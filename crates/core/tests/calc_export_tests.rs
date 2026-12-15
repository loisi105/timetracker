use std::str::FromStr;

use chrono::{FixedOffset, NaiveDate, TimeZone};
use timetracker_core::*;

fn cet() -> FixedOffset {
    FixedOffset::east_opt(3600).unwrap()
}

fn ts(y: i32, m: u32, d: u32, h: u32, min: u32) -> i64 {
    cet()
        .with_ymd_and_hms(y, m, d, h, min, 0)
        .single()
        .unwrap()
        .timestamp()
}

fn date(y: i32, m: u32, d: u32) -> NaiveDate {
    NaiveDate::from_ymd_opt(y, m, d).unwrap()
}

#[test]
fn days_in_month_handles_leap_centuries_december_and_invalid() {
    assert_eq!(days_in_month(2026, 1), 31);
    assert_eq!(days_in_month(2026, 2), 28);
    assert_eq!(days_in_month(2024, 2), 29);
    assert_eq!(days_in_month(1900, 2), 28);
    assert_eq!(days_in_month(2000, 2), 29);
    assert_eq!(days_in_month(2026, 4), 30);
    assert_eq!(days_in_month(2026, 12), 31);
    // Out-of-range fallback
    assert_eq!(days_in_month(2026, 0), 30);
    assert_eq!(days_in_month(2026, 13), 30);
}

#[test]
fn credited_absence_and_day_weights_cover_all_portions() {
    let target = 8 * 3600;

    // Normal workday never credits absence regardless of portion
    assert_eq!(
        credited_absence_secs(DayStatus::Normal, AbsencePortion::Full, target, 0),
        0
    );
    assert_eq!(
        absence_day_weight(DayStatus::Normal, AbsencePortion::Full, target, 0),
        0.0
    );

    // None portion
    assert_eq!(
        credited_absence_secs(DayStatus::Sick, AbsencePortion::None, target, 0),
        0
    );
    assert_eq!(
        absence_day_weight(DayStatus::Sick, AbsencePortion::None, target, 0),
        0.0
    );

    // Full & Half
    assert_eq!(
        credited_absence_secs(DayStatus::PublicHoliday, AbsencePortion::Full, target, 0),
        target
    );
    assert_eq!(
        absence_day_weight(DayStatus::PublicHoliday, AbsencePortion::Full, target, 0),
        1.0
    );
    assert_eq!(
        credited_absence_secs(DayStatus::Vacation, AbsencePortion::Half, target, 0),
        4 * 3600
    );
    assert_eq!(
        absence_day_weight(DayStatus::Vacation, AbsencePortion::Half, target, 0),
        0.5
    );

    // Remainder: partial work, overtime (clamped at 0), zero-target weekend, rounding
    assert_eq!(
        credited_absence_secs(DayStatus::Sick, AbsencePortion::Remainder, target, 2 * 3600),
        6 * 3600
    );
    assert_eq!(
        absence_day_weight(DayStatus::Sick, AbsencePortion::Remainder, target, 2 * 3600),
        0.75
    );
    assert_eq!(
        credited_absence_secs(DayStatus::Sick, AbsencePortion::Remainder, target, 9 * 3600),
        0
    );
    assert_eq!(
        absence_day_weight(DayStatus::Sick, AbsencePortion::Remainder, target, 9 * 3600),
        0.0
    );
    assert_eq!(
        credited_absence_secs(DayStatus::Sick, AbsencePortion::Remainder, 0, 0),
        0
    );
    assert_eq!(
        absence_day_weight(DayStatus::Sick, AbsencePortion::Remainder, 0, 0),
        0.5
    );
    assert_eq!(
        absence_day_weight(DayStatus::Sick, AbsencePortion::Remainder, 3 * 3600, 3600),
        0.67
    );
}

