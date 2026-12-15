use std::sync::{Arc, Mutex, MutexGuard};

use chrono::{Local, NaiveDate, Utc};
use timetracker_core::{
    execute_command, AwayEndOutcome, DaemonSnapshot, Database, IpcRequest, IpcResponse,
    SegmentKind, SegmentSource, WifiLocationRule,
};
use tokio::sync::broadcast;
use tracing::{info, warn};

const SUSPEND_GAP_THRESHOLD_SECS: i64 = 90;

pub fn lock_core(core: &Arc<Mutex<DaemonCore>>) -> MutexGuard<'_, DaemonCore> {
    core.lock().unwrap_or_else(|poisoned| {
        warn!("recovering from poisoned DaemonCore mutex");
        poisoned.into_inner()
    })
}

pub struct DaemonCore {
    pub db: Database,
    pub is_locked: bool,
    pub is_sleeping: bool,
    pub deferred_auto_start: bool,
    pub last_tick_wall_ts: i64,
    cached_settled: Option<(NaiveDate, i64)>,
    pub tx: broadcast::Sender<DaemonSnapshot>,
}

impl DaemonCore {
    pub fn new(db: Database) -> Self {
        let (tx, _) = broadcast::channel(64);
        Self {
            db,
            is_locked: false,
            is_sleeping: false,
            deferred_auto_start: false,
            last_tick_wall_ts: Utc::now().timestamp(),
            cached_settled: None,
            tx,
        }
    }

    pub fn invalidate_cache(&mut self) {
        self.cached_settled = None;
    }

    /// Initializes tracker state on daemon startup, honoring the current session lock state
    /// (`initially_locked`) so restarting inside a locked session never auto-starts work or
    /// advances `last_heartbeat_ts`.
    pub fn startup(&mut self, initially_locked: bool) -> anyhow::Result<Option<i64>> {
        let now = Utc::now().timestamp();
        let today = Local::now().date_naive();
        self.last_tick_wall_ts = now;
        self.is_locked = initially_locked;
        self.deferred_auto_start = false;

        let intentional_restart = self.db.take_restart_pending(now)?;
        let saved_deferred_auto_start = self.db.take_deferred_auto_start_pending()?;
        let mut prompt_id = None;

        if intentional_restart {
            info!(
                initially_locked,
                saved_deferred_auto_start,
                "resuming seamlessly after intentional daemon restart"
            );
            if initially_locked {
                // Keep existing open away (and old heartbeat!) intact; if locked right during restart,
                // record away_start now so the locked interval is tracked.
                if let Some(active) = self.db.active_segment()? {
                    if active.kind == SegmentKind::Work && self.db.active_open_away()?.is_none() {
                        let _ = self.db.record_away_start(now, "lock");
                    }
                } else if saved_deferred_auto_start {
                    // Preserve deferred_auto_start ONLY when it was genuinely armed before restart
                    // (never re-arm after an explicit Stop!).
                    self.deferred_auto_start = true;
                }
            } else if let Some(open_away) = self.db.active_open_away()? {
                if open_away.trigger_kind == "manual_hook" {
                    // Hook-only locker (e.g. hyprlock) doesn't set LockedHint; keep away open & stay locked
                    self.is_locked = true;
                } else {
                    // Screen unlocked while daemon was restarting
                    prompt_id = self.finish_away(now);
                }
            } else {
                self.db.update_heartbeat(now)?;
                if saved_deferred_auto_start {
                    // Screen unlocked while daemon was restarting after a locked startup
                    self.deferred_auto_start = true;
                    self.maybe_run_deferred_auto_start(now);
                }
            }
        } else {
            // Recover crashed segment FIRST at the old heartbeat so lock/power-off downtime is NOT counted as work
            if let Some(recovered) = self.db.recover_unclosed_on_startup(now)? {
                warn!(
                    segment_id = recovered.id,
                    kind = %recovered.kind,
                    closed_at = ?recovered.end_ts,
                    "recovered unclosed segment from previous crash/power-off"
                );
            }

            // Close any orphaned open away row left behind by a crash without prompting (the recovered
            // segment is already closed at the old heartbeat and flagged for user review).
            if let Some(closed_away) = self.db.close_open_away_on_crash(now)? {
                info!(
                    pending_id = closed_away.id,
                    "closed orphaned open away record after crash recovery"
                );
            }

            let settings = self.db.get_settings()?;
            if settings.auto_start_on_login && self.db.active_segment()?.is_none() {
                if initially_locked {
                    info!("session is locked at startup; deferring auto-start until unlock");
                    self.deferred_auto_start = true;
                } else {
                    let seg = self.db.start_work(now, SegmentSource::AutoLogin)?;
                    info!(segment_id = seg.id, "auto-started work segment on login");
                }
            }
        }

        self.ensure_default_location(today, now);
        self.invalidate_cache();
        self.broadcast_snapshot();
        Ok(prompt_id)
    }

