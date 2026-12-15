pub mod month;
pub mod settings;
pub mod today;
pub mod week;
pub mod year;

use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};
use std::time::Duration;

use chrono::{Datelike, Local, NaiveDate, Utc};
use gtk4 as gtk;
use gtk4::glib;
use gtk4::prelude::*;
use libadwaita as adw;
use libadwaita::prelude::*;
use timetracker_core::{
    db_path, format_duration_hms, DaemonSnapshot, Database, SegmentKind, TrackerState,
};

use crate::ipc_client::spawn_snapshot_subscriber;
use crate::widgets::cards::clear_box;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Tab {
    Today,
    Week,
    Month,
    Year,
    Settings,
}

#[derive(Clone)]
pub struct AppContext {
    pub window: adw::ApplicationWindow,
    pub toast: adw::ToastOverlay,
    pub db: Rc<RefCell<Option<Database>>>,
    pub last_snapshot: Rc<RefCell<Option<DaemonSnapshot>>>,
    pub active_tab: Rc<RefCell<Tab>>,
    /// User-controlled layout orientation (false = Vertical stack, true = Horizontal side-by-side).
    pub horizontal_layout: Rc<Cell<bool>>,
    pub week_date: Rc<RefCell<NaiveDate>>,
    pub month_ym: Rc<RefCell<(i32, u32)>>,
    pub stats_year: Rc<RefCell<i32>>,
    pub live_timer_lbl: Rc<RefCell<Option<gtk::Label>>>,
    pub live_break_lbl: Rc<RefCell<Option<gtk::Label>>>,
    refresh_cb: Rc<RefCell<Weak<dyn Fn()>>>,
}

impl AppContext {
    pub fn is_horizontal(&self) -> bool {
        self.horizontal_layout.get()
    }

    /// Runs a closure with the shared SQLite `Database` handle (reopening lazily only if needed).
    pub fn with_db<T>(&self, f: impl FnOnce(&Database) -> anyhow::Result<T>) -> anyhow::Result<T> {
        let mut slot = self.db.borrow_mut();
        if slot.is_none() {
            *slot = Some(Database::open(&db_path())?);
        }
        let db = slot.as_ref().expect("database initialized above");
        f(db)
    }

    pub fn refresh(&self) {
        if let Some(f) = self.refresh_cb.borrow().upgrade() {
            f();
        }
    }

    pub fn switch_tab(&self, tab: Tab) {
        *self.active_tab.borrow_mut() = tab;
        self.refresh();
    }

    pub fn jump_to_month(&self, year: i32, month: u32) {
        *self.month_ym.borrow_mut() = (year, month);
        *self.active_tab.borrow_mut() = Tab::Month;
        self.refresh();
    }

    pub fn notify(&self, message: &str) {
        self.toast.add_toast(adw::Toast::new(message));
    }

    pub fn notify_err(&self, context: &str, err: impl std::fmt::Display) {
        self.toast
            .add_toast(adw::Toast::new(&format!("{context}: {err}")));
    }
}