#[test]
fn should_prompt_and_default_away_action_cover_thresholds_and_midnight() {
    let tz = cet();
    let start = ts(2026, 12, 14, 12, 0);

    // Non-positive or <= 5m on same day -> no prompt
    assert!(!should_prompt_away(start, start, &tz));
    assert!(!should_prompt_away(start, start - 60, &tz));
    assert!(!should_prompt_away(start, start + 5 * 60, &tz));
    assert!(should_prompt_away(start, start + 5 * 60 + 1, &tz));

    // Default actions on same day: <= 30m KeepWork, > 30m MarkBreak
    assert_eq!(
        default_away_action(start, start + 10 * 60, &tz),
        AwayDefaultAction::KeepWork
    );
    assert_eq!(
        default_away_action(start, start + 30 * 60, &tz),
        AwayDefaultAction::KeepWork
    );
    assert_eq!(
        default_away_action(start, start + 30 * 60 + 1, &tz),
        AwayDefaultAction::MarkBreak
    );

    // Crossing midnight: even 2 minutes prompts and defaults to EndPreviousStartNew
    let late = ts(2026, 12, 14, 23, 59);
    let early = ts(2026, 12, 15, 0, 1);
    assert!(should_prompt_away(late, early, &tz));
    assert_eq!(
        default_away_action(late, early, &tz),
        AwayDefaultAction::EndPreviousStartNew
    );
}

#[test]
fn month_summary_and_to_range_summary_aggregate_absences_and_locations() {
    let db = Database::open_in_memory().unwrap();
    let tz = cet();
    db.upsert_goal_schedule(date(2026, 1, 1), 40 * 60, "Full-time")
        .unwrap();

    // Mon Feb 2: 8h work + 30m break at Office
    db.set_day_location(date(2026, 2, 2), "office", "manual", ts(2026, 2, 2, 9, 0))
        .unwrap();
    db.insert_segment(
        ts(2026, 2, 2, 9, 0),
        Some(ts(2026, 2, 2, 17, 30)),
        SegmentKind::Work,
        None,
        SegmentSource::Manual,
        false,
        ts(2026, 2, 2, 18, 0),
    )
    .unwrap();
    db.insert_segment(
        ts(2026, 2, 2, 12, 0),
        Some(ts(2026, 2, 2, 12, 30)),
        SegmentKind::Break,
        Some("Lunch"),
        SegmentSource::Manual,
        false,
        ts(2026, 2, 2, 18, 0),
    )
    .unwrap();

    // Tue Feb 3: 2h work at Home Office + Remainder Sick (credits 6h, 0.75d sick, counts as home_office)
    db.set_day_location(
        date(2026, 2, 3),
        "home_office",
        "manual",
        ts(2026, 2, 3, 9, 0),
    )
    .unwrap();
    db.set_day_status(
        date(2026, 2, 3),
        DayStatus::Sick,
        AbsencePortion::Remainder,
        ts(2026, 2, 3, 11, 0),
    )
    .unwrap();
    db.insert_segment(
        ts(2026, 2, 3, 9, 0),
        Some(ts(2026, 2, 3, 11, 0)),
        SegmentKind::Work,
        None,
        SegmentSource::Manual,
        false,
        ts(2026, 2, 3, 12, 0),
    )
    .unwrap();

    // Wed Feb 4: Half Vacation + 4h work at custom location "Client HQ"
    db.set_day_location(
        date(2026, 2, 4),
        "Client HQ",
        "manual",
        ts(2026, 2, 4, 9, 0),
    )
    .unwrap();
    db.set_day_status(
        date(2026, 2, 4),
        DayStatus::Vacation,
        AbsencePortion::Half,
        ts(2026, 2, 4, 9, 0),
    )
    .unwrap();
    db.insert_segment(
        ts(2026, 2, 4, 9, 0),
        Some(ts(2026, 2, 4, 13, 0)),
        SegmentKind::Work,
        None,
        SegmentSource::Manual,
        false,
        ts(2026, 2, 4, 14, 0),
    )
    .unwrap();

    // Thu Feb 5: Full Public Holiday with location set -> must NOT count toward location days
    db.set_day_location(date(2026, 2, 5), "office", "manual", ts(2026, 2, 5, 9, 0))
        .unwrap();
    db.set_day_status(
        date(2026, 2, 5),
        DayStatus::PublicHoliday,
        AbsencePortion::Full,
        ts(2026, 2, 5, 9, 0),
    )
    .unwrap();

    // Invalid month rejected
    assert!(db
        .month_summary_with_tz(2026, 13, ts(2026, 2, 28, 18, 0), &tz)
        .is_err());

    let ms = db
        .month_summary_with_tz(2026, 2, ts(2026, 2, 28, 18, 0), &tz)
        .unwrap();
    assert_eq!(ms.year, 2026);
    assert_eq!(ms.month, 2);
    assert_eq!(ms.days.len(), 28);
    assert_eq!(ms.worked_secs, 14 * 3600);
    assert_eq!(ms.break_secs, 30 * 60);
    // Credited: 6h sick remainder + 4h half vacation + 8h full holiday = 18h
    assert_eq!(ms.credited_secs, 18 * 3600);
    // Feb 2026 has 20 weekdays * 8h = 160h
    assert_eq!(ms.target_secs, 160 * 3600);
    assert_eq!(ms.delta_secs, (14 + 18 - 160) * 3600);
    assert!((ms.sick_days - 0.75).abs() < 1e-9);
    assert!((ms.vacation_days - 0.5).abs() < 1e-9);
    assert!((ms.public_holiday_days - 1.0).abs() < 1e-9);
    assert_eq!(ms.office_days, 1);
    assert_eq!(ms.home_office_days, 1);
    assert_eq!(ms.other_location_days, 1);

    let rs = ms.to_range_summary();
    assert_eq!(rs.title, "2026-02");
    assert_eq!(rs.start_date, date(2026, 2, 1));
    assert_eq!(rs.end_date, date(2026, 2, 28));
    assert_eq!(rs.worked_secs, ms.worked_secs);
    assert_eq!(rs.public_holiday_days, ms.public_holiday_days);
    assert_eq!(rs.other_location_days, ms.other_location_days);

    // Local-tz convenience wrappers also succeed
    let ms_local = db.month_summary(2026, 2, ts(2026, 2, 28, 18, 0)).unwrap();
    assert_eq!(ms_local.days.len(), 28);
    let range_local = db
        .range_summary(date(2026, 2, 2), date(2026, 2, 4), ts(2026, 2, 28, 18, 0))
        .unwrap();
    assert_eq!(range_local.days.len(), 3);
    assert!(db
        .range_summary_with_tz(
            date(2026, 2, 5),
            date(2026, 2, 2),
            ts(2026, 2, 28, 18, 0),
            &tz
        )
        .is_err());

    // Empty MonthSummary::to_range_summary fallback
    let empty_ms = MonthSummary {
        year: 2026,
        month: 3,
        days: Vec::new(),
        worked_secs: 0,
        break_secs: 0,
        credited_secs: 0,
        target_secs: 0,
        delta_secs: 0,
        sick_days: 0.0,
        vacation_days: 0.0,
        public_holiday_days: 0.0,
        office_days: 0,
        home_office_days: 0,
        other_location_days: 0,
    };
    let empty_rs = empty_ms.to_range_summary();
    assert_eq!(empty_rs.start_date, date(2026, 3, 1));
    assert_eq!(empty_rs.end_date, date(2026, 3, 1));
}

