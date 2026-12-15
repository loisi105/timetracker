use chrono::{FixedOffset, NaiveDate, TimeZone};
use chrono_tz::America::Havana;
use chrono_tz::Europe::Berlin;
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

#[test]
fn effective_dated_goals_and_midweek_transition() {
    let db = Database::open_in_memory().unwrap();
    db.upsert_goal_schedule(
        NaiveDate::from_ymd_opt(2026, 12, 1).unwrap(),
        15 * 60,
        "Part-time",
    )
    .unwrap();
    // Wednesday transition: Mon/Tue = 3h, Wed/Thu/Fri = 8h => 30h total
    db.upsert_goal_schedule(
        NaiveDate::from_ymd_opt(2027, 3, 3).unwrap(),
        40 * 60,
        "Full-time",
    )
    .unwrap();

    let schedules = db.list_goal_schedules().unwrap();
    assert_eq!(
        daily_target_secs(NaiveDate::from_ymd_opt(2026, 11, 30).unwrap(), &schedules),
        0
    );
    assert_eq!(
        daily_target_secs(NaiveDate::from_ymd_opt(2026, 12, 14).unwrap(), &schedules),
        3 * 3600
    );
    assert_eq!(
        daily_target_secs(NaiveDate::from_ymd_opt(2026, 12, 19).unwrap(), &schedules),
        0
    );

    let week = db
        .week_summary_with_tz(
            NaiveDate::from_ymd_opt(2027, 3, 3).unwrap(),
            ts(2027, 3, 5, 17, 0),
            &cet(),
        )
        .unwrap();
    assert_eq!(week.target_secs, (3 + 3 + 8 + 8 + 8) * 3600);
}

#[test]
fn retroactive_break_carves_work_and_prevents_double_counting() {
    let db = Database::open_in_memory().unwrap();
    // Worked 09:00–17:00 (8h) and forgot to pause for 12:00–13:00 Lunch
    db.insert_segment(
        ts(2026, 12, 14, 9, 0),
        Some(ts(2026, 12, 14, 17, 0)),
        SegmentKind::Work,
        None,
        SegmentSource::Manual,
        false,
        ts(2026, 12, 14, 17, 0),
    )
    .unwrap();

    // Insert forgotten 12:00–13:00 Lunch break
    db.insert_segment(
        ts(2026, 12, 14, 12, 0),
        Some(ts(2026, 12, 14, 13, 0)),
        SegmentKind::Break,
        Some("Lunch"),
        SegmentSource::Manual,
        false,
        ts(2026, 12, 14, 17, 5),
    )
    .unwrap();

    let day = db
        .day_summary_with_tz(
            NaiveDate::from_ymd_opt(2026, 12, 14).unwrap(),
            ts(2026, 12, 14, 18, 0),
            &cet(),
        )
        .unwrap();
    // Worked MUST be 7h (not 8h!) and break MUST be 1h -> 8h total span, zero double-counting!
    assert_eq!(day.worked_secs, 7 * 3600);
    assert_eq!(day.break_secs, 3600);
    assert_eq!(day.work_slices.len(), 2);
    assert_eq!(day.break_slices.len(), 1);
    assert_eq!(day.break_slices[0].label.as_deref(), Some("Lunch"));
}

#[test]
fn enforces_single_active_segment_and_rejects_invalid_overlaps() {
    let db = Database::open_in_memory().unwrap();
    db.start_work(ts(2026, 12, 14, 9, 0), SegmentSource::AutoLogin)
        .unwrap();

    // Second open segment must be rejected
    let dup = db.insert_segment(
        ts(2026, 12, 14, 10, 0),
        None,
        SegmentKind::Work,
        None,
        SegmentSource::Manual,
        false,
        ts(2026, 12, 14, 10, 0),
    );
    assert!(dup.is_err());

    // Stop active, add a later closed segment, then try adding an earlier open segment -> rejected
    db.stop_active(ts(2026, 12, 14, 12, 0), SegmentSource::Manual)
        .unwrap();
    let earlier_open = db.insert_segment(
        ts(2026, 12, 14, 8, 0),
        None,
        SegmentKind::Work,
        None,
        SegmentSource::Manual,
        false,
        ts(2026, 12, 14, 12, 5),
    );
    assert!(earlier_open.is_err());

    // Overlapping work segment must be rejected
    let overlap_work = db.insert_segment(
        ts(2026, 12, 14, 11, 0),
        Some(ts(2026, 12, 14, 13, 0)),
        SegmentKind::Work,
        None,
        SegmentSource::Manual,
        false,
        ts(2026, 12, 14, 13, 0),
    );
    assert!(overlap_work.is_err());
}

