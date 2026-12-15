# TimeTracker

Local-only Linux desktop time tracker built in **Rust + GTK4 / libadwaita** for Arch Linux + Hyprland (with native **Noctalia 5.x** and **Waybar** support).

## Features
- **Auto-start on every login** (including weekends) via `systemd --user` (`timetrackerd`).
- **Granular activity log**: Every work block and every break is stored individually (`start`, `end`, `label`, editable & splittable).
- **Automatic lock / suspend / hibernation prompt**:
  - `<= 5 min`: silently stays work.
  - `5–30 min`: opens compact floating prompt pre-selecting **Work**.
  - `> 30 min`: opens prompt pre-selecting **Break** (+ presets `Lunch`, `Break`).
  - **Cross-midnight hibernation/sleep**: pre-selects **End previous day & start new day**.
- **Shutdown auto-stop + crash recovery**: Watches `systemd-logind` `PrepareForShutdown` & `SIGTERM`, backed by a 30-second SQLite WAL heartbeat.
- **Effective-dated weekly goals**: e.g. `15h/week` from `2026-12-01` → `40h/week` from `2027-03-01` (divided evenly across Mon–Fri; weekends = `0h` target).
- **Rolling overtime / deficit balance** (settled through yesterday + live including today).
- **Absences & work location**: Track `Sick`, `Vacation`, `Public Holiday` (full, half, or remainder of day) and `Home Office` / `Office` / custom location (with optional local Wi-Fi SSID auto-detection).
- **Notes & meetings**: Day summary notes and timestamped meeting notes.
- **Responsive GTK4 / libadwaita UI**: Scales cleanly from 1/4-screen Hyprland tiles to full-screen windows.
- **Monthly & yearly dashboards + local exports**: CSV, Markdown, printable HTML, and full JSON backup.

## Install / Update (Arch Linux + Hyprland + Noctalia)

`packaging/install.sh` is idempotent — run it for both fresh installs and updates:

```bash
./packaging/install.sh
```

This builds release binaries and installs/updates:
- `~/.local/bin/timetrackerd`, `~/.local/bin/tt`, `~/.local/bin/timetracker-gui`
- `~/.config/systemd/user/timetrackerd.service` (reloaded, enabled, and restarted)
- `~/.local/share/applications/timetracker.desktop` (with absolute `Exec` path so Noctalia & app launchers open it directly)
- `~/.local/share/timetracker/noctalia-plugins/timetracker` (registered & enabled as `local/timetracker` when Noctalia is installed)

See:
- `packaging/noctalia-config-snippet.toml` for Noctalia bar placement (`local/timetracker:bar`) and lock/shutdown `[hooks]`
- `packaging/waybar-snippet.jsonc` for Waybar live module & styling
- `packaging/hyprland-snippet.conf` for floating prompt window rules, keybinds, and optional `hypridle` hooks

## Quick CLI Commands

```bash
tt status                                    # Live summary
tt toggle                                    # Pause / resume work
tt pause Lunch                               # Start labeled break
tt resume                                    # Resume work
tt stop                                      # Stop workday
tt loc office                                # Tag today as Office (or home_office)
tt status-day sick --portion full            # Mark absence (full / half / remainder)
tt note "Sprint sync" --start 10:00 --end 11:00
tt noctalia --watch                          # Noctalia JSON stream
tt waybar --watch                            # Waybar JSON stream
tt export csv --month 2026-12 -o dec.csv     # Export csv | md | html | json
tt gui                                       # Open GTK4 dashboard
```

## Local Data Paths
- SQLite database: `~/.local/share/timetracker/timetracker.db` (override via `TIMETRACKER_DB`)
- Daemon Unix socket: `$XDG_RUNTIME_DIR/timetracker.sock` (override via `TIMETRACKER_SOCKET`)