#[test]
fn year_stats_aggregates_months_ratios_and_handles_empty_year() {
    let db = Database::open_in_memory().unwrap();
    let tz = cet();
    db.upsert_goal_schedule(date(2024, 1, 1), 40 * 60, "FT")
        .unwrap();

    // Empty year: zero ratios (never NaN) and 366 days for leap year 2024
    let empty = db
        .year_stats_with_tz(2024, ts(2024, 12, 31, 18, 0), &tz)
        .unwrap();
    assert_eq!(empty.months.len(), 12);
    assert_eq!(
        empty.months.iter().map(|m| m.days.len()).sum::<usize>(),
        366
    );
    assert_eq!(empty.office_ratio, 0.0);
    assert_eq!(empty.home_office_ratio, 0.0);

    // Add work & absences across multiple months in 2024
    // Jan 2 (office, 8h), Jan 3 (home_office, 6h), Mar 1 (Client, 4h + half vacation),
    // Jun 3 (full sick), Dec 25 (full public holiday + office location ignored)
    let work_days = [
        (date(2024, 1, 2), "office", 9, 17),
        (date(2024, 1, 3), "home_office", 9, 15),
        (date(2024, 3, 1), "Client", 9, 13),
        (date(2024, 7, 1), "office", 8, 16),
    ];
    for (d, loc, sh, eh) in work_days {
        db.set_day_location(d, loc, "manual", ts(d.year(), d.month(), d.day(), sh, 0))
            .unwrap();
        db.insert_segment(
            ts(d.year(), d.month(), d.day(), sh, 0),
            Some(ts(d.year(), d.month(), d.day(), eh, 0)),
            SegmentKind::Work,
            None,
            SegmentSource::Manual,
            false,
            ts(2024, 12, 31, 18, 0),
        )
        .unwrap();
    }
    db.set_day_status(
        date(2024, 3, 1),
        DayStatus::Vacation,
        AbsencePortion::Half,
        ts(2024, 3, 1, 9, 0),
    )
    .unwrap();
    db.set_day_status(
        date(2024, 6, 3),
        DayStatus::Sick,
        AbsencePortion::Full,
        ts(2024, 6, 3, 9, 0),
    )
    .unwrap();
    db.set_day_location(date(2024, 12, 25), "office", "manual", ts(2024, 12, 25, 9, 0))
        .unwrap();
    db.set_day_status(
        date(2024, 12, 25),
        DayStatus::PublicHoliday,
        AbsencePortion::Full,
        ts(2024, 12, 25, 9, 0),
    )
    .unwrap();

    let ys = db
        .year_stats_with_tz(2024, ts(2024, 12, 31, 18, 0), &tz)
        .unwrap();
    assert_eq!(ys.year, 2024);
    assert_eq!(ys.worked_secs, (8 + 6 + 4 + 8) * 3600);
    assert_eq!(ys.credited_secs, (4 + 8 + 8) * 3600);
    assert_eq!(ys.delta_secs, ys.worked_secs + ys.credited_secs - ys.target_secs);
    assert!((ys.sick_days - 1.0).abs() < 1e-9);
    assert!((ys.vacation_days - 0.5).abs() < 1e-9);
    assert!((ys.public_holiday_days - 1.0).abs() < 1e-9);
    // 2 office, 1 home_office, 1 other => ratios 0.5 and 0.25
    assert_eq!(ys.office_days, 2);
    assert_eq!(ys.home_office_days, 1);
    assert_eq!(ys.other_location_days, 1);
    assert!((ys.office_ratio - 0.5).abs() < 1e-9);
    assert!((ys.home_office_ratio - 0.25).abs() < 1e-9);

    // Local-tz wrapper
    let ys_local = db.year_stats(2024, ts(2024, 12, 31, 18, 0)).unwrap();
    assert_eq!(ys_local.months.len(), 12);
}

