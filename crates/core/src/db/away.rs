use chrono::{Local, TimeZone};
use rusqlite::{params, OptionalExtension};

use crate::calc::should_prompt_away;
use crate::db::tx::ImmediateTx;
use crate::db::Database;
use crate::error::{CoreError, Result};
use crate::model::{
    AwayEndOutcome, AwayResolution, PendingAway, Segment, SegmentKind, SegmentSource,
};

const VALID_TRIGGERS: &[&str] = &["lock", "sleep", "hibernate", "manual_hook", "suspend_gap"];
const END_WORKDAY_GRACE_SECS: i64 = 15 * 60;

pub fn validate_trigger(trigger: &str) -> Result<&str> {
    let trimmed = trigger.trim();
    if VALID_TRIGGERS.contains(&trimmed) {
        Ok(trimmed)
    } else {
        Err(CoreError::InvalidInput(format!(
            "unknown away trigger '{trimmed}' (expected one of: {})",
            VALID_TRIGGERS.join(", ")
        )))
    }
}

impl Database {
    fn row_to_pending_away(r: &rusqlite::Row<'_>) -> rusqlite::Result<PendingAway> {
        Ok(PendingAway {
            id: r.get(0)?,
            away_start_ts: r.get(1)?,
            away_end_ts: r.get(2)?,
            trigger_kind: r.get(3)?,
            resolved: r.get::<_, i64>(4)? != 0,
        })
    }

    pub fn get_pending_away(&self, id: i64) -> Result<Option<PendingAway>> {
        let row = self
            .conn
            .query_row(
                "SELECT id, away_start_ts, away_end_ts, trigger_kind, resolved
                 FROM pending_away WHERE id = ?1",
                [id],
                Self::row_to_pending_away,
            )
            .optional()?;
        Ok(row)
    }

