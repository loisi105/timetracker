use std::cell::RefCell;
use std::rc::Rc;

use chrono::Local;
use gtk4 as gtk;
use gtk4::prelude::*;
use timetracker_core::{format_duration_hm, local_day_bounds, SegmentKind, SegmentSlice};

use crate::time_fmt::{ts_to_hm, ts_to_local_hour};

#[derive(Clone)]
struct HitBar {
    x1: f64,
    x2: f64,
    tooltip: String,
}

/// Horizontal timeline bar visualizing every work and break segment on a single day,
/// with interactive hover tooltips and exact 24:00 midnight-end rendering.
pub fn build_day_timeline(
    work_slices: Vec<SegmentSlice>,
    break_slices: Vec<SegmentSlice>,
) -> gtk::DrawingArea {
    let area = gtk::DrawingArea::new();
    area.set_content_width(0);
    area.set_content_height(66);
    area.set_hexpand(true);

    let mut all: Vec<SegmentSlice> = Vec::with_capacity(work_slices.len() + break_slices.len());
    all.extend(work_slices);
    all.extend(break_slices);
    all.sort_by_key(|s| s.start_ts);

    let hit_bars: Rc<RefCell<Vec<HitBar>>> = Rc::new(RefCell::new(Vec::new()));
    let hit_draw = Rc::clone(&hit_bars);

    area.set_draw_func(move |widget, cr, width, height| {
        let fg = widget.color();
        let bars = draw_timeline(cr, width as f64, height as f64, &all, fg);
        *hit_draw.borrow_mut() = bars;
    });

    // Hover tooltip controller
    let motion = gtk::EventControllerMotion::new();
    let hit_hover = Rc::clone(&hit_bars);
    let area_weak = area.downgrade();
    motion.connect_motion(move |_, x, _y| {
        let Some(area) = area_weak.upgrade() else {
            return;
        };
        let bars = hit_hover.borrow();
        let tip = bars
            .iter()
            .find(|b| x >= b.x1 && x <= b.x2)
            .map(|b| b.tooltip.as_str());
        area.set_tooltip_text(tip);
    });
    area.add_controller(motion);

    area
}

fn slice_end_hour(slice: &SegmentSlice) -> f64 {
    let (_, day_end_ts) = local_day_bounds(slice.date, &Local);
    if slice.end_ts >= day_end_ts {
        24.0
    } else {
        ts_to_local_hour(slice.end_ts)
    }
}

fn draw_timeline(
    cr: &gtk::cairo::Context,
    w: f64,
    h: f64,
    slices: &[SegmentSlice],
    fg: gtk::gdk::RGBA,
) -> Vec<HitBar> {
    let pad_x = 10.0;
    let bar_y = 14.0;
    let bar_h = 26.0;
    let inner_w = (w - pad_x * 2.0).max(10.0);
    let (min_hour, max_hour) = compute_hour_range(slices);
    let span = max_hour - min_hour;

    draw_rounded_rect(cr, pad_x, bar_y, inner_w, bar_h, 6.0);
    cr.set_source_rgba(fg.red() as f64, fg.green() as f64, fg.blue() as f64, 0.11);
    let _ = cr.fill();

    let mut hits = Vec::with_capacity(slices.len());
    for s in slices {
        let st = ts_to_local_hour(s.start_ts).clamp(min_hour, max_hour);
        let en = slice_end_hour(s).clamp(min_hour, max_hour);
        let x1 = pad_x + ((st - min_hour) / span) * inner_w;
        let x2 = pad_x + ((en - min_hour) / span) * inner_w;
        let seg_w = (x2 - x1).max(3.0);

        draw_rounded_rect(cr, x1, bar_y + 2.0, seg_w, bar_h - 4.0, 4.0);
        match s.kind {
            SegmentKind::Work if s.needs_review => cr.set_source_rgba(0.96, 0.62, 0.04, 0.85),
            SegmentKind::Work => cr.set_source_rgba(0.06, 0.72, 0.50, 0.88),
            SegmentKind::Break => cr.set_source_rgba(0.96, 0.62, 0.04, 0.60),
        }
        let _ = cr.fill();

        let title = match s.kind {
            SegmentKind::Work => s.label.as_deref().unwrap_or("Work"),
            SegmentKind::Break => s.label.as_deref().unwrap_or("Break"),
        };
        let end_str = if s.is_active {
            "now".to_string()
        } else if slice_end_hour(s) >= 24.0 {
            "24:00".to_string()
        } else {
            ts_to_hm(s.end_ts)
        };
        hits.push(HitBar {
            x1,
            x2: x1 + seg_w,
            tooltip: format!(
                "{title}: {} – {} ({})",
                ts_to_hm(s.start_ts),
                end_str,
                format_duration_hm(s.duration_secs)
            ),
        });
    }

    draw_hour_ticks(
        cr,
        w,
        h,
        pad_x,
        bar_y + bar_h,
        inner_w,
        min_hour,
        max_hour,
        fg,
    );

    if slices.is_empty() {
        cr.set_source_rgba(fg.red() as f64, fg.green() as f64, fg.blue() as f64, 0.55);
        cr.set_font_size(11.5);
        cr.move_to(pad_x + 12.0, bar_y + 17.0);
        let _ = cr.show_text("No activity recorded yet");
    }

    hits
}