    pub fn ensure_default_location(&self, today: NaiveDate, now_ts: i64) {
        if let Ok(rec) = self.db.get_day_record(today) {
            if rec.location.is_some() {
                return;
            }
        }
        if let Ok(settings) = self.db.get_settings() {
            if !settings.default_location.is_empty() {
                let _ = self
                    .db
                    .set_day_location(today, &settings.default_location, "default", now_ts);
            }
        }
    }

    /// Returns configured Wi-Fi rules if today's location is still unset or `"default"`.
    pub fn wifi_rules_if_needed(&self, today: NaiveDate) -> Option<Vec<WifiLocationRule>> {
        let rec = self.db.get_day_record(today).ok()?;
        if rec.location_source == "manual" || rec.location_source == "auto_wifi" {
            return None;
        }
        let settings = self.db.get_settings().ok()?;
        if settings.wifi_location_rules.is_empty() {
            return None;
        }
        Some(settings.wifi_location_rules)
    }

    pub fn apply_wifi_location(&mut self, today: NaiveDate, location: &str) {
        let now = Utc::now().timestamp();
        if self
            .db
            .set_day_location(today, location, "auto_wifi", now)
            .is_ok()
        {
            info!(location, "updated today's location from Wi-Fi SSID");
            self.broadcast_snapshot();
        }
    }

    pub fn snapshot(&mut self) -> anyhow::Result<DaemonSnapshot> {
        let now = Utc::now().timestamp();
        let today = Local::now().date_naive();

        let settled = match self.cached_settled {
            Some((d, val)) if d == today => val,
            _ => {
                let (s, _) = self.db.rolling_balance(today, now)?;
                self.cached_settled = Some((today, s));
                s
            }
        };

        Ok(self
            .db
            .build_snapshot_cached_with_tz(now, Some(settled), &Local)?)
    }

    pub fn broadcast_snapshot(&mut self) {
        if let Ok(snap) = self.snapshot() {
            let _ = self.tx.send(snap);
        }
    }

    /// Runs every 30s: detects missed suspend wall-clock jumps, updates heartbeat for ANY active
    /// segment (Work OR Break), ensures today's default location, and broadcasts a live snapshot.
    pub fn tick_heartbeat(&mut self) -> Option<i64> {
        let now = Utc::now().timestamp();
        let today = Local::now().date_naive();
        let prev_wall = self.last_tick_wall_ts;
        self.last_tick_wall_ts = now;

        self.ensure_default_location(today, now);

        let mut prompt_id = None;

        // Wall-clock jump fallback: if the machine suspended without delivering PrepareForSleep
        if !self.is_locked && !self.is_sleeping && (now - prev_wall) > SUSPEND_GAP_THRESHOLD_SECS {
            warn!(
                gap_secs = now - prev_wall,
                "detected unexpected wall-clock gap; recording synthesized suspend away interval"
            );
            if let Ok(AwayEndOutcome::NeedsPrompt(p)) =
                self.db
                    .record_synthesized_away_with_tz(prev_wall, now, "suspend_gap", &Local)
            {
                prompt_id = Some(p.id);
            }
        }

        if !self.is_locked && !self.is_sleeping {
            if let Ok(Some(_active)) = self.db.active_segment() {
                if let Err(err) = self.db.update_heartbeat(now) {
                    warn!(error = %err, "failed to write heartbeat");
                }
            }
        }

        self.broadcast_snapshot();
        prompt_id
    }

    /// Reconciles daemon lock state against logind's current `LockedHint` (on initial connect and reconnect).
    pub fn sync_lock_state(&mut self, locked: bool) -> Option<i64> {
        if locked {
            if !self.is_locked {
                return self.on_lock_change(true);
            }
            None
        } else if self.is_locked {
            // Do not prematurely end a manual hook-opened lock on a logind reconnect when the locker
            // itself doesn't set LockedHint (e.g. hyprlock with manual_hook trigger).
            if self
                .db
                .active_open_away()
                .ok()
                .flatten()
                .is_some_and(|a| a.trigger_kind == "manual_hook")
            {
                return None;
            }
            self.on_lock_change(false)
        } else {
            None
        }
    }