#[test]
fn split_and_merge_segments_round_trip() {
    let db = Database::open_in_memory().unwrap();
    let seg = db
        .insert_segment(
            ts(2026, 12, 14, 9, 0),
            Some(ts(2026, 12, 14, 13, 0)),
            SegmentKind::Work,
            None,
            SegmentSource::Manual,
            false,
            ts(2026, 12, 14, 13, 0),
        )
        .unwrap();

    let (a, b) = db
        .split_segment(
            seg.id,
            ts(2026, 12, 14, 11, 0),
            SegmentKind::Work,
            None,
            ts(2026, 12, 14, 13, 5),
        )
        .unwrap();
    assert_eq!(a.end_ts, Some(ts(2026, 12, 14, 11, 0)));
    assert_eq!(b.start_ts, ts(2026, 12, 14, 11, 0));

    let merged = db
        .merge_segments(a.id, b.id, ts(2026, 12, 14, 13, 10))
        .unwrap();
    assert_eq!(merged.start_ts, ts(2026, 12, 14, 9, 0));
    assert_eq!(merged.end_ts, Some(ts(2026, 12, 14, 13, 0)));
}

#[test]
fn end_workday_refused_if_later_work_exists_after_decide_later() {
    let db = Database::open_in_memory().unwrap();
    let tz = cet();

    db.start_work(ts(2026, 12, 14, 9, 0), SegmentSource::AutoLogin)
        .unwrap();
    db.record_away_start(ts(2026, 12, 14, 12, 0), "lock")
        .unwrap();
    let p = match db
        .complete_away_end_with_tz(ts(2026, 12, 14, 12, 45), &tz)
        .unwrap()
    {
        AwayEndOutcome::NeedsPrompt(p) => p,
        other => panic!("expected prompt, got {other:?}"),
    };

    // User clicks "Decide Later", continues working until 17:00, then tries "End Workday"
    let err = db.resolve_away(p.id, &AwayResolution::EndWorkday, ts(2026, 12, 14, 17, 0));
    assert!(
        err.is_err(),
        "EndWorkday must not silently delete 12:45–17:00 work"
    );

    // Resolving as MarkBreak preserves both morning & afternoon work cleanly
    db.resolve_away(
        p.id,
        &AwayResolution::MarkBreak {
            label: Some("Lunch".to_string()),
        },
        ts(2026, 12, 14, 17, 0),
    )
    .unwrap();
    let day = db
        .day_summary_with_tz(
            NaiveDate::from_ymd_opt(2026, 12, 14).unwrap(),
            ts(2026, 12, 14, 17, 0),
            &tz,
        )
        .unwrap();
    assert_eq!(day.worked_secs, (3 * 3600) + (4 * 3600 + 15 * 60));
    assert_eq!(day.break_secs, 45 * 60);
}

#[test]
fn crash_during_break_recovers_exact_break_duration() {
    let db = Database::open_in_memory().unwrap();
    db.start_work(ts(2026, 12, 14, 9, 0), SegmentSource::AutoLogin)
        .unwrap();
    db.start_break(
        ts(2026, 12, 14, 12, 0),
        Some("Lunch"),
        SegmentSource::Manual,
    )
    .unwrap();
    db.update_heartbeat(ts(2026, 12, 14, 12, 35)).unwrap();

    let recovered = db
        .recover_unclosed_on_startup(ts(2026, 12, 14, 14, 0))
        .unwrap()
        .expect("should recover open break");
    assert_eq!(recovered.kind, SegmentKind::Break);
    assert_eq!(recovered.label.as_deref(), Some("Lunch"));
    assert_eq!(recovered.end_ts, Some(ts(2026, 12, 14, 12, 35)));
    assert!(recovered.needs_review);
}

