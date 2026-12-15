use chrono::{NaiveDate, Utc};
use gtk4 as gtk;
use gtk4::prelude::*;
use timetracker_core::{
    AbsencePortion, AppSettings, DayRecord, DayStatus, GoalSchedule, WifiLocationRule,
};

use crate::ipc_client::notify_daemon_refresh;
use crate::views::AppContext;
use crate::widgets::cards::{
    form_field, icon_action_button, layout_two_panels, section_title, wrap_row,
};
use crate::widgets::location_picker::LocationPicker;

pub fn build_settings_view(ctx: &AppContext) -> gtk::Box {
    let root = gtk::Box::new(gtk::Orientation::Vertical, 14);

    let loaded = ctx.with_db(|db| {
        let settings = db.get_settings().unwrap_or_default();
        let schedules = db.list_goal_schedules().unwrap_or_default();
        let holidays = db.list_public_holidays().unwrap_or_default();
        Ok((settings, schedules, holidays))
    });
    let Ok((settings, schedules, holidays)) = loaded else {
        return root;
    };

    let left_col = gtk::Box::new(gtk::Orientation::Vertical, 14);
    left_col.append(&build_goal_schedules_card(ctx, &schedules));
    left_col.append(&build_public_holidays_card(ctx, &holidays));

    let right_col = gtk::Box::new(gtk::Orientation::Vertical, 14);
    right_col.append(&build_overtime_and_defaults_card(ctx, &settings));
    right_col.append(&build_wifi_rules_card(ctx, &settings));

    root.append(&layout_two_panels(
        &left_col,
        &right_col,
        ctx.is_horizontal(),
    ));
    root
}

fn build_goal_schedules_card(ctx: &AppContext, schedules: &[GoalSchedule]) -> gtk::Box {
    let card = gtk::Box::new(gtk::Orientation::Vertical, 10);
    card.add_css_class("tt-card");

    card.append(&section_title("Effective-Dated Weekly Goals"));
    let hint = gtk::Label::new(Some(
        "Weekly goals divide evenly across Mon–Fri (e.g. 15h = 3h/day, 40h = 8h/day). Weekends have 0h target.",
    ));
    hint.add_css_class("tt-muted");
    hint.set_xalign(0.0);
    hint.set_wrap(true);
    hint.set_wrap_mode(gtk::pango::WrapMode::WordChar);
    card.append(&hint);

    for sched in schedules {
        let row = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        row.add_css_class("tt-row-item");

        let hours = sched.weekly_target_minutes as f64 / 60.0;
        let per_day = hours / 5.0;
        let lbl = gtk::Label::new(Some(&format!(
            "From {} → {:.2}h/w ({:.2}h/d){}",
            sched.effective_from.format("%d.%m.%Y"),
            hours,
            per_day,
            if sched.note.is_empty() {
                String::new()
            } else {
                format!(" · {}", sched.note)
            }
        )));
        lbl.add_css_class("tt-mono");
        lbl.set_hexpand(true);
        lbl.set_xalign(0.0);
        lbl.set_wrap(true);
        lbl.set_wrap_mode(gtk::pango::WrapMode::WordChar);

        let del = icon_action_button("user-trash-symbolic", "Delete schedule");
        let id = sched.id;
        let ctx_d = ctx.clone();
        del.connect_clicked(
            move |_| match ctx_d.with_db(|db| Ok(db.delete_goal_schedule(id)?)) {
                Ok(()) => {
                    notify_daemon_refresh();
                    ctx_d.refresh();
                }
                Err(e) => ctx_d.notify_err("Delete failed", e),
            },
        );

        row.append(&lbl);
        row.append(&del);
        card.append(&row);
    }

    let add_box = wrap_row(8);
    let date_e = gtk::Entry::builder()
        .placeholder_text("YYYY-MM-DD")
        .width_chars(12)
        .build();
    let hours_e = gtk::Entry::builder()
        .placeholder_text("Hours/wk")
        .width_chars(9)
        .build();
    let note_e = gtk::Entry::builder()
        .placeholder_text("Note (e.g. Part-time)")
        .width_chars(0)
        .hexpand(true)
        .build();
    let add_btn = gtk::Button::with_label("Add / Update");
    add_btn.add_css_class("suggested-action");

    add_box.append(&date_e);
    add_box.append(&hours_e);
    add_box.append(&note_e);
    add_box.append(&add_btn);

    let ctx_a = ctx.clone();
    add_btn.connect_clicked(move |_| {
        let Ok(date) = NaiveDate::parse_from_str(date_e.text().trim(), "%Y-%m-%d") else {
            ctx_a.notify("Invalid date format (expected YYYY-MM-DD)");
            return;
        };
        let Ok(hours) = hours_e.text().trim().replace(',', ".").parse::<f64>() else {
            ctx_a.notify("Invalid hours number");
            return;
        };
        if hours < 0.0 || hours > 168.0 {
            ctx_a.notify("Weekly hours must be between 0 and 168");
            return;
        }
        let mins = (hours * 60.0).round() as i64;
        match ctx_a.with_db(|db| Ok(db.upsert_goal_schedule(date, mins, note_e.text().as_str())?)) {
            Ok(_) => {
                notify_daemon_refresh();
                ctx_a.notify("Weekly goal schedule saved");
                ctx_a.refresh();
            }
            Err(e) => ctx_a.notify_err("Failed to save schedule", e),
        }
    });

    card.append(&add_box);
    card
}