    pub fn on_sleep_change(&mut self, sleeping: bool) -> Option<i64> {
        let now = Utc::now().timestamp();
        self.last_tick_wall_ts = now;
        if sleeping {
            self.is_sleeping = true;
            if let Err(err) = self.db.record_away_start(now, "sleep") {
                warn!(error = %err, "failed to record sleep away_start");
            }
            self.broadcast_snapshot();
            None
        } else {
            self.is_sleeping = false;
            if self.is_locked {
                self.broadcast_snapshot();
                return None;
            }
            let prompt_id = self.finish_away(now);
            self.maybe_run_deferred_auto_start(now);
            prompt_id
        }
    }

    pub fn on_lock_change(&mut self, locked: bool) -> Option<i64> {
        let now = Utc::now().timestamp();
        self.last_tick_wall_ts = now;
        if locked {
            self.is_locked = true;
            if let Err(err) = self.db.record_away_start(now, "lock") {
                warn!(error = %err, "failed to record lock away_start");
            }
            self.broadcast_snapshot();
            None
        } else {
            self.is_locked = false;
            if self.is_sleeping {
                self.broadcast_snapshot();
                return None;
            }
            let prompt_id = self.finish_away(now);
            self.maybe_run_deferred_auto_start(now);
            prompt_id
        }
    }

    fn maybe_run_deferred_auto_start(&mut self, now_ts: i64) {
        if !self.deferred_auto_start || self.is_locked || self.is_sleeping {
            return;
        }
        self.deferred_auto_start = false;
        let auto = self
            .db
            .get_settings()
            .map(|s| s.auto_start_on_login)
            .unwrap_or(false);
        if auto && self.db.active_segment().ok().flatten().is_none() {
            match self.db.start_work(now_ts, SegmentSource::AutoLogin) {
                Ok(seg) => {
                    info!(segment_id = seg.id, "auto-started work segment after unlock");
                    self.invalidate_cache();
                    self.broadcast_snapshot();
                }
                Err(err) => {
                    warn!(error = %err, "failed to auto-start work after unlock");
                }
            }
        }
    }

    fn finish_away(&mut self, now_ts: i64) -> Option<i64> {
        let today = Local::now().date_naive();
        self.ensure_default_location(today, now_ts);

        match self.db.complete_away_end(now_ts) {
            Ok(AwayEndOutcome::NeedsPrompt(p)) => {
                info!(pending_id = p.id, "away duration exceeded 5m; prompting user");
                self.broadcast_snapshot();
                Some(p.id)
            }
            Ok(AwayEndOutcome::AutoKeptWork) => {
                info!("short away interval (<= 5m) automatically kept as work");
                self.broadcast_snapshot();
                None
            }
            Ok(AwayEndOutcome::NotAway) => {
                self.broadcast_snapshot();
                None
            }
            Err(err) => {
                warn!(error = %err, "failed to complete away_end");
                None
            }
        }
    }

    /// Clean shutdown handler. Preserves the active segment if an intentional restart was requested
    /// via `PrepareRestart` and this is NOT an OS shutdown (`is_system_shutdown == false`).
    pub fn shutdown(&mut self, is_system_shutdown: bool) {
        let now = Utc::now().timestamp();
        if !is_system_shutdown && self.db.is_restart_pending(now).unwrap_or(false) {
            let _ = self
                .db
                .set_deferred_auto_start_pending(self.deferred_auto_start);
            if !self.is_locked
                && !self.is_sleeping
                && self.db.active_open_away().ok().flatten().is_none()
            {
                let _ = self.db.update_heartbeat(now);
            }
            info!("preserving active segment across intentional daemon restart");
            return;
        }
        self.is_locked = false;
        self.is_sleeping = false;
        let _ = self
            .db
            .close_open_away_without_heartbeat_with_tz(now, &Local);
        match self.db.stop_active(now, SegmentSource::Shutdown) {
            Ok(Some(seg)) => info!(segment_id = seg.id, "cleanly stopped active segment on shutdown"),
            Ok(None) => info!("no active segment to stop on shutdown"),
            Err(err) => warn!(error = %err, "error stopping active segment on shutdown"),
        }
        self.broadcast_snapshot();
    }