#[test]
fn real_dst_transitions_berlin_and_midnight_havana() {
    let db = Database::open_in_memory().unwrap();

    // Europe/Berlin spring forward on 2026-03-29 (02:00 -> 03:00, 23h day)
    let start_spring = Berlin
        .with_ymd_and_hms(2026, 3, 29, 1, 30, 0)
        .single()
        .unwrap()
        .timestamp();
    let end_spring = Berlin
        .with_ymd_and_hms(2026, 3, 29, 3, 30, 0)
        .single()
        .unwrap()
        .timestamp();
    // Actual elapsed real time is 1 hour (01:30..02:00 + 03:00..03:30)
    assert_eq!(end_spring - start_spring, 3600);
    db.insert_segment(
        start_spring,
        Some(end_spring),
        SegmentKind::Work,
        None,
        SegmentSource::Manual,
        false,
        end_spring,
    )
    .unwrap();
    let spring_day = db
        .day_summary_with_tz(
            NaiveDate::from_ymd_opt(2026, 3, 29).unwrap(),
            end_spring,
            &Berlin,
        )
        .unwrap();
    assert_eq!(spring_day.worked_secs, 3600);

    // Europe/Berlin fall back on 2026-10-25 (03:00 -> 02:00, 25h day)
    let start_fall = Berlin
        .with_ymd_and_hms(2026, 10, 25, 1, 30, 0)
        .earliest()
        .unwrap()
        .timestamp();
    let end_fall = Berlin
        .with_ymd_and_hms(2026, 10, 25, 3, 30, 0)
        .latest()
        .unwrap()
        .timestamp();
    // Actual elapsed real time is 3 hours
    assert_eq!(end_fall - start_fall, 3 * 3600);
    db.insert_segment(
        start_fall,
        Some(end_fall),
        SegmentKind::Work,
        None,
        SegmentSource::Manual,
        false,
        end_fall,
    )
    .unwrap();
    let fall_day = db
        .day_summary_with_tz(
            NaiveDate::from_ymd_opt(2026, 10, 25).unwrap(),
            end_fall,
            &Berlin,
        )
        .unwrap();
    assert_eq!(fall_day.worked_secs, 3 * 3600);

    // America/Havana DST spring-forward AT MIDNIGHT (2026-03-08 00:00 does not exist!)
    let (havana_start, havana_end) =
        local_day_bounds(NaiveDate::from_ymd_opt(2026, 3, 8).unwrap(), &Havana);
    assert!(havana_end > havana_start);
    assert_eq!(havana_end - havana_start, 23 * 3600);

    // Segment spanning Havana midnight DST jump must split cleanly with zero duplication
    let h_seg = Segment {
        id: 99,
        start_ts: havana_start - 1800,
        end_ts: Some(havana_start + 1800),
        kind: SegmentKind::Work,
        label: None,
        source: SegmentSource::Manual,
        needs_review: false,
        created_at: 0,
        updated_at: 0,
    };
    let slices = split_segment_by_local_day(&h_seg, havana_start + 1800, &Havana);
    assert_eq!(slices.len(), 2);
    assert_eq!(slices[0].duration_secs + slices[1].duration_secs, 3600);
}

#[test]
fn export_sanitization_custom_range_and_lossless_json_roundtrip() {
    let db = Database::open_in_memory().unwrap();
    let d = NaiveDate::from_ymd_opt(2026, 12, 14).unwrap();
    db.upsert_goal_schedule(NaiveDate::from_ymd_opt(2026, 12, 1).unwrap(), 40 * 60, "FT")
        .unwrap();
    db.start_work(ts(2026, 12, 14, 9, 0), SegmentSource::AutoLogin)
        .unwrap();
    db.stop_active(ts(2026, 12, 14, 17, 0), SegmentSource::Manual)
        .unwrap();
    db.set_day_note(d, "=CMD('calc')\nLine 2 | pipe", ts(2026, 12, 14, 17, 0))
        .unwrap();

    // Note time validation
    assert!(db
        .add_note(d, Some("99:99"), None, "Bad time", ts(2026, 12, 14, 17, 0))
        .is_err());
    db.add_note(
        d,
        Some("10:00"),
        Some("11:00"),
        "Valid sync",
        ts(2026, 12, 14, 17, 0),
    )
    .unwrap();

    // Invalid trigger rejected
    assert!(db
        .record_away_start(ts(2026, 12, 14, 17, 5), "evil_trigger")
        .is_err());

    let range = db
        .range_summary_with_tz(
            d,
            NaiveDate::from_ymd_opt(2026, 12, 16).unwrap(),
            ts(2026, 12, 16, 18, 0),
            &cet(),
        )
        .unwrap();
    assert_eq!(range.days.len(), 3);

    let csv = export_range_csv_with_tz(&range, &cet());
    // Leading '=' neutralized with single quote
    assert!(csv.contains("'=CMD('calc')"));

    let md = export_range_markdown_with_tz(&range, &cet());
    // Multi-line note and pipe safely escaped so table never breaks
    assert!(md.contains("<br>"));
    assert!(md.contains("\\|"));

    // Lossless JSON backup & restore into fresh DB
    let backup = export_json_backup(&db).unwrap();
    let db2 = Database::open_in_memory().unwrap();
    import_json_backup(&db2, &backup).unwrap();

    assert_eq!(
        db2.all_segments().unwrap().len(),
        db.all_segments().unwrap().len()
    );
    assert_eq!(
        db2.all_notes().unwrap().len(),
        db.all_notes().unwrap().len()
    );
    assert_eq!(db2.list_goal_schedules().unwrap().len(), 1);
    assert_eq!(
        db2.all_audit_logs().unwrap().len(),
        db.all_audit_logs().unwrap().len()
    );
}

