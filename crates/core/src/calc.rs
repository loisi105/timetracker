use chrono::{Datelike, NaiveDate, TimeZone, Utc, Weekday};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;

use crate::model::{
    AbsencePortion, AwayDefaultAction, DayRecord, DayStatus, GoalSchedule, Note, Segment,
    SegmentKind,
};

pub const AWAY_PROMPT_THRESHOLD_SECS: i64 = 5 * 60;
pub const AWAY_BREAK_DEFAULT_THRESHOLD_SECS: i64 = 30 * 60;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SegmentSlice {
    pub segment_id: i64,
    pub date: NaiveDate,
    pub start_ts: i64,
    pub end_ts: i64,
    pub duration_secs: i64,
    pub kind: SegmentKind,
    pub label: Option<String>,
    pub needs_review: bool,
    pub is_active: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DaySummary {
    pub date: NaiveDate,
    pub worked_secs: i64,
    pub break_secs: i64,
    pub target_secs: i64,
    pub credited_secs: i64,
    pub delta_secs: i64,
    pub first_start_ts: Option<i64>,
    pub last_end_ts: Option<i64>,
    pub work_slices: Vec<SegmentSlice>,
    pub break_slices: Vec<SegmentSlice>,
    pub status: DayStatus,
    pub absence_portion: AbsencePortion,
    pub location: Option<String>,
    pub day_note: String,
    pub notes: Vec<Note>,
    pub has_needs_review: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WeekSummary {
    pub week_start: NaiveDate,
    pub week_end: NaiveDate,
    pub days: Vec<DaySummary>,
    pub worked_secs: i64,
    pub break_secs: i64,
    pub credited_secs: i64,
    pub target_secs: i64,
    pub remaining_secs: i64,
    pub delta_secs: i64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RangeSummary {
    pub title: String,
    pub start_date: NaiveDate,
    pub end_date: NaiveDate,
    pub days: Vec<DaySummary>,
    pub worked_secs: i64,
    pub break_secs: i64,
    pub credited_secs: i64,
    pub target_secs: i64,
    pub delta_secs: i64,
    pub sick_days: f64,
    pub vacation_days: f64,
    pub public_holiday_days: f64,
    pub office_days: usize,
    pub home_office_days: usize,
    pub other_location_days: usize,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MonthSummary {
    pub year: i32,
    pub month: u32,
    pub days: Vec<DaySummary>,
    pub worked_secs: i64,
    pub break_secs: i64,
    pub credited_secs: i64,
    pub target_secs: i64,
    pub delta_secs: i64,
    pub sick_days: f64,
    pub vacation_days: f64,
    pub public_holiday_days: f64,
    pub office_days: usize,
    pub home_office_days: usize,
    pub other_location_days: usize,
}

impl MonthSummary {
    pub fn to_range_summary(&self) -> RangeSummary {
        let start_date = self.days.first().map(|d| d.date).unwrap_or_else(|| {
            NaiveDate::from_ymd_opt(self.year, self.month, 1).unwrap_or_default()
        });
        let end_date = self.days.last().map(|d| d.date).unwrap_or(start_date);
        RangeSummary {
            title: format!("{:04}-{:02}", self.year, self.month),
            start_date,
            end_date,
            days: self.days.clone(),
            worked_secs: self.worked_secs,
            break_secs: self.break_secs,
            credited_secs: self.credited_secs,
            target_secs: self.target_secs,
            delta_secs: self.delta_secs,
            sick_days: self.sick_days,
            vacation_days: self.vacation_days,
            public_holiday_days: self.public_holiday_days,
            office_days: self.office_days,
            home_office_days: self.home_office_days,
            other_location_days: self.other_location_days,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct YearStats {
    pub year: i32,
    pub months: Vec<MonthSummary>,
    pub worked_secs: i64,
    pub credited_secs: i64,
    pub target_secs: i64,
    pub delta_secs: i64,
    pub sick_days: f64,
    pub vacation_days: f64,
    pub public_holiday_days: f64,
    pub office_days: usize,
    pub home_office_days: usize,
    pub other_location_days: usize,
    pub office_ratio: f64,
    pub home_office_ratio: f64,
}

pub fn effective_weekly_target_secs(date: NaiveDate, schedules: &[GoalSchedule]) -> i64 {
    schedules
        .iter()
        .filter(|s| s.effective_from <= date)
        .max_by_key(|s| s.effective_from)
        .map(|s| s.weekly_target_minutes * 60)
        .unwrap_or(0)
}

pub fn daily_target_secs(date: NaiveDate, schedules: &[GoalSchedule]) -> i64 {
    match date.weekday() {
        Weekday::Sat | Weekday::Sun => 0,
        _ => effective_weekly_target_secs(date, schedules) / 5,
    }
}

pub fn monday_of_week(date: NaiveDate) -> NaiveDate {
    let days_from_mon = date.weekday().num_days_from_monday() as i64;
    date - chrono::Duration::days(days_from_mon)
}

pub fn days_in_month(year: i32, month: u32) -> u32 {
    let (next_year, next_month) = if month == 12 {
        (year + 1, 1)
    } else {
        (year, month + 1)
    };
    let Some(first) = NaiveDate::from_ymd_opt(year, month, 1) else {
        return 30;
    };
    let Some(next) = NaiveDate::from_ymd_opt(next_year, next_month, 1) else {
        return 30;
    };
    (next - first).num_days().max(1) as u32
}

/// Resolves the earliest valid Unix timestamp for local start-of-day on `date`,
/// advancing past DST spring-forward gaps when local midnight does not exist.
fn local_start_of_day_ts<Tz: TimeZone>(date: NaiveDate, tz: &Tz) -> i64 {
    let Some(midnight) = date.and_hms_opt(0, 0, 0) else {
        return 0;
    };
    if let Some(dt) = tz.from_local_datetime(&midnight).earliest() {
        return dt.timestamp();
    }
    for mins in 1..=180 {
        let candidate = midnight + chrono::Duration::minutes(mins);
        if let Some(dt) = tz.from_local_datetime(&candidate).earliest() {
            return dt.timestamp();
        }
    }
    Utc.from_utc_datetime(&midnight).timestamp()
}

pub fn local_day_bounds<Tz: TimeZone>(date: NaiveDate, tz: &Tz) -> (i64, i64) {
    let start_ts = local_start_of_day_ts(date, tz);
    let end_ts = date
        .succ_opt()
        .map(|next| local_start_of_day_ts(next, tz))
        .unwrap_or(start_ts + 86_400);
    (start_ts, end_ts.max(start_ts))
}

pub fn local_date_of_ts<Tz: TimeZone>(ts: i64, tz: &Tz) -> NaiveDate {
    Utc.timestamp_opt(ts, 0)
        .single()
        .map(|u| u.with_timezone(tz).date_naive())
        .unwrap_or_else(|| NaiveDate::from_ymd_opt(1970, 1, 1).unwrap())
}

pub fn split_segment_by_local_day<Tz: TimeZone>(
    seg: &Segment,
    now_ts: i64,
    tz: &Tz,
) -> Vec<SegmentSlice> {
    let effective_end = seg.end_ts.unwrap_or(now_ts).max(seg.start_ts);
    if effective_end <= seg.start_ts {
        return Vec::new();
    }

    let mut slices = Vec::new();
    let mut cursor = seg.start_ts;
    let mut current_date = local_date_of_ts(cursor, tz);

    while cursor < effective_end {
        let (_, day_end) = local_day_bounds(current_date, tz);
        if day_end <= cursor {
            match current_date.succ_opt() {
                Some(next) => {
                    current_date = next;
                    continue;
                }
                None => break,
            }
        }
        let slice_end = effective_end.min(day_end);
        if slice_end > cursor {
            slices.push(SegmentSlice {
                segment_id: seg.id,
                date: current_date,
                start_ts: cursor,
                end_ts: slice_end,
                duration_secs: slice_end - cursor,
                kind: seg.kind,
                label: seg.label.clone(),
                needs_review: seg.needs_review,
                is_active: seg.end_ts.is_none() && slice_end == effective_end,
            });
        }
        cursor = slice_end;
        if cursor >= day_end {
            match current_date.succ_opt() {
                Some(next) => current_date = next,
                None => break,
            }
        }
    }

    slices
}

pub fn credited_absence_secs(
    status: DayStatus,
    portion: AbsencePortion,
    target_secs: i64,
    worked_secs: i64,
) -> i64 {
    if !status.is_absence() {
        return 0;
    }
    match portion {
        AbsencePortion::None => 0,
        AbsencePortion::Full => target_secs,
        AbsencePortion::Half => target_secs / 2,
        AbsencePortion::Remainder => (target_secs - worked_secs).max(0),
    }
}

pub fn absence_day_weight(
    status: DayStatus,
    portion: AbsencePortion,
    target_secs: i64,
    worked_secs: i64,
) -> f64 {
    if !status.is_absence() {
        return 0.0;
    }
    match portion {
        AbsencePortion::None => 0.0,
        AbsencePortion::Full => 1.0,
        AbsencePortion::Half => 0.5,
        AbsencePortion::Remainder => {
            if target_secs <= 0 {
                0.5
            } else {
                let rem = (target_secs - worked_secs).max(0) as f64 / target_secs as f64;
                (rem * 100.0).round() / 100.0
            }
        }
    }
}

fn group_slices_by_day<Tz: TimeZone>(
    segments: &[Segment],
    now_ts: i64,
    tz: &Tz,
) -> HashMap<NaiveDate, Vec<SegmentSlice>> {
    let mut map: HashMap<NaiveDate, Vec<SegmentSlice>> = HashMap::new();
    for seg in segments {
        for slice in split_segment_by_local_day(seg, now_ts, tz) {
            map.entry(slice.date).or_default().push(slice);
        }
    }
    map
}

fn group_notes_by_day(notes: &[Note]) -> HashMap<NaiveDate, Vec<Note>> {
    let mut map: HashMap<NaiveDate, Vec<Note>> = HashMap::new();
    for note in notes {
        map.entry(note.date).or_default().push(note.clone());
    }
    map
}

fn build_day_summary_from_slices(
    date: NaiveDate,
    slices: &[SegmentSlice],
    record: Option<&DayRecord>,
    day_notes: Vec<Note>,
    schedules: &[GoalSchedule],
) -> DaySummary {
    let mut work_slices = Vec::new();
    let mut break_slices = Vec::new();
    let mut worked_secs = 0i64;
    let mut break_secs = 0i64;
    let mut first_start_ts: Option<i64> = None;
    let mut last_end_ts: Option<i64> = None;
    let mut has_needs_review = false;

    for slice in slices {
        if slice.needs_review {
            has_needs_review = true;
        }
        first_start_ts = Some(match first_start_ts {
            Some(prev) => prev.min(slice.start_ts),
            None => slice.start_ts,
        });
        last_end_ts = Some(match last_end_ts {
            Some(prev) => prev.max(slice.end_ts),
            None => slice.end_ts,
        });
        match slice.kind {
            SegmentKind::Work => {
                worked_secs += slice.duration_secs;
                work_slices.push(slice.clone());
            }
            SegmentKind::Break => {
                break_secs += slice.duration_secs;
                break_slices.push(slice.clone());
            }
        }
    }

    work_slices.sort_by_key(|s| s.start_ts);
    break_slices.sort_by_key(|s| s.start_ts);

    let default_rec = DayRecord::default_for_date(date);
    let rec = record.unwrap_or(&default_rec);

    let target_secs = daily_target_secs(date, schedules);
    let credited_secs =
        credited_absence_secs(rec.status, rec.absence_portion, target_secs, worked_secs);
    let delta_secs = worked_secs + credited_secs - target_secs;

    DaySummary {
        date,
        worked_secs,
        break_secs,
        target_secs,
        credited_secs,
        delta_secs,
        first_start_ts,
        last_end_ts,
        work_slices,
        break_slices,
        status: rec.status,
        absence_portion: rec.absence_portion,
        location: rec.location.clone(),
        day_note: rec.day_note.clone(),
        notes: day_notes,
        has_needs_review,
    }
}

pub fn compute_day_summary<Tz: TimeZone>(
    date: NaiveDate,
    segments: &[Segment],
    record: Option<&DayRecord>,
    notes: &[Note],
    schedules: &[GoalSchedule],
    now_ts: i64,
    tz: &Tz,
) -> DaySummary {
    let mut slices = Vec::new();
    for seg in segments {
        for slice in split_segment_by_local_day(seg, now_ts, tz) {
            if slice.date == date {
                slices.push(slice);
            }
        }
    }
    let day_notes = notes.iter().filter(|n| n.date == date).cloned().collect();
    build_day_summary_from_slices(date, &slices, record, day_notes, schedules)
}

pub fn compute_week_summary<Tz: TimeZone>(
    any_date_in_week: NaiveDate,
    segments: &[Segment],
    records: &HashMap<NaiveDate, DayRecord>,
    notes: &[Note],
    schedules: &[GoalSchedule],
    now_ts: i64,
    tz: &Tz,
) -> WeekSummary {
    let week_start = monday_of_week(any_date_in_week);
    let week_end = week_start + chrono::Duration::days(6);

    let slices_by_day = group_slices_by_day(segments, now_ts, tz);
    let mut notes_by_day = group_notes_by_day(notes);

    let mut days = Vec::with_capacity(7);
    let mut worked_secs = 0;
    let mut break_secs = 0;
    let mut credited_secs = 0;
    let mut target_secs = 0;

    for offset in 0..7 {
        let d = week_start + chrono::Duration::days(offset);
        let slices = slices_by_day.get(&d).map(Vec::as_slice).unwrap_or(&[]);
        let day_notes = notes_by_day.remove(&d).unwrap_or_default();
        let summary =
            build_day_summary_from_slices(d, slices, records.get(&d), day_notes, schedules);
        worked_secs += summary.worked_secs;
        break_secs += summary.break_secs;
        credited_secs += summary.credited_secs;
        target_secs += summary.target_secs;
        days.push(summary);
    }

    let delta_secs = worked_secs + credited_secs - target_secs;
    let remaining_secs = (target_secs - (worked_secs + credited_secs)).max(0);

    WeekSummary {
        week_start,
        week_end,
        days,
        worked_secs,
        break_secs,
        credited_secs,
        target_secs,
        remaining_secs,
        delta_secs,
    }
}

#[allow(clippy::too_many_arguments)]
pub fn compute_range_summary<Tz: TimeZone>(
    title: String,
    start_date: NaiveDate,
    end_date: NaiveDate,
    segments: &[Segment],
    records: &HashMap<NaiveDate, DayRecord>,
    notes: &[Note],
    schedules: &[GoalSchedule],
    now_ts: i64,
    tz: &Tz,
) -> RangeSummary {
    let slices_by_day = group_slices_by_day(segments, now_ts, tz);
    let mut notes_by_day = group_notes_by_day(notes);

    let mut days = Vec::new();
    let mut worked_secs = 0;
    let mut break_secs = 0;
    let mut credited_secs = 0;
    let mut target_secs = 0;
    let mut sick_days = 0.0;
    let mut vacation_days = 0.0;
    let mut public_holiday_days = 0.0;
    let mut office_days = 0usize;
    let mut home_office_days = 0usize;
    let mut other_location_days = 0usize;

    let mut d = start_date;
    while d <= end_date {
        let slices = slices_by_day.get(&d).map(Vec::as_slice).unwrap_or(&[]);
        let day_notes = notes_by_day.remove(&d).unwrap_or_default();
        let summary =
            build_day_summary_from_slices(d, slices, records.get(&d), day_notes, schedules);

        worked_secs += summary.worked_secs;
        break_secs += summary.break_secs;
        credited_secs += summary.credited_secs;
        target_secs += summary.target_secs;

        let weight = absence_day_weight(
            summary.status,
            summary.absence_portion,
            summary.target_secs,
            summary.worked_secs,
        );
        match summary.status {
            DayStatus::Sick => sick_days += weight,
            DayStatus::Vacation => vacation_days += weight,
            DayStatus::PublicHoliday => public_holiday_days += weight,
            DayStatus::Normal => {}
        }

        let is_full_absence =
            summary.status.is_absence() && summary.absence_portion == AbsencePortion::Full;
        if !is_full_absence && summary.worked_secs > 0 {
            if let Some(loc) = summary.location.as_deref() {
                match loc {
                    "office" => office_days += 1,
                    "home_office" => home_office_days += 1,
                    s if !s.is_empty() => other_location_days += 1,
                    _ => {}
                }
            }
        }

        days.push(summary);
        match d.succ_opt() {
            Some(next) => d = next,
            None => break,
        }
    }

    let delta_secs = worked_secs + credited_secs - target_secs;

    RangeSummary {
        title,
        start_date,
        end_date,
        days,
        worked_secs,
        break_secs,
        credited_secs,
        target_secs,
        delta_secs,
        sick_days,
        vacation_days,
        public_holiday_days,
        office_days,
        home_office_days,
        other_location_days,
    }
}

#[allow(clippy::too_many_arguments)]
pub fn compute_month_summary<Tz: TimeZone>(
    year: i32,
    month: u32,
    segments: &[Segment],
    records: &HashMap<NaiveDate, DayRecord>,
    notes: &[Note],
    schedules: &[GoalSchedule],
    now_ts: i64,
    tz: &Tz,
) -> MonthSummary {
    let start_date = NaiveDate::from_ymd_opt(year, month, 1)
        .unwrap_or_else(|| NaiveDate::from_ymd_opt(1970, 1, 1).unwrap());
    let end_date =
        NaiveDate::from_ymd_opt(year, month, days_in_month(year, month)).unwrap_or(start_date);
    let range = compute_range_summary(
        format!("{year:04}-{month:02}"),
        start_date,
        end_date,
        segments,
        records,
        notes,
        schedules,
        now_ts,
        tz,
    );
    MonthSummary {
        year,
        month,
        days: range.days,
        worked_secs: range.worked_secs,
        break_secs: range.break_secs,
        credited_secs: range.credited_secs,
        target_secs: range.target_secs,
        delta_secs: range.delta_secs,
        sick_days: range.sick_days,
        vacation_days: range.vacation_days,
        public_holiday_days: range.public_holiday_days,
        office_days: range.office_days,
        home_office_days: range.home_office_days,
        other_location_days: range.other_location_days,
    }
}

pub fn compute_year_stats<Tz: TimeZone>(
    year: i32,
    segments: &[Segment],
    records: &HashMap<NaiveDate, DayRecord>,
    notes: &[Note],
    schedules: &[GoalSchedule],
    now_ts: i64,
    tz: &Tz,
) -> YearStats {
    // Group segments & notes ONCE for the entire year -> O(365 + segments + notes)
    let slices_by_day = group_slices_by_day(segments, now_ts, tz);
    let mut notes_by_day = group_notes_by_day(notes);

    let mut months = Vec::with_capacity(12);
    let mut worked_secs = 0;
    let mut credited_secs = 0;
    let mut target_secs = 0;
    let mut sick_days = 0.0;
    let mut vacation_days = 0.0;
    let mut public_holiday_days = 0.0;
    let mut office_days = 0;
    let mut home_office_days = 0;
    let mut other_location_days = 0;

    for m in 1..=12 {
        let count = days_in_month(year, m);
        let mut days = Vec::with_capacity(count as usize);
        let mut m_worked = 0;
        let mut m_break = 0;
        let mut m_credited = 0;
        let mut m_target = 0;
        let mut m_sick = 0.0;
        let mut m_vac = 0.0;
        let mut m_hol = 0.0;
        let mut m_off = 0usize;
        let mut m_home = 0usize;
        let mut m_other = 0usize;

        for day in 1..=count {
            let Some(d) = NaiveDate::from_ymd_opt(year, m, day) else {
                continue;
            };
            let slices = slices_by_day.get(&d).map(Vec::as_slice).unwrap_or(&[]);
            let day_notes = notes_by_day.remove(&d).unwrap_or_default();
            let s = build_day_summary_from_slices(d, slices, records.get(&d), day_notes, schedules);

            m_worked += s.worked_secs;
            m_break += s.break_secs;
            m_credited += s.credited_secs;
            m_target += s.target_secs;

            let weight =
                absence_day_weight(s.status, s.absence_portion, s.target_secs, s.worked_secs);
            match s.status {
                DayStatus::Sick => m_sick += weight,
                DayStatus::Vacation => m_vac += weight,
                DayStatus::PublicHoliday => m_hol += weight,
                DayStatus::Normal => {}
            }

            let is_full_abs = s.status.is_absence() && s.absence_portion == AbsencePortion::Full;
            if !is_full_abs && s.worked_secs > 0 {
                if let Some(loc) = s.location.as_deref() {
                    match loc {
                        "office" => m_off += 1,
                        "home_office" => m_home += 1,
                        other if !other.is_empty() => m_other += 1,
                        _ => {}
                    }
                }
            }
            days.push(s);
        }

        let ms = MonthSummary {
            year,
            month: m,
            days,
            worked_secs: m_worked,
            break_secs: m_break,
            credited_secs: m_credited,
            target_secs: m_target,
            delta_secs: m_worked + m_credited - m_target,
            sick_days: m_sick,
            vacation_days: m_vac,
            public_holiday_days: m_hol,
            office_days: m_off,
            home_office_days: m_home,
            other_location_days: m_other,
        };
        worked_secs += ms.worked_secs;
        credited_secs += ms.credited_secs;
        target_secs += ms.target_secs;
        sick_days += ms.sick_days;
        vacation_days += ms.vacation_days;
        public_holiday_days += ms.public_holiday_days;
        office_days += ms.office_days;
        home_office_days += ms.home_office_days;
        other_location_days += ms.other_location_days;
        months.push(ms);
    }

    let delta_secs = worked_secs + credited_secs - target_secs;
    let total_loc = (office_days + home_office_days + other_location_days) as f64;
    let (office_ratio, home_office_ratio) = if total_loc > 0.0 {
        (
            office_days as f64 / total_loc,
            home_office_days as f64 / total_loc,
        )
    } else {
        (0.0, 0.0)
    };

    YearStats {
        year,
        months,
        worked_secs,
        credited_secs,
        target_secs,
        delta_secs,
        sick_days,
        vacation_days,
        public_holiday_days,
        office_days,
        home_office_days,
        other_location_days,
        office_ratio,
        home_office_ratio,
    }
}

/// Computes `(settled_balance_secs, live_balance_secs)` where `settled` sums from
/// `start_date` through `today - 1 day`, and `live` includes `today`.
#[allow(clippy::too_many_arguments)]
pub fn compute_rolling_balance<Tz: TimeZone>(
    start_date: Option<NaiveDate>,
    today: NaiveDate,
    initial_balance_secs: i64,
    segments: &[Segment],
    records: &HashMap<NaiveDate, DayRecord>,
    schedules: &[GoalSchedule],
    now_ts: i64,
    tz: &Tz,
) -> (i64, i64) {
    let Some(start) = start_date else {
        return (initial_balance_secs, initial_balance_secs);
    };
    if start > today {
        return (initial_balance_secs, initial_balance_secs);
    }

    let mut worked_by_day: HashMap<NaiveDate, i64> = HashMap::new();
    for seg in segments {
        if seg.kind != SegmentKind::Work {
            continue;
        }
        for slice in split_segment_by_local_day(seg, now_ts, tz) {
            if slice.date >= start && slice.date <= today {
                *worked_by_day.entry(slice.date).or_insert(0) += slice.duration_secs;
            }
        }
    }

    let mut settled = initial_balance_secs;
    let mut d = start;
    while d < today {
        let worked = *worked_by_day.get(&d).unwrap_or(&0);
        let target = daily_target_secs(d, schedules);
        let credited = records
            .get(&d)
            .map(|r| credited_absence_secs(r.status, r.absence_portion, target, worked))
            .unwrap_or(0);
        settled += worked + credited - target;
        match d.succ_opt() {
            Some(next) => d = next,
            None => break,
        }
    }

    let today_worked = *worked_by_day.get(&today).unwrap_or(&0);
    let today_target = daily_target_secs(today, schedules);
    let today_credited = records
        .get(&today)
        .map(|r| credited_absence_secs(r.status, r.absence_portion, today_target, today_worked))
        .unwrap_or(0);
    let live = settled + today_worked + today_credited - today_target;

    (settled, live)
}

pub fn should_prompt_away<Tz: TimeZone>(away_start_ts: i64, away_end_ts: i64, tz: &Tz) -> bool {
    if away_end_ts <= away_start_ts {
        return false;
    }
    let crosses_midnight = local_date_of_ts(away_start_ts, tz) != local_date_of_ts(away_end_ts, tz);
    crosses_midnight || (away_end_ts - away_start_ts) > AWAY_PROMPT_THRESHOLD_SECS
}

pub fn default_away_action<Tz: TimeZone>(
    away_start_ts: i64,
    away_end_ts: i64,
    tz: &Tz,
) -> AwayDefaultAction {
    if local_date_of_ts(away_start_ts, tz) != local_date_of_ts(away_end_ts, tz) {
        return AwayDefaultAction::EndPreviousStartNew;
    }
    if (away_end_ts - away_start_ts) > AWAY_BREAK_DEFAULT_THRESHOLD_SECS {
        AwayDefaultAction::MarkBreak
    } else {
        AwayDefaultAction::KeepWork
    }
}
