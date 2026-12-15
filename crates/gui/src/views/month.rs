use std::rc::Rc;

use chrono::{Datelike, Local, NaiveDate, Utc, Weekday};
use gtk4 as gtk;
use gtk4::prelude::*;
use timetracker_core::{format_duration_hm, format_signed_hm, DayStatus, DaySummary, MonthSummary};

use crate::dialogs::day_editor::open_day_editor;
use crate::dialogs::export_dialog::open_export_dialog;
use crate::time_fmt::ts_to_hm;
use crate::views::AppContext;
use crate::widgets::badges::{day_status_pill, location_pill, signed_delta_label};
use crate::widgets::cards::{kpi_card, kpi_flow, layout_two_panels, section_title, wrap_row};

pub fn build_month_view(ctx: &AppContext) -> gtk::Box {
    let root = gtk::Box::new(gtk::Orientation::Vertical, 14);
    let now = Utc::now().timestamp();
    let today = Local::now().date_naive();
    let (year, month) = *ctx.month_ym.borrow();

    let Ok(summary) = ctx.with_db(|db| Ok(db.month_summary(year, month, now)?)) else {
        return root;
    };

    root.append(&build_month_nav(ctx, year, month));
    root.append(&build_month_kpis(&summary));

    let cal_card = build_month_calendar_card(ctx, &summary, today);
    let log_card = build_month_table(ctx, &summary, today);
    root.append(&layout_two_panels(
        &cal_card,
        &log_card,
        ctx.is_horizontal(),
    ));
    root
}

fn build_month_nav(ctx: &AppContext, year: i32, month: u32) -> libadwaita::WrapBox {
    let bar = wrap_row(8);
    let month_date = NaiveDate::from_ymd_opt(year, month, 1).unwrap_or_default();
    let title = section_title(&month_date.format("%B %Y").to_string());
    title.set_hexpand(true);

    let controls = wrap_row(6);
    let prev = gtk::Button::with_label("◀");
    prev.set_tooltip_text(Some("Previous month"));
    let current = gtk::Button::with_label("This Month");
    let next = gtk::Button::with_label("▶");
    next.set_tooltip_text(Some("Next month"));
    let export_btn = gtk::Button::with_label("Export…");
    export_btn.add_css_class("suggested-action");

    {
        let ctx = ctx.clone();
        prev.connect_clicked(move |_| {
            let (y, m) = *ctx.month_ym.borrow();
            *ctx.month_ym.borrow_mut() = if m == 1 { (y - 1, 12) } else { (y, m - 1) };
            ctx.refresh();
        });
    }
    {
        let ctx = ctx.clone();
        current.connect_clicked(move |_| {
            let t = Local::now().date_naive();
            *ctx.month_ym.borrow_mut() = (t.year(), t.month());
            ctx.refresh();
        });
    }
    {
        let ctx = ctx.clone();
        next.connect_clicked(move |_| {
            let (y, m) = *ctx.month_ym.borrow();
            *ctx.month_ym.borrow_mut() = if m == 12 { (y + 1, 1) } else { (y, m + 1) };
            ctx.refresh();
        });
    }
    {
        let ctx = ctx.clone();
        export_btn.connect_clicked(move |_| {
            let ctx_r = ctx.clone();
            open_export_dialog(
                &ctx.window,
                &ctx.toast,
                Rc::clone(&ctx.db),
                year,
                month,
                Rc::new(move || ctx_r.refresh()),
            );
        });
    }

    controls.append(&prev);
    controls.append(&current);
    controls.append(&next);
    controls.append(&export_btn);

    bar.append(&title);
    bar.append(&controls);
    bar
}