#[test]
fn absences_and_rolling_overtime_math() {
    let db = Database::open_in_memory().unwrap();
    db.upsert_goal_schedule(NaiveDate::from_ymd_opt(2026, 12, 1).unwrap(), 40 * 60, "")
        .unwrap();
    let mut settings = db.get_settings().unwrap();
    settings.balance_start_date = Some(NaiveDate::from_ymd_opt(2026, 12, 14).unwrap());
    settings.initial_balance_minutes = 60;
    db.save_settings(&settings).unwrap();

    // Mon: 9h (+1h)
    db.start_work(ts(2026, 12, 14, 8, 0), SegmentSource::AutoLogin)
        .unwrap();
    db.stop_active(ts(2026, 12, 14, 17, 0), SegmentSource::Manual)
        .unwrap();

    // Tue: Full sick (0 delta)
    db.set_day_status(
        NaiveDate::from_ymd_opt(2026, 12, 15).unwrap(),
        DayStatus::Sick,
        AbsencePortion::Full,
        ts(2026, 12, 15, 9, 0),
    )
    .unwrap();

    // Wed: Half vacation + 3h work (-1h delta)
    db.set_day_status(
        NaiveDate::from_ymd_opt(2026, 12, 16).unwrap(),
        DayStatus::Vacation,
        AbsencePortion::Half,
        ts(2026, 12, 16, 9, 0),
    )
    .unwrap();
    db.start_work(ts(2026, 12, 16, 9, 0), SegmentSource::AutoLogin)
        .unwrap();
    db.stop_active(ts(2026, 12, 16, 12, 0), SegmentSource::Manual)
        .unwrap();

    // Thu (today): 2h worked so far
    db.start_work(ts(2026, 12, 17, 9, 0), SegmentSource::AutoLogin)
        .unwrap();

    let (settled, live) = db
        .rolling_balance_with_tz(
            NaiveDate::from_ymd_opt(2026, 12, 17).unwrap(),
            ts(2026, 12, 17, 11, 0),
            &cet(),
        )
        .unwrap();
    assert_eq!(settled, 3600);
    assert_eq!(live, -5 * 3600);
}

#[test]
fn away_resolution_rejects_overlap_after_manual_break_h1() {
    let db = Database::open_in_memory().unwrap();
    let tz = cet();
    let day_date = NaiveDate::from_ymd_opt(2026, 12, 14).unwrap();

    // Work starts 08:00, lock 12:00, unlock 13:00 -> user clicks "Decide Later"
    db.start_work(ts(2026, 12, 14, 8, 0), SegmentSource::AutoLogin)
        .unwrap();
    db.record_away_start(ts(2026, 12, 14, 12, 0), "lock")
        .unwrap();
    let pending = match db
        .complete_away_end_with_tz(ts(2026, 12, 14, 13, 0), &tz)
        .unwrap()
    {
        AwayEndOutcome::NeedsPrompt(p) => p,
        other => panic!("expected prompt, got {other:?}"),
    };

    // User manually inserts Break 12:10–12:40 while away prompt is still pending
    db.insert_segment(
        ts(2026, 12, 14, 12, 10),
        Some(ts(2026, 12, 14, 12, 40)),
        SegmentKind::Break,
        Some("Lunch"),
        SegmentSource::Manual,
        false,
        ts(2026, 12, 14, 13, 5),
    )
    .unwrap();

    // Resolving pending away [12:00, 13:00] as MarkBreak OR EndPreviousStartNew MUST fail
    assert!(db
        .resolve_away(
            pending.id,
            &AwayResolution::MarkBreak {
                label: Some("Away".to_string()),
            },
            ts(2026, 12, 14, 13, 10),
        )
        .is_err());
    assert!(db
        .resolve_away(
            pending.id,
            &AwayResolution::EndPreviousStartNew,
            ts(2026, 12, 14, 13, 10),
        )
        .is_err());

    // Totals must have ZERO double counting: 08:00–12:10 (4h10m) + 12:40–13:10 (30m) = 4h40m work, 30m break
    let summary = db
        .day_summary_with_tz(day_date, ts(2026, 12, 14, 13, 10), &tz)
        .unwrap();
    assert_eq!(summary.worked_secs, 4 * 3600 + 40 * 60);
    assert_eq!(summary.break_secs, 30 * 60);
}