    pub fn all_pending_away(&self) -> Result<Vec<PendingAway>> {
        let mut stmt = self.conn.prepare(
            "SELECT id, away_start_ts, away_end_ts, trigger_kind, resolved
             FROM pending_away ORDER BY id ASC",
        )?;
        let rows = stmt
            .query_map([], Self::row_to_pending_away)?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    pub fn active_open_away(&self) -> Result<Option<PendingAway>> {
        let row = self
            .conn
            .query_row(
                "SELECT id, away_start_ts, away_end_ts, trigger_kind, resolved
                 FROM pending_away
                 WHERE resolved = 0 AND away_end_ts IS NULL
                 ORDER BY away_start_ts ASC LIMIT 1",
                [],
                Self::row_to_pending_away,
            )
            .optional()?;
        Ok(row)
    }

    /// Returns unresolved completed away prompts ordered newest-first.
    pub fn unresolved_away_prompts(&self) -> Result<Vec<PendingAway>> {
        let mut stmt = self.conn.prepare(
            "SELECT id, away_start_ts, away_end_ts, trigger_kind, resolved
             FROM pending_away
             WHERE resolved = 0 AND away_end_ts IS NOT NULL
             ORDER BY away_start_ts DESC, id DESC",
        )?;
        let rows = stmt
            .query_map([], Self::row_to_pending_away)?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    /// Returns true if truncating the covering segment to `away_start_ts` would discard
    /// post-unlock work inside that segment, meaning `EndWorkday` must not be allowed.
    pub fn has_later_work_after_away(&self, pending: &PendingAway, now_ts: i64) -> Result<bool> {
        let away_end = pending.away_end_ts.unwrap_or(now_ts);
        let covering: Option<Segment> = self
            .conn
            .query_row(
                "SELECT id, start_ts, end_ts, kind, label, source, needs_review, created_at, updated_at
                 FROM segments
                 WHERE kind = 'work' AND start_ts <= ?1 AND (end_ts IS NULL OR end_ts > ?1)
                 ORDER BY start_ts DESC LIMIT 1",
                [pending.away_start_ts],
                Self::row_to_segment,
            )
            .optional()?;
        if let Some(seg) = covering {
            match seg.end_ts {
                Some(e) if e > away_end + 60 => return Ok(true),
                None if now_ts > away_end + END_WORKDAY_GRACE_SECS => return Ok(true),
                _ => {}
            }
        }
        Ok(false)
    }

    pub fn record_away_start(
        &self,
        now_ts: i64,
        trigger_kind: &str,
    ) -> Result<Option<PendingAway>> {
        let trigger = validate_trigger(trigger_kind)?;
        let tx = ImmediateTx::begin(&self.conn)?;

        let Some(active) = self.active_segment()? else {
            tx.commit()?;
            return Ok(None);
        };
        if active.kind != SegmentKind::Work {
            tx.commit()?;
            return Ok(None);
        }

        if let Some(existing) = self.active_open_away()? {
            let stale_by_segment = existing.away_start_ts < active.start_ts;
            let stale_by_heartbeat = self
                .last_heartbeat()?
                .is_some_and(|hb| hb > existing.away_start_ts);
            if stale_by_segment || stale_by_heartbeat {
                let stale_end = if stale_by_segment {
                    active.start_ts.max(existing.away_start_ts)
                } else {
                    self.last_heartbeat()?
                        .unwrap_or(now_ts)
                        .min(now_ts)
                        .max(existing.away_start_ts)
                };
                self.conn.execute(
                    "UPDATE pending_away SET away_end_ts = ?2, resolved = 1 WHERE id = ?1",
                    params![existing.id, stale_end],
                )?;
            } else {
                if trigger != existing.trigger_kind && trigger != "lock" {
                    self.conn.execute(
                        "UPDATE pending_away SET trigger_kind = ?2 WHERE id = ?1",
                        params![existing.id, trigger],
                    )?;
                }
                let updated = self.active_open_away()?;
                tx.commit()?;
                return Ok(updated);
            }
        }

        self.conn.execute(
            "INSERT INTO pending_away (away_start_ts, away_end_ts, trigger_kind, resolved)
             VALUES (?1, NULL, ?2, 0)",
            params![now_ts, trigger],
        )?;
        let id = self.conn.last_insert_rowid();
        self.log_audit(
            now_ts,
            "away_start",
            &serde_json::json!({ "pending_id": id, "trigger": trigger }),
        )?;
        let created = self.active_open_away()?;
        tx.commit()?;
        Ok(created)
    }

    /// Synthesizes an already-bounded away interval (e.g. detected via wall-clock jump across suspend
    /// when D-Bus sleep signals were missed) and evaluates whether it requires a prompt.
    pub fn record_synthesized_away_with_tz<Tz: TimeZone>(
        &self,
        away_start_ts: i64,
        away_end_ts: i64,
        trigger_kind: &str,
        tz: &Tz,
    ) -> Result<AwayEndOutcome> {
        let trigger = validate_trigger(trigger_kind)?;
        let tx = ImmediateTx::begin(&self.conn)?;
        let Some(active) = self.active_segment()? else {
            tx.commit()?;
            return Ok(AwayEndOutcome::NotAway);
        };
        if active.kind != SegmentKind::Work || self.active_open_away()?.is_some() {
            tx.commit()?;
            return Ok(AwayEndOutcome::NotAway);
        }

        let start = away_start_ts.max(active.start_ts);
        let end = away_end_ts.max(start);
        if !should_prompt_away(start, end, tz) {
            tx.commit()?;
            return Ok(AwayEndOutcome::AutoKeptWork);
        }

        self.conn.execute(
            "INSERT INTO pending_away (away_start_ts, away_end_ts, trigger_kind, resolved)
             VALUES (?1, ?2, ?3, 0)",
            params![start, end, trigger],
        )?;
        let id = self.conn.last_insert_rowid();
        self.log_audit(
            end,
            "away_synthesized_gap",
            &serde_json::json!({ "pending_id": id, "duration_secs": end - start, "trigger": trigger }),
        )?;
        let pending = self
            .get_pending_away(id)?
            .ok_or_else(|| CoreError::NotFound(format!("pending_away {id}")))?;
        tx.commit()?;
        Ok(AwayEndOutcome::NeedsPrompt(pending))
    }

    /// Closes and marks resolved any orphaned open `pending_away` row after a crash/power-off
    /// recovery (the interrupted segment was already closed at the last heartbeat and flagged
    /// for review, so prompting "Keep as Work" would be contradictory). Never touches heartbeat.
    pub fn close_open_away_on_crash(&self, close_ts: i64) -> Result<Option<PendingAway>> {
        let tx = ImmediateTx::begin(&self.conn)?;
        let Some(mut pending) = self.active_open_away()? else {
            tx.commit()?;
            return Ok(None);
        };
        let end_ts = close_ts.max(pending.away_start_ts);
        self.conn.execute(
            "UPDATE pending_away SET away_end_ts = ?2, resolved = 1 WHERE id = ?1",
            params![pending.id, end_ts],
        )?;
        pending.away_end_ts = Some(end_ts);
        pending.resolved = true;
        self.log_audit(
            end_ts,
            "away_closed_on_crash_recovery",
            &serde_json::json!({
                "pending_id": pending.id,
                "away_start_ts": pending.away_start_ts,
                "closed_at": end_ts
            }),
        )?;
        tx.commit()?;
        Ok(Some(pending))
    }

    /// Closes an open `pending_away` row at `now_ts` WITHOUT touching `last_heartbeat_ts`.
    /// Used both on crash recovery (after recovering the segment at the old heartbeat)
    /// and when manual commands (`Start`/`Pause`/`Resume`/`Stop`) supersede a missed unlock.
    pub fn close_open_away_without_heartbeat_with_tz<Tz: TimeZone>(
        &self,
        now_ts: i64,
        tz: &Tz,
    ) -> Result<AwayEndOutcome> {
        self.finish_open_away_inner(now_ts, tz, false)
    }

    pub fn complete_away_end_with_tz<Tz: TimeZone>(
        &self,
        now_ts: i64,
        tz: &Tz,
    ) -> Result<AwayEndOutcome> {
        self.finish_open_away_inner(now_ts, tz, true)
    }

    fn finish_open_away_inner<Tz: TimeZone>(
        &self,
        now_ts: i64,
        tz: &Tz,
        touch_heartbeat: bool,
    ) -> Result<AwayEndOutcome> {
        let tx = ImmediateTx::begin(&self.conn)?;
        let outcome = self.close_open_away_in_tx(now_ts, tz, touch_heartbeat)?;
        tx.commit()?;
        Ok(outcome)
    }

    /// Closes an open `pending_away` row inside the caller's active transaction.
    pub(crate) fn close_open_away_in_tx<Tz: TimeZone>(
        &self,
        now_ts: i64,
        tz: &Tz,
        touch_heartbeat: bool,
    ) -> Result<AwayEndOutcome> {
        let Some(mut pending) = self.active_open_away()? else {
            return Ok(AwayEndOutcome::NotAway);
        };
        let end_ts = now_ts.max(pending.away_start_ts);
        if !should_prompt_away(pending.away_start_ts, end_ts, tz) {
            self.conn.execute(
                "UPDATE pending_away SET away_end_ts = ?2, resolved = 1 WHERE id = ?1",
                params![pending.id, end_ts],
            )?;
            if touch_heartbeat {
                self.update_heartbeat(end_ts)?;
            }
            self.log_audit(
                end_ts,
                "away_auto_kept_work",
                &serde_json::json!({
                    "pending_id": pending.id,
                    "duration_secs": end_ts - pending.away_start_ts
                }),
            )?;
            return Ok(AwayEndOutcome::AutoKeptWork);
        }

        self.conn.execute(
            "UPDATE pending_away SET away_end_ts = ?2 WHERE id = ?1",
            params![pending.id, end_ts],
        )?;
        pending.away_end_ts = Some(end_ts);
        if touch_heartbeat {
            self.update_heartbeat(end_ts)?;
        }
        self.log_audit(
            end_ts,
            "away_needs_prompt",
            &serde_json::json!({
                "pending_id": pending.id,
                "duration_secs": end_ts - pending.away_start_ts
            }),
        )?;
        Ok(AwayEndOutcome::NeedsPrompt(pending))
    }

    pub fn complete_away_end(&self, now_ts: i64) -> Result<AwayEndOutcome> {
        self.complete_away_end_with_tz(now_ts, &Local)
    }

    pub fn resolve_away(
        &self,
        pending_id: i64,
        resolution: &AwayResolution,
        now_ts: i64,
    ) -> Result<()> {
        let tx = ImmediateTx::begin(&self.conn)?;
        let pending = self
            .get_pending_away(pending_id)?
            .ok_or_else(|| CoreError::NotFound(format!("pending_away {pending_id}")))?;

        if pending.resolved {
            tx.commit()?;
            return Ok(());
        }
        let away_start = pending.away_start_ts;
        let away_end = pending.away_end_ts.unwrap_or(now_ts).max(away_start);

        let covering: Option<Segment> = self
            .conn
            .query_row(
                "SELECT id, start_ts, end_ts, kind, label, source, needs_review, created_at, updated_at
                 FROM segments
                 WHERE kind = 'work' AND start_ts <= ?1 AND (end_ts IS NULL OR end_ts > ?1)
                 ORDER BY start_ts DESC LIMIT 1",
                [away_start],
                Self::row_to_segment,
            )
            .optional()?;

        match resolution {
            AwayResolution::KeepWork => {}
            AwayResolution::MarkBreak { label } => {
                self.apply_away_break(away_start, away_end, label.as_deref(), now_ts)?;
            }
            AwayResolution::EndWorkday => {
                if self.has_later_work_after_away(&pending, now_ts)? {
                    return Err(CoreError::InvalidInput(
                        "Later work already exists after this away period — choose 'Mark as Break' or 'End previous day & start new' to avoid losing later work"
                            .to_string(),
                    ));
                }
                self.apply_away_end_day(covering, away_start, now_ts)?;
            }
            AwayResolution::EndPreviousStartNew => {
                self.apply_away_split_days(covering, away_start, away_end, now_ts)?;
            }
        }

        self.conn.execute(
            "UPDATE pending_away SET away_end_ts = ?2, resolved = 1 WHERE id = ?1",
            params![pending_id, away_end],
        )?;
        self.log_audit(
            now_ts,
            "away_resolved",
            &serde_json::json!({ "pending_id": pending_id, "resolution": resolution }),
        )?;
        tx.commit()?;
        Ok(())
    }

    /// Carves all overlapping Work segments around `[away_start, away_end)` and inserts the Break,
    /// enforcing the exact same non-overlap guarantee as `insert_segment`.
    fn apply_away_break(
        &self,
        away_start: i64,
        away_end: i64,
        label: Option<&str>,
        now_ts: i64,
    ) -> Result<()> {
        if away_end <= away_start {
            return Ok(());
        }
        if away_end > now_ts {
            return Err(CoreError::InvalidInput(
                "away interval ends in the future — check system clock before applying".to_string(),
            ));
        }
        let lbl = label
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .or(Some("Break"));

        let conflicts = self.find_conflicting_segments(away_start, Some(away_end), None)?;
        if conflicts.iter().any(|c| c.kind == SegmentKind::Break) {
            return Err(CoreError::InvalidInput(
                "another break already overlaps this away period — edit segments manually or choose 'Keep as Work'"
                    .to_string(),
            ));
        }

        if !conflicts.is_empty() {
            self.carve_work_around_break(&conflicts, away_start, away_end, now_ts)?;
        }

        // Verify zero remaining conflicts before inserting the break
        if !self
            .find_conflicting_segments(away_start, Some(away_end), None)?
            .is_empty()
        {
            return Err(CoreError::InvalidInput(
                "cannot insert away break without overlapping existing segments".to_string(),
            ));
        }

        self.insert_segment_raw(
            away_start,
            Some(away_end),
            SegmentKind::Break,
            lbl,
            SegmentSource::AwayPrompt,
            false,
            now_ts,
        )?;
        Ok(())
    }

    fn apply_away_end_day(
        &self,
        covering: Option<Segment>,
        away_start: i64,
        now_ts: i64,
    ) -> Result<()> {
        if let Some(seg) = covering {
            if seg.start_ts < away_start {
                self.conn.execute(
                    "UPDATE segments SET end_ts = ?2, source = ?3, updated_at = ?4 WHERE id = ?1",
                    params![
                        seg.id,
                        away_start,
                        SegmentSource::AwayPrompt.as_str(),
                        now_ts
                    ],
                )?;
            } else {
                self.conn
                    .execute("DELETE FROM segments WHERE id = ?1", [seg.id])?;
            }
        }
        Ok(())
    }

    fn apply_away_split_days(
        &self,
        covering: Option<Segment>,
        away_start: i64,
        away_end: i64,
        now_ts: i64,
    ) -> Result<()> {
        if away_end > now_ts {
            return Err(CoreError::InvalidInput(
                "away interval ends in the future — check system clock before applying".to_string(),
            ));
        }
        // Reject if other segments (e.g. manually added breaks/work) already fall inside the away gap
        let in_window = self.find_conflicting_segments(
            away_start,
            Some(away_end),
            covering.as_ref().map(|s| s.id),
        )?;
        if !in_window.is_empty() {
            return Err(CoreError::InvalidInput(
                "other segments already exist inside this away period — edit segments manually or choose 'Keep as Work'"
                    .to_string(),
            ));
        }

        if let Some(seg) = covering {
            let orig_end = seg.end_ts;
            if seg.start_ts < away_start {
                self.conn.execute(
                    "UPDATE segments SET end_ts = ?2, updated_at = ?3 WHERE id = ?1",
                    params![seg.id, away_start, now_ts],
                )?;
            } else {
                self.conn
                    .execute("DELETE FROM segments WHERE id = ?1", [seg.id])?;
            }
            if orig_end.is_none() || orig_end.unwrap() > away_end {
                if orig_end.is_none() {
                    self.validate_open_allowed(away_end, None)?;
                }
                if !self
                    .find_conflicting_segments(away_end, orig_end, None)?
                    .is_empty()
                {
                    return Err(CoreError::InvalidInput(
                        "cannot start new day segment because it overlaps an existing segment"
                            .to_string(),
                    ));
                }
                self.insert_segment_raw(
                    away_end,
                    orig_end,
                    SegmentKind::Work,
                    None,
                    SegmentSource::AwayPrompt,
                    false,
                    now_ts,
                )?;
            }
        } else if self.active_segment()?.is_none() {
            self.validate_open_allowed(away_end, None)?;
            if !self
                .find_conflicting_segments(away_end, None, None)?
                .is_empty()
            {
                return Err(CoreError::InvalidInput(
                    "cannot start new day segment because a later segment already exists"
                        .to_string(),
                ));
            }
            self.insert_segment_raw(
                away_end,
                None,
                SegmentKind::Work,
                None,
                SegmentSource::AwayPrompt,
                false,
                now_ts,
            )?;
        }
        Ok(())
    }
}