fn build_overtime_and_defaults_card(ctx: &AppContext, settings: &AppSettings) -> gtk::Box {
    let card = gtk::Box::new(gtk::Orientation::Vertical, 12);
    card.add_css_class("tt-card");
    card.append(&section_title("Rolling Overtime & Tracking Defaults"));

    let start_e = gtk::Entry::builder()
        .text(
            settings
                .balance_start_date
                .map(|d| d.format("%Y-%m-%d").to_string())
                .unwrap_or_default(),
        )
        .placeholder_text("Blank = first logged day")
        .width_chars(0)
        .build();

    let offset_e = gtk::Entry::builder()
        .text(format!(
            "{:.2}",
            settings.initial_balance_minutes as f64 / 60.0
        ))
        .placeholder_text("Initial balance in hours (e.g. 2.5 or -1.0)")
        .width_chars(0)
        .build();

    let f_start = form_field("Balance Start Date (YYYY-MM-DD)", &start_e);
    let f_offset = form_field("Initial Balance Offset (hours)", &offset_e);
    card.append(&form_pair_flow(&f_start, &f_offset));

    let loc_picker = LocationPicker::new(&settings.default_location, Some("None"));
    let presets_e = gtk::Entry::builder()
        .text(settings.break_presets.join(", "))
        .placeholder_text("Lunch, Break")
        .width_chars(0)
        .build();

    let f_loc = form_field("Default Location", loc_picker.widget());
    let f_presets = form_field("Break Label Presets (comma-separated)", &presets_e);
    card.append(&form_pair_flow(&f_loc, &f_presets));

    let bottom = wrap_row(10);
    let autostart_chk = gtk::CheckButton::with_label("Auto-start work on every login");
    autostart_chk.set_active(settings.auto_start_on_login);
    autostart_chk.set_hexpand(true);

    let save_btn = gtk::Button::with_label("Save Settings");
    save_btn.add_css_class("suggested-action");

    bottom.append(&autostart_chk);
    bottom.append(&save_btn);

    let ctx_s = ctx.clone();
    save_btn.connect_clicked(move |_| {
        let start_raw = start_e.text().trim().to_string();
        let balance_start_date = if start_raw.is_empty() {
            None
        } else {
            match NaiveDate::parse_from_str(&start_raw, "%Y-%m-%d") {
                Ok(d) => Some(d),
                Err(_) => {
                    ctx_s.notify("Invalid balance start date (use YYYY-MM-DD)");
                    return;
                }
            }
        };

        let offset_raw = offset_e.text().trim().replace(',', ".");
        let Ok(offset_hours) = offset_raw.parse::<f64>() else {
            ctx_s.notify("Invalid initial balance hours (must be a number like 2.5 or -1.0)");
            return;
        };
        let initial_balance_minutes = (offset_hours * 60.0).round() as i64;

        let break_presets: Vec<String> = presets_e
            .text()
            .split(',')
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .collect();

        let res = ctx_s.with_db(|db| {
            let current = db.get_settings().unwrap_or_default();
            let updated = AppSettings {
                balance_start_date,
                initial_balance_minutes,
                default_location: loc_picker.value(),
                break_presets: if break_presets.is_empty() {
                    AppSettings::default().break_presets
                } else {
                    break_presets
                },
                wifi_location_rules: current.wifi_location_rules,
                auto_start_on_login: autostart_chk.is_active(),
            };
            db.save_settings(&updated)?;
            Ok(())
        });

        match res {
            Ok(()) => {
                notify_daemon_refresh();
                ctx_s.notify("Settings saved");
                ctx_s.refresh();
            }
            Err(e) => ctx_s.notify_err("Failed to save settings", e),
        }
    });

    card.append(&bottom);
    card
}