use chrono::Datelike;

#[test]
fn rolling_balance_edge_cases_earliest_activity_and_cached_snapshot() {
    let db = Database::open_in_memory().unwrap();
    let tz = cet();
    db.upsert_goal_schedule(date(2026, 12, 1), 40 * 60, "FT")
        .unwrap();

    // Empty DB -> earliest activity is None, rolling balance returns initial balance
    assert_eq!(db.earliest_activity_date(&tz).unwrap(), None);
    let mut settings = db.get_settings().unwrap();
    settings.initial_balance_minutes = 90;
    db.save_settings(&settings).unwrap();
    assert_eq!(
        db.rolling_balance_with_tz(date(2026, 12, 15), ts(2026, 12, 15, 12, 0), &tz)
            .unwrap(),
        (90 * 60, 90 * 60)
    );

    // balance_start_date in the future -> returns initial balance untouched
    settings.balance_start_date = Some(date(2026, 12, 20));
    db.save_settings(&settings).unwrap();
    assert_eq!(
        db.rolling_balance_with_tz(date(2026, 12, 15), ts(2026, 12, 15, 12, 0), &tz)
            .unwrap(),
        (90 * 60, 90 * 60)
    );
    assert_eq!(
        compute_rolling_balance(
            None,
            date(2026, 12, 15),
            120,
            &[],
            &std::collections::HashMap::new(),
            &[],
            ts(2026, 12, 15, 12, 0),
            &tz,
        ),
        (120, 120)
    );

    // Absence earlier than first segment -> earliest_activity_date picks the min
    db.set_day_status(
        date(2026, 12, 10),
        DayStatus::Sick,
        AbsencePortion::Full,
        ts(2026, 12, 10, 9, 0),
    )
    .unwrap();
    assert_eq!(
        db.earliest_activity_date(&tz).unwrap(),
        Some(date(2026, 12, 10))
    );
    db.insert_segment(
        ts(2026, 12, 14, 9, 0),
        Some(ts(2026, 12, 14, 17, 0)),
        SegmentKind::Work,
        None,
        SegmentSource::Manual,
        false,
        ts(2026, 12, 14, 18, 0),
    )
    .unwrap();
    assert_eq!(
        db.earliest_activity_date(&tz).unwrap(),
        Some(date(2026, 12, 10))
    );

    // Cached snapshot uses cached settled + today's delta
    let snap = db
        .build_snapshot_cached_with_tz(ts(2026, 12, 15, 12, 0), Some(3600), &tz)
        .unwrap();
    assert_eq!(snap.state, TrackerState::Stopped);
    assert_eq!(snap.settled_overtime_secs, 3600);
    // Today (Tue Dec 15) has 0 worked vs 8h target => -8h delta => live = +1h - 8h = -7h
    assert_eq!(snap.live_overtime_secs, -7 * 3600);

    // Local-tz query wrappers
    let _ = db.day_summary(date(2026, 12, 14), ts(2026, 12, 14, 18, 0)).unwrap();
    let _ = db
        .week_summary(date(2026, 12, 14), ts(2026, 12, 14, 18, 0))
        .unwrap();
    let _ = db.build_snapshot(ts(2026, 12, 15, 12, 0)).unwrap();
}