pub fn build_dashboard_window(app: &adw::Application) -> adw::ApplicationWindow {
    let window = adw::ApplicationWindow::builder()
        .application(app)
        .title("TimeTracker")
        .default_width(860)
        .default_height(720)
        .build();

    let toast = adw::ToastOverlay::new();
    let today_date = Local::now().date_naive();

    let ctx = AppContext {
        window: window.clone(),
        toast: toast.clone(),
        db: Rc::new(RefCell::new(Database::open(&db_path()).ok())),
        last_snapshot: Rc::new(RefCell::new(None)),
        active_tab: Rc::new(RefCell::new(Tab::Today)),
        horizontal_layout: Rc::new(Cell::new(false)),
        week_date: Rc::new(RefCell::new(today_date)),
        month_ym: Rc::new(RefCell::new((today_date.year(), today_date.month()))),
        stats_year: Rc::new(RefCell::new(today_date.year())),
        live_timer_lbl: Rc::new(RefCell::new(None)),
        live_break_lbl: Rc::new(RefCell::new(None)),
        refresh_cb: Rc::new(RefCell::new(Weak::<fn()>::new())),
    };

    let root = gtk::Box::new(gtk::Orientation::Vertical, 0);
    let (header, nav_buttons, layout_btn) = build_header_bar(&ctx);
    root.append(&header);

    let scroll = gtk::ScrolledWindow::builder()
        .vexpand(true)
        .hexpand(true)
        .hscrollbar_policy(gtk::PolicyType::Never)
        .build();

    let page_host = gtk::Box::new(gtk::Orientation::Vertical, 0);
    page_host.add_css_class("tt-page");
    scroll.set_child(Some(&page_host));
    root.append(&scroll);

    toast.set_child(Some(&root));
    window.set_content(Some(&toast));

    // Keep strong owner of render closure only on window lifecycle so Weak inside AppContext breaks any Rc cycle
    let render: Rc<dyn Fn()> = {
        let ctx = ctx.clone();
        let page_host = page_host.clone();
        let nav_buttons = nav_buttons.clone();
        let layout_btn = layout_btn.clone();
        Rc::new(move || {
            let tab = *ctx.active_tab.borrow();
            update_nav_styles(&nav_buttons, tab);
            update_layout_button(&layout_btn, ctx.is_horizontal());
            *ctx.live_timer_lbl.borrow_mut() = None;
            *ctx.live_break_lbl.borrow_mut() = None;
            clear_box(&page_host);

            let view = match tab {
                Tab::Today => today::build_today_view(&ctx),
                Tab::Week => week::build_week_view(&ctx),
                Tab::Month => month::build_month_view(&ctx),
                Tab::Year => year::build_year_view(&ctx),
                Tab::Settings => settings::build_settings_view(&ctx),
            };
            page_host.append(&view);
        })
    };

    *ctx.refresh_cb.borrow_mut() = Rc::downgrade(&render);
    type RenderOwner = Rc<RefCell<Option<Rc<dyn Fn()>>>>;
    let render_owner: RenderOwner = Rc::new(RefCell::new(Some(render)));
    {
        let owner = Rc::clone(&render_owner);
        window.connect_close_request(move |_| {
            owner.borrow_mut().take();
            glib::Propagation::Proceed
        });
    }

    ctx.refresh();
    start_daemon_subscription_loop(ctx.clone());
    start_in_memory_timer_tick(ctx);

    window
}

fn build_header_bar(ctx: &AppContext) -> (adw::HeaderBar, Vec<(Tab, gtk::Button)>, gtk::Button) {
    let header = adw::HeaderBar::new();

    let nav_box = gtk::Box::new(gtk::Orientation::Horizontal, 2);
    let specs = [
        (Tab::Today, "Today"),
        (Tab::Week, "Week"),
        (Tab::Month, "Month"),
        (Tab::Year, "Year"),
        (Tab::Settings, "Settings"),
    ];

    let mut buttons = Vec::with_capacity(specs.len());
    for (tab, label) in specs {
        let btn = gtk::Button::with_label(label);
        btn.add_css_class("flat");
        btn.add_css_class("tt-nav-btn");
        let ctx_c = ctx.clone();
        btn.connect_clicked(move |_| ctx_c.switch_tab(tab));
        nav_box.append(&btn);
        buttons.push((tab, btn));
    }

    let layout_btn = gtk::Button::new();
    update_layout_button(&layout_btn, ctx.is_horizontal());
    {
        let ctx_l = ctx.clone();
        layout_btn.connect_clicked(move |_| {
            let next = !ctx_l.horizontal_layout.get();
            ctx_l.horizontal_layout.set(next);
            ctx_l.refresh();
        });
    }

    let refresh_btn = gtk::Button::from_icon_name("view-refresh-symbolic");
    refresh_btn.set_tooltip_text(Some("Refresh"));
    let ctx_r = ctx.clone();
    refresh_btn.connect_clicked(move |_| ctx_r.refresh());

    header.set_title_widget(Some(&nav_box));
    header.pack_end(&refresh_btn);
    header.pack_end(&layout_btn);
    (header, buttons, layout_btn)
}

