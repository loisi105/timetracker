# TimeTracker — Requirements & Architecture Specification

A local-only Linux desktop time tracker designed for Arch Linux + Hyprland, built in **100% Rust** (`timetrackerd` daemon + `tt` CLI/Waybar integration + native **GTK4 / libadwaita** desktop app).

---

## 1. Core Requirements

### 1.1 Session Lifecycle & Autostart
- **Auto-start on every login**: `timetrackerd` runs as a `systemd --user` service and starts a `work` segment automatically on every login, including weekends.
- **Easy pausing & resuming**:
  - One-click toggle via **Waybar** or the desktop app, plus Hyprland keybinds via CLI (`tt toggle`, `tt pause lunch`, `tt resume`).
  - Supports preset break labels (`Lunch`, `Break`, `Errand`, `Interruption`) and custom free-text labels.
- **Granular action tracking**:
  - Every work block and every break/interruption is stored as a discrete, timestamped segment (`start_ts`, `end_ts`, `kind`, `label`, `source`) — never collapsed into a single daily break duration.
  - All segments can be edited, split, merged, or inserted retroactively (e.g., if you forgot to pause).
- **Automatic stop on shutdown & crash recovery**:
  - **Primary (clean shutdown/logout)**: Subscribe to `systemd-logind` D-Bus `PrepareForShutdown` and handle `SIGTERM`/`SIGINT` to immediately record a clean stop event.
  - **Fallback (hard power-off / kernel panic)**: While a work segment is active, write a `last_seen_at` heartbeat to SQLite (WAL mode) every 30 seconds. On next boot, if an unclosed work segment exists, retroactively close it at `last_seen_at` and flag `needs_review = true` so the dashboard highlights it for verification.

### 1.2 Lock, Suspend & Hibernation Classification
The daemon watches `systemd-logind` (`PrepareForSleep`, `Lock`/`Unlock`, `LockedHint`) and also exposes `tt away-start` / `tt away-end` hooks (for `hypridle` or custom lock scripts).

When the machine locks, suspends, or hibernates while a `work` segment is active:
1. Daemon records `away_start_ts` and pauses the active heartbeat.
2. On unlock / resume (`now`):
   - **`<= 5 min` (same day)**: Silently kept as continuous **Work** — no prompt shown.
   - **`> 5 min` to `30 min` (same day)**: Launches/focuses the compact GTK4 prompt dialog with **`Work`** pre-selected (press `Enter` to confirm) and quick choices for **`Break`** (+ label) or **`End Workday`**.
   - **`> 30 min` (same day)**: Launches/focuses the prompt dialog with **`Break`** pre-selected (+ preset/custom label) and alternatives for **`Work`** or **`End Workday`**.
   - **Crosses local midnight (e.g., overnight hibernation/sleep)**: Launches/focuses the prompt dialog with **`End previous day at <away_start> & start new day at <now>`** pre-selected (alternatives: `Break`, `Work`).
3. **Already paused edge case**: If the user manually paused before locking/sleeping, the daemon does not ask to classify the away duration as work (remains paused until resumed).
4. **Dismissal safety**: If the prompt window is closed without answering, the pending away interval remains persisted in SQLite with a Waybar indicator and dashboard banner until resolved.

### 1.3 Effective-Dated Weekly Goals & Rolling Overtime
- **Versioned schedules**: Configure weekly hour targets with an `effective_from` date (e.g., `2026-12-01 → 15h/week`, `2027-03-01 → 40h/week`). All dashboards, history, and exports evaluate every date against the rule active on that date.
- **Daily target math (even Mon–Fri split)**:
  - **Mon–Fri**: `daily_target = weekly_target / 5` (computed in integer seconds, e.g. `15h/week = 3h/day`, `40h/week = 8h/day`).
  - **Sat–Sun**: `daily_target = 0`. Working on weekends counts fully toward weekly actual hours and overtime without ever penalizing days off.
  - **Mid-week goal transitions**: Weekly target = sum of `daily_target` for Mon–Sun of that ISO week, automatically pro-rating changes that fall mid-week.