#[test]
fn html_monthly_exports_escape_content_and_format_all_elements() {
    let db = Database::open_in_memory().unwrap();
    let tz = cet();
    db.upsert_goal_schedule(date(2026, 12, 1), 40 * 60, "FT")
        .unwrap();

    // Mon Dec 14: 9h worked, 1 labeled break + 1 unlabeled break, custom XSS location & notes
    let d1 = date(2026, 12, 14);
    db.set_day_location(d1, "Lab & <Dev> \"A\"", "manual", ts(2026, 12, 14, 8, 0))
        .unwrap();
    db.insert_segment(
        ts(2026, 12, 14, 8, 0),
        Some(ts(2026, 12, 14, 18, 0)),
        SegmentKind::Work,
        None,
        SegmentSource::Manual,
        false,
        ts(2026, 12, 14, 18, 30),
    )
    .unwrap();
    db.insert_segment(
        ts(2026, 12, 14, 12, 0),
        Some(ts(2026, 12, 14, 12, 30)),
        SegmentKind::Break,
        Some("Lunch & <Tea>"),
        SegmentSource::Manual,
        false,
        ts(2026, 12, 14, 18, 30),
    )
    .unwrap();
    db.insert_segment(
        ts(2026, 12, 14, 15, 0),
        Some(ts(2026, 12, 14, 15, 30)),
        SegmentKind::Break,
        None,
        SegmentSource::Manual,
        false,
        ts(2026, 12, 14, 18, 30),
    )
    .unwrap();
    db.set_day_note(d1, "Line 1 <script>\nLine 2 & \"quote\"", ts(2026, 12, 14, 18, 30))
        .unwrap();
    db.add_note(d1, Some("10:00"), None, "Standup", ts(2026, 12, 14, 18, 30))
        .unwrap();
    db.add_note(d1, None, None, "Untimed note", ts(2026, 12, 14, 18, 30))
        .unwrap();

    // Tue Dec 15: Public holiday + negative-formula note to test all CSV formula prefixes
    let d2 = date(2026, 12, 15);
    db.set_day_status(
        d2,
        DayStatus::PublicHoliday,
        AbsencePortion::Full,
        ts(2026, 12, 15, 9, 0),
    )
    .unwrap();
    db.set_day_note(d2, "+SUM(A1:A2), \"quoted\"", ts(2026, 12, 15, 9, 0))
        .unwrap();

    // Wed Dec 16: Empty workday (negative delta)
    let ms = db
        .month_summary_with_tz(2026, 12, ts(2026, 12, 31, 18, 0), &tz)
        .unwrap();

    let html = export_month_html_with_tz(&ms, &tz);
    assert!(html.contains("<!DOCTYPE html>"));
    assert!(html.contains("<title>Timesheet 2026-12</title>"));
    assert!(!html.contains("<script>"));
    assert!(html.contains("&lt;script&gt;"));
    assert!(html.contains("Lab &amp; &lt;Dev&gt; &quot;A&quot;"));
    assert!(html.contains("12:00-12:30 Lunch &amp; &lt;Tea&gt; (0h 30m)"));
    assert!(html.contains("15:00-15:30 (0h 30m)"));
    assert!(html.contains("10:00 Standup"));
    assert!(html.contains("Untimed note"));
    assert!(html.contains("<br>"));
    assert!(html.contains("<span class=\"badge public_holiday\">Public Holiday (full)</span>"));
    assert!(html.contains("class=\"mono pos\">+1h 00m</td>"));
    assert!(html.contains("class=\"mono neg\">-8h 00m</td>"));

    // Monthly CSV & Markdown exports + local-tz wrappers
    let csv = export_month_csv_with_tz(&ms, &tz);
    assert!(csv.contains("\"'+SUM(A1:A2), \"\"quoted\"\"\""));
    assert!(csv.contains("2026-12-16,Wed,normal,none,,,,0,0h 00m,0,,480,0,-480,"));

    let md = export_month_markdown_with_tz(&ms, &tz);
    assert!(md.contains("# Timesheet — 2026-12"));
    assert!(md.contains("Public Holiday (full)"));

    let range = ms.to_range_summary();
    assert!(!export_range_csv(&range).is_empty());
    assert!(!export_month_csv(&ms).is_empty());
    assert!(!export_range_markdown(&range).is_empty());
    assert!(!export_month_markdown(&ms).is_empty());
    assert!(!export_range_html(&range).is_empty());
    assert!(!export_month_html(&ms).is_empty());
}

