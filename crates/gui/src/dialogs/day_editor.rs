use std::cell::RefCell;
use std::rc::Rc;

use chrono::{NaiveDate, Utc};
use gtk4 as gtk;
use gtk4::prelude::*;
use libadwaita as adw;
use libadwaita::prelude::*;
use timetracker_core::{
    db_path, format_duration_hm, AbsencePortion, Database, DayRecord, DayStatus, DaySummary,
};

use crate::dialogs::segment_editor::open_segment_editor;
use crate::dialogs::split_segment::open_split_segment_dialog;
use crate::ipc_client::notify_daemon_refresh;
use crate::time_fmt::{autofill_hm, ts_to_hm};
use crate::widgets::badges::segment_kind_pill;
use crate::widgets::cards::{clear_box, click_activates, icon_action_button, section_title, wrap_row};
use crate::widgets::location_picker::LocationPicker;

/// Modal dialog for inspecting & editing a single day (status, location, segments, notes).
pub fn open_day_editor(
    parent: &adw::ApplicationWindow,
    shared_db: Rc<RefCell<Option<Database>>>,
    date: NaiveDate,
    on_changed: Rc<dyn Fn()>,
) {
    let win = adw::Window::builder()
        .transient_for(parent)
        .modal(true)
        .title(format!("Day — {}", date.format("%A, %d.%m.%Y")))
        .default_width(560)
        .default_height(620)
        .width_request(340)
        .build();

    let toast_overlay = adw::ToastOverlay::new();
    let root = gtk::Box::new(gtk::Orientation::Vertical, 0);
    root.append(&adw::HeaderBar::new());

    let scroll = gtk::ScrolledWindow::builder()
        .vexpand(true)
        .hexpand(true)
        .hscrollbar_policy(gtk::PolicyType::Never)
        .build();
    let content = gtk::Box::new(gtk::Orientation::Vertical, 14);
    content.set_margin_top(14);
    content.set_margin_bottom(18);
    content.set_margin_start(14);
    content.set_margin_end(14);
    scroll.set_child(Some(&content));
    root.append(&scroll);

    toast_overlay.set_child(Some(&root));
    win.set_content(Some(&toast_overlay));

    // Use Weak reference + close_request cleanup to avoid Rc memory cycles
    type RefreshSlot = Rc<RefCell<Option<Rc<dyn Fn()>>>>;
    let refresh_slot: RefreshSlot = Rc::new(RefCell::new(None));
    let slot_weak = Rc::downgrade(&refresh_slot);
    let parent_ref = parent.clone();
    let toast_ref = toast_overlay.clone();

    let render: Rc<dyn Fn()> = Rc::new(move || {
        clear_box(&content);
        let now = Utc::now().timestamp();
        let loaded = {
            let mut slot = shared_db.borrow_mut();
            if slot.is_none() {
                *slot = Database::open(&db_path()).ok();
            }
            slot.as_ref().and_then(|db| {
                Some((
                    db.day_summary(date, now).ok()?,
                    db.get_day_record(date).ok()?,
                ))
            })
        };
        let Some((summary, rec)) = loaded else {
            toast_ref.add_toast(adw::Toast::new("Failed to open local database"));
            return;
        };

        let on_update: Rc<dyn Fn()> = {
            let on_changed = Rc::clone(&on_changed);
            let slot_weak = slot_weak.clone();
            Rc::new(move || {
                on_changed();
                if let Some(slot) = slot_weak.upgrade() {
                    if let Some(ref f) = *slot.borrow() {
                        f();
                    }
                }
            })
        };

        content.append(&build_day_meta_card(
            Rc::clone(&shared_db),
            date,
            &rec,
            &toast_ref,
            Rc::clone(&on_update),
        ));
        content.append(&build_day_segments_card(
            &parent_ref,
            Rc::clone(&shared_db),
            &toast_ref,
            date,
            &summary,
            Rc::clone(&on_update),
        ));
        content.append(&build_day_notes_card(
            Rc::clone(&shared_db),
            date,
            &summary,
            &toast_ref,
            Rc::clone(&on_update),
        ));
    });

    *refresh_slot.borrow_mut() = Some(Rc::clone(&render));
    render();

    let cleanup_slot = Rc::clone(&refresh_slot);
    win.connect_close_request(move |_| {
        cleanup_slot.borrow_mut().take();
        gtk::glib::Propagation::Proceed
    });

    win.present();
}