    pub fn handle_request(&mut self, req: IpcRequest) -> (IpcResponse, Option<i64>) {
        let now = Utc::now().timestamp();
        let today = Local::now().date_naive();
        self.ensure_default_location(today, now);
        self.update_away_flags_for_request(&req);

        let is_get_snapshot = matches!(req, IpcRequest::GetSnapshot);
        let is_prepare_restart = matches!(req, IpcRequest::PrepareRestart);
        match execute_command(&self.db, &req, now) {
            Ok(outcome) => {
                if is_prepare_restart {
                    let _ = self
                        .db
                        .set_deferred_auto_start_pending(self.deferred_auto_start);
                }
                if outcome.mutated {
                    self.invalidate_cache();
                }
                if outcome.refresh_location {
                    self.ensure_default_location(today, now);
                }
                match self.snapshot() {
                    Ok(snap) => {
                        let _ = self.tx.send(snap.clone());
                        let resp = if is_get_snapshot {
                            IpcResponse::Snapshot(snap)
                        } else {
                            IpcResponse::Ok {
                                message: outcome.message,
                                snapshot: snap,
                            }
                        };
                        (resp, outcome.prompt_pending_id)
                    }
                    Err(err) => (
                        IpcResponse::Error {
                            message: err.to_string(),
                        },
                        outcome.prompt_pending_id,
                    ),
                }
            }
            Err(err) => (
                IpcResponse::Error {
                    message: err.to_string(),
                },
                None,
            ),
        }
    }