#[test]
fn json_import_rejects_corrupt_end_before_start_multiple_open_and_open_before_closed() {
    let db = Database::open_in_memory().unwrap();
    let baseline = export_json_backup(&db).unwrap();

    // 1. end_ts < start_ts
    let mut bad1: serde_json::Value = serde_json::from_str(&baseline).unwrap();
    bad1["segments"] = serde_json::json!([{
        "id": 1, "start_ts": 2000, "end_ts": 1000,
        "kind": "work", "label": null, "source": "manual",
        "needs_review": false, "created_at": 0, "updated_at": 0
    }]);
    assert!(import_json_backup(&db, &bad1.to_string()).is_err());

    // 2. Two open segments
    let mut bad2: serde_json::Value = serde_json::from_str(&baseline).unwrap();
    bad2["segments"] = serde_json::json!([
        {
            "id": 1, "start_ts": 1000, "end_ts": null,
            "kind": "work", "label": null, "source": "manual",
            "needs_review": false, "created_at": 0, "updated_at": 0
        },
        {
            "id": 2, "start_ts": 2000, "end_ts": null,
            "kind": "work", "label": null, "source": "manual",
            "needs_review": false, "created_at": 0, "updated_at": 0
        }
    ]);
    assert!(import_json_backup(&db, &bad2.to_string()).is_err());

    // 3. Open segment before a later closed segment
    let mut bad3: serde_json::Value = serde_json::from_str(&baseline).unwrap();
    bad3["segments"] = serde_json::json!([
        {
            "id": 1, "start_ts": 1000, "end_ts": null,
            "kind": "work", "label": null, "source": "manual",
            "needs_review": false, "created_at": 0, "updated_at": 0
        },
        {
            "id": 2, "start_ts": 2000, "end_ts": 3000,
            "kind": "work", "label": null, "source": "manual",
            "needs_review": false, "created_at": 0, "updated_at": 0
        }
    ]);
    assert!(import_json_backup(&db, &bad3.to_string()).is_err());

    // 4. Valid backup with pending_away + day_records restores faithfully
    db.start_work(ts(2026, 12, 14, 9, 0), SegmentSource::Manual)
        .unwrap();
    db.record_away_start(ts(2026, 12, 14, 12, 0), "lock")
        .unwrap();
    db.set_day_location(
        date(2026, 12, 14),
        "office",
        "manual",
        ts(2026, 12, 14, 9, 0),
    )
    .unwrap();
    let full_backup = export_json_backup(&db).unwrap();
    let db2 = Database::open_in_memory().unwrap();
    import_json_backup(&db2, &full_backup).unwrap();
    assert_eq!(db2.all_pending_away().unwrap().len(), 1);
    assert_eq!(
        db2.get_day_record(date(2026, 12, 14))
            .unwrap()
            .location
            .as_deref(),
        Some("office")
    );
}