fn build_wifi_rules_card(ctx: &AppContext, settings: &AppSettings) -> gtk::Box {
    let card = gtk::Box::new(gtk::Orientation::Vertical, 10);
    card.add_css_class("tt-card");
    card.append(&section_title("Wi-Fi Location Auto-Detection"));

    let hint = gtk::Label::new(Some(
        "Map local Wi-Fi SSIDs to pre-select Office or Home Office on login (manual overrides always win).",
    ));
    hint.add_css_class("tt-muted");
    hint.set_xalign(0.0);
    hint.set_wrap(true);
    hint.set_wrap_mode(gtk::pango::WrapMode::WordChar);
    card.append(&hint);

    for (idx, rule) in settings.wifi_location_rules.iter().enumerate() {
        let row = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        row.add_css_class("tt-row-item");
        let lbl = gtk::Label::new(Some(&format!("SSID \"{}\" → {}", rule.ssid, rule.location)));
        lbl.set_hexpand(true);
        lbl.set_xalign(0.0);
        lbl.set_wrap(true);
        lbl.set_wrap_mode(gtk::pango::WrapMode::WordChar);

        let del = icon_action_button("user-trash-symbolic", "Delete rule");
        let ctx_d = ctx.clone();
        del.connect_clicked(move |_| {
            let res = ctx_d.with_db(|db| {
                let mut current = db.get_settings()?;
                if idx < current.wifi_location_rules.len() {
                    current.wifi_location_rules.remove(idx);
                    db.save_settings(&current)?;
                }
                Ok(())
            });
            match res {
                Ok(()) => {
                    notify_daemon_refresh();
                    ctx_d.refresh();
                }
                Err(e) => ctx_d.notify_err("Delete rule failed", e),
            }
        });
        row.append(&lbl);
        row.append(&del);
        card.append(&row);
    }

    let add_box = wrap_row(8);
    let ssid_e = gtk::Entry::builder()
        .placeholder_text("Wi-Fi SSID")
        .width_chars(0)
        .hexpand(true)
        .build();
    let loc_picker = LocationPicker::new("office", None);
    let add_btn = gtk::Button::with_label("Add Rule");

    add_box.append(&ssid_e);
    add_box.append(loc_picker.widget());
    add_box.append(&add_btn);

    let ctx_a = ctx.clone();
    add_btn.connect_clicked(move |_| {
        let ssid = ssid_e.text().trim().to_string();
        let loc = loc_picker.value();
        if ssid.is_empty() || loc.is_empty() {
            return;
        }
        let res = ctx_a.with_db(|db| {
            let mut current = db.get_settings()?;
            current.wifi_location_rules.push(WifiLocationRule {
                ssid,
                location: loc,
            });
            db.save_settings(&current)?;
            Ok(())
        });
        match res {
            Ok(()) => {
                notify_daemon_refresh();
                ctx_a.refresh();
            }
            Err(e) => ctx_a.notify_err("Add rule failed", e),
        }
    });

    card.append(&add_box);
    card
}