#[test]
fn manual_stop_and_next_day_start_clear_stale_away_h2() {
    let db = Database::open_in_memory().unwrap();
    let tz = cet();
    let day1 = NaiveDate::from_ymd_opt(2026, 12, 14).unwrap();
    let day2 = NaiveDate::from_ymd_opt(2026, 12, 15).unwrap();

    // Day 1: work 08:00, lock 12:00 (missed unlock), `tt stop` at 17:00
    execute_command_with_tz(&db, &IpcRequest::StartWork, ts(2026, 12, 14, 8, 0), &tz).unwrap();
    execute_command_with_tz(
        &db,
        &IpcRequest::AwayStart {
            trigger: "lock".to_string(),
        },
        ts(2026, 12, 14, 12, 0),
        &tz,
    )
    .unwrap();
    execute_command_with_tz(&db, &IpcRequest::Stop, ts(2026, 12, 14, 17, 0), &tz).unwrap();

    // Day 2: `tt start` at 08:00 -> state must be Working, NOT Away
    execute_command_with_tz(&db, &IpcRequest::StartWork, ts(2026, 12, 15, 8, 0), &tz).unwrap();
    let snap = db
        .build_snapshot_with_tz(ts(2026, 12, 15, 8, 5), &tz)
        .unwrap();
    assert_eq!(snap.state, TrackerState::Working);

    // Day 2: lock 12:00, unlock 12:10 -> prompt MUST only span Day 2 12:00–12:10
    execute_command_with_tz(
        &db,
        &IpcRequest::AwayStart {
            trigger: "lock".to_string(),
        },
        ts(2026, 12, 15, 12, 0),
        &tz,
    )
    .unwrap();
    let end_out =
        execute_command_with_tz(&db, &IpcRequest::AwayEnd, ts(2026, 12, 15, 12, 10), &tz).unwrap();
    let day2_prompt_id = end_out.prompt_pending_id.expect("10m lock must prompt");
    let day2_prompt = db.get_pending_away(day2_prompt_id).unwrap().unwrap();
    assert_eq!(day2_prompt.away_start_ts, ts(2026, 12, 15, 12, 0));
    assert_eq!(day2_prompt.away_end_ts, Some(ts(2026, 12, 15, 12, 10)));

    // Resolving Day 2 prompt as MarkBreak must leave Day 1 untouched (9h) and only carve 10m from Day 2
    db.resolve_away(
        day2_prompt_id,
        &AwayResolution::MarkBreak {
            label: Some("Coffee".to_string()),
        },
        ts(2026, 12, 15, 12, 11),
    )
    .unwrap();

    let s1 = db
        .day_summary_with_tz(day1, ts(2026, 12, 15, 13, 0), &tz)
        .unwrap();
    let s2 = db
        .day_summary_with_tz(day2, ts(2026, 12, 15, 13, 0), &tz)
        .unwrap();
    assert_eq!(s1.worked_secs, 9 * 3600);
    assert_eq!(s1.break_secs, 0);
    assert_eq!(s2.worked_secs, 4 * 3600 + 50 * 60);
    assert_eq!(s2.break_secs, 10 * 60);
}

#[test]
fn direct_db_stop_active_closes_open_away_row() {
    let db = Database::open_in_memory().unwrap();
    let tz = cet();
    db.start_work(ts(2026, 12, 14, 8, 0), SegmentSource::AutoLogin)
        .unwrap();
    db.record_away_start(ts(2026, 12, 14, 12, 0), "lock")
        .unwrap();
    db.stop_active(ts(2026, 12, 14, 17, 0), SegmentSource::Manual)
        .unwrap();
    assert!(db.active_open_away().unwrap().is_none());

    db.start_work(ts(2026, 12, 15, 8, 0), SegmentSource::Manual)
        .unwrap();
    let snap = db
        .build_snapshot_with_tz(ts(2026, 12, 15, 8, 5), &tz)
        .unwrap();
    assert_eq!(snap.state, TrackerState::Working);
}