- **Rolling overtime / deficit balance**:
  - `daily_delta = worked_seconds + credited_absence_seconds - daily_target_seconds`
  - `settled_balance = initial_balance + sum(daily_delta from balance_start_date .. yesterday)`
  - `live_balance = settled_balance + daily_delta(today)`
  - Dashboards display both **weekly remaining/surplus** and the **rolling overtime/deficit counter** (distinguishing settled balance through yesterday from live balance including today).

### 1.4 Sickness, Holidays & Work Location
- **Day status / absences**:
  - Supported statuses: `normal`, `sick`, `vacation`, `public_holiday`.
  - Portion modes: `full` (credits `daily_target`), `half` (credits `daily_target / 2`), `remainder` (credits `max(0, daily_target - worked)` — useful when leaving work sick mid-day).
  - Credited absence prevents false weekly/overtime deficits while remaining clearly separated from actual worked time in statistics.
- **Work location**:
  - Day-level location tag: `home_office`, `office`, or custom label (e.g., `client`, `travel`), with configurable default and optional local Wi-Fi SSID auto-detection (always 1-click overridable).
  - Full absence days are excluded from Office vs. Home Office statistics; partial workdays count.
  - Monthly and calendar-year totals & percentages (useful for hybrid quotas and tax reporting).

### 1.5 Notes
- **Day notes**: Free-text note per day.
- **Time-scoped notes (e.g., meetings)**: Optional `start_time` / `end_time` + text attached to a day (`10:00–11:00 Sprint planning`). Displayed in timelines, monthly overviews, and exports (no separate meeting-time analytics).

### 1.6 Dashboards, Monthly Overview & Local-Only Exports
- **100% local storage**: Single SQLite database at `$XDG_DATA_HOME/timetracker/timetracker.db` (default `~/.local/share/timetracker/timetracker.db`). Zero network requests.
- **Views**:
  - **Today**: Live timer, Pause/Resume + break label picker, Location toggle, visual daily timeline of every work & break block, editable segment list, Day & Meeting notes.
  - **Week**: Mon–Sun breakdown, worked vs. weekly target progress, missing/surplus hours, rolling overtime balance.
  - **Month Overview**: Calendar & day-by-day table showing date, status badge, location, start/end, individual breaks, net worked, daily delta, and notes — plus inline editing.
  - **Year / Statistics**: Monthly worked vs. target chart, rolling overtime progression, sick/vacation/holiday counts, Office vs. Home Office totals & ratio.
  - **Settings**: Effective-dated goal rules, rolling balance start date & initial offset, break presets, default location & optional Wi-Fi SSID rules, public holiday list.
- **Exports**:
  - **CSV** (monthly or custom date range, spreadsheet/payroll ready)
  - **Markdown & printable HTML** (clean monthly timesheet with breaks, absences, location, and notes)
  - **JSON** (full lossless local backup/export)

---

## 2. System Architecture

### 2.1 Cargo Workspace Layout
```text
timetracker/
├── Cargo.toml                  # Workspace definition
├── SPEC.md                     # This specification
├── crates/
│   ├── core/                   # Shared domain logic, SQLite DB, calculations, exporters
│   ├── daemon/                 # `timetrackerd` — systemd daemon, D-Bus logind, heartbeat, IPC
│   ├── cli/                    # `tt` — Waybar streaming module & Hyprland keybind CLI
│   └── gui/                    # `timetracker-gui` — GTK4 + libadwaita dashboard & away prompt
└── packaging/
    ├── timetrackerd.service    # systemd --user unit
    ├── waybar-snippet.jsonc    # Example Waybar custom module config
    └── hyprland-snippet.conf   # Example Hyprland window rules & keybinds
```

