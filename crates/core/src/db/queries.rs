use chrono::{Local, NaiveDate, TimeZone};

use crate::calc::{
    compute_day_summary, compute_month_summary, compute_range_summary, compute_rolling_balance,
    compute_week_summary, compute_year_stats, days_in_month, local_date_of_ts, local_day_bounds,
    monday_of_week, DaySummary, MonthSummary, RangeSummary, WeekSummary, YearStats,
};
use crate::db::Database;
use crate::error::{CoreError, Result};
use crate::model::{DaemonSnapshot, SegmentKind, TrackerState};

impl Database {
    pub fn earliest_activity_date<Tz: TimeZone>(&self, tz: &Tz) -> Result<Option<NaiveDate>> {
        let min_seg_ts: Option<i64> =
            self.conn
                .query_row("SELECT MIN(start_ts) FROM segments", [], |r| r.get(0))?;
        let min_seg_date = min_seg_ts.map(|ts| local_date_of_ts(ts, tz));

        let min_rec_str: Option<String> = self.conn.query_row(
            "SELECT MIN(date) FROM day_records WHERE status != 'normal'",
            [],
            |r| r.get(0),
        )?;
        let min_rec_date = min_rec_str
            .as_deref()
            .and_then(|s| NaiveDate::parse_from_str(s, "%Y-%m-%d").ok());

        Ok(match (min_seg_date, min_rec_date) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (Some(a), None) => Some(a),
            (None, Some(b)) => Some(b),
            (None, None) => None,
        })
    }

    pub fn day_summary_with_tz<Tz: TimeZone>(
        &self,
        date: NaiveDate,
        now_ts: i64,
        tz: &Tz,
    ) -> Result<DaySummary> {
        let (start_ts, end_ts) = local_day_bounds(date, tz);
        let segments = self.segments_overlapping(start_ts, end_ts)?;
        let rec = self.get_day_record(date)?;
        let notes = self.notes_in_range(date, date)?;
        let schedules = self.list_goal_schedules()?;
        Ok(compute_day_summary(
            date,
            &segments,
            Some(&rec),
            &notes,
            &schedules,
            now_ts,
            tz,
        ))
    }

    pub fn day_summary(&self, date: NaiveDate, now_ts: i64) -> Result<DaySummary> {
        self.day_summary_with_tz(date, now_ts, &Local)
    }

    pub fn week_summary_with_tz<Tz: TimeZone>(
        &self,
        any_date_in_week: NaiveDate,
        now_ts: i64,
        tz: &Tz,
    ) -> Result<WeekSummary> {
        let mon = monday_of_week(any_date_in_week);
        let sun = mon + chrono::Duration::days(6);
        let (start_ts, _) = local_day_bounds(mon, tz);
        let (_, end_ts) = local_day_bounds(sun, tz);
        let segments = self.segments_overlapping(start_ts, end_ts)?;
        let records = self.day_records_in_range(mon, sun)?;
        let notes = self.notes_in_range(mon, sun)?;
        let schedules = self.list_goal_schedules()?;
        Ok(compute_week_summary(
            any_date_in_week,
            &segments,
            &records,
            &notes,
            &schedules,
            now_ts,
            tz,
        ))
    }

    pub fn week_summary(&self, any_date_in_week: NaiveDate, now_ts: i64) -> Result<WeekSummary> {
        self.week_summary_with_tz(any_date_in_week, now_ts, &Local)
    }

    pub fn range_summary_with_tz<Tz: TimeZone>(
        &self,
        start_date: NaiveDate,
        end_date: NaiveDate,
        now_ts: i64,
        tz: &Tz,
    ) -> Result<RangeSummary> {
        if end_date < start_date {
            return Err(CoreError::InvalidInput(
                "end date cannot be before start date".to_string(),
            ));
        }
        let (start_ts, _) = local_day_bounds(start_date, tz);
        let (_, end_ts) = local_day_bounds(end_date, tz);
        let segments = self.segments_overlapping(start_ts, end_ts)?;
        let records = self.day_records_in_range(start_date, end_date)?;
        let notes = self.notes_in_range(start_date, end_date)?;
        let schedules = self.list_goal_schedules()?;
        let title = format!(
            "{} to {}",
            start_date.format("%Y-%m-%d"),
            end_date.format("%Y-%m-%d")
        );
        Ok(compute_range_summary(
            title, start_date, end_date, &segments, &records, &notes, &schedules, now_ts, tz,
        ))
    }

    pub fn range_summary(
        &self,
        start_date: NaiveDate,
        end_date: NaiveDate,
        now_ts: i64,
    ) -> Result<RangeSummary> {
        self.range_summary_with_tz(start_date, end_date, now_ts, &Local)
    }

    pub fn month_summary_with_tz<Tz: TimeZone>(
        &self,
        year: i32,
        month: u32,
        now_ts: i64,
        tz: &Tz,
    ) -> Result<MonthSummary> {
        let first = NaiveDate::from_ymd_opt(year, month, 1)
            .ok_or_else(|| CoreError::InvalidInput(format!("invalid month {year}-{month}")))?;
        let last = NaiveDate::from_ymd_opt(year, month, days_in_month(year, month))
            .ok_or_else(|| CoreError::InvalidInput(format!("invalid month {year}-{month}")))?;
        let (start_ts, _) = local_day_bounds(first, tz);
        let (_, end_ts) = local_day_bounds(last, tz);
        let segments = self.segments_overlapping(start_ts, end_ts)?;
        let records = self.day_records_in_range(first, last)?;
        let notes = self.notes_in_range(first, last)?;
        let schedules = self.list_goal_schedules()?;
        Ok(compute_month_summary(
            year, month, &segments, &records, &notes, &schedules, now_ts, tz,
        ))
    }

    pub fn month_summary(&self, year: i32, month: u32, now_ts: i64) -> Result<MonthSummary> {
        self.month_summary_with_tz(year, month, now_ts, &Local)
    }

    pub fn year_stats_with_tz<Tz: TimeZone>(
        &self,
        year: i32,
        now_ts: i64,
        tz: &Tz,
    ) -> Result<YearStats> {
        let first = NaiveDate::from_ymd_opt(year, 1, 1)
            .ok_or_else(|| CoreError::InvalidInput(format!("invalid year {year}")))?;
        let last = NaiveDate::from_ymd_opt(year, 12, 31)
            .ok_or_else(|| CoreError::InvalidInput(format!("invalid year {year}")))?;
        let (start_ts, _) = local_day_bounds(first, tz);
        let (_, end_ts) = local_day_bounds(last, tz);
        let segments = self.segments_overlapping(start_ts, end_ts)?;
        let records = self.day_records_in_range(first, last)?;
        let notes = self.notes_in_range(first, last)?;
        let schedules = self.list_goal_schedules()?;
        Ok(compute_year_stats(
            year, &segments, &records, &notes, &schedules, now_ts, tz,
        ))
    }

    pub fn year_stats(&self, year: i32, now_ts: i64) -> Result<YearStats> {
        self.year_stats_with_tz(year, now_ts, &Local)
    }

    pub fn rolling_balance_with_tz<Tz: TimeZone>(
        &self,
        today: NaiveDate,
        now_ts: i64,
        tz: &Tz,
    ) -> Result<(i64, i64)> {
        let settings = self.get_settings()?;
        let start_date = match settings.balance_start_date {
            Some(d) => Some(d),
            None => self.earliest_activity_date(tz)?,
        };
        let Some(start) = start_date else {
            let init = settings.initial_balance_minutes * 60;
            return Ok((init, init));
        };
        let (range_start, _) = local_day_bounds(start, tz);
        let (_, range_end) = local_day_bounds(today, tz);
        let segments = self.segments_overlapping(range_start, range_end)?;
        let records = self.day_records_in_range(start, today)?;
        let schedules = self.list_goal_schedules()?;
        Ok(compute_rolling_balance(
            Some(start),
            today,
            settings.initial_balance_minutes * 60,
            &segments,
            &records,
            &schedules,
            now_ts,
            tz,
        ))
    }

    pub fn rolling_balance(&self, today: NaiveDate, now_ts: i64) -> Result<(i64, i64)> {
        self.rolling_balance_with_tz(today, now_ts, &Local)
    }

    /// Builds a snapshot using an optional pre-cached `settled_overtime_secs` (through yesterday)
    /// to avoid rescanning multi-year history on every daemon tick.
    pub fn build_snapshot_cached_with_tz<Tz: TimeZone>(
        &self,
        now_ts: i64,
        cached_settled: Option<i64>,
        tz: &Tz,
    ) -> Result<DaemonSnapshot> {
        let today = local_date_of_ts(now_ts, tz);
        let active = self.active_segment()?;
        let is_open_away = active.as_ref().is_some_and(|s| s.kind == SegmentKind::Work)
            && self.active_open_away()?.is_some_and(|a| {
                active
                    .as_ref()
                    .is_some_and(|s| a.away_start_ts >= s.start_ts)
            });
        let state = if is_open_away {
            TrackerState::Away
        } else {
            match active.as_ref().map(|s| s.kind) {
                Some(SegmentKind::Work) => TrackerState::Working,
                Some(SegmentKind::Break) => TrackerState::Paused,
                None => TrackerState::Stopped,
            }
        };

        let day = self.day_summary_with_tz(today, now_ts, tz)?;
        let week = self.week_summary_with_tz(today, now_ts, tz)?;
        let (settled_overtime_secs, live_overtime_secs) = match cached_settled {
            Some(settled) => (settled, settled + day.delta_secs),
            None => self.rolling_balance_with_tz(today, now_ts, tz)?,
        };
        let pending_away = self.unresolved_away_prompts()?;
        let needs_review_count = self.segments_needing_review()?.len();
        let break_presets = self.get_settings().unwrap_or_default().break_presets;

        Ok(DaemonSnapshot {
            now_ts,
            state,
            active_segment: active,
            today_worked_secs: day.worked_secs,
            today_break_secs: day.break_secs,
            today_target_secs: day.target_secs,
            today_credited_secs: day.credited_secs,
            week_worked_secs: week.worked_secs,
            week_credited_secs: week.credited_secs,
            week_target_secs: week.target_secs,
            week_remaining_secs: week.remaining_secs,
            settled_overtime_secs,
            live_overtime_secs,
            today_location: day.location,
            break_presets,
            pending_away,
            needs_review_count,
        })
    }

    pub fn build_snapshot_with_tz<Tz: TimeZone>(
        &self,
        now_ts: i64,
        tz: &Tz,
    ) -> Result<DaemonSnapshot> {
        self.build_snapshot_cached_with_tz(now_ts, None, tz)
    }

    pub fn build_snapshot(&self, now_ts: i64) -> Result<DaemonSnapshot> {
        self.build_snapshot_cached_with_tz(now_ts, None, &Local)
    }
}