#[test]
fn future_break_is_rejected_without_inflating_active_work_h3() {
    let db = Database::open_in_memory().unwrap();
    let tz = cet();
    let day = NaiveDate::from_ymd_opt(2026, 12, 14).unwrap();

    db.start_work(ts(2026, 12, 14, 7, 0), SegmentSource::AutoLogin)
        .unwrap();

    // At 08:00, attempting to add a future planned lunch break 12:00–13:00 MUST fail
    let res = db.insert_segment(
        ts(2026, 12, 14, 12, 0),
        Some(ts(2026, 12, 14, 13, 0)),
        SegmentKind::Break,
        Some("Planned Lunch"),
        SegmentSource::Manual,
        false,
        ts(2026, 12, 14, 8, 0),
    );
    assert!(res.is_err());

    // Stopping at 08:30 must record exact 1.5h worked and zero future/zero-length segments
    db.stop_active(ts(2026, 12, 14, 8, 30), SegmentSource::Manual)
        .unwrap();
    let summary = db
        .day_summary_with_tz(day, ts(2026, 12, 14, 8, 30), &tz)
        .unwrap();
    assert_eq!(summary.worked_secs, 90 * 60);
    assert_eq!(summary.break_secs, 0);
    assert_eq!(db.all_segments().unwrap().len(), 1);
}

#[test]
fn start_work_and_break_reject_later_segments_and_backward_clock_m1() {
    let db = Database::open_in_memory().unwrap();

    // Closed work 14:00–15:00 exists
    db.insert_segment(
        ts(2026, 12, 14, 14, 0),
        Some(ts(2026, 12, 14, 15, 0)),
        SegmentKind::Work,
        None,
        SegmentSource::Manual,
        false,
        ts(2026, 12, 14, 15, 0),
    )
    .unwrap();

    // Starting an open segment at 10:00 (before the 14:00–15:00 segment) MUST fail
    assert!(db
        .start_work(ts(2026, 12, 14, 10, 0), SegmentSource::Manual)
        .is_err());
    assert!(db
        .start_break(
            ts(2026, 12, 14, 10, 0),
            Some("Break"),
            SegmentSource::Manual
        )
        .is_err());

    // Starting at 16:00 succeeds, then backward clock stop_active(15:30) MUST fail
    db.start_work(ts(2026, 12, 14, 16, 0), SegmentSource::Manual)
        .unwrap();
    assert!(db
        .stop_active(ts(2026, 12, 14, 15, 30), SegmentSource::Manual)
        .is_err());
}

#[test]
fn lossless_json_import_preserves_ids_and_rejects_overlaps() {
    let db = Database::open_in_memory().unwrap();
    let s1 = db
        .insert_segment(
            ts(2026, 12, 14, 8, 0),
            Some(ts(2026, 12, 14, 9, 0)),
            SegmentKind::Work,
            None,
            SegmentSource::Manual,
            false,
            ts(2026, 12, 14, 9, 0),
        )
        .unwrap();
    let s2 = db
        .insert_segment(
            ts(2026, 12, 14, 10, 0),
            Some(ts(2026, 12, 14, 12, 0)),
            SegmentKind::Work,
            None,
            SegmentSource::Manual,
            false,
            ts(2026, 12, 14, 12, 0),
        )
        .unwrap();
    // Delete s1 so s2 has an ID gap (id = 2)
    db.delete_segment(s1.id).unwrap();

    let backup = export_json_backup(&db).unwrap();
    let db2 = Database::open_in_memory().unwrap();
    import_json_backup(&db2, &backup).unwrap();

    let restored = db2.all_segments().unwrap();
    assert_eq!(restored.len(), 1);
    assert_eq!(restored[0].id, s2.id);

    // Corrupt backup with overlapping segments MUST be rejected atomically
    let mut bad: serde_json::Value = serde_json::from_str(&backup).unwrap();
    bad["segments"] = serde_json::json!([
        {
            "id": 10, "start_ts": ts(2026, 12, 14, 9, 0), "end_ts": ts(2026, 12, 14, 11, 0),
            "kind": "work", "label": null, "source": "manual", "needs_review": false,
            "created_at": 0, "updated_at": 0
        },
        {
            "id": 11, "start_ts": ts(2026, 12, 14, 10, 0), "end_ts": ts(2026, 12, 14, 12, 0),
            "kind": "work", "label": null, "source": "manual", "needs_review": false,
            "created_at": 0, "updated_at": 0
        }
    ]);
    assert!(import_json_backup(&db2, &bad.to_string()).is_err());
    // Original restored data must remain intact after failed import
    assert_eq!(db2.all_segments().unwrap()[0].id, s2.id);

    // L-1: importing a backup with last_heartbeat_ts: null MUST clear an existing heartbeat
    db2.update_heartbeat(ts(2026, 12, 14, 15, 0)).unwrap();
    assert!(db2.last_heartbeat().unwrap().is_some());
    let mut null_hb: serde_json::Value = serde_json::from_str(&backup).unwrap();
    null_hb["last_heartbeat_ts"] = serde_json::Value::Null;
    import_json_backup(&db2, &null_hb.to_string()).unwrap();
    assert_eq!(db2.last_heartbeat().unwrap(), None);
}