### 2.2 Component Communication
- **`timetrackerd`** owns write lifecycle state (active session, heartbeat, `logind` signals, pending away prompts) and listens on a Unix domain socket at `$XDG_RUNTIME_DIR/timetracker.sock` (newline-delimited JSON RPC + live state subscription stream).
- **`tt`** connects to the Unix socket for commands (`toggle`, `pause`, `resume`, `stop`, `loc`, `note`, `status`, `away-start`, `away-end`) and `tt waybar --watch` subscribes to live push events (updating every second only while displaying seconds/minutes, or immediately on state change).
- **`timetracker-gui`** talks to `timetrackerd` over the Unix socket for live state/mutations and queries `timetracker-core` (SQLite WAL) for fast dashboard reads and exports.
  - Launched as `timetracker-gui` (app ID `dev.timetracker.app`) for the full dashboard.
  - Launched by the daemon as `timetracker-gui --prompt` (app ID `dev.timetracker.prompt`) for a compact floating modal on unlock/resume (`> 5 min`), easily styled with Hyprland `windowrule` (`float`, `center`, `stayfocused`).

---

## 3. SQLite Data Model

Database runs in `PRAGMA journal_mode = WAL; PRAGMA foreign_keys = ON;`. Timestamps are stored as Unix epoch seconds (UTC) and converted to local time for day attribution and display.

```sql
-- Discrete work and break intervals (every action preserved individually)
CREATE TABLE segments (
    id            INTEGER PRIMARY KEY AUTOINCREMENT,
    start_ts      INTEGER NOT NULL,
    end_ts        INTEGER,                       -- NULL only while segment is currently active
    kind          TEXT NOT NULL CHECK (kind IN ('work', 'break')),
    label         TEXT,                          -- e.g. 'Lunch', 'Interruption'
    source        TEXT NOT NULL,                 -- 'auto_login' | 'manual' | 'away_prompt' | 'shutdown' | 'heartbeat_recovery'
    needs_review  INTEGER NOT NULL DEFAULT 0,    -- 1 if auto-recovered after crash
    created_at    INTEGER NOT NULL,
    updated_at    INTEGER NOT NULL
);
CREATE INDEX idx_segments_start ON segments(start_ts);

-- Per-day metadata (absences, location, day note)
CREATE TABLE day_records (
    date             TEXT PRIMARY KEY,           -- Local ISO date 'YYYY-MM-DD'
    status           TEXT NOT NULL DEFAULT 'normal'
                     CHECK (status IN ('normal', 'sick', 'vacation', 'public_holiday')),
    absence_portion  TEXT NOT NULL DEFAULT 'none'
                     CHECK (absence_portion IN ('none', 'full', 'half', 'remainder')),
    location         TEXT,                       -- 'home_office' | 'office' | custom
    location_source  TEXT DEFAULT 'default',     -- 'default' | 'auto_wifi' | 'manual'
    day_note         TEXT NOT NULL DEFAULT '',
    updated_at       INTEGER NOT NULL
);

-- Time-scoped / meeting notes within a day
CREATE TABLE notes (
    id          INTEGER PRIMARY KEY AUTOINCREMENT,
    date        TEXT NOT NULL,                   -- Local ISO date 'YYYY-MM-DD'
    start_time  TEXT,                            -- Optional 'HH:MM'
    end_time    TEXT,                            -- Optional 'HH:MM'
    content     TEXT NOT NULL,
    created_at  INTEGER NOT NULL
);
CREATE INDEX idx_notes_date ON notes(date);

-- Effective-dated weekly hour targets
CREATE TABLE goal_schedules (
    id                    INTEGER PRIMARY KEY AUTOINCREMENT,
    effective_from        TEXT NOT NULL UNIQUE,  -- Local ISO date 'YYYY-MM-DD'
    weekly_target_minutes INTEGER NOT NULL,      -- e.g. 900 (15h), 2400 (40h)
    note                  TEXT NOT NULL DEFAULT ''
);

-- Unresolved lock/sleep/hibernation away intervals waiting for user classification
CREATE TABLE pending_away (
    id             INTEGER PRIMARY KEY AUTOINCREMENT,
    away_start_ts  INTEGER NOT NULL,
    away_end_ts    INTEGER,                      -- Set on unlock/resume
    trigger_kind   TEXT NOT NULL,                -- 'lock' | 'sleep' | 'hibernate' | 'manual_hook'
    resolved       INTEGER NOT NULL DEFAULT 0
);

-- Daemon runtime state & key-value settings (heartbeat, balance start date, initial offset, presets)
CREATE TABLE settings (
    key    TEXT PRIMARY KEY,
    value  TEXT NOT NULL
);

-- Append-only diagnostic & lifecycle audit log
CREATE TABLE audit_log (
    id       INTEGER PRIMARY KEY AUTOINCREMENT,
    ts       INTEGER NOT NULL,
    event    TEXT NOT NULL,
    payload  TEXT NOT NULL DEFAULT '{}'
);
```