fn update_layout_button(btn: &gtk::Button, horizontal: bool) {
    if horizontal {
        btn.set_icon_name("view-list-symbolic");
        btn.set_tooltip_text(Some("Layout: Horizontal (click to switch to Vertical)"));
    } else {
        btn.set_icon_name("view-dual-symbolic");
        btn.set_tooltip_text(Some("Layout: Vertical (click to switch to Horizontal)"));
    }
}

fn update_nav_styles(buttons: &[(Tab, gtk::Button)], active: Tab) {
    for (tab, btn) in buttons {
        if *tab == active {
            btn.add_css_class("tt-nav-btn-active");
        } else {
            btn.remove_css_class("tt-nav-btn-active");
        }
    }
}

/// Polls live daemon snapshots from the subscriber thread and refreshes the UI whenever
/// externally visible state changes (e.g. from Noctalia, Waybar, CLI, or away prompt).
fn start_daemon_subscription_loop(ctx: AppContext) {
    let rx = spawn_snapshot_subscriber();
    glib::timeout_add_local(Duration::from_millis(300), move || {
        let mut latest = None;
        while let Ok(snap) = rx.try_recv() {
            latest = Some(snap);
        }
        let Some(new_snap) = latest else {
            return glib::ControlFlow::Continue;
        };

        let needs_redraw = {
            let prev = ctx.last_snapshot.borrow();
            match prev.as_ref() {
                None => true,
                Some(old) => {
                    old.state != new_snap.state
                        || old.active_segment.as_ref().map(|s| (s.id, &s.label))
                            != new_snap.active_segment.as_ref().map(|s| (s.id, &s.label))
                        || old.today_location != new_snap.today_location
                        || old.pending_away.len() != new_snap.pending_away.len()
                        || old.needs_review_count != new_snap.needs_review_count
                }
            }
        };

        *ctx.last_snapshot.borrow_mut() = Some(new_snap);
        if needs_redraw && *ctx.active_tab.borrow() != Tab::Settings {
            ctx.refresh();
        }
        glib::ControlFlow::Continue
    });
}

/// Pure in-memory 1-second timer tick derived from the cached snapshot — zero SQLite opens per tick.
fn start_in_memory_timer_tick(ctx: AppContext) {
    glib::timeout_add_seconds_local(1, move || {
        if *ctx.active_tab.borrow() != Tab::Today {
            return glib::ControlFlow::Continue;
        }
        let snap_opt = ctx.last_snapshot.borrow().clone();
        let Some(snap) = snap_opt else {
            return glib::ControlFlow::Continue;
        };
        let now = Utc::now().timestamp();
        let delta = (now - snap.now_ts).max(0);

        if let Some(lbl) = ctx.live_timer_lbl.borrow().as_ref() {
            let worked = if snap.state == TrackerState::Working {
                snap.today_worked_secs + delta
            } else {
                snap.today_worked_secs
            };
            lbl.set_text(&format_duration_hms(worked));
        }

        if let Some(lbl) = ctx.live_break_lbl.borrow().as_ref() {
            if snap.state == TrackerState::Paused {
                if let Some(ref seg) = snap.active_segment {
                    if seg.kind == SegmentKind::Break {
                        let elapsed = (now - seg.start_ts).max(0);
                        let reason = seg.label.as_deref().unwrap_or("Break");
                        lbl.set_text(&format!(
                            "Current break: {reason} · {}",
                            format_duration_hms(elapsed)
                        ));
                    }
                }
            }
        }

        glib::ControlFlow::Continue
    });
}