fn with_shared_db<T>(
    shared_db: &Rc<RefCell<Option<Database>>>,
    f: impl FnOnce(&Database) -> timetracker_core::Result<T>,
) -> timetracker_core::Result<T> {
    let mut slot = shared_db.borrow_mut();
    if slot.is_none() {
        *slot = Some(Database::open(&db_path())?);
    }
    let db = slot.as_ref().expect("database initialized");
    f(db)
}

fn build_day_meta_card(
    shared_db: Rc<RefCell<Option<Database>>>,
    date: NaiveDate,
    rec: &DayRecord,
    toast: &adw::ToastOverlay,
    on_update: Rc<dyn Fn()>,
) -> gtk::Box {
    let card = gtk::Box::new(gtk::Orientation::Vertical, 10);
    card.add_css_class("tt-card");

    let top_row = wrap_row(8);
    let status_dd = gtk::DropDown::from_strings(&["Workday", "Sick", "Vacation", "Public Holiday"]);
    status_dd.set_selected(match rec.status {
        DayStatus::Normal => 0,
        DayStatus::Sick => 1,
        DayStatus::Vacation => 2,
        DayStatus::PublicHoliday => 3,
    });

    let portion_dd = gtk::DropDown::from_strings(&["Full Day", "Half Day", "Remainder of Day"]);
    portion_dd.set_selected(match rec.absence_portion {
        AbsencePortion::Half => 1,
        AbsencePortion::Remainder => 2,
        _ => 0,
    });
    portion_dd.set_sensitive(rec.status.is_absence());

    let p_dd = portion_dd.clone();
    status_dd.connect_selected_notify(move |dd| p_dd.set_sensitive(dd.selected() != 0));

    let loc_picker =
        LocationPicker::new(rec.location.as_deref().unwrap_or(""), Some("No location"));

    top_row.append(&status_dd);
    top_row.append(&portion_dd);
    top_row.append(loc_picker.widget());

    let note_row = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    let note_entry = gtk::Entry::builder()
        .text(&rec.day_note)
        .placeholder_text("Day note / summary…")
        .width_chars(0)
        .hexpand(true)
        .build();
    let save_btn = gtk::Button::with_label("Save Day");
    save_btn.add_css_class("suggested-action");
    note_row.append(&note_entry);
    note_row.append(&save_btn);

    let toast_c = toast.clone();
    save_btn.connect_clicked(move |_| {
        let status = match status_dd.selected() {
            1 => DayStatus::Sick,
            2 => DayStatus::Vacation,
            3 => DayStatus::PublicHoliday,
            _ => DayStatus::Normal,
        };
        let portion = if status.is_absence() {
            match portion_dd.selected() {
                1 => AbsencePortion::Half,
                2 => AbsencePortion::Remainder,
                _ => AbsencePortion::Full,
            }
        } else {
            AbsencePortion::None
        };
        let now = Utc::now().timestamp();
        let res = with_shared_db(&shared_db, |db| {
            db.set_day_status(date, status, portion, now)?;
            db.set_day_location(date, &loc_picker.value(), "manual", now)?;
            db.set_day_note(date, note_entry.text().as_str(), now)?;
            Ok(())
        });
        match res {
            Ok(()) => {
                notify_daemon_refresh();
                toast_c.add_toast(adw::Toast::new("Day saved"));
                on_update();
            }
            Err(e) => toast_c.add_toast(adw::Toast::new(&format!("Save failed: {e}"))),
        }
    });

    card.append(&top_row);
    card.append(&note_row);
    card
}