fn compute_hour_range(slices: &[SegmentSlice]) -> (f64, f64) {
    let mut min_hour: f64 = 8.0;
    let mut max_hour: f64 = 18.0;
    for s in slices {
        min_hour = min_hour.min(ts_to_local_hour(s.start_ts).floor());
        max_hour = max_hour.max(slice_end_hour(s).ceil().min(24.0));
    }
    if max_hour <= min_hour + 1.0 {
        max_hour = (min_hour + 2.0).min(24.0);
    }
    (min_hour, max_hour)
}

#[allow(clippy::too_many_arguments)]
fn draw_hour_ticks(
    cr: &gtk::cairo::Context,
    w: f64,
    h: f64,
    pad_x: f64,
    bar_bottom: f64,
    inner_w: f64,
    min_hour: f64,
    max_hour: f64,
    fg: gtk::gdk::RGBA,
) {
    let span = max_hour - min_hour;
    let step = if inner_w < 340.0 {
        4
    } else if inner_w < 500.0 || span > 14.0 {
        3
    } else {
        2
    };
    cr.set_font_size(10.5);
    for hr in (min_hour.floor() as i32..=max_hour.ceil() as i32).step_by(step) {
        let frac = (hr as f64 - min_hour) / span;
        if !(0.0..=1.0).contains(&frac) {
            continue;
        }
        let x = pad_x + frac * inner_w;
        cr.set_source_rgba(fg.red() as f64, fg.green() as f64, fg.blue() as f64, 0.25);
        cr.set_line_width(1.0);
        cr.move_to(x, bar_bottom + 2.0);
        cr.line_to(x, bar_bottom + 6.0);
        let _ = cr.stroke();

        cr.set_source_rgba(fg.red() as f64, fg.green() as f64, fg.blue() as f64, 0.65);
        let label = format!("{:02}:00", hr.min(24));
        let text_x = (x - 14.0).clamp(pad_x, w - pad_x - 32.0);
        cr.move_to(text_x, (h - 6.0).max(bar_bottom + 18.0));
        let _ = cr.show_text(&label);
    }
}

pub(crate) fn draw_rounded_rect(
    cr: &gtk::cairo::Context,
    x: f64,
    y: f64,
    w: f64,
    h: f64,
    radius: f64,
) {
    let r = radius.min(w / 2.0).min(h / 2.0).max(0.0);
    let deg = std::f64::consts::PI / 180.0;
    cr.new_sub_path();
    cr.arc(x + w - r, y + r, r, -90.0 * deg, 0.0);
    cr.arc(x + w - r, y + h - r, r, 0.0, 90.0 * deg);
    cr.arc(x + r, y + h - r, r, 90.0 * deg, 180.0 * deg);
    cr.arc(x + r, y + r, r, 180.0 * deg, 270.0 * deg);
    cr.close_path();
}