fn build_month_kpis(summary: &MonthSummary) -> gtk::FlowBox {
    let d_cls = if summary.delta_secs < 0 {
        Some("tt-neg")
    } else if summary.delta_secs > 0 {
        Some("tt-pos")
    } else {
        None
    };

    kpi_flow(vec![
        kpi_card(
            "Worked / Target",
            &format_duration_hm(summary.worked_secs),
            &format!(
                "Target {} · Cred {}",
                format_duration_hm(summary.target_secs),
                format_duration_hm(summary.credited_secs)
            ),
            None,
        ),
        kpi_card(
            "Monthly Delta",
            &format_signed_hm(summary.delta_secs),
            &format!("Breaks: {}", format_duration_hm(summary.break_secs)),
            d_cls,
        ),
        kpi_card(
            "Absences",
            &format!(
                "{:.1}d total",
                summary.sick_days + summary.vacation_days + summary.public_holiday_days
            ),
            &format!(
                "Sick {:.1} · Vac {:.1} · Hol {:.1}",
                summary.sick_days, summary.vacation_days, summary.public_holiday_days
            ),
            None,
        ),
        kpi_card(
            "Work Location",
            &format!(
                "{} HO / {} Off",
                summary.home_office_days, summary.office_days
            ),
            &format!(
                "Home {}d · Office {}d · Other {}d",
                summary.home_office_days, summary.office_days, summary.other_location_days
            ),
            None,
        ),
    ])
}

/// Interactive 7-column Mon–Sun calendar grid with worked-hours & absence indicators.
fn build_month_calendar_card(
    ctx: &AppContext,
    summary: &MonthSummary,
    today: NaiveDate,
) -> gtk::Box {
    let card = gtk::Box::new(gtk::Orientation::Vertical, 8);
    card.add_css_class("tt-card");
    card.append(&section_title("Calendar"));

    let grid = gtk::Grid::new();
    grid.set_column_homogeneous(true);
    grid.set_column_spacing(4);
    grid.set_row_spacing(4);
    grid.set_hexpand(true);

    for (col, wd) in ["Mo", "Tu", "We", "Th", "Fr", "Sa", "Su"]
        .iter()
        .enumerate()
    {
        let lbl = gtk::Label::new(Some(wd));
        lbl.add_css_class("tt-kpi-label");
        lbl.set_xalign(0.5);
        grid.attach(&lbl, col as i32, 0, 1, 1);
    }

    let first_offset = summary
        .days
        .first()
        .map(|d| d.date.weekday().num_days_from_monday() as usize)
        .unwrap_or(0);

    for (idx, day) in summary.days.iter().enumerate() {
        let slot = first_offset + idx;
        let col = (slot % 7) as i32;
        let row = (slot / 7) as i32 + 1;

        let cell_btn = gtk::Button::new();
        cell_btn.add_css_class("flat");
        cell_btn.add_css_class("tt-cal-cell");

        if day.date == today {
            cell_btn.add_css_class("tt-row-today");
        } else if matches!(day.date.weekday(), Weekday::Sat | Weekday::Sun) {
            cell_btn.add_css_class("tt-row-weekend");
        }

        let inner = gtk::Box::new(gtk::Orientation::Vertical, 2);
        let num = gtk::Label::new(Some(&day.date.day().to_string()));
        num.add_css_class("tt-mono");
        num.set_xalign(0.5);
        inner.append(&num);

        let sub_text = match day.status {
            DayStatus::Sick => "Sick".to_string(),
            DayStatus::Vacation => "Vac".to_string(),
            DayStatus::PublicHoliday => "Hol".to_string(),
            DayStatus::Normal if day.worked_secs > 0 => format_duration_hm(day.worked_secs),
            DayStatus::Normal => "·".to_string(),
        };
        let sub = gtk::Label::new(Some(&sub_text));
        sub.add_css_class("tt-cal-sub");
        sub.set_xalign(0.5);
        sub.set_ellipsize(gtk::pango::EllipsizeMode::End);
        match day.status {
            DayStatus::Sick => sub.add_css_class("tt-pill-sick"),
            DayStatus::Vacation => sub.add_css_class("tt-pill-vacation"),
            DayStatus::PublicHoliday => sub.add_css_class("tt-pill-holiday"),
            DayStatus::Normal if day.worked_secs > 0 => sub.add_css_class("tt-pos"),
            DayStatus::Normal => sub.add_css_class("tt-muted"),
        }
        inner.append(&sub);

        cell_btn.set_child(Some(&inner));

        let ctx_c = ctx.clone();
        let date = day.date;
        cell_btn.connect_clicked(move |_| {
            let ctx_r = ctx_c.clone();
            open_day_editor(
                &ctx_c.window,
                Rc::clone(&ctx_c.db),
                date,
                Rc::new(move || ctx_r.refresh()),
            );
        });

        grid.attach(&cell_btn, col, row, 1, 1);
    }

    card.append(&grid);
    card
}