> **Note on midnight-crossing segments**: If a work or break segment spans local midnight, computation splits its duration across the respective calendar dates at `00:00:00` local time so daily, weekly, and monthly sums remain exact.

---

## 4. UI Styling (GTK4 + libadwaita)

- Uses `libadwaita` (`AdwApplicationWindow`, `AdwNavigationSplitView` / `AdwViewStack`, `AdwHeaderBar`, `AdwToastOverlay`) with a custom GTK CSS stylesheet inspired by `shadcn/ui`:
  - Neutral zinc/slate dark & light surface palette, crisp 1px subtle borders, clean radius (`8px`/`10px`), muted secondary labels, tabular monospace numbers (`font-variant-numeric: tabular-nums`) for all timers and hour columns.
  - Distinct semantic pills for status (`Working`, `Paused`, `Sick`, `Vacation`, `Holiday`) and location (`Home Office`, `Office`).
- Custom Cairo `DrawingArea` widgets for:
  - Daily horizontal timeline bar (colored work blocks + break gaps with hover tooltips).
  - Weekly/monthly hours bar chart with target reference line.

---

## 5. System Dependencies (Arch Linux)

Already installed on this system:
- `gtk4` (`4.24.2`), `libadwaita` (`1.10.0`), `sqlite` (`3.54.1`), `pkgconf`, `base-devel`

Required to build:
- Rust toolchain (`pacman -S rust` or `rustup`)

---

## 6. Phased Implementation Plan

1. **Phase 1 — Core Engine (`crates/core`)**:
   - SQLite migrations, segment CRUD & splitting, day/note/goal repositories.
   - Calculation engine: effective-dated Mon–Fri daily targets, absence crediting (`full`/`half`/`remainder`), weekly remaining, rolling overtime (settled + live), monthly/yearly location & absence stats.
   - Comprehensive unit tests covering mid-week goal changes, weekends, cross-midnight segments, half/remainder sick days, and rolling overtime.
2. **Phase 2 — Daemon & CLI (`crates/daemon`, `crates/cli`)**:
   - `timetrackerd`: auto-start on login, 30s heartbeat & crash recovery, `zbus` `logind` shutdown/sleep/lock listeners, away-prompt state machine, Unix socket IPC server, optional Wi-Fi SSID location detection.
   - `tt` CLI: `status`, `toggle`, `pause`, `resume`, `stop`, `loc`, `note`, `away-start`, `away-end`, `waybar --watch`, `export`.
   - `systemd --user` unit + Hyprland/Waybar config snippets.
3. **Phase 3 — GTK4 / libadwaita Desktop App (`crates/gui`)**:
   - Custom minimal shadcn-inspired GTK4 CSS theme.
   - Compact **Away Classification Prompt** (`--prompt`) with smart defaults (`Work` for 5–30m, `Break` for >30m, `End previous day & start new day` across midnight).
   - Full Dashboard: **Today** (live timer, timeline bar, segment editor, quick pause/location/notes), **Week**, **Month Overview** (table + calendar + export dialog), **Year Stats**, and **Settings**.
4. **Phase 4 — Polish & Packaging**:
   - CSV, Markdown, printable HTML, and JSON exports.
   - End-to-end verification on Hyprland (systemd service, Waybar output, simulated lock/hibernation prompt, shutdown/recovery test).
