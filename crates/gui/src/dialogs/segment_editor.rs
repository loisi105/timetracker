use std::cell::RefCell;
use std::rc::Rc;

use chrono::{Local, NaiveDate, TimeZone, Utc};
use gtk4 as gtk;
use gtk4::prelude::*;
use libadwaita as adw;
use libadwaita::prelude::*;
use timetracker_core::{db_path, Database, Segment, SegmentKind, SegmentSource};

use crate::ipc_client::notify_daemon_refresh;
use crate::time_fmt::{autofill_hm, parse_date_hm, ts_to_hm};
use crate::widgets::cards::form_field;

/// Modal dialog to add or edit a single work/break segment (supports overnight end dates).
pub fn open_segment_editor(
    parent: &adw::ApplicationWindow,
    shared_db: Rc<RefCell<Option<Database>>>,
    default_date: NaiveDate,
    existing: Option<Segment>,
    on_saved: Rc<dyn Fn()>,
) {
    let win = adw::Window::builder()
        .transient_for(parent)
        .modal(true)
        .title(if existing.is_some() {
            "Edit Segment"
        } else {
            "Add Segment"
        })
        .default_width(420)
        .resizable(false)
        .build();

    let root = gtk::Box::new(gtk::Orientation::Vertical, 0);
    root.append(&adw::HeaderBar::new());

    let body = gtk::Box::new(gtk::Orientation::Vertical, 12);
    body.set_margin_top(16);
    body.set_margin_bottom(18);
    body.set_margin_start(18);
    body.set_margin_end(18);

    let start_date = existing
        .as_ref()
        .and_then(|s| Utc.timestamp_opt(s.start_ts, 0).single())
        .map(|u| u.with_timezone(&Local).date_naive())
        .unwrap_or(default_date);

    let end_date = existing
        .as_ref()
        .and_then(|s| s.end_ts)
        .and_then(|e| Utc.timestamp_opt(e, 0).single())
        .map(|u| u.with_timezone(&Local).date_naive())
        .unwrap_or(start_date);

    let kind_dd = gtk::DropDown::from_strings(&["Work", "Break"]);
    if let Some(ref s) = existing {
        kind_dd.set_selected(match s.kind {
            SegmentKind::Work => 0,
            SegmentKind::Break => 1,
        });
    }

    let start_date_entry = gtk::Entry::builder()
        .text(start_date.format("%Y-%m-%d").to_string())
        .placeholder_text("YYYY-MM-DD")
        .build();
    let start_time_entry = gtk::Entry::builder()
        .text(
            existing
                .as_ref()
                .map(|s| ts_to_hm(s.start_ts))
                .unwrap_or_else(|| "09:00".to_string()),
        )
        .placeholder_text("HH:MM")
        .build();

    let end_date_entry = gtk::Entry::builder()
        .text(end_date.format("%Y-%m-%d").to_string())
        .placeholder_text("YYYY-MM-DD")
        .build();
    let end_time_entry = gtk::Entry::builder()
        .text(
            existing
                .as_ref()
                .and_then(|s| s.end_ts.map(ts_to_hm))
                .unwrap_or_else(|| {
                    if existing.is_some() {
                        String::new()
                    } else {
                        "10:00".to_string()
                    }
                }),
        )
        .placeholder_text("HH:MM (blank if active)")
        .build();
    autofill_hm(&start_time_entry);
    autofill_hm(&end_time_entry);

    let label_entry = gtk::Entry::builder()
        .text(
            existing
                .as_ref()
                .and_then(|s| s.label.clone())
                .unwrap_or_default(),
        )
        .placeholder_text("Optional label (e.g. Lunch)")
        .build();

    let hint_lbl = gtk::Label::new(Some(
        "Tip: Adding a past Break over an existing Work block automatically carves it out of work time (start cannot be in the future; end may be up to 15 min ahead).",
    ));
    hint_lbl.add_css_class("tt-muted");
    hint_lbl.set_xalign(0.0);
    hint_lbl.set_wrap(true);
    hint_lbl.set_wrap_mode(gtk::pango::WrapMode::WordChar);

    let error_lbl = gtk::Label::new(None);
    error_lbl.add_css_class("tt-neg");
    error_lbl.set_xalign(0.0);
    error_lbl.set_wrap(true);
    error_lbl.set_wrap_mode(gtk::pango::WrapMode::WordChar);
    error_lbl.set_visible(false);

    let start_row = gtk::Box::new(gtk::Orientation::Horizontal, 10);
    start_row.append(&form_field("Start Date", &start_date_entry));
    start_row.append(&form_field("Start (HH:MM)", &start_time_entry));

    let end_row = gtk::Box::new(gtk::Orientation::Horizontal, 10);
    end_row.append(&form_field("End Date", &end_date_entry));
    end_row.append(&form_field("End (HH:MM)", &end_time_entry));

    body.append(&form_field("Type", &kind_dd));
    body.append(&start_row);
    body.append(&end_row);
    body.append(&form_field("Label", &label_entry));
    if existing.is_none() {
        body.append(&hint_lbl);
    }
    body.append(&error_lbl);

    let btn_row = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    btn_row.set_halign(gtk::Align::End);
    btn_row.set_margin_top(6);
    let cancel_btn = gtk::Button::with_label("Cancel");
    let save_btn = gtk::Button::with_label("Save");
    save_btn.add_css_class("suggested-action");
    btn_row.append(&cancel_btn);
    btn_row.append(&save_btn);
    body.append(&btn_row);

    root.append(&body);
    win.set_content(Some(&root));

    let win_cancel = win.clone();
    cancel_btn.connect_clicked(move |_| win_cancel.close());

    let win_save = win.clone();
    save_btn.connect_clicked(move |_| {
        match persist_segment(
            &shared_db,
            existing.as_ref(),
            start_date_entry.text().as_str(),
            start_time_entry.text().as_str(),
            end_date_entry.text().as_str(),
            end_time_entry.text().as_str(),
            kind_dd.selected(),
            label_entry.text().as_str(),
        ) {
            Ok(()) => {
                notify_daemon_refresh();
                on_saved();
                win_save.close();
            }
            Err(msg) => {
                error_lbl.set_text(&msg);
                error_lbl.set_visible(true);
            }
        }
    });

    win.present();
}

