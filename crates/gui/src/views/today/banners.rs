use std::rc::Rc;

use chrono::Utc;
use gtk4 as gtk;
use gtk4::prelude::*;
use timetracker_core::{AppSettings, DaemonSnapshot};

use crate::dialogs::away_prompt::create_prompt_dialog;
use crate::ipc_client::notify_daemon_refresh;
use crate::views::AppContext;
use crate::widgets::cards::wrap_row;

pub fn build_attention_banners(
    ctx: &AppContext,
    snap: &DaemonSnapshot,
    settings: &AppSettings,
) -> Option<gtk::Box> {
    if snap.pending_away.is_empty() && snap.needs_review_count == 0 {
        return None;
    }
    let stack = gtk::Box::new(gtk::Orientation::Vertical, 8);

    if let Some(pending) = snap.pending_away.first().cloned() {
        let row = wrap_row(10);
        row.add_css_class("tt-banner-warn");
        let lbl = gtk::Label::new(Some(&format!(
            "{} away interval(s) awaiting classification.",
            snap.pending_away.len()
        )));
        lbl.set_hexpand(true);
        lbl.set_xalign(0.0);
        lbl.set_wrap(true);
        lbl.set_wrap_mode(gtk::pango::WrapMode::WordChar);

        let btn = gtk::Button::with_label("Classify Now");
        btn.add_css_class("suggested-action");
        let ctx_c = ctx.clone();
        let presets = settings.break_presets.clone();
        btn.connect_clicked(move |_| {
            let has_later = ctx_c
                .with_db(|db| Ok(db.has_later_work_after_away(&pending, Utc::now().timestamp())?))
                .unwrap_or(false);
            let ctx_done = ctx_c.clone();
            let dlg = create_prompt_dialog(
                None,
                pending.clone(),
                presets.clone(),
                has_later,
                Some(Rc::new(move || ctx_done.refresh())),
            );
            dlg.present();
        });

        row.append(&lbl);
        row.append(&btn);
        stack.append(&row);
    }

    if snap.needs_review_count > 0 {
        let row = wrap_row(10);
        row.add_css_class("tt-banner-warn");
        let lbl = gtk::Label::new(Some(&format!(
            "{} segment(s) need review (crash-recovered or overlapping).",
            snap.needs_review_count
        )));
        lbl.set_hexpand(true);
        lbl.set_xalign(0.0);
        lbl.set_wrap(true);
        lbl.set_wrap_mode(gtk::pango::WrapMode::WordChar);

        let btn = gtk::Button::with_label("Mark All Reviewed");
        let ctx_c = ctx.clone();
        btn.connect_clicked(move |_| {
            let res = ctx_c.with_db(|db| {
                let now = Utc::now().timestamp();
                Ok(db.clear_non_overlapping_reviews(now)?)
            });
            match res {
                Ok((_, 0)) => {
                    notify_daemon_refresh();
                    ctx_c.refresh();
                }
                Ok((cleared, skipped)) => {
                    notify_daemon_refresh();
                    ctx_c.notify(&format!(
                        "Cleared {cleared}; {skipped} overlapping segment(s) still need editing"
                    ));
                    ctx_c.refresh();
                }
                Err(e) => ctx_c.notify_err("Review update failed", e),
            }
        });

        row.append(&lbl);
        row.append(&btn);
        stack.append(&row);
    }

    Some(stack)
}
