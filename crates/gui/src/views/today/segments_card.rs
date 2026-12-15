use std::rc::Rc;

use chrono::{NaiveDate, Utc};
use gtk4 as gtk;
use gtk4::prelude::*;
use libadwaita as adw;
use timetracker_core::{format_duration_hm, DaySummary, SegmentSlice};

use crate::dialogs::segment_editor::open_segment_editor;
use crate::dialogs::split_segment::open_split_segment_dialog;
use crate::ipc_client::notify_daemon_refresh;
use crate::time_fmt::ts_to_hm;
use crate::views::AppContext;
use crate::widgets::badges::segment_kind_pill;
use crate::widgets::cards::{click_activates, icon_action_button, section_title, wrap_row};

pub fn build_segments_card(ctx: &AppContext, today: NaiveDate, summary: &DaySummary) -> gtk::Box {
    let card = gtk::Box::new(gtk::Orientation::Vertical, 10);
    card.add_css_class("tt-card");

    let hdr = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    let title = section_title("Activity Log");
    title.set_hexpand(true);

    let add_btn = gtk::Button::with_label("+ Add");
    let ctx_a = ctx.clone();
    add_btn.connect_clicked(move |_| {
        let ctx_r = ctx_a.clone();
        open_segment_editor(
            &ctx_a.window,
            Rc::clone(&ctx_a.db),
            today,
            None,
            Rc::new(move || ctx_r.refresh()),
        );
    });
    hdr.append(&title);
    hdr.append(&add_btn);
    card.append(&hdr);

    let mut slices = Vec::new();
    slices.extend(summary.work_slices.iter().cloned());
    slices.extend(summary.break_slices.iter().cloned());
    slices.sort_by_key(|s| s.start_ts);

    if slices.is_empty() {
        let empty = gtk::Label::new(Some("No activity logged today."));
        empty.add_css_class("tt-muted");
        empty.set_xalign(0.0);
        card.append(&empty);
        return card;
    }

    // Merge targets follow chronological order (a slice merges with the one after it),
    // but the log is displayed newest first.
    let rows: Vec<_> = slices
        .iter()
        .enumerate()
        .map(|(idx, slice)| {
            let next_merge_id = slices
                .get(idx + 1)
                .filter(|next| next.kind == slice.kind && next.segment_id != slice.segment_id)
                .map(|next| next.segment_id);
            (slice, next_merge_id)
        })
        .collect();
    for (slice, next_merge_id) in rows.into_iter().rev() {
        card.append(&build_segment_row(ctx, today, slice, next_merge_id));
    }
    card
}

fn build_segment_row(
    ctx: &AppContext,
    today: NaiveDate,
    slice: &SegmentSlice,
    next_merge_id: Option<i64>,
) -> adw::WrapBox {
    let row = wrap_row(6);
    row.add_css_class("tt-row-item");

    let info_line = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    info_line.set_hexpand(true);

    let pill = segment_kind_pill(slice.kind, slice.label.as_deref());
    let span = gtk::Label::new(Some(&format!(
        "{}–{} · {}",
        ts_to_hm(slice.start_ts),
        if slice.is_active {
            "now".to_string()
        } else {
            ts_to_hm(slice.end_ts)
        },
        format_duration_hm(slice.duration_secs),
    )));
    span.add_css_class("tt-mono");
    span.set_hexpand(true);
    span.set_xalign(0.0);
    span.set_ellipsize(gtk::pango::EllipsizeMode::End);

    info_line.append(&pill);
    info_line.append(&span);

    let actions = gtk::Box::new(gtk::Orientation::Horizontal, 4);

    let edit_btn = icon_action_button("document-edit-symbolic", "Edit segment");
    let split_btn = icon_action_button("edit-cut-symbolic", "Split segment");
    let del_btn = icon_action_button("user-trash-symbolic", "Delete segment");

    let seg_id = slice.segment_id;
    {
        let ctx_e = ctx.clone();
        edit_btn.connect_clicked(move |_| {
            if let Ok(Some(seg)) = ctx_e.with_db(|db| Ok(db.get_segment(seg_id)?)) {
                let ctx_r = ctx_e.clone();
                open_segment_editor(
                    &ctx_e.window,
                    Rc::clone(&ctx_e.db),
                    today,
                    Some(seg),
                    Rc::new(move || ctx_r.refresh()),
                );
            }
        });
    }
    {
        let ctx_sp = ctx.clone();
        split_btn.connect_clicked(move |_| {
            if let Ok(Some(seg)) = ctx_sp.with_db(|db| Ok(db.get_segment(seg_id)?)) {
                let ctx_r = ctx_sp.clone();
                open_split_segment_dialog(
                    &ctx_sp.window,
                    Rc::clone(&ctx_sp.db),
                    seg,
                    Rc::new(move || ctx_r.refresh()),
                );
            }
        });
    }

    click_activates(&info_line, &edit_btn);
    actions.append(&edit_btn);
    actions.append(&split_btn);

    if let Some(next_id) = next_merge_id {
        let merge_btn = icon_action_button("insert-link-symbolic", "Merge with next segment");
        let ctx_m = ctx.clone();
        merge_btn.connect_clicked(move |_| {
            match ctx_m
                .with_db(|db| Ok(db.merge_segments(seg_id, next_id, Utc::now().timestamp())?))
            {
                Ok(_) => {
                    notify_daemon_refresh();
                    ctx_m.notify("Segments merged");
                    ctx_m.refresh();
                }
                Err(e) => ctx_m.notify_err("Merge failed", e),
            }
        });
        actions.append(&merge_btn);
    }

    {
        let ctx_d = ctx.clone();
        del_btn.connect_clicked(move |_| {
            match ctx_d.with_db(|db| Ok(db.delete_segment(seg_id)?)) {
                Ok(deleted) => {
                    notify_daemon_refresh();
                    let undo_toast = adw::Toast::builder()
                        .title("Segment deleted")
                        .button_label("Undo")
                        .build();
                    let ctx_u = ctx_d.clone();
                    undo_toast.connect_button_clicked(move |_| {
                        match ctx_u
                            .with_db(|db| Ok(db.restore_segment(&deleted, Utc::now().timestamp())?))
                        {
                            Ok(_) => {
                                notify_daemon_refresh();
                                ctx_u.refresh();
                            }
                            Err(e) => ctx_u.notify_err("Undo failed", e),
                        }
                    });
                    ctx_d.toast.add_toast(undo_toast);
                    ctx_d.refresh();
                }
                Err(e) => ctx_d.notify_err("Delete failed", e),
            }
        });
    }

    actions.append(&del_btn);
    row.append(&info_line);
    row.append(&actions);
    row
}
