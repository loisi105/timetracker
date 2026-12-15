use std::cell::RefCell;
use std::rc::Rc;

use chrono::{NaiveDate, Utc};
use gtk4 as gtk;
use gtk4::prelude::*;
use libadwaita as adw;
use libadwaita::prelude::*;
use timetracker_core::{
    days_in_month, db_path, export_json_backup, export_range_csv, export_range_html,
    export_range_markdown, import_json_backup, Database,
};

use crate::ipc_client::notify_daemon_refresh;
use crate::widgets::cards::form_field;

/// Native save/open dialog picker for month/custom-range exports and lossless JSON backup/restore.
pub fn open_export_dialog(
    parent: &adw::ApplicationWindow,
    toast_overlay: &adw::ToastOverlay,
    shared_db: Rc<RefCell<Option<Database>>>,
    year: i32,
    month: u32,
    on_restored: Rc<dyn Fn()>,
) {
    let win = adw::Window::builder()
        .transient_for(parent)
        .modal(true)
        .title(format!("Export & Backup — {:04}-{:02}", year, month))
        .default_width(400)
        .resizable(false)
        .build();

    let root = gtk::Box::new(gtk::Orientation::Vertical, 0);
    root.append(&adw::HeaderBar::new());

    let body = gtk::Box::new(gtk::Orientation::Vertical, 10);
    body.set_margin_top(16);
    body.set_margin_bottom(18);
    body.set_margin_start(18);
    body.set_margin_end(18);

    let first_day = NaiveDate::from_ymd_opt(year, month, 1).unwrap_or_default();
    let last_day =
        NaiveDate::from_ymd_opt(year, month, days_in_month(year, month)).unwrap_or(first_day);

    let from_e = gtk::Entry::builder()
        .text(first_day.format("%Y-%m-%d").to_string())
        .placeholder_text("YYYY-MM-DD")
        .build();
    let to_e = gtk::Entry::builder()
        .text(last_day.format("%Y-%m-%d").to_string())
        .placeholder_text("YYYY-MM-DD")
        .build();

    let range_row = gtk::Box::new(gtk::Orientation::Horizontal, 10);
    range_row.append(&form_field("From (YYYY-MM-DD)", &from_e));
    range_row.append(&form_field("To (YYYY-MM-DD)", &to_e));
    body.append(&range_row);

    let err_lbl = gtk::Label::new(None);
    err_lbl.add_css_class("tt-neg");
    err_lbl.set_xalign(0.0);
    err_lbl.set_visible(false);
    body.append(&err_lbl);

    let formats = [
        ("CSV Timesheet (.csv)", "csv"),
        ("Markdown Overview (.md)", "md"),
        ("Printable HTML Report (.html)", "html"),
        ("Full Lossless Backup (.json)", "json"),
    ];

    for (caption, ext) in formats {
        let btn = gtk::Button::with_label(caption);
        btn.add_css_class("tt-choice-card");
        let parent = parent.clone();
        let toast_overlay = toast_overlay.clone();
        let win_ref = win.clone();
        let from_ref = from_e.clone();
        let to_ref = to_e.clone();
        let err_ref = err_lbl.clone();
        let db_ref = Rc::clone(&shared_db);
        let ext = ext.to_string();

        btn.connect_clicked(move |_| {
            let Ok(start) = NaiveDate::parse_from_str(from_ref.text().trim(), "%Y-%m-%d") else {
                err_ref.set_text("Invalid From date (use YYYY-MM-DD)");
                err_ref.set_visible(true);
                return;
            };
            let Ok(end) = NaiveDate::parse_from_str(to_ref.text().trim(), "%Y-%m-%d") else {
                err_ref.set_text("Invalid To date (use YYYY-MM-DD)");
                err_ref.set_visible(true);
                return;
            };
            if end < start {
                err_ref.set_text("To date cannot be before From date");
                err_ref.set_visible(true);
                return;
            }
            err_ref.set_visible(false);
            save_with_format(
                &parent,
                &toast_overlay,
                &win_ref,
                Rc::clone(&db_ref),
                start,
                end,
                &ext,
            );
        });
        body.append(&btn);
    }

    body.append(&gtk::Separator::new(gtk::Orientation::Horizontal));

    let restore_btn = gtk::Button::with_label("Restore from JSON Backup…");
    restore_btn.add_css_class("tt-choice-card");
    {
        let parent = parent.clone();
        let toast = toast_overlay.clone();
        let win_ref = win.clone();
        let db_ref = Rc::clone(&shared_db);
        restore_btn.connect_clicked(move |_| {
            let dlg = gtk::FileDialog::builder()
                .title("Open TimeTracker JSON Backup")
                .build();
            let toast_c = toast.clone();
            let win_c = win_ref.clone();
            let db_c = Rc::clone(&db_ref);
            let on_restored = Rc::clone(&on_restored);
            dlg.open(Some(&parent), None::<&gtk::gio::Cancellable>, move |res| {
                let Ok(file) = res else {
                    return;
                };
                let Some(path) = file.path() else {
                    return;
                };
                let imported = std::fs::read_to_string(&path)
                    .map_err(anyhow::Error::from)
                    .and_then(|raw| {
                        let mut slot = db_c.borrow_mut();
                        if slot.is_none() {
                            *slot = Some(Database::open(&db_path())?);
                        }
                        let db = slot.as_ref().expect("database initialized");
                        import_json_backup(db, &raw)?;
                        Ok(())
                    });
                match imported {
                    Ok(()) => {
                        notify_daemon_refresh();
                        toast_c.add_toast(adw::Toast::new("Backup restored"));
                        on_restored();
                        win_c.close();
                    }
                    Err(e) => toast_c.add_toast(adw::Toast::new(&format!("Restore failed: {e}"))),
                }
            });
        });
    }
    body.append(&restore_btn);

    root.append(&body);
    win.set_content(Some(&root));
    win.present();
}

