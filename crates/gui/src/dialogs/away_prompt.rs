use std::cell::RefCell;
use std::rc::Rc;

use chrono::{Local, TimeZone, Utc};
use gtk4 as gtk;
use gtk4::prelude::*;
use libadwaita as adw;
use libadwaita::prelude::*;
use timetracker_core::{
    db_path, default_away_action, format_duration_hm, AwayDefaultAction, AwayResolution, Database,
    IpcRequest, PendingAway,
};

use crate::ipc_client::send_ipc;
use crate::widgets::cards::wrap_row;

pub fn build_prompt_window(
    app: &adw::Application,
    target_pending_id: Option<i64>,
) -> Option<adw::ApplicationWindow> {
    let db = Database::open(&db_path()).ok()?;
    let pending = match target_pending_id {
        Some(id) => db
            .get_pending_away(id)
            .ok()
            .flatten()
            .filter(|p| !p.resolved),
        None => db.unresolved_away_prompts().ok()?.into_iter().next(),
    }?;
    let settings = db.get_settings().unwrap_or_default();
    let has_later_work = db
        .has_later_work_after_away(&pending, Utc::now().timestamp())
        .unwrap_or(false);

    Some(create_prompt_dialog(
        Some(app),
        pending,
        settings.break_presets,
        has_later_work,
        None,
    ))
}

pub fn create_prompt_dialog(
    app: Option<&adw::Application>,
    pending: PendingAway,
    presets: Vec<String>,
    has_later_work: bool,
    on_done: Option<Rc<dyn Fn()>>,
) -> adw::ApplicationWindow {
    let window = build_dialog_shell(app);
    let away_start = pending.away_start_ts;
    let away_end = pending
        .away_end_ts
        .unwrap_or_else(|| Utc::now().timestamp());
    let duration_secs = (away_end - away_start).max(0);
    let default_action = default_away_action(away_start, away_end, &Local);

    let root = gtk::Box::new(gtk::Orientation::Vertical, 0);
    root.append(&adw::HeaderBar::new());

    let body = gtk::Box::new(gtk::Orientation::Vertical, 14);
    body.set_margin_top(16);
    body.set_margin_bottom(20);
    body.set_margin_start(20);
    body.set_margin_end(20);

    body.append(&build_summary_card(
        away_start,
        away_end,
        duration_secs,
        &pending.trigger_kind,
    ));

    let choices = build_choice_radios(away_start, away_end, default_action, has_later_work);
    body.append(&choices.container);

    let (break_box, lbl_entry) =
        build_break_label_controls(&presets, duration_secs, &choices.btn_break);
    body.append(&break_box);

    let error_lbl = gtk::Label::new(None);
    error_lbl.add_css_class("tt-neg");
    error_lbl.set_xalign(0.0);
    error_lbl.set_wrap(true);
    error_lbl.set_wrap_mode(gtk::pango::WrapMode::WordChar);
    error_lbl.set_visible(false);
    body.append(&error_lbl);

    let (actions, later_btn, confirm_btn) = build_action_buttons();
    body.append(&actions);

    root.append(&body);
    window.set_content(Some(&root));
    window.set_default_widget(Some(&confirm_btn));

    let confirm_focus = confirm_btn.clone();
    window.connect_show(move |_| {
        confirm_focus.grab_focus();
    });

    wire_prompt_handlers(
        &window,
        pending.id,
        choices,
        lbl_entry,
        error_lbl,
        later_btn,
        confirm_btn,
        on_done,
    );

    window
}

fn build_dialog_shell(app: Option<&adw::Application>) -> adw::ApplicationWindow {
    let mut builder = adw::ApplicationWindow::builder()
        .title("Classify Away Time")
        .default_width(460)
        .resizable(false);
    if let Some(a) = app {
        builder = builder.application(a);
    }
    builder.build()
}

fn local_dt(ts: i64) -> chrono::DateTime<Local> {
    Utc.timestamp_opt(ts, 0)
        .single()
        .map(|u| u.with_timezone(&Local))
        .unwrap_or_else(Local::now)
}

fn build_summary_card(
    away_start: i64,
    away_end: i64,
    duration_secs: i64,
    trigger: &str,
) -> gtk::Box {
    let start_local = local_dt(away_start);
    let end_local = local_dt(away_end);

    let span_text = if start_local.date_naive() != end_local.date_naive() {
        format!(
            "{}  →  {}",
            start_local.format("%a %d.%m %H:%M"),
            end_local.format("%a %d.%m %H:%M")
        )
    } else {
        format!(
            "{}  –  {}",
            start_local.format("%H:%M"),
            end_local.format("%H:%M")
        )
    };

    let card = gtk::Box::new(gtk::Orientation::Vertical, 4);
    card.add_css_class("tt-card");

    let headline = gtk::Label::new(Some(&format!(
        "You were away for {}",
        format_duration_hm(duration_secs)
    )));
    headline.add_css_class("tt-section-title");
    headline.set_xalign(0.0);

    let sub = gtk::Label::new(Some(&format!("{span_text}  ·  trigger: {trigger}")));
    sub.add_css_class("tt-muted");
    sub.add_css_class("tt-mono");
    sub.set_xalign(0.0);

    card.append(&headline);
    card.append(&sub);
    card
}

struct ChoiceRadios {
    container: gtk::Box,
    btn_work: gtk::CheckButton,
    btn_break: gtk::CheckButton,
    btn_split: gtk::CheckButton,
}