#[test]
fn recovery_drops_immediate_autologin_crash_but_preserves_offline_manual_start_ma() {
    // 1. Immediate crash (<= 5s) right after AutoLogin before first heartbeat -> dropped cleanly
    let db = Database::open_in_memory().unwrap();
    let start = ts(2026, 12, 14, 9, 0);
    db.start_work(start, SegmentSource::AutoLogin).unwrap();
    let recovered = db.recover_unclosed_on_startup(start + 3).unwrap();
    assert!(recovered.is_none());
    assert!(db.all_segments().unwrap().is_empty());

    // 2. Offline Manual start 2 hours earlier (no daemon heartbeat) -> NEVER deleted, flagged for review
    let db2 = Database::open_in_memory().unwrap();
    db2.start_work(start, SegmentSource::Manual).unwrap();
    let recovered2 = db2
        .recover_unclosed_on_startup(start + 7200)
        .unwrap()
        .expect("offline manual segment must be preserved for review");
    assert_eq!(recovered2.start_ts, start);
    assert_eq!(recovered2.end_ts, Some(start + 1));
    assert!(recovered2.needs_review);
    assert_eq!(recovered2.source, SegmentSource::HeartbeatRecovery);

    // 3. Manual start younger than 5 seconds -> still preserved (NOT dropped like AutoLogin!)
    let db3 = Database::open_in_memory().unwrap();
    db3.start_work(start, SegmentSource::Manual).unwrap();
    let recovered3 = db3
        .recover_unclosed_on_startup(start + 3)
        .unwrap()
        .expect("manual start <5s old must still be preserved for review");
    assert_eq!(recovered3.start_ts, start);
    assert_eq!(recovered3.end_ts, Some(start + 1));
    assert!(recovered3.needs_review);

    // 4. Backward clock (now < start) with heartbeat > start -> left untouched (never negative length)
    let db4 = Database::open_in_memory().unwrap();
    db4.start_work(start, SegmentSource::AutoLogin).unwrap();
    db4.update_heartbeat(start + 1800).unwrap();
    assert!(db4
        .recover_unclosed_on_startup(start - 600)
        .unwrap()
        .is_none());
    let still_open = db4
        .active_segment()
        .unwrap()
        .expect("segment must remain untouched on clock skew");
    assert_eq!(still_open.start_ts, start);
    assert_eq!(still_open.end_ts, None);

    // 5. Backward clock (now < start) with NO later heartbeat on AutoLogin -> left untouched (NOT deleted!)
    let db5 = Database::open_in_memory().unwrap();
    db5.start_work(start, SegmentSource::AutoLogin).unwrap();
    assert!(db5
        .recover_unclosed_on_startup(start - 600)
        .unwrap()
        .is_none());
    assert!(db5.active_segment().unwrap().is_some());
}

#[test]
fn atomic_away_close_rolls_back_when_segment_transition_fails_l3() {
    let db = Database::open_in_memory().unwrap();
    let tz = cet();

    db.start_work(ts(2026, 12, 14, 9, 0), SegmentSource::AutoLogin)
        .unwrap();
    db.record_away_start(ts(2026, 12, 14, 10, 0), "lock")
        .unwrap();

    // Backward clock causes Stop to fail; the open away MUST roll back and stay open atomically
    let res = execute_command_with_tz(&db, &IpcRequest::Stop, ts(2026, 12, 14, 8, 30), &tz);
    assert!(res.is_err());
    assert!(
        db.active_open_away().unwrap().is_some(),
        "failed transition must roll back away closure in the same transaction"
    );
}

