use std::rc::Rc;

use chrono::{NaiveDate, Utc};
use gtk4 as gtk;
use gtk4::prelude::*;
use timetracker_core::{DayRecord, DaySummary, IpcRequest};

use crate::ipc_client::{notify_daemon_refresh, send_ipc};
use crate::time_fmt::autofill_hm;
use crate::views::AppContext;
use crate::widgets::cards::{icon_action_button, section_title};

/// Day note card above the meetings card, stacked as one panel.
pub fn build_notes_panel(
    ctx: &AppContext,
    today: NaiveDate,
    rec: &DayRecord,
    summary: &DaySummary,
) -> gtk::Box {
    let panel = gtk::Box::new(gtk::Orientation::Vertical, 14);
    panel.append(&build_day_note_card(ctx, today, rec));
    panel.append(&build_meetings_card(ctx, today, summary));
    panel
}

fn build_day_note_card(ctx: &AppContext, today: NaiveDate, rec: &DayRecord) -> gtk::Box {
    let card = gtk::Box::new(gtk::Orientation::Vertical, 10);
    card.add_css_class("tt-card");
    card.append(&section_title("Notes"));
    card.append(&build_day_note_input(ctx, today, &rec.day_note));
    card
}

fn build_meetings_card(ctx: &AppContext, today: NaiveDate, summary: &DaySummary) -> gtk::Box {
    let card = gtk::Box::new(gtk::Orientation::Vertical, 10);
    card.add_css_class("tt-card");
    card.append(&section_title("Meetings"));
    card.append(&build_meeting_note_input(ctx, today));

    if summary.notes.is_empty() {
        let empty = gtk::Label::new(Some("No meetings added yet."));
        empty.add_css_class("tt-muted");
        empty.set_xalign(0.0);
        card.append(&empty);
    } else {
        for note in &summary.notes {
            card.append(&build_note_row(ctx, note));
        }
    }

    card
}

fn build_day_note_input(ctx: &AppContext, today: NaiveDate, current_note: &str) -> gtk::Box {
    let row = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    let entry = gtk::Entry::builder()
        .text(current_note)
        .placeholder_text("Day note / summary…")
        .width_chars(0)
        .hexpand(true)
        .build();
    let save_btn = gtk::Button::with_label("Save");
    row.append(&entry);
    row.append(&save_btn);

    let ctx_n = ctx.clone();
    save_btn.connect_clicked(move |_| {
        match ctx_n.with_db(|db| {
            Ok(db.set_day_note(today, entry.text().as_str(), Utc::now().timestamp())?)
        }) {
            Ok(_) => {
                notify_daemon_refresh();
                ctx_n.notify("Day note saved");
            }
            Err(e) => ctx_n.notify_err("Failed to save note", e),
        }
    });

    row
}

fn build_meeting_note_input(ctx: &AppContext, today: NaiveDate) -> gtk::Box {
    let box_col = gtk::Box::new(gtk::Orientation::Vertical, 6);

    let text_row = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    let text_e = gtk::Entry::builder()
        .placeholder_text("Meeting or part-of-day note…")
        .width_chars(0)
        .hexpand(true)
        .build();
    let add_btn = gtk::Button::with_label("Add");
    text_row.append(&text_e);
    text_row.append(&add_btn);

    let time_row = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    let time_lbl = gtk::Label::new(Some("TIME (OPT.)"));
    time_lbl.add_css_class("tt-kpi-label");
    let start_e = gtk::Entry::builder()
        .placeholder_text("10:00")
        .width_chars(5)
        .max_width_chars(6)
        .build();
    let dash = gtk::Label::new(Some("–"));
    dash.add_css_class("tt-muted");
    let end_e = gtk::Entry::builder()
        .placeholder_text("11:00")
        .width_chars(5)
        .max_width_chars(6)
        .build();
    autofill_hm(&start_e);
    autofill_hm(&end_e);

    time_row.append(&time_lbl);
    time_row.append(&start_e);
    time_row.append(&dash);
    time_row.append(&end_e);

    box_col.append(&text_row);
    box_col.append(&time_row);

    let submit = {
        let ctx_a = ctx.clone();
        let text_ref = text_e.clone();
        Rc::new(move || {
            let content = text_ref.text().trim().to_string();
            if content.is_empty() {
                return;
            }
            let start_raw = start_e.text().trim().to_string();
            let end_raw = end_e.text().trim().to_string();
            match send_ipc(IpcRequest::AddNote {
                date: Some(today),
                start_time: (!start_raw.is_empty()).then_some(start_raw),
                end_time: (!end_raw.is_empty()).then_some(end_raw),
                content,
            }) {
                Ok(_) => ctx_a.refresh(),
                Err(e) => ctx_a.notify_err("Failed to add note", e),
            }
        })
    };

    let s1 = Rc::clone(&submit);
    add_btn.connect_clicked(move |_| s1());
    let s2 = Rc::clone(&submit);
    text_e.connect_activate(move |_| s2());

    box_col
}

fn build_note_row(ctx: &AppContext, note: &timetracker_core::Note) -> gtk::Box {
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

    let del = icon_action_button("user-trash-symbolic", "Delete note");
    let nid = note.id;
    let ctx_d = ctx.clone();
    del.connect_clicked(
        move |_| match ctx_d.with_db(|db| Ok(db.delete_note(nid)?)) {
            Ok(()) => {
                notify_daemon_refresh();
                ctx_d.refresh();
            }
            Err(e) => ctx_d.notify_err("Delete note failed", e),
        },
    );

    row.append(&lbl);
    row.append(&del);
    row
}
