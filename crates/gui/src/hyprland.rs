//! Hyprland integration: bring our existing window to the user's current workspace.
//!
//! Hyprland ignores `gtk_window_present()` activation requests for windows on other
//! workspaces (unless `misc.focus_on_activate` is set). Because the GUI is a
//! single-instance GApplication, a relaunch only re-presents the existing window, which
//! looked like "the app doesn't start" when that window sat on another workspace/monitor.

use std::process::Command;

/// Move this process's window to the focused workspace and focus it.
/// No-op outside Hyprland; failures are logged and otherwise ignored.
pub fn summon_own_window() {
    if std::env::var_os("HYPRLAND_INSTANCE_SIGNATURE").is_none() {
        return;
    }
    // Run off the GTK main thread so a slow/hung hyprctl never freezes the UI.
    std::thread::spawn(|| {
        if let Err(err) = summon(std::process::id()) {
            eprintln!("timetracker-gui: could not move window to current workspace: {err}");
        }
    });
}

fn summon(pid: u32) -> Result<(), String> {
    let ws = active_workspace()?;
    let window = format!("pid:{pid}");

    // Hyprland >= 0.55 (Lua config): dispatchers are Lua expressions.
    let ws_lua = if ws.id > 0 {
        ws.id.to_string()
    } else {
        lua_string(&ws.name)
    };
    let lua_move = format!(
        "hl.dsp.window.move({{ workspace = {ws_lua}, window = {}, follow = false }})",
        lua_string(&window)
    );
    let lua_focus = format!("hl.dsp.focus({{ window = {} }})", lua_string(&window));

    if dispatch(&[&lua_move]).is_ok() {
        return dispatch(&[&lua_focus]);
    }

    // Legacy (hyprlang) dispatcher syntax.
    let ws_legacy = if ws.id > 0 {
        ws.id.to_string()
    } else {
        format!("name:{}", ws.name)
    };
    dispatch(&["movetoworkspacesilent", &format!("{ws_legacy},{window}")])?;
    dispatch(&["focuswindow", &window])
}

struct Workspace {
    id: i64,
    name: String,
}

fn active_workspace() -> Result<Workspace, String> {
    let out = Command::new("hyprctl")
        .args(["activeworkspace", "-j"])
        .output()
        .map_err(|e| format!("hyprctl: {e}"))?;
    let v: serde_json::Value =
        serde_json::from_slice(&out.stdout).map_err(|e| format!("parsing activeworkspace: {e}"))?;
    Ok(Workspace {
        id: v["id"].as_i64().ok_or("activeworkspace has no id")?,
        name: v["name"].as_str().unwrap_or_default().to_owned(),
    })
}

/// Run `hyprctl dispatch <args>`; hyprctl exits 0 even on dispatcher errors,
/// so anything other than "ok" on stdout counts as failure.
fn dispatch(args: &[&str]) -> Result<(), String> {
    let out = Command::new("hyprctl")
        .arg("dispatch")
        .args(args)
        .output()
        .map_err(|e| format!("hyprctl: {e}"))?;
    let stdout = String::from_utf8_lossy(&out.stdout);
    if stdout.trim() == "ok" {
        Ok(())
    } else {
        Err(stdout.trim().to_owned())
    }
}

fn lua_string(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for c in s.chars() {
        match c {
            '"' | '\\' => {
                out.push('\\');
                out.push(c);
            }
            '\n' => out.push_str("\\n"),
            c if c.is_control() => {}
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

#[cfg(test)]
mod tests {
    use super::lua_string;

    #[test]
    fn lua_string_escapes_quotes_and_backslashes() {
        assert_eq!(lua_string("gaming"), "\"gaming\"");
        assert_eq!(lua_string("a\"b\\c"), "\"a\\\"b\\\\c\"");
    }
}