#[test]
fn end_workday_allowed_after_shutdown_and_next_day_start_l4() {
    let db = Database::open_in_memory().unwrap();
    let tz = cet();
    let day1 = NaiveDate::from_ymd_opt(2026, 12, 14).unwrap();
    let day2 = NaiveDate::from_ymd_opt(2026, 12, 15).unwrap();

    // Day 1: work 08:00, lock 12:00, shutdown 14:00
    db.start_work(ts(2026, 12, 14, 8, 0), SegmentSource::AutoLogin)
        .unwrap();
    db.record_away_start(ts(2026, 12, 14, 12, 0), "lock")
        .unwrap();
    let (_, away_out) = db
        .stop_active_with_away_tz(ts(2026, 12, 14, 14, 0), SegmentSource::Shutdown, &tz)
        .unwrap();
    let pending = match away_out {
        AwayEndOutcome::NeedsPrompt(p) => p,
        other => panic!("expected prompt, got {other:?}"),
    };

    // Day 2: auto-start work at 08:00
    db.start_work(ts(2026, 12, 15, 8, 0), SegmentSource::AutoLogin)
        .unwrap();

    // EndWorkday MUST be allowed because truncating Day 1's closed 08:00–14:00 to 12:00 touches nothing on Day 2
    assert!(!db
        .has_later_work_after_away(&pending, ts(2026, 12, 15, 8, 5))
        .unwrap());
    db.resolve_away(
        pending.id,
        &AwayResolution::EndWorkday,
        ts(2026, 12, 15, 8, 5),
    )
    .unwrap();

    let s1 = db
        .day_summary_with_tz(day1, ts(2026, 12, 15, 9, 0), &tz)
        .unwrap();
    let s2 = db
        .day_summary_with_tz(day2, ts(2026, 12, 15, 9, 0), &tz)
        .unwrap();
    assert_eq!(s1.worked_secs, 4 * 3600);
    assert_eq!(s2.worked_secs, 3600);
}

#[test]
fn parse_hm_flexible_accepts_short_forms() {
    let ok = |s: &str| parse_hm_flexible(s).map(|t| t.format("%H:%M").to_string());
    assert_eq!(ok("13").as_deref(), Some("13:00"));
    assert_eq!(ok("1300").as_deref(), Some("13:00"));
    assert_eq!(ok("9").as_deref(), Some("09:00"));
    assert_eq!(ok("930").as_deref(), Some("09:30"));
    assert_eq!(ok("0930").as_deref(), Some("09:30"));
    assert_eq!(ok("13:00").as_deref(), Some("13:00"));
    assert_eq!(ok("9:05").as_deref(), Some("09:05"));
    assert_eq!(ok("13.30").as_deref(), Some("13:30"));
    assert_eq!(ok(" 1745 ").as_deref(), Some("17:45"));
    assert_eq!(ok("0").as_deref(), Some("00:00"));
    for bad in [
        "", "24", "2400", "1360", "12345", "abc", "13:", ":30", "1:2", "-1", "13:00x",
    ] {
        assert_eq!(ok(bad), None, "{bad:?} should be rejected");
    }
}

#[test]
fn note_times_accept_short_forms() {
    let db = Database::open_in_memory().unwrap();
    let date = NaiveDate::from_ymd_opt(2026, 12, 15).unwrap();
    let note = db
        .add_note(date, Some("10"), Some("1130"), "Sync", 0)
        .unwrap();
    assert_eq!(note.start_time.as_deref(), Some("10:00"));
    assert_eq!(note.end_time.as_deref(), Some("11:30"));
}

#[test]
fn end_time_may_be_up_to_15_minutes_in_the_future() {
    let db = Database::open_in_memory().unwrap();
    let now = ts(2026, 12, 15, 12, 0);
    let ins = |start: i64, end: i64| {
        db.insert_segment(
            start,
            Some(end),
            SegmentKind::Work,
            None,
            SegmentSource::Manual,
            false,
            now,
        )
    };

    // exactly 15 min ahead is allowed
    let seg = ins(ts(2026, 12, 15, 11, 0), now + 15 * 60).unwrap();
    // 15 min + 1 s ahead is rejected (fresh DB so no overlap is involved)
    let db2 = Database::open_in_memory().unwrap();
    let err = db2
        .insert_segment(
            ts(2026, 12, 15, 11, 0),
            Some(now + 15 * 60 + 1),
            SegmentKind::Work,
            None,
            SegmentSource::Manual,
            false,
            now,
        )
        .unwrap_err();
    assert!(err.to_string().contains("future"), "{err}");

    // editing to a near-future end works too
    db.update_segment(
        seg.id,
        seg.start_ts,
        Some(now + 10 * 60),
        SegmentKind::Work,
        None,
        false,
        now,
    )
    .unwrap();

    // start time in the future is still rejected
    assert!(ins(now + 60, now + 5 * 60).is_err());
}
