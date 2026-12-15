mod dialogs;
mod hyprland;
mod ipc_client;
mod time_fmt;
mod views;
mod widgets;

use clap::Parser;
use gtk4 as gtk;
use gtk4::gdk;
use gtk4::prelude::*;
use libadwaita as adw;

use crate::dialogs::away_prompt::build_prompt_window;
use crate::views::build_dashboard_window;

const STYLE_CSS: &str = include_str!("style.css");

#[derive(Parser)]
#[command(
    name = "timetracker-gui",
    about = "TimeTracker native GTK4 desktop app"
)]
struct Args {
    /// Open compact away classification modal (optionally for a specific pending ID)
    #[arg(long)]
    prompt: Option<Option<i64>>,
}

fn main() {
    let args = Args::parse();
    let prompt_mode = args.prompt.is_some();
    let target_pending_id = args.prompt.flatten();

    let app_id = if prompt_mode {
        "dev.timetracker.prompt"
    } else {
        "dev.timetracker.app"
    };

    let app = if prompt_mode {
        // NON_UNIQUE ensures a second `--prompt <new_id>` opens cleanly for the new ID
        adw::Application::builder()
            .application_id(app_id)
            .flags(gtk::gio::ApplicationFlags::NON_UNIQUE)
            .build()
    } else {
        adw::Application::builder().application_id(app_id).build()
    };

    app.connect_startup(|_| load_css());

    app.connect_activate(move |app| {
        if let Some(existing) = app.active_window() {
            existing.present();
            hyprland::summon_own_window();
            return;
        }
        if prompt_mode {
            if let Some(win) = build_prompt_window(app, target_pending_id) {
                win.present();
            }
        } else {
            let win = build_dashboard_window(app);
            // Launched by something carrying Hyprland's HL_INITIAL_WORKSPACE_TOKEN (e.g. the
            // Noctalia app launcher), the window would open on that launcher's startup
            // workspace; pull it onto the active one once it is mapped.
            if std::env::var_os("HL_INITIAL_WORKSPACE_TOKEN").is_some() {
                win.connect_map(|_| hyprland::summon_own_window());
            }
            win.present();
        }
    });

    app.run_with_args::<&str>(&[]);
}

fn load_css() {
    let provider = gtk::CssProvider::new();
    provider.load_from_string(STYLE_CSS);
    if let Some(display) = gdk::Display::default() {
        gtk::style_context_add_provider_for_display(
            &display,
            &provider,
            gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
        );
    }
}
