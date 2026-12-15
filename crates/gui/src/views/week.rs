use std::rc::Rc;

use chrono::{Datelike, Duration, Local, NaiveDate, Utc, Weekday};
use gtk4 as gtk;
use gtk4::prelude::*;
use timetracker_core::{format_duration_hm, format_signed_hm, DaySummary, WeekSummary};

use crate::dialogs::day_editor::open_day_editor;
use crate::time_fmt::ts_to_hm;
use crate::views::AppContext;
use crate::widgets::badges::{day_status_pill, location_pill, signed_delta_label};
use crate::widgets::bar_chart::{build_bar_chart, BarChartItem};
use crate::widgets::cards::{kpi_card, kpi_flow, layout_two_panels, section_title, wrap_row};

pub fn build_week_view(ctx: &AppContext) -> gtk::Box {
    let root = gtk::Box::new(gtk::Orientation::Vertical, 14);
    let now = Utc::now().timestamp();
    let today = Local::now().date_naive();
    let selected_date = *ctx.week_date.borrow();

    let loaded = ctx.with_db(|db| {
        let week = db.week_summary(selected_date, now)?;
        let bal = db.rolling_balance(today, now).unwrap_or((0, 0));
        Ok((week, bal))
    });
    let Ok((week, (settled, live))) = loaded else {
        return root;
    };

    root.append(&build_week_nav(ctx, &week));
    root.append(&build_week_kpis(&week, settled, live));

    let left_col = gtk::Box::new(gtk::Orientation::Vertical, 14);
    left_col.append(&build_week_progress_card(&week));
    left_col.append(&build_week_chart_card(&week, today));
    let days_card = build_week_days_list(ctx, &week, today);
    root.append(&layout_two_panels(
        &left_col,
        &days_card,
        ctx.is_horizontal(),
    ));
    root
}

fn build_week_nav(ctx: &AppContext, week: &WeekSummary) -> libadwaita::WrapBox {
    let bar = wrap_row(8);
    let iso_week = week.week_start.iso_week().week();
    let title = section_title(&format!(
        "W{:02} · {} – {}",
        iso_week,
        week.week_start.format("%d.%m"),
        week.week_end.format("%d.%m.%Y")
    ));
    title.set_hexpand(true);

    let btns = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    let prev = gtk::Button::with_label("◀");
    prev.set_tooltip_text(Some("Previous week"));
    let current = gtk::Button::with_label("This Week");
    let next = gtk::Button::with_label("▶");
    next.set_tooltip_text(Some("Next week"));

    {
        let ctx = ctx.clone();
        prev.connect_clicked(move |_| {
            let d = *ctx.week_date.borrow() - Duration::days(7);
            *ctx.week_date.borrow_mut() = d;
            ctx.refresh();
        });
    }
    {
        let ctx = ctx.clone();
        current.connect_clicked(move |_| {
            *ctx.week_date.borrow_mut() = Local::now().date_naive();
            ctx.refresh();
        });
    }
    {
        let ctx = ctx.clone();
        next.connect_clicked(move |_| {
            let d = *ctx.week_date.borrow() + Duration::days(7);
            *ctx.week_date.borrow_mut() = d;
            ctx.refresh();
        });
    }

    btns.append(&prev);
    btns.append(&current);
    btns.append(&next);
    bar.append(&title);
    bar.append(&btns);
    bar
}

fn build_week_kpis(week: &WeekSummary, settled: i64, live: i64) -> gtk::FlowBox {
    let eff = week.worked_secs + week.credited_secs;
    let rem_val = if week.remaining_secs > 0 {
        format_duration_hm(week.remaining_secs)
    } else {
        "0h 00m".to_string()
    };
    let rem_sub = if week.target_secs == 0 {
        "No goal configured".to_string()
    } else if week.remaining_secs > 0 {
        format!("Missing of {} goal", format_duration_hm(week.target_secs))
    } else {
        format!(
            "Goal {} met ({})",
            format_duration_hm(week.target_secs),
            format_signed_hm(week.delta_secs)
        )
    };

    let delta_cls = if week.delta_secs < 0 {
        Some("tt-neg")
    } else if week.delta_secs > 0 {
        Some("tt-pos")
    } else {
        None
    };

    let bal_cls = if settled < 0 {
        Some("tt-neg")
    } else if settled > 0 {
        Some("tt-pos")
    } else {
        None
    };

    kpi_flow(vec![
        kpi_card(
            "Worked + Credited",
            &format_duration_hm(eff),
            &format!(
                "Work {} · Cred {}",
                format_duration_hm(week.worked_secs),
                format_duration_hm(week.credited_secs)
            ),
            None,
        ),
        kpi_card("Missing This Week", &rem_val, &rem_sub, None),
        kpi_card(
            "Week Delta",
            &format_signed_hm(week.delta_secs),
            &format!("Breaks: {}", format_duration_hm(week.break_secs)),
            delta_cls,
        ),
        kpi_card(
            "Rolling Overtime",
            &format_signed_hm(settled),
            &format!("Live: {}", format_signed_hm(live)),
            bal_cls,
        ),
    ])
}