#[allow(clippy::too_many_arguments)]
fn persist_segment(
    shared_db: &Rc<RefCell<Option<Database>>>,
    existing: Option<&Segment>,
    start_date_str: &str,
    start_hm: &str,
    end_date_str: &str,
    end_hm: &str,
    kind_idx: u32,
    label_raw: &str,
) -> Result<(), String> {
    let start_date = NaiveDate::parse_from_str(start_date_str.trim(), "%Y-%m-%d")
        .map_err(|_| "Invalid start date (use YYYY-MM-DD)".to_string())?;
    let start_ts = parse_date_hm(start_date, start_hm)
        .ok_or_else(|| "Invalid start time (use HH:MM)".to_string())?;

    let end_ts = if end_hm.trim().is_empty() {
        None
    } else {
        let mut end_date = if end_date_str.trim().is_empty() {
            start_date
        } else {
            NaiveDate::parse_from_str(end_date_str.trim(), "%Y-%m-%d")
                .map_err(|_| "Invalid end date (use YYYY-MM-DD)".to_string())?
        };
        let mut candidate = parse_date_hm(end_date, end_hm)
            .ok_or_else(|| "Invalid end time (use HH:MM)".to_string())?;
        // Convenience for overnight segments when end_date was left equal to start_date
        if candidate < start_ts && end_date == start_date {
            if let Some(next_day) = end_date.succ_opt() {
                if let Some(next_ts) = parse_date_hm(next_day, end_hm) {
                    end_date = next_day;
                    candidate = next_ts;
                }
            }
        }
        let _ = end_date;
        if candidate <= start_ts {
            return Err("End time must be after start time".to_string());
        }
        Some(candidate)
    };

    let kind = if kind_idx == 0 {
        SegmentKind::Work
    } else {
        SegmentKind::Break
    };
    let lbl = label_raw.trim();
    let lbl_opt = (!lbl.is_empty()).then_some(lbl);
    let now = Utc::now().timestamp();

    let mut slot = shared_db.borrow_mut();
    if slot.is_none() {
        *slot = Some(Database::open(&db_path()).map_err(|e| e.to_string())?);
    }
    let db = slot.as_ref().expect("database initialized");
    if let Some(ex) = existing {
        db.update_segment(ex.id, start_ts, end_ts, kind, lbl_opt, false, now)
            .map_err(|e| e.to_string())?;
    } else {
        db.insert_segment(
            start_ts,
            end_ts,
            kind,
            lbl_opt,
            SegmentSource::Manual,
            false,
            now,
        )
        .map_err(|e| e.to_string())?;
    }
    Ok(())
}
