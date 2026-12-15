use chrono::{Datelike, Local, NaiveDate, Utc};
use gtk4 as gtk;
use gtk4::prelude::*;
use timetracker_core::{format_duration_hm, format_signed_hm, YearStats};

use crate::views::AppContext;
use crate::widgets::badges::signed_delta_label;
use crate::widgets::bar_chart::{build_bar_chart, BarChartItem};
use crate::widgets::cards::{kpi_card, kpi_flow, layout_two_panels, section_title, wrap_row};

pub fn build_year_view(ctx: &AppContext) -> gtk::Box {
    let root = gtk::Box::new(gtk::Orientation::Vertical, 14);
    let now = Utc::now().timestamp();
    let today = Local::now().date_naive();
    let year = *ctx.stats_year.borrow();

    let Ok(stats) = ctx.with_db(|db| Ok(db.year_stats(year, now)?)) else {
        return root;
    };

    root.append(&build_year_nav(ctx, year));
    root.append(&build_year_kpis(&stats));

    let left_col = gtk::Box::new(gtk::Orientation::Vertical, 14);
    left_col.append(&build_location_summary_card(&stats));
    left_col.append(&build_year_chart_card(&stats, today));
    let months_card = build_months_breakdown_card(ctx, &stats);
    root.append(&layout_two_panels(
        &left_col,
        &months_card,
        ctx.is_horizontal(),
    ));
    root
}