fn build_day_segments_card(
    parent: &adw::ApplicationWindow,
    shared_db: Rc<RefCell<Option<Database>>>,
    toast: &adw::ToastOverlay,
    date: NaiveDate,
    summary: &DaySummary,
    on_update: Rc<dyn Fn()>,
) -> gtk::Box {
    let card = gtk::Box::new(gtk::Orientation::Vertical, 8);
    card.add_css_class("tt-card");

    let hdr = wrap_row(8);
    let title = section_title(&format!(
        "Segments — Work {} · Breaks {}",
        format_duration_hm(summary.worked_secs),
        format_duration_hm(summary.break_secs),
    ));
    title.set_hexpand(true);

    let add_btn = gtk::Button::with_label("+ Add");
    {
        let parent = parent.clone();
        let db_ref = Rc::clone(&shared_db);
        let on_update = Rc::clone(&on_update);
        add_btn.connect_clicked(move |_| {
            open_segment_editor(
                &parent,
                Rc::clone(&db_ref),
                date,
                None,
                Rc::clone(&on_update),
            );
        });
    }
    hdr.append(&title);
    hdr.append(&add_btn);
    card.append(&hdr);

    let mut slices = Vec::new();
    slices.extend(summary.work_slices.iter().cloned());
    slices.extend(summary.break_slices.iter().cloned());
    slices.sort_by_key(|s| s.start_ts);

    if slices.is_empty() {
        let empty = gtk::Label::new(Some("No segments logged for this day."));
        empty.add_css_class("tt-muted");
        empty.set_xalign(0.0);
        card.append(&empty);
        return card;
    }

    for (idx, slice) in slices.iter().enumerate() {
        let next_merge_id = slices
            .get(idx + 1)
            .filter(|next| next.kind == slice.kind && next.segment_id != slice.segment_id)
            .map(|next| next.segment_id);

        let row = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        row.add_css_class("tt-row-item");

        let badge = segment_kind_pill(slice.kind, slice.label.as_deref());
        let span = gtk::Label::new(Some(&format!(
            "{}–{} · {}",
            ts_to_hm(slice.start_ts),
            if slice.is_active {
                "now".to_string()
            } else {
                ts_to_hm(slice.end_ts)
            },
            format_duration_hm(slice.duration_secs),
        )));
        span.add_css_class("tt-mono");
        span.set_hexpand(true);
        span.set_xalign(0.0);
        span.set_ellipsize(gtk::pango::EllipsizeMode::End);

        let edit_btn = icon_action_button("document-edit-symbolic", "Edit segment");
        let split_btn = icon_action_button("edit-cut-symbolic", "Split segment");
        let del_btn = icon_action_button("user-trash-symbolic", "Delete segment");

        let seg_id = slice.segment_id;
        {
            let parent = parent.clone();
            let db_ref = Rc::clone(&shared_db);
            let on_update = Rc::clone(&on_update);
            edit_btn.connect_clicked(move |_| {
                if let Ok(Some(seg)) = with_shared_db(&db_ref, |db| db.get_segment(seg_id)) {
                    open_segment_editor(
                        &parent,
                        Rc::clone(&db_ref),
                        date,
                        Some(seg),
                        Rc::clone(&on_update),
                    );
                }
            });
        }
        {
            let parent = parent.clone();
            let db_ref = Rc::clone(&shared_db);
            let on_update = Rc::clone(&on_update);
            split_btn.connect_clicked(move |_| {
                if let Ok(Some(seg)) = with_shared_db(&db_ref, |db| db.get_segment(seg_id)) {
                    open_split_segment_dialog(
                        &parent,
                        Rc::clone(&db_ref),
                        seg,
                        Rc::clone(&on_update),
                    );
                }
            });
        }

        click_activates(&badge, &edit_btn);
        click_activates(&span, &edit_btn);
        row.append(&badge);
        row.append(&span);
        row.append(&edit_btn);
        row.append(&split_btn);

        if let Some(next_id) = next_merge_id {
            let merge_btn = icon_action_button("insert-link-symbolic", "Merge with next segment");
            let toast_m = toast.clone();
            let db_ref = Rc::clone(&shared_db);
            let on_update = Rc::clone(&on_update);
            merge_btn.connect_clicked(move |_| {
                let res = with_shared_db(&db_ref, |db| {
                    db.merge_segments(seg_id, next_id, Utc::now().timestamp())
                });
                match res {
                    Ok(_) => {
                        notify_daemon_refresh();
                        toast_m.add_toast(adw::Toast::new("Segments merged"));
                        on_update();
                    }
                    Err(e) => toast_m.add_toast(adw::Toast::new(&format!("Merge failed: {e}"))),
                }
            });
            row.append(&merge_btn);
        }

        {
            let toast_d = toast.clone();
            let db_ref = Rc::clone(&shared_db);
            let on_update = Rc::clone(&on_update);
            del_btn.connect_clicked(move |_| {
                let res = with_shared_db(&db_ref, |db| db.delete_segment(seg_id));
                match res {
                    Ok(deleted) => {
                        notify_daemon_refresh();
                        let undo_toast = adw::Toast::builder()
                            .title("Segment deleted")
                            .button_label("Undo")
                            .build();
                        let on_undo = Rc::clone(&on_update);
                        let toast_err = toast_d.clone();
                        let db_undo = Rc::clone(&db_ref);
                        undo_toast.connect_button_clicked(move |_| {
                            let r = with_shared_db(&db_undo, |db| {
                                db.restore_segment(&deleted, Utc::now().timestamp())
                            });
                            match r {
                                Ok(_) => {
                                    notify_daemon_refresh();
                                    on_undo();
                                }
                                Err(e) => toast_err
                                    .add_toast(adw::Toast::new(&format!("Undo failed: {e}"))),
                            }
                        });
                        toast_d.add_toast(undo_toast);
                        on_update();
                    }
                    Err(e) => toast_d.add_toast(adw::Toast::new(&format!("Delete failed: {e}"))),
                }
            });
        }

        row.append(&del_btn);
        card.append(&row);
    }

    card
}

