use gtk4 as gtk;
use gtk4::prelude::*;

use crate::widgets::timeline_chart::draw_rounded_rect;

#[derive(Clone)]
pub struct BarChartItem {
    pub label: String,
    pub worked_hours: f64,
    pub credited_hours: f64,
    pub target_hours: f64,
    pub is_highlight: bool,
}

/// Vertical stacked bar chart (worked + credited absence) with theme-aware target markers.
pub fn build_bar_chart(items: Vec<BarChartItem>, height_px: i32) -> gtk::DrawingArea {
    let area = gtk::DrawingArea::new();
    area.set_content_width(0);
    area.set_content_height(height_px);
    area.set_hexpand(true);

    area.set_draw_func(move |widget, cr, width, height| {
        let fg = widget.color();
        draw_bars(cr, width as f64, height as f64, &items, fg);
    });

    area
}

fn draw_bars(cr: &gtk::cairo::Context, w: f64, h: f64, items: &[BarChartItem], fg: gtk::gdk::RGBA) {
    if items.is_empty() || w < 40.0 || h < 40.0 {
        return;
    }

    let pad_left = 36.0;
    let pad_right = 12.0;
    let pad_top = 14.0;
    let pad_bottom = 26.0;
    let plot_w = (w - pad_left - pad_right).max(10.0);
    let plot_h = (h - pad_top - pad_bottom).max(10.0);

    let max_val = items
        .iter()
        .map(|i| (i.worked_hours + i.credited_hours).max(i.target_hours))
        .fold(1.0_f64, f64::max)
        * 1.15;

    draw_gridlines(cr, w, pad_left, pad_right, pad_top, plot_h, max_val, fg);

    let slot_w = plot_w / items.len() as f64;
    let bar_w = (slot_w * 0.54).clamp(10.0, 44.0);
    let compact_labels = slot_w < 42.0;

    for (idx, item) in items.iter().enumerate() {
        let cx = pad_left + slot_w * (idx as f64 + 0.5);
        draw_single_bar(
            cr,
            cx,
            bar_w,
            slot_w,
            pad_top,
            plot_h,
            h,
            max_val,
            item,
            compact_labels,
            fg,
        );
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_gridlines(
    cr: &gtk::cairo::Context,
    w: f64,
    pad_left: f64,
    pad_right: f64,
    pad_top: f64,
    plot_h: f64,
    max_val: f64,
    fg: gtk::gdk::RGBA,
) {
    cr.set_font_size(10.0);
    for frac in [0.0, 0.5, 1.0] {
        let y = pad_top + plot_h * (1.0 - frac);
        cr.set_source_rgba(fg.red() as f64, fg.green() as f64, fg.blue() as f64, 0.14);
        cr.set_line_width(1.0);
        cr.move_to(pad_left, y);
        cr.line_to(w - pad_right, y);
        let _ = cr.stroke();

        cr.set_source_rgba(fg.red() as f64, fg.green() as f64, fg.blue() as f64, 0.62);
        let v = max_val * frac;
        let txt = if v >= 10.0 {
            format!("{:.0}h", v)
        } else {
            format!("{:.1}h", v)
        };
        cr.move_to(2.0, y + 3.5);
        let _ = cr.show_text(&txt);
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_single_bar(
    cr: &gtk::cairo::Context,
    cx: f64,
    bar_w: f64,
    slot_w: f64,
    pad_top: f64,
    plot_h: f64,
    total_h: f64,
    max_val: f64,
    item: &BarChartItem,
    compact_labels: bool,
    fg: gtk::gdk::RGBA,
) {
    let x = cx - bar_w / 2.0;
    let worked_h = ((item.worked_hours / max_val) * plot_h).max(0.0);
    let credited_h = ((item.credited_hours / max_val) * plot_h).max(0.0);

    if worked_h > 0.5 {
        let y = pad_top + plot_h - worked_h;
        draw_rounded_rect(cr, x, y, bar_w, worked_h, 4.0);
        let alpha = if item.is_highlight { 0.95 } else { 0.72 };
        cr.set_source_rgba(0.06, 0.72, 0.50, alpha);
        let _ = cr.fill();
    }

    if credited_h > 0.5 {
        let y = pad_top + plot_h - worked_h - credited_h;
        draw_rounded_rect(cr, x, y, bar_w, credited_h, 4.0);
        cr.set_source_rgba(0.39, 0.40, 0.95, 0.58);
        let _ = cr.fill();
    }

    // Theme-aware target line (high contrast on both dark and light themes)
    if item.target_hours > 0.0 {
        let ty = pad_top + plot_h - (item.target_hours / max_val) * plot_h;
        cr.set_source_rgba(fg.red() as f64, fg.green() as f64, fg.blue() as f64, 0.62);
        cr.set_line_width(1.6);
        cr.set_dash(&[4.0, 3.0], 0.0);
        cr.move_to(cx - slot_w * 0.4, ty);
        cr.line_to(cx + slot_w * 0.4, ty);
        let _ = cr.stroke();
        cr.set_dash(&[], 0.0);
    }

    let lbl_alpha = if item.is_highlight { 0.95 } else { 0.68 };
    cr.set_source_rgba(
        fg.red() as f64,
        fg.green() as f64,
        fg.blue() as f64,
        lbl_alpha,
    );
    cr.set_font_size(if compact_labels { 9.5 } else { 10.5 });
    let short_lbl = if compact_labels {
        item.label.chars().take(3).collect::<String>()
    } else {
        item.label.clone()
    };
    let approx_w = short_lbl.len() as f64 * if compact_labels { 5.2 } else { 5.8 };
    cr.move_to(cx - approx_w / 2.0, total_h - 8.0);
    let _ = cr.show_text(&short_lbl);
}
