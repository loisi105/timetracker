use std::rc::Rc;

use chrono::NaiveDate;
use gtk4 as gtk;
use gtk4::prelude::*;
use timetracker_core::{
    format_duration_hms, AbsencePortion, AppSettings, DaemonSnapshot, DayRecord, DayStatus,
    IpcRequest, TrackerState,
};

use crate::ipc_client::send_ipc;
use crate::views::AppContext;
use crate::widgets::badges::tracker_state_pill;
use crate::widgets::cards::wrap_row;

pub fn build_hero_card(
    ctx: &AppContext,
    today: NaiveDate,
    snap: &DaemonSnapshot,
    rec: &DayRecord,
    settings: &AppSettings,
) -> gtk::Box {
    let card = gtk::Box::new(gtk::Orientation::Vertical, 12);
    card.add_css_class("tt-hero-card");

    let horizontal = ctx.is_horizontal();
    let top_orient = if horizontal {
        gtk::Orientation::Horizontal
    } else {
        gtk::Orientation::Vertical
    };
    let top = gtk::Box::new(top_orient, 12);
    top.append(&build_timer_column(ctx, today, snap));
    top.append(&build_action_controls(ctx, snap, settings, horizontal));

    card.append(&top);
    card.append(&gtk::Separator::new(gtk::Orientation::Horizontal));
    card.append(&build_day_quick_bar(ctx, today, rec));
    card
}

fn run_action(ctx: &AppContext, req: IpcRequest) {
    match send_ipc(req) {
        Ok(snap) => {
            *ctx.last_snapshot.borrow_mut() = Some(snap);
            ctx.refresh();
        }
        Err(e) => ctx.notify_err("Action failed", e),
    }
}

fn build_timer_column(ctx: &AppContext, today: NaiveDate, snap: &DaemonSnapshot) -> gtk::Box {
    let left = gtk::Box::new(gtk::Orientation::Vertical, 4);
    left.set_hexpand(true);

    let pill_row = wrap_row(8);
    let break_label = snap
        .active_segment
        .as_ref()
        .and_then(|s| s.label.as_deref());
    pill_row.append(&tracker_state_pill(snap.state, break_label));

    let date_lbl = gtk::Label::new(Some(&today.format("%a, %d.%m.%Y").to_string()));
    date_lbl.add_css_class("tt-muted");
    pill_row.append(&date_lbl);

    let timer_lbl = gtk::Label::new(Some(&format_duration_hms(snap.today_worked_secs)));
    timer_lbl.add_css_class("tt-timer");
    timer_lbl.set_xalign(0.0);
    *ctx.live_timer_lbl.borrow_mut() = Some(timer_lbl.clone());

    left.append(&pill_row);
    left.append(&timer_lbl);

    if snap.state == TrackerState::Paused {
        if let Some(ref seg) = snap.active_segment {
            let elapsed = (snap.now_ts - seg.start_ts).max(0);
            let reason = seg.label.as_deref().unwrap_or("Break");
            let b_lbl = gtk::Label::new(Some(&format!(
                "Current break: {reason} · {}",
                format_duration_hms(elapsed)
            )));
            b_lbl.add_css_class("tt-muted");
            b_lbl.add_css_class("tt-mono");
            b_lbl.set_xalign(0.0);
            *ctx.live_break_lbl.borrow_mut() = Some(b_lbl.clone());
            left.append(&b_lbl);
        }
    }

    left
}