fn build_day_notes_card(
    shared_db: Rc<RefCell<Option<Database>>>,
    date: NaiveDate,
    summary: &DaySummary,
    toast: &adw::ToastOverlay,
    on_update: Rc<dyn Fn()>,
) -> gtk::Box {
    let card = gtk::Box::new(gtk::Orientation::Vertical, 8);
    card.add_css_class("tt-card");
    card.append(&section_title("Meeting & Part-of-Day Notes"));

    let text_row = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    let n_text = gtk::Entry::builder()
        .placeholder_text("Meeting / note…")
        .width_chars(0)
        .hexpand(true)
        .build();
    let add_btn = gtk::Button::with_label("Add");
    text_row.append(&n_text);
    text_row.append(&add_btn);

    let time_row = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    let n_start = gtk::Entry::builder()
        .placeholder_text("10:00")
        .width_chars(5)
        .max_width_chars(6)
        .build();
    let n_end = gtk::Entry::builder()
        .placeholder_text("11:00")
        .width_chars(5)
        .max_width_chars(6)
        .build();
    autofill_hm(&n_start);
    autofill_hm(&n_end);
    time_row.append(
        &gtk::Label::builder()
            .label("TIME (OPT.)")
            .css_classes(["tt-kpi-label"])
            .build(),
    );
    time_row.append(&n_start);
    time_row.append(&gtk::Label::new(Some("–")));
    time_row.append(&n_end);

    {
        let on_update = Rc::clone(&on_update);
        let toast_a = toast.clone();
        let db_ref = Rc::clone(&shared_db);
        add_btn.connect_clicked(move |_| {
            let text = n_text.text().trim().to_string();
            if text.is_empty() {
                return;
            }
            let res = with_shared_db(&db_ref, |db| {
                db.add_note(
                    date,
                    Some(n_start.text().as_str()),
                    Some(n_end.text().as_str()),
                    &text,
                    Utc::now().timestamp(),
                )
            });
            match res {
                Ok(_) => {
                    notify_daemon_refresh();
                    on_update();
                }
                Err(e) => toast_a.add_toast(adw::Toast::new(&format!("Note failed: {e}"))),
            }
        });
    }

    card.append(&text_row);
    card.append(&time_row);

    for note in &summary.notes {
        let row = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        row.add_css_class("tt-row-item");
        let prefix = match (&note.start_time, &note.end_time) {
            (Some(s), Some(e)) => format!("{s}–{e}  "),
            (Some(s), None) => format!("{s}  "),
            _ => String::new(),
        };
        let lbl = gtk::Label::new(Some(&format!("{prefix}{}", note.content)));
        lbl.set_hexpand(true);
        lbl.set_xalign(0.0);
        lbl.set_wrap(true);
        lbl.set_wrap_mode(gtk::pango::WrapMode::WordChar);

        let del_btn = icon_action_button("user-trash-symbolic", "Delete note");
        let nid = note.id;
        let on_update = Rc::clone(&on_update);
        let toast_d = toast.clone();
        let db_ref = Rc::clone(&shared_db);
        del_btn.connect_clicked(move |_| {
            let res = with_shared_db(&db_ref, |db| db.delete_note(nid));
            match res {
                Ok(()) => {
                    notify_daemon_refresh();
                    on_update();
                }
                Err(e) => toast_d.add_toast(adw::Toast::new(&format!("Delete failed: {e}"))),
            }
        });

        row.append(&lbl);
        row.append(&del_btn);
        card.append(&row);
    }

    card
}