fn build_month_table(ctx: &AppContext, summary: &MonthSummary, today: NaiveDate) -> gtk::Box {
    let card = gtk::Box::new(gtk::Orientation::Vertical, 6);
    card.add_css_class("tt-card");
    card.append(&section_title("Day-by-Day Log (click a day to edit)"));

    let mut any = false;
    for day in summary.days.iter().filter(|d| d.worked_secs > 0) {
        card.append(&build_month_day_row(ctx, day, day.date == today));
        any = true;
    }
    if !any {
        let empty = gtk::Label::new(Some("No work logged this month."));
        empty.add_css_class("tt-muted");
        empty.set_xalign(0.0);
        card.append(&empty);
    }
    card
}

fn build_month_day_row(ctx: &AppContext, day: &DaySummary, is_today: bool) -> gtk::Button {
    let btn = gtk::Button::new();
    btn.add_css_class("flat");

    let outer = gtk::Box::new(gtk::Orientation::Vertical, 4);
    outer.add_css_class("tt-row-item");
    if is_today {
        outer.add_css_class("tt-row-today");
    } else if matches!(day.date.weekday(), Weekday::Sat | Weekday::Sun) {
        outer.add_css_class("tt-row-weekend");
    }

    let top = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    let date_lbl = gtk::Label::new(Some(&day.date.format("%d.%m %a").to_string()));
    date_lbl.add_css_class("tt-mono");
    date_lbl.set_xalign(0.0);
    top.append(&date_lbl);

    let badges = wrap_row(5);
    badges.set_hexpand(true);
    if let Some(pill) = day_status_pill(day.status, day.absence_portion) {
        badges.append(&pill);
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

    let mut detail_parts = Vec::new();
    if let (Some(s), Some(e)) = (day.first_start_ts, day.last_end_ts) {
        detail_parts.push(format!("{}–{}", ts_to_hm(s), ts_to_hm(e)));
    }
    let breaks = format_breaks_inline(day);
    if !breaks.is_empty() {
        detail_parts.push(breaks);
    }
    if !detail_parts.is_empty() {
        let d_lbl = gtk::Label::new(Some(&detail_parts.join("  ·  ")));
        d_lbl.add_css_class("tt-muted");
        d_lbl.add_css_class("tt-mono");
        d_lbl.set_xalign(0.0);
        d_lbl.set_wrap(true);
        d_lbl.set_wrap_mode(gtk::pango::WrapMode::WordChar);
        outer.append(&d_lbl);
    }

    let notes_text = format_notes_inline(day);
    if !notes_text.is_empty() {
        let note_lbl = gtk::Label::new(Some(&notes_text));
        note_lbl.add_css_class("tt-muted");
        note_lbl.set_xalign(0.0);
        note_lbl.set_wrap(true);
        note_lbl.set_wrap_mode(gtk::pango::WrapMode::WordChar);
        outer.append(&note_lbl);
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

fn format_breaks_inline(day: &DaySummary) -> String {
    day.break_slices
        .iter()
        .map(|b| {
            let lbl = b.label.as_deref().unwrap_or("Break");
            format!("{}-{} {}", ts_to_hm(b.start_ts), ts_to_hm(b.end_ts), lbl)
        })
        .collect::<Vec<_>>()
        .join(" · ")
}

fn format_notes_inline(day: &DaySummary) -> String {
    let mut parts = Vec::new();
    if !day.day_note.trim().is_empty() {
        parts.push(day.day_note.trim().to_string());
    }
    for n in &day.notes {
        let prefix = match (&n.start_time, &n.end_time) {
            (Some(s), Some(e)) => format!("{s}–{e} "),
            (Some(s), None) => format!("{s} "),
            _ => String::new(),
        };
        parts.push(format!("{prefix}{}", n.content.trim()));
    }
    parts.join("  ·  ")
}
