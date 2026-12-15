use chrono::{Local, TimeZone};
use rusqlite::{params, OptionalExtension};
use std::str::FromStr;

use crate::db::tx::ImmediateTx;
use crate::db::Database;
use crate::error::{CoreError, Result};
use crate::model::{AwayEndOutcome, Segment, SegmentKind, SegmentSource};

/// How far in the future a segment's end time may be set.
pub const MAX_FUTURE_END_SECS: i64 = 15 * 60;

impl Database {
    pub(crate) fn row_to_segment(row: &rusqlite::Row<'_>) -> rusqlite::Result<Segment> {
        let kind_str: String = row.get(3)?;
        let source_str: String = row.get(5)?;
        let needs_review_int: i64 = row.get(6)?;
        Ok(Segment {
            id: row.get(0)?,
            start_ts: row.get(1)?,
            end_ts: row.get(2)?,
            kind: SegmentKind::from_str(&kind_str).unwrap_or(SegmentKind::Work),
            label: row.get(4)?,
            source: SegmentSource::from_str(&source_str).unwrap_or(SegmentSource::Manual),
            needs_review: needs_review_int != 0,
            created_at: row.get(7)?,
            updated_at: row.get(8)?,
        })
    }

    pub fn active_segment(&self) -> Result<Option<Segment>> {
        let seg = self
            .conn
            .query_row(
                "SELECT id, start_ts, end_ts, kind, label, source, needs_review, created_at, updated_at
                 FROM segments WHERE end_ts IS NULL ORDER BY start_ts DESC, id DESC LIMIT 1",
                [],
                Self::row_to_segment,
            )
            .optional()?;
        Ok(seg)
    }

    pub fn get_segment(&self, id: i64) -> Result<Option<Segment>> {
        let seg = self
            .conn
            .query_row(
                "SELECT id, start_ts, end_ts, kind, label, source, needs_review, created_at, updated_at
                 FROM segments WHERE id = ?1",
                [id],
                Self::row_to_segment,
            )
            .optional()?;
        Ok(seg)
    }