fn build_choice_radios(
    away_start: i64,
    away_end: i64,
    default_action: AwayDefaultAction,
    has_later_work: bool,
) -> ChoiceRadios {
    let start_hm = local_dt(away_start).format("%H:%M").to_string();
    let end_hm = local_dt(away_end).format("%H:%M").to_string();

    let container = gtk::Box::new(gtk::Orientation::Vertical, 8);
    let btn_work = gtk::CheckButton::with_label("Keep as Work  (continuous work session)");
    let btn_break = gtk::CheckButton::with_label("Mark as Break");
    btn_break.set_group(Some(&btn_work));

    let btn_split = gtk::CheckButton::with_label(&format!(
        "End previous day at {start_hm} & start new day at {end_hm}"
    ));
    btn_split.set_group(Some(&btn_work));

    let btn_end = gtk::CheckButton::with_label(&if has_later_work {
        format!("End Workday at {start_hm} (unavailable — later work exists)")
    } else {
        format!("End Workday at {start_hm}  (stop tracking)")
    });
    btn_end.set_group(Some(&btn_work));
    btn_end.set_sensitive(!has_later_work);

    match default_action {
        AwayDefaultAction::KeepWork => btn_work.set_active(true),
        AwayDefaultAction::MarkBreak => btn_break.set_active(true),
        AwayDefaultAction::EndPreviousStartNew => btn_split.set_active(true),
    }

    for btn in [&btn_work, &btn_break, &btn_split, &btn_end] {
        btn.add_css_class("tt-choice-card");
        container.append(btn);
    }

    ChoiceRadios {
        container,
        btn_work,
        btn_break,
        btn_split,
    }
}

fn build_break_label_controls(
    presets: &[String],
    duration_secs: i64,
    btn_break: &gtk::CheckButton,
) -> (gtk::Box, gtk::Entry) {
    let break_box = gtk::Box::new(gtk::Orientation::Vertical, 8);
    let default_lbl = if duration_secs > 40 * 60 {
        "Lunch"
    } else {
        "Break"
    };
    let lbl_entry = gtk::Entry::builder()
        .placeholder_text("Break reason (e.g. Lunch)")
        .text(default_lbl)
        .build();

    let chips = wrap_row(6);
    for preset in presets {
        let chip = gtk::Button::with_label(preset);
        chip.add_css_class("tt-chip");
        let entry_ref = lbl_entry.clone();
        let break_ref = btn_break.clone();
        let text = preset.clone();
        chip.connect_clicked(move |_| {
            entry_ref.set_text(&text);
            break_ref.set_active(true);
        });
        chips.append(&chip);
    }

    break_box.append(&chips);
    break_box.append(&lbl_entry);
    break_box.set_visible(btn_break.is_active());

    let box_ref = break_box.clone();
    btn_break.connect_toggled(move |b| box_ref.set_visible(b.is_active()));

    (break_box, lbl_entry)
}

fn build_action_buttons() -> (gtk::Box, gtk::Button, gtk::Button) {
    let actions = gtk::Box::new(gtk::Orientation::Horizontal, 10);
    actions.set_halign(gtk::Align::End);
    actions.set_margin_top(6);

    let later_btn = gtk::Button::with_label("Decide Later");
    let confirm_btn = gtk::Button::with_label("Confirm");
    confirm_btn.add_css_class("suggested-action");
    actions.append(&later_btn);
    actions.append(&confirm_btn);
    (actions, later_btn, confirm_btn)
}

#[allow(clippy::too_many_arguments)]
fn wire_prompt_handlers(
    window: &adw::ApplicationWindow,
    pending_id: i64,
    choices: ChoiceRadios,
    lbl_entry: gtk::Entry,
    error_lbl: gtk::Label,
    later_btn: gtk::Button,
    confirm_btn: gtk::Button,
    on_done: Option<Rc<dyn Fn()>>,
) {
    let resolved_once = Rc::new(RefCell::new(false));
    let do_confirm = {
        let window = window.clone();
        let lbl_entry = lbl_entry.clone();
        let error_lbl = error_lbl.clone();
        Rc::new(move || {
            if *resolved_once.borrow() {
                return;
            }

            let resolution = if choices.btn_work.is_active() {
                AwayResolution::KeepWork
            } else if choices.btn_break.is_active() {
                let text = lbl_entry.text().trim().to_string();
                AwayResolution::MarkBreak {
                    label: (!text.is_empty()).then_some(text),
                }
            } else if choices.btn_split.is_active() {
                AwayResolution::EndPreviousStartNew
            } else {
                AwayResolution::EndWorkday
            };

            match send_ipc(IpcRequest::ResolveAway {
                pending_id,
                resolution,
            }) {
                Ok(_) => {
                    *resolved_once.borrow_mut() = true;
                    if let Some(cb) = &on_done {
                        cb();
                    }
                    window.close();
                }
                Err(err) => {
                    error_lbl.set_text(&err.to_string());
                    error_lbl.set_visible(true);
                }
            }
        })
    };

    let c1 = Rc::clone(&do_confirm);
    confirm_btn.connect_clicked(move |_| c1());

    let c2 = Rc::clone(&do_confirm);
    lbl_entry.connect_activate(move |_| c2());

    let win = window.clone();
    later_btn.connect_clicked(move |_| win.close());
}