fn build_year_nav(ctx: &AppContext, year: i32) -> libadwaita::WrapBox {
    let bar = wrap_row(8);
    let title = section_title(&format!("Year Overview — {year}"));
    title.set_hexpand(true);

    let btns = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    let prev = gtk::Button::with_label("◀");
    let current = gtk::Button::with_label("This Year");
    let next = gtk::Button::with_label("▶");

    {
        let ctx = ctx.clone();
        prev.connect_clicked(move |_| {
            *ctx.stats_year.borrow_mut() -= 1;
            ctx.refresh();
        });
    }
    {
        let ctx = ctx.clone();
        current.connect_clicked(move |_| {
            *ctx.stats_year.borrow_mut() = Local::now().date_naive().year();
            ctx.refresh();
        });
    }
    {
        let ctx = ctx.clone();
        next.connect_clicked(move |_| {
            *ctx.stats_year.borrow_mut() += 1;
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

fn build_year_kpis(stats: &YearStats) -> gtk::FlowBox {
    let d_cls = if stats.delta_secs < 0 {
        Some("tt-neg")
    } else if stats.delta_secs > 0 {
        Some("tt-pos")
    } else {
        None
    };

    kpi_flow(vec![
        kpi_card(
            "Worked This Year",
            &format_duration_hm(stats.worked_secs),
            &format!(
                "Target {} · Cred {}",
                format_duration_hm(stats.target_secs),
                format_duration_hm(stats.credited_secs)
            ),
            None,
        ),
        kpi_card(
            "Year Delta",
            &format_signed_hm(stats.delta_secs),
            "Worked + Credited − Target",
            d_cls,
        ),
        kpi_card(
            "Sick Days",
            &format!("{:.1}d", stats.sick_days),
            &format!("Public Holidays: {:.1}d", stats.public_holiday_days),
            None,
        ),
        kpi_card(
            "Vacation Days",
            &format!("{:.1}d", stats.vacation_days),
            "Full & half days combined",
            None,
        ),
    ])
}

fn build_location_summary_card(stats: &YearStats) -> gtk::Box {
    let card = gtk::Box::new(gtk::Orientation::Vertical, 8);
    card.add_css_class("tt-card");

    let hdr = wrap_row(8);
    let title = section_title("Work Location Split");
    title.set_hexpand(true);
    let detail = gtk::Label::new(Some(&format!(
        "Home Office {}d ({:.0}%) · Office {}d ({:.0}%) · Other {}d",
        stats.home_office_days,
        stats.home_office_ratio * 100.0,
        stats.office_days,
        stats.office_ratio * 100.0,
        stats.other_location_days,
    )));
    detail.add_css_class("tt-mono");
    detail.add_css_class("tt-muted");
    detail.set_xalign(0.0);
    detail.set_wrap(true);
    hdr.append(&title);
    hdr.append(&detail);
    card.append(&hdr);

    let bar = gtk::ProgressBar::new();
    bar.set_fraction(stats.home_office_ratio);
    bar.set_show_text(true);
    bar.set_text(Some(&format!(
        "Home Office {:.0}%  /  Office {:.0}%",
        stats.home_office_ratio * 100.0,
        stats.office_ratio * 100.0
    )));
    card.append(&bar);
    card
}

fn build_year_chart_card(stats: &YearStats, today: NaiveDate) -> gtk::Box {
    let card = gtk::Box::new(gtk::Orientation::Vertical, 6);
    card.add_css_class("tt-card");

    let hdr = wrap_row(8);
    let title = section_title("Monthly Hours vs. Effective Target");
    title.set_hexpand(true);
    let legend = gtk::Label::new(Some("Green: Work · Indigo: Credited · Dashed: Goal"));
    legend.add_css_class("tt-muted");
    hdr.append(&title);
    hdr.append(&legend);

    let items: Vec<BarChartItem> = stats
        .months
        .iter()
        .map(|m| {
            let d = NaiveDate::from_ymd_opt(m.year, m.month, 1).unwrap();
            BarChartItem {
                label: d.format("%b").to_string(),
                worked_hours: m.worked_secs as f64 / 3600.0,
                credited_hours: m.credited_secs as f64 / 3600.0,
                target_hours: m.target_secs as f64 / 3600.0,
                is_highlight: m.year == today.year() && m.month == today.month(),
            }
        })
        .collect();

    card.append(&hdr);
    card.append(&build_bar_chart(items, 195));
    card
}

fn build_months_breakdown_card(ctx: &AppContext, stats: &YearStats) -> gtk::Box {
    let card = gtk::Box::new(gtk::Orientation::Vertical, 6);
    card.add_css_class("tt-card");
    card.append(&section_title("Monthly Breakdown (click a month to open)"));

    for m in &stats.months {
        let btn = gtk::Button::new();
        btn.add_css_class("flat");

        let outer = gtk::Box::new(gtk::Orientation::Vertical, 3);
        outer.add_css_class("tt-row-item");

        let top = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        let d = NaiveDate::from_ymd_opt(m.year, m.month, 1).unwrap();
        let name = gtk::Label::new(Some(&d.format("%B").to_string()));
        name.set_hexpand(true);
        name.set_xalign(0.0);

        let worked = gtk::Label::new(Some(&format!(
            "{} / {}",
            format_duration_hm(m.worked_secs),
            format_duration_hm(m.target_secs)
        )));
        worked.add_css_class("tt-mono");
        worked.add_css_class("tt-muted");

        let delta = signed_delta_label(m.delta_secs);
        delta.set_width_chars(8);
        delta.set_xalign(1.0);

        top.append(&name);
        top.append(&worked);
        top.append(&delta);
        outer.append(&top);

        let sub = gtk::Label::new(Some(&format!(
            "HO {}d · Off {}d  ·  Sick {:.1}d · Vac {:.1}d · Hol {:.1}d",
            m.home_office_days, m.office_days, m.sick_days, m.vacation_days, m.public_holiday_days,
        )));
        sub.add_css_class("tt-muted");
        sub.add_css_class("tt-mono");
        sub.set_xalign(0.0);
        sub.set_ellipsize(gtk::pango::EllipsizeMode::End);
        outer.append(&sub);

        btn.set_child(Some(&outer));

        let ctx_c = ctx.clone();
        let (yr, mo) = (m.year, m.month);
        btn.connect_clicked(move |_| ctx_c.jump_to_month(yr, mo));
        card.append(&btn);
    }

    card
}