fn save_with_format(
    parent: &adw::ApplicationWindow,
    toast_overlay: &adw::ToastOverlay,
    picker_win: &adw::Window,
    shared_db: Rc<RefCell<Option<Database>>>,
    start: NaiveDate,
    end: NaiveDate,
    ext: &str,
) {
    let suggested = if ext == "json" {
        "timetracker-backup.json".to_string()
    } else {
        format!(
            "timesheet-{}-to-{}.{ext}",
            start.format("%Y-%m-%d"),
            end.format("%Y-%m-%d")
        )
    };

    let dialog = gtk::FileDialog::builder()
        .title("Save Export")
        .initial_name(&suggested)
        .build();

    let toast = toast_overlay.clone();
    let ext_owned = ext.to_string();
    let picker_close = picker_win.clone();

    dialog.save(Some(parent), None::<&gtk::gio::Cancellable>, move |res| {
        let Ok(file) = res else {
            return;
        };
        let Some(path) = file.path() else {
            return;
        };
        match write_export_file(&shared_db, &path, start, end, &ext_owned) {
            Ok(()) => {
                toast.add_toast(adw::Toast::new(&format!("Exported to {}", path.display())));
                picker_close.close();
            }
            Err(err) => {
                toast.add_toast(adw::Toast::new(&format!("Export failed: {err}")));
            }
        }
    });
}

fn write_export_file(
    shared_db: &Rc<RefCell<Option<Database>>>,
    path: &std::path::Path,
    start: NaiveDate,
    end: NaiveDate,
    ext: &str,
) -> anyhow::Result<()> {
    let mut slot = shared_db.borrow_mut();
    if slot.is_none() {
        *slot = Some(Database::open(&db_path())?);
    }
    let db = slot.as_ref().expect("database initialized");
    let now = Utc::now().timestamp();
    let content = match ext {
        "csv" => export_range_csv(&db.range_summary(start, end, now)?),
        "md" => export_range_markdown(&db.range_summary(start, end, now)?),
        "html" => export_range_html(&db.range_summary(start, end, now)?),
        _ => export_json_backup(db)?,
    };
    std::fs::write(path, content)?;
    Ok(())
}