fn build_action_controls(
    ctx: &AppContext,
    snap: &DaemonSnapshot,
    settings: &AppSettings,
    horizontal: bool,
) -> gtk::Box {
    let box_col = gtk::Box::new(gtk::Orientation::Vertical, 8);
    box_col.set_valign(gtk::Align::Center);

    let primary_row = wrap_row(8);
    if horizontal {
        primary_row.set_halign(gtk::Align::End);
    }

    match snap.state {
        TrackerState::Working => {
            let pause_btn = gtk::Button::with_label("Pause");
            pause_btn.add_css_class("suggested-action");
            let ctx_c = ctx.clone();
            pause_btn.connect_clicked(move |_| {
                run_action(
                    &ctx_c,
                    IpcRequest::Pause {
                        label: Some("Break".to_string()),
                    },
                );
            });
            primary_row.append(&pause_btn);

            let stop_btn = gtk::Button::with_label("Stop Day");
            let ctx_s = ctx.clone();
            stop_btn.connect_clicked(move |_| run_action(&ctx_s, IpcRequest::Stop));
            primary_row.append(&stop_btn);
        }
        TrackerState::Paused => {
            let resume_btn = gtk::Button::with_label("Resume Work");
            resume_btn.add_css_class("suggested-action");
            let ctx_c = ctx.clone();
            resume_btn.connect_clicked(move |_| run_action(&ctx_c, IpcRequest::Resume));
            primary_row.append(&resume_btn);

            let stop_btn = gtk::Button::with_label("Stop Day");
            let ctx_s = ctx.clone();
            stop_btn.connect_clicked(move |_| run_action(&ctx_s, IpcRequest::Stop));
            primary_row.append(&stop_btn);
        }
        TrackerState::Stopped => {
            let start_btn = gtk::Button::with_label("Start Working");
            start_btn.add_css_class("suggested-action");
            let ctx_c = ctx.clone();
            start_btn.connect_clicked(move |_| run_action(&ctx_c, IpcRequest::StartWork));
            primary_row.append(&start_btn);
        }
        TrackerState::Away => {
            let end_away_btn = gtk::Button::with_label("End Away & Resume");
            end_away_btn.add_css_class("suggested-action");
            let ctx_c = ctx.clone();
            end_away_btn.connect_clicked(move |_| run_action(&ctx_c, IpcRequest::AwayEnd));
            primary_row.append(&end_away_btn);
        }
    }

    box_col.append(&primary_row);

    if snap.state == TrackerState::Working {
        let presets_row = wrap_row(6);
        if horizontal {
            presets_row.set_halign(gtk::Align::End);
        }
        for preset in &settings.break_presets {
            let chip = gtk::Button::with_label(preset);
            chip.add_css_class("tt-chip");
            let ctx_p = ctx.clone();
            let lbl = preset.clone();
            chip.connect_clicked(move |_| {
                run_action(
                    &ctx_p,
                    IpcRequest::Pause {
                        label: Some(lbl.clone()),
                    },
                );
            });
            presets_row.append(&chip);
        }
        box_col.append(&presets_row);
    }

    box_col
}

fn build_day_quick_bar(ctx: &AppContext, today: NaiveDate, rec: &DayRecord) -> libadwaita::WrapBox {
    let bar = wrap_row(10);

    let loc_group = wrap_row(6);
    let loc_label = gtk::Label::new(Some("LOCATION"));
    loc_label.add_css_class("tt-kpi-label");
    loc_group.append(&loc_label);

    let current_loc = rec.location.as_deref().unwrap_or("");
    for (key, caption) in [("home_office", "Home Office"), ("office", "Office")] {
        let btn = gtk::Button::with_label(caption);
        btn.add_css_class("tt-chip");
        if current_loc == key {
            btn.add_css_class("suggested-action");
        }
        let ctx_l = ctx.clone();
        let loc_key = key.to_string();
        btn.connect_clicked(move |_| {
            run_action(
                &ctx_l,
                IpcRequest::SetLocation {
                    date: Some(today),
                    location: loc_key.clone(),
                },
            );
        });
        loc_group.append(&btn);
    }
    bar.append(&loc_group);

    let status_group = wrap_row(6);
    let status_lbl = gtk::Label::new(Some("STATUS"));
    status_lbl.add_css_class("tt-kpi-label");
    status_group.append(&status_lbl);

    let status_dd = gtk::DropDown::from_strings(&["Workday", "Sick", "Vacation", "Public Holiday"]);
    status_dd.set_selected(match rec.status {
        DayStatus::Normal => 0,
        DayStatus::Sick => 1,
        DayStatus::Vacation => 2,
        DayStatus::PublicHoliday => 3,
    });

    let portion_dd = gtk::DropDown::from_strings(&["Full", "Half", "Remainder"]);
    portion_dd.set_selected(match rec.absence_portion {
        AbsencePortion::Half => 1,
        AbsencePortion::Remainder => 2,
        _ => 0,
    });
    portion_dd.set_visible(rec.status.is_absence());

    let apply_status = {
        let ctx_s = ctx.clone();
        let status_dd = status_dd.clone();
        let portion_dd = portion_dd.clone();
        Rc::new(move || {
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
            run_action(
                &ctx_s,
                IpcRequest::SetDayStatus {
                    date: Some(today),
                    status,
                    portion,
                },
            );
        })
    };

    let a1 = Rc::clone(&apply_status);
    status_dd.connect_selected_notify(move |_| a1());
    let a2 = Rc::clone(&apply_status);
    portion_dd.connect_selected_notify(move |_| a2());

    status_group.append(&status_dd);
    status_group.append(&portion_dd);
    bar.append(&status_group);

    bar
}