#[test]
fn model_enum_conversions_labels_and_duration_formatters() {
    // SegmentKind
    assert_eq!(format!("{}", SegmentKind::Work), "work");
    assert_eq!(format!("{}", SegmentKind::Break), "break");
    assert_eq!(SegmentKind::from_str("work").unwrap(), SegmentKind::Work);
    assert_eq!(SegmentKind::from_str("break").unwrap(), SegmentKind::Break);
    assert!(SegmentKind::from_str("other").is_err());

    // SegmentSource
    for (s, expected) in [
        ("auto_login", SegmentSource::AutoLogin),
        ("manual", SegmentSource::Manual),
        ("away_prompt", SegmentSource::AwayPrompt),
        ("shutdown", SegmentSource::Shutdown),
        ("heartbeat_recovery", SegmentSource::HeartbeatRecovery),
    ] {
        assert_eq!(SegmentSource::from_str(s).unwrap(), expected);
        assert_eq!(expected.as_str(), s);
    }
    assert!(SegmentSource::from_str("unknown").is_err());

    // DayStatus
    assert_eq!(DayStatus::Normal.display_label(), "Workday");
    assert_eq!(DayStatus::Sick.display_label(), "Sick");
    assert_eq!(DayStatus::Vacation.display_label(), "Vacation");
    assert_eq!(DayStatus::PublicHoliday.display_label(), "Public Holiday");
    assert_eq!(DayStatus::from_str("workday").unwrap(), DayStatus::Normal);
    assert_eq!(DayStatus::from_str("KRANK").unwrap(), DayStatus::Sick);
    assert_eq!(DayStatus::from_str("urlaub").unwrap(), DayStatus::Vacation);
    assert_eq!(
        DayStatus::from_str("Feiertag").unwrap(),
        DayStatus::PublicHoliday
    );
    assert!(DayStatus::from_str("nope").is_err());

    // AbsencePortion
    assert_eq!(AbsencePortion::None.display_label(), "None");
    assert_eq!(AbsencePortion::Full.display_label(), "Full Day");
    assert_eq!(AbsencePortion::Half.display_label(), "Half Day");
    assert_eq!(AbsencePortion::Remainder.display_label(), "Remainder of Day");
    assert_eq!(
        AbsencePortion::from_str("rest").unwrap(),
        AbsencePortion::Remainder
    );
    assert_eq!(
        AbsencePortion::from_str("full").unwrap(),
        AbsencePortion::Full
    );
    assert_eq!(
        AbsencePortion::from_str("half").unwrap(),
        AbsencePortion::Half
    );
    assert_eq!(
        AbsencePortion::from_str("none").unwrap(),
        AbsencePortion::None
    );
    assert!(AbsencePortion::from_str("quarter").is_err());

    // TrackerState
    assert_eq!(TrackerState::Working.display_label(), "Working");
    assert_eq!(TrackerState::Paused.display_label(), "Paused");
    assert_eq!(TrackerState::Stopped.display_label(), "Stopped");
    assert_eq!(TrackerState::Away.display_label(), "Away");

    // Location helpers
    assert_eq!(location_display_label("home_office"), "Home Office");
    assert_eq!(location_display_label("home"), "Home Office");
    assert_eq!(location_display_label("office"), "Office");
    assert_eq!(location_display_label(""), "Unspecified");
    assert_eq!(location_display_label("coworking"), "Coworking");

    assert_eq!(normalize_location(" Home Office "), "home_office");
    assert_eq!(normalize_location("remote"), "home_office");
    assert_eq!(normalize_location("Büro"), "office");
    assert_eq!(normalize_location("buero"), "office");
    assert_eq!(normalize_location("  Client Site  "), "Client Site");

    // Duration formatters
    assert_eq!(format_duration_hm(0), "0h 00m");
    assert_eq!(format_duration_hm(29), "0h 00m");
    assert_eq!(format_duration_hm(30), "0h 01m");
    assert_eq!(format_duration_hm(-3660), "-1h 01m");

    assert_eq!(format_duration_hms(0), "00:00:00");
    assert_eq!(format_duration_hms(3661), "01:01:01");
    assert_eq!(format_duration_hms(-65), "-00:01:05");

    assert_eq!(format_signed_hm(0), "+0h 00m");
    assert_eq!(format_signed_hm(5400), "+1h 30m");
    assert_eq!(format_signed_hm(-5400), "-1h 30m");
}
