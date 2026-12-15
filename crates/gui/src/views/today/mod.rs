mod banners;
mod hero;
mod notes_card;
mod segments_card;

use chrono::{Local, Utc};
use gtk4 as gtk;
use gtk4::prelude::*;
use timetracker_core::{
    format_duration_hm, format_signed_hm, DaemonSnapshot, DayRecord, DaySummary,
};

use crate::views::AppContext;
use crate::widgets::cards::{kpi_card, kpi_flow, layout_two_panels, section_title, wrap_row};
use crate::widgets::timeline_chart::build_day_timeline;

pub fn build_today_view(ctx: &AppContext) -> gtk::Box {
    let root = gtk::Box::new(gtk::Orientation::Vertical, 14);
    let now = Utc::now().timestamp();
    let today = Local::now().date_naive();

    let loaded = ctx.with_db(|db| {
        let snap = db.build_snapshot(now)?;
        let summary = db.day_summary(today, now)?;
        let rec = db
            .get_day_record(today)
            .unwrap_or_else(|_| DayRecord::default_for_date(today));
        let settings = db.get_settings().unwrap_or_default();
        Ok((snap, summary, rec, settings))
    });

    let Ok((snap, summary, rec, settings)) = loaded else {
        root.append(&gtk::Label::new(Some("Failed to load local database.")));
        return root;
    };

    // Keep cached snapshot in sync for the 1s in-memory timer tick
    *ctx.last_snapshot.borrow_mut() = Some(snap.clone());

    if let Some(banner) = banners::build_attention_banners(ctx, &snap, &settings) {
        root.append(&banner);
    }
    root.append(&hero::build_hero_card(ctx, today, &snap, &rec, &settings));
    root.append(&build_kpi_grid(&snap, &summary));
    root.append(&build_timeline_card(&summary));

    let segs_card = segments_card::build_segments_card(ctx, today, &summary);
    let notes_panel = notes_card::build_notes_panel(ctx, today, &rec, &summary);
    root.append(&layout_two_panels(
        &segs_card,
        &notes_panel,
        ctx.is_horizontal(),
    ));

    root
}

fn build_kpi_grid(snap: &DaemonSnapshot, summary: &DaySummary) -> gtk::FlowBox {
    let today_sub = if summary.credited_secs > 0 {
        format!(
            "Target {} · Credited {}",
            format_duration_hm(summary.target_secs),
            format_duration_hm(summary.credited_secs)
        )
    } else {
        format!("Target {}", format_duration_hm(summary.target_secs))
    };

    let week_done = snap.week_worked_secs + snap.week_credited_secs;
    let week_sub = if snap.week_target_secs == 0 {
        "Set weekly goal in Settings".to_string()
    } else if snap.week_remaining_secs > 0 {
        format!(
            "{} missing of {}",
            format_duration_hm(snap.week_remaining_secs),
            format_duration_hm(snap.week_target_secs)
        )
    } else {
        format!(
            "Goal {} met ({})",
            format_duration_hm(snap.week_target_secs),
            format_signed_hm(week_done - snap.week_target_secs)
        )
    };

    let bal_cls = if snap.settled_overtime_secs < 0 {
        Some("tt-neg")
    } else if snap.settled_overtime_secs > 0 {
        Some("tt-pos")
    } else {
        None
    };

    kpi_flow(vec![
        kpi_card(
            "Today Worked",
            &format_duration_hm(summary.worked_secs),
            &today_sub,
            None,
        ),
        kpi_card(
            "Breaks Today",
            &format_duration_hm(summary.break_secs),
            &format!("{} break(s) logged", summary.break_slices.len()),
            None,
        ),
        kpi_card("This Week", &format_duration_hm(week_done), &week_sub, None),
        kpi_card(
            "Rolling Overtime",
            &format_signed_hm(snap.settled_overtime_secs),
            &format!(
                "Live incl. today: {}",
                format_signed_hm(snap.live_overtime_secs)
            ),
            bal_cls,
        ),
    ])
}

fn build_timeline_card(summary: &DaySummary) -> gtk::Box {
    let card = gtk::Box::new(gtk::Orientation::Vertical, 6);
    card.add_css_class("tt-card");

    let hdr = wrap_row(8);
    let title = section_title("Today Timeline");
    title.set_hexpand(true);
    let legend = gtk::Label::new(Some("Green: Work · Amber: Breaks · Hover for details"));
    legend.add_css_class("tt-muted");
    legend.set_xalign(0.0);
    hdr.append(&title);
    hdr.append(&legend);

    card.append(&hdr);
    card.append(&build_day_timeline(
        summary.work_slices.clone(),
        summary.break_slices.clone(),
    ));
    card
}