    fn update_away_flags_for_request(&mut self, req: &IpcRequest) {
        match req {
            IpcRequest::StartWork
            | IpcRequest::Pause { .. }
            | IpcRequest::Resume
            | IpcRequest::Toggle { .. }
            | IpcRequest::Stop => {
                self.is_locked = false;
                self.is_sleeping = false;
                self.deferred_auto_start = false;
            }
            IpcRequest::AwayEnd | IpcRequest::ResolveAway { .. } => {
                self.is_locked = false;
                self.is_sleeping = false;
            }
            IpcRequest::AwayStart { trigger } => {
                if trigger == "sleep" || trigger == "hibernate" || trigger == "suspend_gap" {
                    self.is_sleeping = true;
                } else if trigger == "lock" || trigger == "manual_hook" {
                    self.is_locked = true;
                }
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use timetracker_core::{SegmentKind, TrackerState};

    #[test]
    fn intentional_restart_preserves_lunch_break() {
        let db = Database::open_in_memory().unwrap();
        let now = Utc::now().timestamp();
        db.start_work(now - 3600, SegmentSource::AutoLogin).unwrap();
        db.start_break(now - 600, Some("Lunch"), SegmentSource::Manual)
            .unwrap();

        let mut core = DaemonCore::new(db);
        let (resp, _) = core.handle_request(IpcRequest::PrepareRestart);
        assert!(matches!(resp, IpcResponse::Ok { .. }));

        // SIGTERM during restart must NOT close the Lunch break
        core.shutdown(false);
        let active = core.db.active_segment().unwrap().expect("break must remain open");
        assert_eq!(active.kind, SegmentKind::Break);
        assert_eq!(active.label.as_deref(), Some("Lunch"));

        // Startup after restart preserves Lunch break and does not auto-start Work
        core.startup(false).unwrap();
        let snap = core.snapshot().unwrap();
        assert_eq!(snap.state, TrackerState::Paused);
        assert_eq!(
            snap.active_segment.as_ref().and_then(|s| s.label.as_deref()),
            Some("Lunch")
        );
    }

    #[test]
    fn lock_plus_sleep_interleaving_waits_for_unlock() {
        let db = Database::open_in_memory().unwrap();
        let now = Utc::now().timestamp();
        db.start_work(now - 3600, SegmentSource::AutoLogin).unwrap();
        let mut core = DaemonCore::new(db);

        // Lock then sleep
        assert_eq!(core.on_lock_change(true), None);
        assert_eq!(core.on_sleep_change(true), None);
        assert!(core.is_locked && core.is_sleeping);

        // Resume from sleep while still behind lockscreen -> must NOT end away yet
        assert_eq!(core.on_sleep_change(false), None);
        assert!(core.db.active_open_away().unwrap().is_some());

        // Unlock -> now finishes away interval
        let _ = core.on_lock_change(false);
        assert!(core.db.active_open_away().unwrap().is_none());
    }

    #[test]
    fn manual_resume_clears_stuck_away_flags() {
        let db = Database::open_in_memory().unwrap();
        let mut core = DaemonCore::new(db);
        core.is_locked = true;
        core.is_sleeping = true;
        let _ = core.handle_request(IpcRequest::StartWork);
        assert!(!core.is_locked && !core.is_sleeping);
    }

    #[test]
    fn wall_clock_suspend_gap_creates_pending_away_prompt() {
        let db = Database::open_in_memory().unwrap();
        let now = Utc::now().timestamp();
        db.start_work(now - 7200, SegmentSource::AutoLogin).unwrap();
        let mut core = DaemonCore::new(db);
        // Simulate last tick 40 minutes ago (missed PrepareForSleep)
        core.last_tick_wall_ts = now - 40 * 60;
        let prompt_id = core.tick_heartbeat();
        assert!(prompt_id.is_some());
        assert_eq!(core.db.unresolved_away_prompts().unwrap().len(), 1);
    }

    #[test]
    fn crash_while_locked_recovers_at_old_heartbeat_and_defers_autostart_until_unlock() {
        let db = Database::open_in_memory().unwrap();
        let now = Utc::now().timestamp();
        let work_start = now - 6 * 3600;
        let lock_ts = now - 4 * 3600;
        db.start_work(work_start, SegmentSource::AutoLogin).unwrap();
        db.update_heartbeat(lock_ts).unwrap();
        db.record_away_start(lock_ts, "lock").unwrap();

        let mut core = DaemonCore::new(db);
        let prompt_id = core.startup(true).unwrap();
        // Crash recovery already closed the segment at lock_ts & flagged it for review — no contradictory prompt
        assert!(prompt_id.is_none());
        assert!(core.db.active_open_away().unwrap().is_none());
        assert!(core.db.unresolved_away_prompts().unwrap().is_empty());

        // Recovered segment MUST end at lock_ts (old heartbeat), NOT boot time (`now`)
        let segs = core.db.all_segments().unwrap();
        assert_eq!(segs.len(), 1);
        assert_eq!(segs[0].start_ts, work_start);
        assert_eq!(segs[0].end_ts, Some(lock_ts));
        assert!(segs[0].needs_review);

        // Session is locked -> MUST NOT auto-start work or write heartbeats while locked
        assert!(core.is_locked);
        assert!(core.deferred_auto_start);
        assert!(core.db.active_segment().unwrap().is_none());
        let _ = core.tick_heartbeat();
        assert_eq!(core.db.last_heartbeat().unwrap(), Some(lock_ts));
        assert!(core.db.active_segment().unwrap().is_none());

        // Unlocking finally triggers the deferred auto-start right at unlock time
        let _ = core.on_lock_change(false);
        assert!(!core.is_locked);
        assert!(!core.deferred_auto_start);
        let active = core
            .db
            .active_segment()
            .unwrap()
            .expect("work should auto-start once unlocked");
        assert_eq!(active.kind, SegmentKind::Work);
    }

    #[test]
    fn intentional_restart_while_locked_preserves_lock_and_heartbeat_m1() {
        let db = Database::open_in_memory().unwrap();
        let now = Utc::now().timestamp();
        let work_start = now - 2 * 3600;
        let lock_ts = now - 3600;
        db.start_work(work_start, SegmentSource::AutoLogin).unwrap();
        db.update_heartbeat(lock_ts).unwrap();
        db.record_away_start(lock_ts, "lock").unwrap();

        let mut core = DaemonCore::new(db);
        core.is_locked = true;
        let (resp, _) = core.handle_request(IpcRequest::PrepareRestart);
        assert!(matches!(resp, IpcResponse::Ok { .. }));
        core.shutdown(false);

        // Neither PrepareRestart nor shutdown(false) while locked may bump last_heartbeat_ts
        assert_eq!(core.db.last_heartbeat().unwrap(), Some(lock_ts));

        // Restart inside the still-locked session
        let prompt_id = core.startup(true).unwrap();
        assert!(prompt_id.is_none());
        assert!(core.is_locked);
        assert_eq!(core.db.last_heartbeat().unwrap(), Some(lock_ts));

        // Heartbeat ticks while locked must NOT bump last_heartbeat_ts
        let _ = core.tick_heartbeat();
        assert_eq!(core.db.last_heartbeat().unwrap(), Some(lock_ts));

        // Later sleep while locked must keep the original lock_ts (NOT drop it as stale!)
        assert_eq!(core.on_sleep_change(true), None);
        let open_away = core
            .db
            .active_open_away()
            .unwrap()
            .expect("lock+sleep away must remain open");
        assert_eq!(open_away.away_start_ts, lock_ts);
        assert_eq!(open_away.trigger_kind, "sleep");

        // Wake while still locked -> stays away; unlock -> produces prompt spanning from lock_ts
        assert_eq!(core.on_sleep_change(false), None);
        let pid = core
            .on_lock_change(false)
            .expect("unlock after 1h locked+sleeping must prompt");
        let pending = core.db.get_pending_away(pid).unwrap().unwrap();
        assert_eq!(pending.away_start_ts, lock_ts);
        assert!(!pending.resolved);
    }

    #[test]
    fn sync_lock_state_reconciles_after_logind_reconnect() {
        let db = Database::open_in_memory().unwrap();
        let now = Utc::now().timestamp();
        db.start_work(now - 3600, SegmentSource::AutoLogin).unwrap();

        let mut core = DaemonCore::new(db);
        // Reconnect discovers session is locked
        assert_eq!(core.sync_lock_state(true), None);
        assert!(core.is_locked);
        assert!(core.db.active_open_away().unwrap().is_some());

        // Reconnect discovers session was unlocked while disconnected
        let _ = core.sync_lock_state(false);
        assert!(!core.is_locked);
        assert!(core.db.active_open_away().unwrap().is_none());
    }

    #[test]
    fn toggle_and_resolve_away_clear_locked_and_sleeping_flags_m2() {
        let db = Database::open_in_memory().unwrap();
        let now = Utc::now().timestamp();
        db.start_work(now - 3600, SegmentSource::AutoLogin).unwrap();
        db.record_away_start(now - 1200, "lock").unwrap();

        let mut core = DaemonCore::new(db);
        core.is_locked = true;
        core.is_sleeping = true;

        // Toggle must clear both in-memory flags and close the open away row
        let (_, prompt_id) = core.handle_request(IpcRequest::Toggle { label: None });
        assert!(!core.is_locked && !core.is_sleeping);
        assert!(core.db.active_open_away().unwrap().is_none());
        let pid = prompt_id.expect("20m lock should produce prompt");

        // ResolveAway must also clear stuck flags
        core.is_locked = true;
        let _ = core.handle_request(IpcRequest::ResolveAway {
            pending_id: pid,
            resolution: timetracker_core::AwayResolution::KeepWork,
        });
        assert!(!core.is_locked && !core.is_sleeping);
    }

    #[test]
    fn clean_shutdown_while_locked_closes_open_away() {
        let db = Database::open_in_memory().unwrap();
        let now = Utc::now().timestamp();
        db.start_work(now - 7200, SegmentSource::AutoLogin).unwrap();
        db.record_away_start(now - 3600, "lock").unwrap();

        let mut core = DaemonCore::new(db);
        core.is_locked = true;
        core.shutdown(true);

        assert!(!core.is_locked && !core.is_sleeping);
        assert!(core.db.active_segment().unwrap().is_none());
        assert!(core.db.active_open_away().unwrap().is_none());
    }

    #[test]
    fn offline_manual_start_is_preserved_for_review_on_daemon_startup_ma() {
        let db = Database::open_in_memory().unwrap();
        let now = Utc::now().timestamp();
        let offline_start = now - 7200;

        // Simulate GUI offline fallback starting work while daemon is stopped
        execute_command(&db, &IpcRequest::StartWork, offline_start).unwrap();
        assert_eq!(db.last_heartbeat().unwrap(), Some(offline_start));

        // Later daemon starts normally (no restart marker)
        let mut core = DaemonCore::new(db);
        core.startup(false).unwrap();

        let segs = core.db.all_segments().unwrap();
        let offline = segs
            .iter()
            .find(|s| s.start_ts == offline_start)
            .expect("offline user-started segment must NEVER be silently deleted");
        assert_eq!(offline.end_ts, Some(offline_start + 1));
        assert!(offline.needs_review);

        let snap = core.snapshot().unwrap();
        assert_eq!(snap.needs_review_count, 1);
        assert!(snap.active_segment.is_some());
    }

    #[test]
    fn intentional_restart_while_locked_before_first_unlock_preserves_deferred_autostart() {
        let db = Database::open_in_memory().unwrap();
        let mut core = DaemonCore::new(db);
        // First startup while locked -> defers auto-start
        core.startup(true).unwrap();
        assert!(core.deferred_auto_start);
        assert!(core.db.active_segment().unwrap().is_none());

        // Intentional restart while STILL locked before first unlock
        let (resp, _) = core.handle_request(IpcRequest::PrepareRestart);
        assert!(matches!(resp, IpcResponse::Ok { .. }));
        core.shutdown(false);
        core.startup(true).unwrap();

        assert!(core.is_locked);
        assert!(core.deferred_auto_start);
        assert!(core.db.active_segment().unwrap().is_none());

        // Unlocking triggers the deferred auto-start
        let _ = core.on_lock_change(false);
        assert!(!core.deferred_auto_start);
        assert!(core.db.active_segment().unwrap().is_some());
    }

    #[test]
    fn stop_then_lock_then_intentional_restart_does_not_phantom_autostart_m1() {
        let db = Database::open_in_memory().unwrap();
        let now = Utc::now().timestamp();
        let mut core = DaemonCore::new(db);

        // User starts work, then explicitly presses Stop at end of day
        core.db
            .start_work(now - 3600, SegmentSource::AutoLogin)
            .unwrap();
        let (stop_resp, _) = core.handle_request(IpcRequest::Stop);
        assert!(matches!(stop_resp, IpcResponse::Ok { .. }));
        assert!(!core.deferred_auto_start);
        assert!(core.db.active_segment().unwrap().is_none());

        // User locks screen while install.sh runs PrepareRestart + restart
        let _ = core.on_lock_change(true);
        let (prep_resp, _) = core.handle_request(IpcRequest::PrepareRestart);
        assert!(matches!(prep_resp, IpcResponse::Ok { .. }));
        core.shutdown(false);
        core.startup(true).unwrap();

        assert!(core.is_locked);
        assert!(!core.deferred_auto_start);
        assert!(core.db.active_segment().unwrap().is_none());

        // Unlocking MUST NOT phantom-start a new Work segment!
        let _ = core.on_lock_change(false);
        assert!(core.db.active_segment().unwrap().is_none());
    }

    #[test]
    fn intentional_restart_preserves_manual_hook_away_when_locked_hint_false_l1() {
        let db = Database::open_in_memory().unwrap();
        let now = Utc::now().timestamp();
        let lock_ts = now - 1800;
        db.start_work(now - 3600, SegmentSource::AutoLogin).unwrap();
        db.update_heartbeat(lock_ts).unwrap();
        db.record_away_start(lock_ts, "manual_hook").unwrap();

        let mut core = DaemonCore::new(db);
        core.is_locked = true;
        let (prep_resp, _) = core.handle_request(IpcRequest::PrepareRestart);
        assert!(matches!(prep_resp, IpcResponse::Ok { .. }));
        core.shutdown(false);

        // Hook-only locker (hyprlock) reports LockedHint == false -> startup(false)
        let prompt_id = core.startup(false).unwrap();
        assert!(prompt_id.is_none());
        assert!(core.is_locked);
        assert_eq!(core.db.last_heartbeat().unwrap(), Some(lock_ts));
        let open = core
            .db
            .active_open_away()
            .unwrap()
            .expect("manual_hook away must remain open across restart");
        assert_eq!(open.away_start_ts, lock_ts);
        assert_eq!(open.trigger_kind, "manual_hook");
    }

    #[test]
    fn wifi_rules_if_needed_and_apply_wifi_location_respect_manual_override() {
        let db = Database::open_in_memory().unwrap();
        let today = Local::now().date_naive();
        let mut core = DaemonCore::new(db);
        let mut rx = core.tx.subscribe();

        // No rules configured -> None
        assert!(core.wifi_rules_if_needed(today).is_none());

        // Configure a rule; today's location is unset/default -> returns rules
        let mut settings = core.db.get_settings().unwrap();
        settings.wifi_location_rules.push(WifiLocationRule {
            ssid: "OfficeWifi".to_string(),
            location: "office".to_string(),
        });
        core.db.save_settings(&settings).unwrap();
        assert_eq!(core.wifi_rules_if_needed(today).unwrap().len(), 1);

        // Apply Wi-Fi location -> updates DB with auto_wifi source & broadcasts snapshot
        core.apply_wifi_location(today, "office");
        let rec = core.db.get_day_record(today).unwrap();
        assert_eq!(rec.location.as_deref(), Some("office"));
        assert_eq!(rec.location_source, "auto_wifi");
        let broadcast_snap = rx.try_recv().expect("apply_wifi_location should broadcast");
        assert_eq!(broadcast_snap.today_location.as_deref(), Some("office"));

        // Already auto_wifi -> wifi_rules_if_needed returns None
        assert!(core.wifi_rules_if_needed(today).is_none());

        // Manual override -> wifi_rules_if_needed still None and apply_wifi_location won't clobber
        core.db
            .set_day_location(today, "Client HQ", "manual", Utc::now().timestamp())
            .unwrap();
        assert!(core.wifi_rules_if_needed(today).is_none());
        core.apply_wifi_location(today, "office");
        assert_eq!(
            core.db.get_day_record(today).unwrap().location.as_deref(),
            Some("Client HQ")
        );
    }

    #[test]
    fn handle_request_away_flags_errors_and_get_snapshot() {
        let db = Database::open_in_memory().unwrap();
        let mut core = DaemonCore::new(db);

        let (resp, pid) = core.handle_request(IpcRequest::GetSnapshot);
        assert!(matches!(resp, IpcResponse::Snapshot(s) if s.state == TrackerState::Stopped));
        assert!(pid.is_none());

        // Start work, then AwayStart(sleep) sets is_sleeping; AwayStart(manual_hook) sets is_locked
        let _ = core.handle_request(IpcRequest::StartWork);
        let _ = core.handle_request(IpcRequest::AwayStart {
            trigger: "sleep".to_string(),
        });
        assert!(core.is_sleeping);
        let _ = core.handle_request(IpcRequest::AwayStart {
            trigger: "manual_hook".to_string(),
        });
        assert!(core.is_locked);

        // Logind reconnect reporting unlocked MUST NOT clear a manual_hook lock
        assert_eq!(core.sync_lock_state(false), None);
        assert!(core.is_locked);

        // AwayEnd clears both flags
        let _ = core.handle_request(IpcRequest::AwayEnd);
        assert!(!core.is_locked && !core.is_sleeping);

        // Invalid request yields IpcResponse::Error
        let (err_resp, err_pid) = core.handle_request(IpcRequest::AwayStart {
            trigger: "not_a_trigger".to_string(),
        });
        assert!(matches!(err_resp, IpcResponse::Error { .. }));
        assert!(err_pid.is_none());
    }

    #[test]
    fn intentional_restart_unlocked_mid_restart_and_system_shutdown_override() {
        // 1. Unlocked mid-restart while a lock away was open -> finishes away & produces prompt
        let db = Database::open_in_memory().unwrap();
        let now = Utc::now().timestamp();
        db.start_work(now - 3600, SegmentSource::AutoLogin).unwrap();
        db.record_away_start(now - 1200, "lock").unwrap();
        let mut core = DaemonCore::new(db);
        core.is_locked = true;
        let _ = core.handle_request(IpcRequest::PrepareRestart);
        core.shutdown(false);
        let pid = core.startup(false).unwrap();
        assert!(pid.is_some());
        assert!(!core.is_locked);

        // 2. Unlocked mid-restart after locked startup -> runs deferred auto-start on startup(false)
        let db2 = Database::open_in_memory().unwrap();
        let mut core2 = DaemonCore::new(db2);
        core2.startup(true).unwrap();
        assert!(core2.deferred_auto_start);
        let _ = core2.handle_request(IpcRequest::PrepareRestart);
        core2.shutdown(false);
        core2.startup(false).unwrap();
        assert!(!core2.deferred_auto_start);
        assert!(core2.db.active_segment().unwrap().is_some());

        // 3. Real OS shutdown (is_system_shutdown = true) MUST stop work even after PrepareRestart
        let _ = core2.handle_request(IpcRequest::PrepareRestart);
        core2.shutdown(true);
        assert!(core2.db.active_segment().unwrap().is_none());
    }

    #[test]
    fn lock_core_recovers_from_poisoned_mutex() {
        let db = Database::open_in_memory().unwrap();
        let core = Arc::new(Mutex::new(DaemonCore::new(db)));
        let poisoned = Arc::clone(&core);
        let _ = std::thread::spawn(move || {
            let _guard = poisoned.lock().unwrap();
            panic!("intentional poison");
        })
        .join();
        assert!(core.is_poisoned());
        let mut guard = lock_core(&core);
        assert!(guard.snapshot().is_ok());
    }
}