fn build_public_holidays_card(ctx: &AppContext, holidays: &[DayRecord]) -> gtk::Box {
    let card = gtk::Box::new(gtk::Orientation::Vertical, 10);
    card.add_css_class("tt-card");
    card.append(&section_title("Public Holidays"));

    for hol in holidays {
        let row = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        row.add_css_class("tt-row-item");
        let desc = if hol.day_note.trim().is_empty() {
            hol.date.format("%d.%m.%Y (%a)").to_string()
        } else {
            format!(
                "{} — {}",
                hol.date.format("%d.%m.%Y (%a)"),
                hol.day_note.trim()
            )
        };
        let lbl = gtk::Label::new(Some(&desc));
        lbl.add_css_class("tt-mono");
        lbl.set_hexpand(true);
        lbl.set_xalign(0.0);
        lbl.set_wrap(true);
        lbl.set_wrap_mode(gtk::pango::WrapMode::WordChar);

        let del = icon_action_button("user-trash-symbolic", "Remove public holiday");
        let d = hol.date;
        let ctx_d = ctx.clone();
        del.connect_clicked(move |_| {
            let res = ctx_d.with_db(|db| {
                db.set_day_status(
                    d,
                    DayStatus::Normal,
                    AbsencePortion::None,
                    Utc::now().timestamp(),
                )?;
                Ok(())
            });
            match res {
                Ok(()) => {
                    notify_daemon_refresh();
                    ctx_d.refresh();
                }
                Err(e) => ctx_d.notify_err("Failed to remove holiday", e),
            }
        });
        row.append(&lbl);
        row.append(&del);
        card.append(&row);
    }

    let row = wrap_row(8);
    let date_e = gtk::Entry::builder()
        .placeholder_text("YYYY-MM-DD")
        .width_chars(12)
        .build();
    let note_e = gtk::Entry::builder()
        .placeholder_text("Holiday name (e.g. Christmas Day)")
        .width_chars(0)
        .hexpand(true)
        .build();
    let add_btn = gtk::Button::with_label("Mark Holiday");

    row.append(&date_e);
    row.append(&note_e);
    row.append(&add_btn);

    let ctx_h = ctx.clone();
    add_btn.connect_clicked(move |_| {
        let Ok(date) = NaiveDate::parse_from_str(date_e.text().trim(), "%Y-%m-%d") else {
            ctx_h.notify("Invalid date (use YYYY-MM-DD)");
            return;
        };
        let now = Utc::now().timestamp();
        let name = note_e.text().trim().to_string();
        let res = ctx_h.with_db(|db| {
            db.set_day_status(date, DayStatus::PublicHoliday, AbsencePortion::Full, now)?;
            if !name.is_empty() {
                let rec = db.get_day_record(date)?;
                let existing = rec.day_note.trim();
                let next_note = if existing.is_empty() {
                    name.clone()
                } else if existing.contains(&name) {
                    existing.to_string()
                } else {
                    format!("{existing}; {name}")
                };
                db.set_day_note(date, &next_note, now)?;
            }
            Ok(())
        });
        match res {
            Ok(()) => {
                notify_daemon_refresh();
                ctx_h.notify(&format!(
                    "Marked {} as Public Holiday",
                    date.format("%d.%m.%Y")
                ));
                ctx_h.refresh();
            }
            Err(e) => ctx_h.notify_err("Failed to mark holiday", e),
        }
    });

    card.append(&row);
    card
}

fn form_pair_flow(first: &gtk::Box, second: &gtk::Box) -> gtk::FlowBox {
    first.set_width_request(210);
    second.set_width_request(210);
    let flow = gtk::FlowBox::builder()
        .selection_mode(gtk::SelectionMode::None)
        .homogeneous(true)
        .min_children_per_line(1)
        .max_children_per_line(2)
        .column_spacing(10)
        .row_spacing(10)
        .hexpand(true)
        .build();
    flow.add_css_class("tt-kpi-flow");
    flow.append(first);
    flow.append(second);
    flow
}
