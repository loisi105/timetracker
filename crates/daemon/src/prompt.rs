use std::collections::HashMap;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use tracing::{info, warn};

/// Spawns `timetracker-gui --prompt [id]` off the async runtime thread so querying
/// systemd display environment variables or launching the process never stalls tokio workers.
pub fn spawn_away_prompt(pending_id: Option<i64>) {
    std::thread::spawn(move || {
        let bin = resolve_gui_binary();
        info!(binary = %bin.display(), ?pending_id, "spawning away classification prompt");

        let mut cmd = Command::new(&bin);
        cmd.arg("--prompt");
        if let Some(id) = pending_id {
            cmd.arg(id.to_string());
        }

        if std::env::var_os("WAYLAND_DISPLAY").is_none() && std::env::var_os("DISPLAY").is_none() {
            for (k, v) in read_systemd_display_env() {
                cmd.env(k, v);
            }
        }

        match cmd
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
        {
            Ok(mut child) => {
                let _ = child.wait();
            }
            Err(err) => {
                warn!(binary = %bin.display(), error = %err, "failed to spawn timetracker-gui --prompt");
            }
        }
    });
}

fn parse_systemd_display_env(stdout: &str) -> HashMap<String, String> {
    let mut map = HashMap::new();
    let want = [
        "WAYLAND_DISPLAY",
        "DISPLAY",
        "XDG_RUNTIME_DIR",
        "XDG_CURRENT_DESKTOP",
        "HYPRLAND_INSTANCE_SIGNATURE",
    ];
    for line in stdout.lines() {
        if let Some((k, v)) = line.split_once('=') {
            if want.contains(&k) && !v.is_empty() {
                map.insert(k.to_string(), v.to_string());
            }
        }
    }
    map
}

fn read_systemd_display_env() -> HashMap<String, String> {
    let Ok(out) = Command::new("systemctl")
        .args(["--user", "show-environment"])
        .output()
    else {
        return HashMap::new();
    };
    if !out.status.success() {
        return HashMap::new();
    }
    parse_systemd_display_env(&String::from_utf8_lossy(&out.stdout))
}

fn resolve_gui_binary() -> PathBuf {
    if let Ok(explicit) = std::env::var("TIMETRACKER_GUI_BIN") {
        if !explicit.trim().is_empty() {
            return PathBuf::from(explicit);
        }
    }

    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            let sibling = dir.join("timetracker-gui");
            if sibling.exists() {
                return sibling;
            }
        }
    }

    PathBuf::from("timetracker-gui")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_systemd_display_env_filters_whitelisted_nonempty_vars() {
        let sample = "\
HOME=/home/user
WAYLAND_DISPLAY=wayland-1
DISPLAY=
XDG_RUNTIME_DIR=/run/user/1000
XDG_CURRENT_DESKTOP=Hyprland
HYPRLAND_INSTANCE_SIGNATURE=abc=123
SECRET_TOKEN=ignore-me
MALFORMED_LINE
";
        let env = parse_systemd_display_env(sample);
        assert_eq!(env.len(), 4);
        assert_eq!(env.get("WAYLAND_DISPLAY").map(String::as_str), Some("wayland-1"));
        assert_eq!(env.get("XDG_RUNTIME_DIR").map(String::as_str), Some("/run/user/1000"));
        assert_eq!(env.get("XDG_CURRENT_DESKTOP").map(String::as_str), Some("Hyprland"));
        assert_eq!(
            env.get("HYPRLAND_INSTANCE_SIGNATURE").map(String::as_str),
            Some("abc=123")
        );
        assert!(!env.contains_key("DISPLAY"));
        assert!(!env.contains_key("SECRET_TOKEN"));
    }
}