fn build_week_progress_card(week: &WeekSummary) -> gtk::Box {
    let card = gtk::Box::new(gtk::Orientation::Vertical, 6);
    card.add_css_class("tt-card");

    let eff = week.worked_secs + week.credited_secs;
    let frac = if week.target_secs > 0 {
        (eff as f64 / week.target_secs as f64).clamp(0.0, 1.0)
    } else {
        0.0
    };
    let pct = if week.target_secs > 0 {
        (eff as f64 / week.target_secs as f64) * 100.0
    } else {
        0.0
    };

    let bar = gtk::ProgressBar::new();
    bar.set_fraction(frac);
    bar.set_show_text(true);
    bar.set_text(Some(&format!(
        "{} / {}  ({:.0}%)",
        format_duration_hm(eff),
        format_duration_hm(week.target_secs),
        pct
    )));
    card.append(&bar);
    card
}

fn build_week_chart_card(week: &WeekSummary, today: NaiveDate) -> gtk::Box {
    let card = gtk::Box::new(gtk::Orientation::Vertical, 6);
    card.add_css_class("tt-card");

    let hdr = wrap_row(8);
    let title = section_title("Daily Hours vs. Target");
    title.set_hexpand(true);
    let legend = gtk::Label::new(Some("Green: Work · Indigo: Credited · Dashed: Goal"));
    legend.add_css_class("tt-muted");
    hdr.append(&title);
    hdr.append(&legend);

    let items: Vec<BarChartItem> = week
        .days
        .iter()
        .map(|d| BarChartItem {
            label: d.date.format("%a %d").to_string(),
            worked_hours: d.worked_secs as f64 / 3600.0,
            credited_hours: d.credited_secs as f64 / 3600.0,
            target_hours: d.target_secs as f64 / 3600.0,
            is_highlight: d.date == today,
        })
        .collect();

    card.append(&hdr);
    card.append(&build_bar_chart(items, 170));
    card
}

fn build_week_days_list(ctx: &AppContext, week: &WeekSummary, today: NaiveDate) -> gtk::Box {
    let card = gtk::Box::new(gtk::Orientation::Vertical, 8);
    card.add_css_class("tt-card");
    card.append(&section_title("Day Breakdown (click a day to edit)"));

    for day in &week.days {
        card.append(&build_week_day_row(ctx, day, day.date == today));
    }
    card
}

fn build_week_day_row(ctx: &AppContext, day: &DaySummary, is_today: bool) -> gtk::Button {
    let btn = gtk::Button::new();
    btn.add_css_class("flat");

    let outer = gtk::Box::new(gtk::Orientation::Vertical, 4);
    outer.add_css_class("tt-row-item");
    if is_today {
        outer.add_css_class("tt-row-today");
    } else if matches!(day.date.weekday(), Weekday::Sat | Weekday::Sun) {
        outer.add_css_class("tt-row-weekend");
    }

    // Line 1: Date + badges on left, Worked + Delta pinned right
    let top = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    let date_lbl = gtk::Label::new(Some(&day.date.format("%a %d.%m").to_string()));
    date_lbl.add_css_class("tt-mono");
    date_lbl.set_xalign(0.0);
    top.append(&date_lbl);

    let badges = wrap_row(6);
    badges.set_hexpand(true);
    if let Some(status_pill) = day_status_pill(day.status, day.absence_portion) {
        badges.append(&status_pill);
    }
    if let Some(loc) = day.location.as_deref() {
        badges.append(&location_pill(loc));
    }
    top.append(&badges);

    let worked_lbl = gtk::Label::new(Some(&format_duration_hm(day.worked_secs)));
    worked_lbl.add_css_class("tt-mono");
    top.append(&worked_lbl);

    let delta_lbl = signed_delta_label(day.delta_secs);
    delta_lbl.set_width_chars(8);
    delta_lbl.set_xalign(1.0);
    top.append(&delta_lbl);
    outer.append(&top);

    // Line 2: Span + breaks summary (only when activity exists)
    let mut sub_parts = Vec::new();
    if let (Some(s), Some(e)) = (day.first_start_ts, day.last_end_ts) {
        sub_parts.push(format!("{}–{}", ts_to_hm(s), ts_to_hm(e)));
    }
    if !day.break_slices.is_empty() {
        sub_parts.push(format!(
            "{} break(s) · {}",
            day.break_slices.len(),
            format_duration_hm(day.break_secs)
        ));
    }
    if !sub_parts.is_empty() {
        let sub = gtk::Label::new(Some(&sub_parts.join("  ·  ")));
        sub.add_css_class("tt-muted");
        sub.add_css_class("tt-mono");
        sub.set_xalign(0.0);
        sub.set_ellipsize(gtk::pango::EllipsizeMode::End);
        outer.append(&sub);
    }

    btn.set_child(Some(&outer));

    let ctx_c = ctx.clone();
    let date = day.date;
    btn.connect_clicked(move |_| {
        let ctx_r = ctx_c.clone();
        open_day_editor(
            &ctx_c.window,
            Rc::clone(&ctx_c.db),
            date,
            Rc::new(move || ctx_r.refresh()),
        );
    });

    btn
}
