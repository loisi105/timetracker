use std::cell::RefCell;
use std::rc::Rc;

use chrono::{Local, TimeZone, Utc};
use gtk4 as gtk;
use gtk4::prelude::*;
use libadwaita as adw;
use libadwaita::prelude::*;
use timetracker_core::{db_path, Database, Segment, SegmentKind};

use crate::ipc_client::notify_daemon_refresh;
use crate::time_fmt::{autofill_hm, parse_date_hm, ts_to_hm};
use crate::widgets::cards::form_field;

/// Modal dialog to split a segment at a given timestamp (e.g. carve out a forgotten break).
pub fn open_split_segment_dialog(
    parent: &adw::ApplicationWindow,
    shared_db: Rc<RefCell<Option<Database>>>,
    segment: Segment,
    on_saved: Rc<dyn Fn()>,
) {
    let win = adw::Window::builder()
        .transient_for(parent)
        .modal(true)
        .title("Split Segment")
        .default_width(380)
        .resizable(false)
        .build();

    let root = gtk::Box::new(gtk::Orientation::Vertical, 0);
    root.append(&adw::HeaderBar::new());

    let body = gtk::Box::new(gtk::Orientation::Vertical, 12);
    body.set_margin_top(16);
    body.set_margin_bottom(18);
    body.set_margin_start(18);
    body.set_margin_end(18);

    let now = Utc::now().timestamp();
    let seg_end = segment.end_ts.unwrap_or(now);
    let mid_ts = segment.start_ts + (seg_end - segment.start_ts) / 2;
    let seg_date = Utc
        .timestamp_opt(mid_ts, 0)
        .single()
        .map(|u| u.with_timezone(&Local).date_naive())
        .unwrap_or_else(|| Local::now().date_naive());

    let info = gtk::Label::new(Some(&format!(
        "Segment {} – {} ({})",
        ts_to_hm(segment.start_ts),
        ts_to_hm(seg_end),
        segment.kind
    )));
    info.add_css_class("tt-muted");
    info.set_xalign(0.0);

    let split_entry = gtk::Entry::builder()
        .text(ts_to_hm(mid_ts))
        .placeholder_text("HH:MM")
        .build();
    autofill_hm(&split_entry);
    let kind_dd = gtk::DropDown::from_strings(&["Break", "Work"]);
    let label_entry = gtk::Entry::builder()
        .placeholder_text("Second part label (e.g. Lunch)")
        .build();

    let err_lbl = gtk::Label::new(None);
    err_lbl.add_css_class("tt-neg");
    err_lbl.set_xalign(0.0);
    err_lbl.set_wrap(true);
    err_lbl.set_wrap_mode(gtk::pango::WrapMode::WordChar);
    err_lbl.set_visible(false);

    body.append(&info);
    body.append(&form_field("Split Time (HH:MM)", &split_entry));
    body.append(&form_field("Second Half Type", &kind_dd));
    body.append(&form_field("Second Half Label", &label_entry));
    body.append(&err_lbl);

    let btns = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    btns.set_halign(gtk::Align::End);
    let cancel = gtk::Button::with_label("Cancel");
    let ok = gtk::Button::with_label("Split");
    ok.add_css_class("suggested-action");
    btns.append(&cancel);
    btns.append(&ok);
    body.append(&btns);

    root.append(&body);
    win.set_content(Some(&root));

    let win_cancel = win.clone();
    cancel.connect_clicked(move |_| win_cancel.close());

    let win_ok = win.clone();
    ok.connect_clicked(move |_| {
        let Some(mut split_ts) = parse_date_hm(seg_date, split_entry.text().as_str()) else {
            err_lbl.set_text("Invalid time (use HH:MM)");
            err_lbl.set_visible(true);
            return;
        };
        if split_ts <= segment.start_ts {
            if let Some(next_d) = seg_date.succ_opt() {
                if let Some(next_ts) = parse_date_hm(next_d, split_entry.text().as_str()) {
                    split_ts = next_ts;
                }
            }
        }
        let second_kind = if kind_dd.selected() == 0 {
            SegmentKind::Break
        } else {
            SegmentKind::Work
        };
        let lbl = label_entry.text().trim().to_string();
        let lbl_opt = (!lbl.is_empty()).then_some(lbl.as_str());

        let res = (|| -> timetracker_core::Result<()> {
            let mut slot = shared_db.borrow_mut();
            if slot.is_none() {
                *slot = Some(Database::open(&db_path())?);
            }
            let db = slot.as_ref().expect("database initialized");
            db.split_segment(
                segment.id,
                split_ts,
                second_kind,
                lbl_opt,
                Utc::now().timestamp(),
            )?;
            Ok(())
        })();

        match res {
            Ok(()) => {
                notify_daemon_refresh();
                on_saved();
                win_ok.close();
            }
            Err(e) => {
                err_lbl.set_text(&e.to_string());
                err_lbl.set_visible(true);
            }
        }
    });

    win.present();
}