    pub fn all_segments(&self) -> Result<Vec<Segment>> {
        let mut stmt = self.conn.prepare(
            "SELECT id, start_ts, end_ts, kind, label, source, needs_review, created_at, updated_at
             FROM segments ORDER BY start_ts ASC, id ASC",
        )?;
        let rows = stmt
            .query_map([], Self::row_to_segment)?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    pub fn segments_overlapping(
        &self,
        range_start_ts: i64,
        range_end_ts: i64,
    ) -> Result<Vec<Segment>> {
        let mut stmt = self.conn.prepare(
            "SELECT id, start_ts, end_ts, kind, label, source, needs_review, created_at, updated_at
             FROM segments
             WHERE start_ts < ?2 AND (end_ts IS NULL OR end_ts > ?1)
             ORDER BY start_ts ASC, id ASC",
        )?;
        let rows = stmt
            .query_map(params![range_start_ts, range_end_ts], Self::row_to_segment)?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    pub fn segments_needing_review(&self) -> Result<Vec<Segment>> {
        let mut stmt = self.conn.prepare(
            "SELECT id, start_ts, end_ts, kind, label, source, needs_review, created_at, updated_at
             FROM segments WHERE needs_review = 1 ORDER BY start_ts DESC",
        )?;
        let rows = stmt
            .query_map([], Self::row_to_segment)?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    pub fn mark_segment_reviewed(&self, id: i64, now_ts: i64) -> Result<()> {
        self.conn.execute(
            "UPDATE segments SET needs_review = 0, updated_at = ?2 WHERE id = ?1",
            params![id, now_ts],
        )?;
        Ok(())
    }

    /// Marks reviewed only those flagged segments that do NOT overlap any other segment.
    /// Returns `(cleared_count, skipped_overlapping_count)` so legacy overlaps cannot be
    /// silently dismissed without fixing them first.
    pub fn clear_non_overlapping_reviews(&self, now_ts: i64) -> Result<(usize, usize)> {
        let tx = ImmediateTx::begin(&self.conn)?;
        let flagged = self.segments_needing_review()?;
        let mut cleared = 0usize;
        let mut skipped = 0usize;
        for seg in flagged {
            let conflicts =
                self.find_conflicting_segments(seg.start_ts, seg.end_ts, Some(seg.id))?;
            if conflicts.is_empty() {
                self.conn.execute(
                    "UPDATE segments SET needs_review = 0, updated_at = ?2 WHERE id = ?1",
                    params![seg.id, now_ts],
                )?;
                cleared += 1;
            } else {
                skipped += 1;
            }
        }
        tx.commit()?;
        Ok((cleared, skipped))
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn insert_segment_raw(
        &self,
        start_ts: i64,
        end_ts: Option<i64>,
        kind: SegmentKind,
        label: Option<&str>,
        source: SegmentSource,
        needs_review: bool,
        now_ts: i64,
    ) -> Result<Segment> {
        let clean_label = label
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToOwned::to_owned);

        self.conn.execute(
            "INSERT INTO segments (start_ts, end_ts, kind, label, source, needs_review, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            params![
                start_ts,
                end_ts,
                kind.as_str(),
                clean_label,
                source.as_str(),
                if needs_review { 1 } else { 0 },
                now_ts,
                now_ts,
            ],
        )?;
        let id = self.conn.last_insert_rowid();
        self.get_segment(id)?
            .ok_or_else(|| CoreError::NotFound(format!("segment {id}")))
    }

    /// Finds segments overlapping `[start_ts, end_ts)` (or `[start_ts, +inf)` when `end_ts` is None),
    /// optionally excluding one segment ID.
    pub(crate) fn find_conflicting_segments(
        &self,
        start_ts: i64,
        end_ts: Option<i64>,
        exclude_id: Option<i64>,
    ) -> Result<Vec<Segment>> {
        let excl = exclude_id.unwrap_or(-1);
        let rows = match end_ts {
            Some(end) => {
                let mut stmt = self.conn.prepare(
                    "SELECT id, start_ts, end_ts, kind, label, source, needs_review, created_at, updated_at
                     FROM segments
                     WHERE id != ?1 AND start_ts < ?3 AND (end_ts IS NULL OR end_ts > ?2)
                     ORDER BY start_ts ASC, id ASC",
                )?;
                let collected = stmt
                    .query_map(params![excl, start_ts, end], Self::row_to_segment)?
                    .collect::<std::result::Result<Vec<_>, _>>()?;
                collected
            }
            None => {
                let mut stmt = self.conn.prepare(
                    "SELECT id, start_ts, end_ts, kind, label, source, needs_review, created_at, updated_at
                     FROM segments
                     WHERE id != ?1 AND (end_ts IS NULL OR end_ts > ?2)
                     ORDER BY start_ts ASC, id ASC",
                )?;
                let collected = stmt
                    .query_map(params![excl, start_ts], Self::row_to_segment)?
                    .collect::<std::result::Result<Vec<_>, _>>()?;
                collected
            }
        };
        Ok(rows)
    }

    pub(crate) fn validate_open_allowed(
        &self,
        start_ts: i64,
        exclude_id: Option<i64>,
    ) -> Result<()> {
        let excl = exclude_id.unwrap_or(-1);
        let other_open: Option<i64> = self
            .conn
            .query_row(
                "SELECT id FROM segments WHERE end_ts IS NULL AND id != ?1 LIMIT 1",
                [excl],
                |r| r.get(0),
            )
            .optional()?;
        if other_open.is_some() {
            return Err(CoreError::InvalidInput(
                "another active segment is already running — close it first or specify an end time"
                    .to_string(),
            ));
        }
        let later_exists: Option<i64> = self
            .conn
            .query_row(
                "SELECT id FROM segments WHERE id != ?1 AND start_ts >= ?2 LIMIT 1",
                params![excl, start_ts],
                |r| r.get(0),
            )
            .optional()?;
        if later_exists.is_some() {
            return Err(CoreError::InvalidInput(
                "only the newest segment can be left active (a later segment already exists)"
                    .to_string(),
            ));
        }
        Ok(())
    }

    /// End times may lie slightly ahead of "now" (e.g. logging a meeting that ends in a few
    /// minutes); start times may not.
    fn validate_timestamps(start_ts: i64, end_ts: Option<i64>, now_ts: i64) -> Result<()> {
        if start_ts > now_ts {
            return Err(CoreError::InvalidInput(
                "segment start time cannot be in the future".to_string(),
            ));
        }
        if let Some(end) = end_ts {
            if end > now_ts + MAX_FUTURE_END_SECS {
                return Err(CoreError::InvalidInput(format!(
                    "segment end time cannot be more than {} min in the future",
                    MAX_FUTURE_END_SECS / 60
                )));
            }
            if end < start_ts {
                return Err(CoreError::InvalidInput(
                    "segment end_ts cannot be before start_ts".to_string(),
                ));
            }
            if end == start_ts {
                return Err(CoreError::InvalidInput(
                    "segment duration must be greater than zero".to_string(),
                ));
            }
        }
        Ok(())
    }

    /// Inserts a segment atomically while enforcing non-future, non-overlap, and single-active
    /// invariants. Closed `Break` inserts overlapping `Work` segment(s) automatically carve
    /// the work segment(s) around the break so retroactive breaks never double-count.
    #[allow(clippy::too_many_arguments)]
    pub fn insert_segment(
        &self,
        start_ts: i64,
        end_ts: Option<i64>,
        kind: SegmentKind,
        label: Option<&str>,
        source: SegmentSource,
        needs_review: bool,
        now_ts: i64,
    ) -> Result<Segment> {
        Self::validate_timestamps(start_ts, end_ts, now_ts)?;

        let tx = ImmediateTx::begin(&self.conn)?;

        if end_ts.is_none() {
            self.validate_open_allowed(start_ts, None)?;
        }

        let conflicts = self.find_conflicting_segments(start_ts, end_ts, None)?;
        if !conflicts.is_empty() {
            if kind == SegmentKind::Break {
                if let Some(break_end) = end_ts {
                    if conflicts.iter().any(|c| c.kind == SegmentKind::Break) {
                        return Err(CoreError::InvalidInput(
                            "break overlaps an existing break segment".to_string(),
                        ));
                    }
                    self.carve_work_around_break(&conflicts, start_ts, break_end, now_ts)?;
                } else {
                    return Err(CoreError::InvalidInput(
                        "active break overlaps an existing segment".to_string(),
                    ));
                }
            } else {
                return Err(CoreError::InvalidInput(
                    "segment overlaps an existing segment".to_string(),
                ));
            }
        }

        let seg =
            self.insert_segment_raw(start_ts, end_ts, kind, label, source, needs_review, now_ts)?;
        tx.commit()?;
        Ok(seg)
    }

    pub(crate) fn carve_work_around_break(
        &self,
        work_segs: &[Segment],
        break_start: i64,
        break_end: i64,
        now_ts: i64,
    ) -> Result<()> {
        for seg in work_segs {
            let orig_end = seg.end_ts;
            let starts_before = seg.start_ts < break_start;
            let ends_after = orig_end.is_none() || orig_end.unwrap() > break_end;

            match (starts_before, ends_after) {
                (true, true) => {
                    self.conn.execute(
                        "UPDATE segments SET end_ts = ?2, updated_at = ?3 WHERE id = ?1",
                        params![seg.id, break_start, now_ts],
                    )?;
                    if orig_end.is_none() {
                        self.validate_open_allowed(break_end, None)?;
                    }
                    self.insert_segment_raw(
                        break_end,
                        orig_end,
                        SegmentKind::Work,
                        seg.label.as_deref(),
                        seg.source,
                        seg.needs_review,
                        now_ts,
                    )?;
                }
                (true, false) => {
                    self.conn.execute(
                        "UPDATE segments SET end_ts = ?2, updated_at = ?3 WHERE id = ?1",
                        params![seg.id, break_start, now_ts],
                    )?;
                }
                (false, true) => {
                    self.conn.execute(
                        "UPDATE segments SET start_ts = ?2, updated_at = ?3 WHERE id = ?1",
                        params![seg.id, break_end, now_ts],
                    )?;
                }
                (false, false) => {
                    self.conn
                        .execute("DELETE FROM segments WHERE id = ?1", [seg.id])?;
                }
            }
        }
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    pub fn update_segment(
        &self,
        id: i64,
        start_ts: i64,
        end_ts: Option<i64>,
        kind: SegmentKind,
        label: Option<&str>,
        needs_review: bool,
        now_ts: i64,
    ) -> Result<Segment> {
        Self::validate_timestamps(start_ts, end_ts, now_ts)?;

        let tx = ImmediateTx::begin(&self.conn)?;

        if end_ts.is_none() {
            self.validate_open_allowed(start_ts, Some(id))?;
        }
        let conflicts = self.find_conflicting_segments(start_ts, end_ts, Some(id))?;
        if !conflicts.is_empty() {
            return Err(CoreError::InvalidInput(
                "updated segment overlaps an existing segment".to_string(),
            ));
        }

        let clean_label = label
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToOwned::to_owned);

        let changed = self.conn.execute(
            "UPDATE segments
             SET start_ts = ?2, end_ts = ?3, kind = ?4, label = ?5, needs_review = ?6, updated_at = ?7
             WHERE id = ?1",
            params![
                id,
                start_ts,
                end_ts,
                kind.as_str(),
                clean_label,
                if needs_review { 1 } else { 0 },
                now_ts,
            ],
        )?;
        if changed == 0 {
            return Err(CoreError::NotFound(format!("segment {id}")));
        }
        let seg = self
            .get_segment(id)?
            .ok_or_else(|| CoreError::NotFound(format!("segment {id}")))?;
        tx.commit()?;
        Ok(seg)
    }

    pub fn delete_segment(&self, id: i64) -> Result<Segment> {
        let tx = ImmediateTx::begin(&self.conn)?;
        let seg = self
            .get_segment(id)?
            .ok_or_else(|| CoreError::NotFound(format!("segment {id}")))?;
        self.conn
            .execute("DELETE FROM segments WHERE id = ?1", [id])?;
        tx.commit()?;
        Ok(seg)
    }

    /// Restores a previously deleted segment (e.g. from GUI Toast Undo).
    pub fn restore_segment(&self, seg: &Segment, now_ts: i64) -> Result<Segment> {
        self.insert_segment(
            seg.start_ts,
            seg.end_ts,
            seg.kind,
            seg.label.as_deref(),
            seg.source,
            seg.needs_review,
            now_ts,
        )
    }

    pub fn split_segment(
        &self,
        id: i64,
        split_ts: i64,
        second_kind: SegmentKind,
        second_label: Option<&str>,
        now_ts: i64,
    ) -> Result<(Segment, Segment)> {
        let tx = ImmediateTx::begin(&self.conn)?;
        let seg = self
            .get_segment(id)?
            .ok_or_else(|| CoreError::NotFound(format!("segment {id}")))?;
        let effective_end = seg.end_ts.unwrap_or(now_ts);
        if split_ts <= seg.start_ts || split_ts >= effective_end || split_ts > now_ts {
            return Err(CoreError::InvalidInput(
                "split timestamp must be strictly inside segment bounds and not in the future"
                    .to_string(),
            ));
        }
        if seg.end_ts.is_none() {
            let conflicts = self.find_conflicting_segments(split_ts, None, Some(seg.id))?;
            if !conflicts.is_empty() {
                return Err(CoreError::InvalidInput(
                    "cannot split active segment across a later existing segment".to_string(),
                ));
            }
        }
        self.conn.execute(
            "UPDATE segments SET end_ts = ?2, needs_review = 0, updated_at = ?3 WHERE id = ?1",
            params![seg.id, split_ts, now_ts],
        )?;
        let first = self
            .get_segment(seg.id)?
            .ok_or_else(|| CoreError::NotFound(format!("segment {}", seg.id)))?;
        let second = self.insert_segment_raw(
            split_ts,
            seg.end_ts,
            second_kind,
            second_label,
            SegmentSource::Manual,
            false,
            now_ts,
        )?;
        tx.commit()?;
        Ok((first, second))
    }

    /// Merges two consecutive segments of the same kind into one continuous segment.
    pub fn merge_segments(&self, id_a: i64, id_b: i64, now_ts: i64) -> Result<Segment> {
        if id_a == id_b {
            return Err(CoreError::InvalidInput(
                "cannot merge a segment with itself".to_string(),
            ));
        }
        let tx = ImmediateTx::begin(&self.conn)?;
        let a = self
            .get_segment(id_a)?
            .ok_or_else(|| CoreError::NotFound(format!("segment {id_a}")))?;
        let b = self
            .get_segment(id_b)?
            .ok_or_else(|| CoreError::NotFound(format!("segment {id_b}")))?;

        let (first, second) = if a.start_ts <= b.start_ts {
            (a, b)
        } else {
            (b, a)
        };
        if first.kind != second.kind {
            return Err(CoreError::InvalidInput(
                "can only merge two segments of the same type (work+work or break+break)"
                    .to_string(),
            ));
        }
        let Some(first_end) = first.end_ts else {
            return Err(CoreError::InvalidInput(
                "cannot merge when earlier segment is still active".to_string(),
            ));
        };
        let between = self.find_conflicting_segments(first_end, Some(second.start_ts), None)?;
        if !between.is_empty() {
            return Err(CoreError::InvalidInput(
                "cannot merge segments with another segment in between".to_string(),
            ));
        }

        let merged_label = first.label.or(second.label);
        self.conn
            .execute("DELETE FROM segments WHERE id = ?1", [second.id])?;
        self.conn.execute(
            "UPDATE segments SET end_ts = ?2, label = ?3, needs_review = 0, updated_at = ?4 WHERE id = ?1",
            params![first.id, second.end_ts, merged_label, now_ts],
        )?;
        let merged = self
            .get_segment(first.id)?
            .ok_or_else(|| CoreError::NotFound(format!("segment {}", first.id)))?;
        tx.commit()?;
        Ok(merged)
    }

    fn close_or_drop_active_for_transition(&self, active: &Segment, now_ts: i64) -> Result<()> {
        if now_ts < active.start_ts {
            return Err(CoreError::InvalidInput(
                "current clock timestamp is earlier than the active segment's start time"
                    .to_string(),
            ));
        }
        if now_ts == active.start_ts {
            self.conn
                .execute("DELETE FROM segments WHERE id = ?1", [active.id])?;
        } else {
            self.conn.execute(
                "UPDATE segments SET end_ts = ?2, updated_at = ?2 WHERE id = ?1",
                params![active.id, now_ts],
            )?;
        }
        Ok(())
    }

    pub fn start_work(&self, now_ts: i64, source: SegmentSource) -> Result<Segment> {
        let (seg, _) = self.start_work_with_away_tz(now_ts, source, &Local)?;
        Ok(seg)
    }

    pub fn start_work_with_away_tz<Tz: TimeZone>(
        &self,
        now_ts: i64,
        source: SegmentSource,
        tz: &Tz,
    ) -> Result<(Segment, AwayEndOutcome)> {
        let tx = ImmediateTx::begin(&self.conn)?;
        let away_outcome = self.close_open_away_in_tx(now_ts, tz, false)?;
        if let Some(active) = self.active_segment()? {
            if active.kind == SegmentKind::Work {
                tx.commit()?;
                return Ok((active, away_outcome));
            }
            self.close_or_drop_active_for_transition(&active, now_ts)?;
        }
        self.validate_open_allowed(now_ts, None)?;
        if !self
            .find_conflicting_segments(now_ts, None, None)?
            .is_empty()
        {
            return Err(CoreError::InvalidInput(
                "cannot start a work segment that overlaps a later existing segment".to_string(),
            ));
        }
        let seg =
            self.insert_segment_raw(now_ts, None, SegmentKind::Work, None, source, false, now_ts)?;
        self.update_heartbeat(now_ts)?;
        self.log_audit(
            now_ts,
            "start_work",
            &serde_json::json!({ "segment_id": seg.id, "source": source.as_str() }),
        )?;
        tx.commit()?;
        Ok((seg, away_outcome))
    }

    pub fn start_break(
        &self,
        now_ts: i64,
        label: Option<&str>,
        source: SegmentSource,
    ) -> Result<Segment> {
        let (seg, _) = self.start_break_with_away_tz(now_ts, label, source, &Local)?;
        Ok(seg)
    }

    pub fn start_break_with_away_tz<Tz: TimeZone>(
        &self,
        now_ts: i64,
        label: Option<&str>,
        source: SegmentSource,
        tz: &Tz,
    ) -> Result<(Segment, AwayEndOutcome)> {
        let tx = ImmediateTx::begin(&self.conn)?;
        let away_outcome = self.close_open_away_in_tx(now_ts, tz, false)?;
        if let Some(active) = self.active_segment()? {
            if active.kind == SegmentKind::Break {
                if let Some(lbl) = label.map(str::trim).filter(|s| !s.is_empty()) {
                    self.conn.execute(
                        "UPDATE segments SET label = ?2, updated_at = ?3 WHERE id = ?1",
                        params![active.id, lbl, now_ts],
                    )?;
                    let updated = self
                        .get_segment(active.id)?
                        .ok_or_else(|| CoreError::NotFound(format!("segment {}", active.id)))?;
                    tx.commit()?;
                    return Ok((updated, away_outcome));
                }
                tx.commit()?;
                return Ok((active, away_outcome));
            }
            self.close_or_drop_active_for_transition(&active, now_ts)?;
        }
        self.validate_open_allowed(now_ts, None)?;
        if !self
            .find_conflicting_segments(now_ts, None, None)?
            .is_empty()
        {
            return Err(CoreError::InvalidInput(
                "cannot start a break segment that overlaps a later existing segment".to_string(),
            ));
        }
        let lbl = label
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .or(Some("Break"));
        let seg =
            self.insert_segment_raw(now_ts, None, SegmentKind::Break, lbl, source, false, now_ts)?;
        self.update_heartbeat(now_ts)?;
        self.log_audit(
            now_ts,
            "start_break",
            &serde_json::json!({ "segment_id": seg.id, "label": lbl }),
        )?;
        tx.commit()?;
        Ok((seg, away_outcome))
    }

    pub fn resume_work(&self, now_ts: i64, source: SegmentSource) -> Result<Segment> {
        self.start_work(now_ts, source)
    }

    pub fn stop_active(&self, now_ts: i64, source: SegmentSource) -> Result<Option<Segment>> {
        let (seg, _) = self.stop_active_with_away_tz(now_ts, source, &Local)?;
        Ok(seg)
    }

    pub fn stop_active_with_away_tz<Tz: TimeZone>(
        &self,
        now_ts: i64,
        source: SegmentSource,
        tz: &Tz,
    ) -> Result<(Option<Segment>, AwayEndOutcome)> {
        let tx = ImmediateTx::begin(&self.conn)?;
        let away_outcome = self.close_open_away_in_tx(now_ts, tz, false)?;
        let Some(active) = self.active_segment()? else {
            tx.commit()?;
            return Ok((None, away_outcome));
        };
        if now_ts < active.start_ts {
            return Err(CoreError::InvalidInput(
                "current clock timestamp is earlier than the active segment's start time"
                    .to_string(),
            ));
        }
        if now_ts == active.start_ts {
            self.conn
                .execute("DELETE FROM segments WHERE id = ?1", [active.id])?;
            self.log_audit(
                now_ts,
                "stop_active_zero_dropped",
                &serde_json::json!({ "segment_id": active.id, "source": source.as_str() }),
            )?;
            tx.commit()?;
            return Ok((None, away_outcome));
        }
        self.conn.execute(
            "UPDATE segments SET end_ts = ?2, updated_at = ?2 WHERE id = ?1",
            params![active.id, now_ts],
        )?;
        self.log_audit(
            now_ts,
            "stop_active",
            &serde_json::json!({ "segment_id": active.id, "source": source.as_str() }),
        )?;
        let stopped = self.get_segment(active.id)?;
        tx.commit()?;
        Ok((stopped, away_outcome))
    }

    /// Recovers any unclosed segment (Work OR Break) left behind by a hard power-off or crash.
    /// - If `now_ts <= active.start_ts` (same-second start or backwards clock jump), leaves the
    ///   segment untouched rather than deleting it or producing a zero/negative duration.
    /// - When a later heartbeat exists (`hb > start_ts`), closes at `hb.min(now_ts)` with `needs_review = 1`.
    /// - Only a same-second `AutoLogin` crash (`0..=5s` elapsed with no heartbeat) is dropped cleanly.
    /// - User-started segments (e.g. offline GUI/CLI `Manual` or `AwayPrompt`) or any segment older than 5s
    ///   are NEVER silently deleted: they are preserved with `needs_review = 1` and a minimal positive
    ///   duration (`start_ts + 1`, guaranteed `<= now_ts`) so the review banner alerts the user.
    pub fn recover_unclosed_on_startup(&self, now_ts: i64) -> Result<Option<Segment>> {
        let tx = ImmediateTx::begin(&self.conn)?;
        let Some(active) = self.active_segment()? else {
            tx.commit()?;
            return Ok(None);
        };
        if now_ts <= active.start_ts {
            // Same-second start or backward clock jump: never delete or create zero/negative length
            tx.commit()?;
            return Ok(None);
        }
        let hb = self.last_heartbeat()?;
        let close_ts: i64 = match hb {
            Some(h) if h > active.start_ts => h.min(now_ts),
            _ => {
                let elapsed = now_ts - active.start_ts;
                if active.source == SegmentSource::AutoLogin && (0..=5).contains(&elapsed) {
                    self.conn
                        .execute("DELETE FROM segments WHERE id = ?1", [active.id])?;
                    self.log_audit(
                        now_ts,
                        "heartbeat_recovery_zero_dropped",
                        &serde_json::json!({
                            "segment_id": active.id,
                            "kind": active.kind.as_str(),
                            "start_ts": active.start_ts
                        }),
                    )?;
                    tx.commit()?;
                    return Ok(None);
                }
                active.start_ts + 1
            }
        };
        self.conn.execute(
            "UPDATE segments
             SET end_ts = ?2, source = ?3, needs_review = 1, updated_at = ?4
             WHERE id = ?1",
            params![
                active.id,
                close_ts,
                SegmentSource::HeartbeatRecovery.as_str(),
                now_ts
            ],
        )?;
        self.log_audit(
            now_ts,
            "heartbeat_recovery",
            &serde_json::json!({
                "segment_id": active.id,
                "kind": active.kind.as_str(),
                "closed_at": close_ts
            }),
        )?;
        let recovered = self.get_segment(active.id)?;
        tx.commit()?;
        Ok(recovered)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clear_non_overlapping_reviews_keeps_overlapping_segments_flagged_l6() {
        let db = Database::open_in_memory().unwrap();
        // 1 clean crash-recovered segment (non-overlapping)
        let clean = db
            .insert_segment_raw(
                1000,
                Some(2000),
                SegmentKind::Work,
                None,
                SegmentSource::HeartbeatRecovery,
                true,
                2000,
            )
            .unwrap();
        // 2 legacy overlapping closed segments flagged by migration
        let ov1 = db
            .insert_segment_raw(
                3000,
                Some(5000),
                SegmentKind::Work,
                None,
                SegmentSource::Manual,
                true,
                5000,
            )
            .unwrap();
        let ov2 = db
            .insert_segment_raw(
                4000,
                Some(6000),
                SegmentKind::Work,
                None,
                SegmentSource::Manual,
                true,
                6000,
            )
            .unwrap();

        let (cleared, skipped) = db.clear_non_overlapping_reviews(7000).unwrap();
        assert_eq!(cleared, 1);
        assert_eq!(skipped, 2);
        assert!(!db.get_segment(clean.id).unwrap().unwrap().needs_review);
        assert!(db.get_segment(ov1.id).unwrap().unwrap().needs_review);
        assert!(db.get_segment(ov2.id).unwrap().unwrap().needs_review);
    }
}
