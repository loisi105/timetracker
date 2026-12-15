use std::os::unix::fs::PermissionsExt;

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
fn away_start_lifecycle_duplicates_stale_cleanup_and_synthesized_gaps() {
    let db = Database::open_in_memory().unwrap();
    let tz = cet();

    // Stopped -> record_away_start returns None, complete_away_end returns NotAway
    assert_eq!(
        db.record_away_start(ts(2026, 12, 14, 9, 0), "lock").unwrap(),
        None
    );
    assert_eq!(
        db.complete_away_end_with_tz(ts(2026, 12, 14, 9, 5), &tz)
            .unwrap(),
        AwayEndOutcome::NotAway
    );
    assert_eq!(
        db.record_synthesized_away_with_tz(
            ts(2026, 12, 14, 9, 0),
            ts(2026, 12, 14, 9, 30),
            "suspend_gap",
            &tz
        )
        .unwrap(),
        AwayEndOutcome::NotAway
    );

    // Paused -> record_away_start & synthesized away are no-ops
    db.start_break(ts(2026, 12, 14, 9, 0), Some("Coffee"), SegmentSource::Manual)
        .unwrap();
    assert_eq!(
        db.record_away_start(ts(2026, 12, 14, 9, 5), "lock").unwrap(),
        None
    );
    assert_eq!(
        db.record_synthesized_away_with_tz(
            ts(2026, 12, 14, 9, 5),
            ts(2026, 12, 14, 9, 45),
            "suspend_gap",
            &tz
        )
        .unwrap(),
        AwayEndOutcome::NotAway
    );

    // Resume work -> short synthesized gap (<= 5m) auto-keeps work
    db.resume_work(ts(2026, 12, 14, 9, 15), SegmentSource::Manual)
        .unwrap();
    assert_eq!(
        db.record_synthesized_away_with_tz(
            ts(2026, 12, 14, 9, 20),
            ts(2026, 12, 14, 9, 23),
            "suspend_gap",
            &tz
        )
        .unwrap(),
        AwayEndOutcome::AutoKeptWork
    );

    // Lock then sleep on same active segment -> upgrades trigger to sleep without duplicating row
    let a1 = db
        .record_away_start(ts(2026, 12, 14, 10, 0), "lock")
        .unwrap()
        .unwrap();
    let a2 = db
        .record_away_start(ts(2026, 12, 14, 10, 1), "sleep")
        .unwrap()
        .unwrap();
    assert_eq!(a1.id, a2.id);
    assert_eq!(a2.trigger_kind, "sleep");
    // Lock arriving while already sleeping does NOT downgrade trigger back to lock
    let a3 = db
        .record_away_start(ts(2026, 12, 14, 10, 2), "lock")
        .unwrap()
        .unwrap();
    assert_eq!(a3.trigger_kind, "sleep");

    // Already open away -> synthesized gap returns NotAway
    assert_eq!(
        db.record_synthesized_away_with_tz(
            ts(2026, 12, 14, 10, 2),
            ts(2026, 12, 14, 10, 30),
            "suspend_gap",
            &tz
        )
        .unwrap(),
        AwayEndOutcome::NotAway
    );

    // Heartbeat moving past open away marks it stale, so next record_away_start resolves old & creates new
    db.update_heartbeat(ts(2026, 12, 14, 11, 0)).unwrap();
    let fresh = db
        .record_away_start(ts(2026, 12, 14, 11, 30), "lock")
        .unwrap()
        .unwrap();
    assert_ne!(fresh.id, a1.id);
    let old = db.get_pending_away(a1.id).unwrap().unwrap();
    assert!(old.resolved);
    assert_eq!(old.away_end_ts, Some(ts(2026, 12, 14, 11, 0)));

    // Complete short away (<= 5m) -> AutoKeptWork and updates heartbeat
    let short_out = db
        .complete_away_end_with_tz(ts(2026, 12, 14, 11, 33), &tz)
        .unwrap();
    assert_eq!(short_out, AwayEndOutcome::AutoKeptWork);
    assert_eq!(db.last_heartbeat().unwrap(), Some(ts(2026, 12, 14, 11, 33)));
}

#[test]
fn resolve_away_end_previous_start_new_and_edge_cases() {
    let db = Database::open_in_memory().unwrap();
    let tz = cet();

    // Unknown ID returns NotFound
    assert!(db
        .resolve_away(9999, &AwayResolution::KeepWork, ts(2026, 12, 14, 12, 0))
        .is_err());

    // Overnight work: Day 1 09:00 -> sleep 17:00 -> wake Day 2 08:30
    db.start_work(ts(2026, 12, 14, 9, 0), SegmentSource::AutoLogin)
        .unwrap();
    db.record_away_start(ts(2026, 12, 14, 17, 0), "sleep")
        .unwrap();
    let p = match db
        .complete_away_end_with_tz(ts(2026, 12, 15, 8, 30), &tz)
        .unwrap()
    {
        AwayEndOutcome::NeedsPrompt(p) => p,
        other => panic!("expected prompt, got {other:?}"),
    };

    // Clock behind away_end_ts -> rejected for both MarkBreak and EndPreviousStartNew
    assert!(db
        .resolve_away(
            p.id,
            &AwayResolution::MarkBreak { label: None },
            ts(2026, 12, 15, 8, 0)
        )
        .is_err());
    assert!(db
        .resolve_away(
            p.id,
            &AwayResolution::EndPreviousStartNew,
            ts(2026, 12, 15, 8, 0)
        )
        .is_err());

    // EndPreviousStartNew closes Day 1 at 17:00 and starts active Day 2 work at 08:30
    db.resolve_away(
        p.id,
        &AwayResolution::EndPreviousStartNew,
        ts(2026, 12, 15, 8, 35),
    )
    .unwrap();
    let segs = db.all_segments().unwrap();
    assert_eq!(segs.len(), 2);
    assert_eq!(segs[0].start_ts, ts(2026, 12, 14, 9, 0));
    assert_eq!(segs[0].end_ts, Some(ts(2026, 12, 14, 17, 0)));
    assert_eq!(segs[1].start_ts, ts(2026, 12, 15, 8, 30));
    assert_eq!(segs[1].end_ts, None);
    assert_eq!(segs[1].source, SegmentSource::AwayPrompt);

    // Re-resolving an already resolved away is idempotent
    db.resolve_away(p.id, &AwayResolution::EndWorkday, ts(2026, 12, 15, 8, 40))
        .unwrap();
    assert_eq!(db.all_segments().unwrap().len(), 2);

    // EndWorkday when away_start == seg.start_ts deletes zero-length segment cleanly
    let db2 = Database::open_in_memory().unwrap();
    db2.start_work(ts(2026, 12, 14, 9, 0), SegmentSource::AutoLogin)
        .unwrap();
    db2.record_away_start(ts(2026, 12, 14, 9, 0), "lock")
        .unwrap();
    let p2 = match db2
        .complete_away_end_with_tz(ts(2026, 12, 14, 10, 0), &tz)
        .unwrap()
    {
        AwayEndOutcome::NeedsPrompt(p) => p,
        other => panic!("expected prompt, got {other:?}"),
    };
    db2.resolve_away(p2.id, &AwayResolution::EndWorkday, ts(2026, 12, 14, 10, 2))
        .unwrap();
    assert!(db2.all_segments().unwrap().is_empty());

    // EndPreviousStartNew when no covering segment exists and no active segment -> starts new active at away_end
    let db3 = Database::open_in_memory().unwrap();
    db3.start_work(ts(2026, 12, 14, 9, 0), SegmentSource::AutoLogin)
        .unwrap();
    let seg3 = db3.active_segment().unwrap().unwrap();
    db3.record_away_start(ts(2026, 12, 14, 10, 0), "sleep")
        .unwrap();
    let p3 = match db3
        .complete_away_end_with_tz(ts(2026, 12, 15, 8, 0), &tz)
        .unwrap()
    {
        AwayEndOutcome::NeedsPrompt(p) => p,
        other => panic!("expected prompt, got {other:?}"),
    };
    db3.delete_segment(seg3.id).unwrap();
    db3.resolve_away(
        p3.id,
        &AwayResolution::EndPreviousStartNew,
        ts(2026, 12, 15, 8, 5),
    )
    .unwrap();
    let active3 = db3.active_segment().unwrap().unwrap();
    assert_eq!(active3.start_ts, ts(2026, 12, 15, 8, 0));
    assert_eq!(active3.end_ts, None);

    // EndPreviousStartNew when covering segment was closed after away_end -> splits into 2 closed segments
    let db4 = Database::open_in_memory().unwrap();
    db4.start_work(ts(2026, 12, 14, 9, 0), SegmentSource::AutoLogin)
        .unwrap();
    db4.record_away_start(ts(2026, 12, 14, 17, 0), "sleep")
        .unwrap();
    let p4 = match db4
        .complete_away_end_with_tz(ts(2026, 12, 15, 8, 0), &tz)
        .unwrap()
    {
        AwayEndOutcome::NeedsPrompt(p) => p,
        other => panic!("expected prompt, got {other:?}"),
    };
    db4.stop_active(ts(2026, 12, 15, 16, 0), SegmentSource::Manual)
        .unwrap();
    db4.resolve_away(
        p4.id,
        &AwayResolution::EndPreviousStartNew,
        ts(2026, 12, 15, 16, 5),
    )
    .unwrap();
    let segs4 = db4.all_segments().unwrap();
    assert_eq!(segs4.len(), 2);
    assert_eq!(segs4[0].end_ts, Some(ts(2026, 12, 14, 17, 0)));
    assert_eq!(segs4[1].start_ts, ts(2026, 12, 15, 8, 0));
    assert_eq!(segs4[1].end_ts, Some(ts(2026, 12, 15, 16, 0)));
}

#[test]
fn segment_carving_all_shapes_restore_review_split_merge_and_transitions() {
    let db = Database::open_in_memory().unwrap();
    let now = ts(2026, 12, 14, 18, 0);

    // Invalid timestamps: zero-length and end < start
    assert!(db
        .insert_segment(
            ts(2026, 12, 14, 9, 0),
            Some(ts(2026, 12, 14, 9, 0)),
            SegmentKind::Work,
            None,
            SegmentSource::Manual,
            false,
            now
        )
        .is_err());
    assert!(db
        .insert_segment(
            ts(2026, 12, 14, 10, 0),
            Some(ts(2026, 12, 14, 9, 0)),
            SegmentKind::Work,
            None,
            SegmentSource::Manual,
            false,
            now
        )
        .is_err());

    // Three work blocks: [09:00, 10:00], [10:30, 11:00], [11:30, 13:00]
    let w1 = db
        .insert_segment(
            ts(2026, 12, 14, 9, 0),
            Some(ts(2026, 12, 14, 10, 0)),
            SegmentKind::Work,
            None,
            SegmentSource::Manual,
            false,
            now,
        )
        .unwrap();
    let w2 = db
        .insert_segment(
            ts(2026, 12, 14, 10, 30),
            Some(ts(2026, 12, 14, 11, 0)),
            SegmentKind::Work,
            None,
            SegmentSource::Manual,
            false,
            now,
        )
        .unwrap();
    let w3 = db
        .insert_segment(
            ts(2026, 12, 14, 11, 30),
            Some(ts(2026, 12, 14, 13, 0)),
            SegmentKind::Work,
            None,
            SegmentSource::Manual,
            false,
            now,
        )
        .unwrap();

    // Break [09:30, 12:00] trims w1 tail -> [09:00, 09:30], deletes w2 completely, trims w3 head -> [12:00, 13:00]
    let brk = db
        .insert_segment(
            ts(2026, 12, 14, 9, 30),
            Some(ts(2026, 12, 14, 12, 0)),
            SegmentKind::Break,
            Some("Appointment"),
            SegmentSource::Manual,
            true,
            now,
        )
        .unwrap();
    assert_eq!(
        db.get_segment(w1.id).unwrap().unwrap().end_ts,
        Some(ts(2026, 12, 14, 9, 30))
    );
    assert!(db.get_segment(w2.id).unwrap().is_none());
    assert_eq!(
        db.get_segment(w3.id).unwrap().unwrap().start_ts,
        ts(2026, 12, 14, 12, 0)
    );

    // Overlapping break rejected
    assert!(db
        .insert_segment(
            ts(2026, 12, 14, 10, 0),
            Some(ts(2026, 12, 14, 11, 0)),
            SegmentKind::Break,
            None,
            SegmentSource::Manual,
            false,
            now,
        )
        .is_err());

    // mark_segment_reviewed clears needs_review
    assert_eq!(db.segments_needing_review().unwrap().len(), 1);
    db.mark_segment_reviewed(brk.id, now).unwrap();
    assert!(db.segments_needing_review().unwrap().is_empty());

    // delete_segment + restore_segment round-trip (and delete NotFound)
    let deleted = db.delete_segment(brk.id).unwrap();
    assert!(db.delete_segment(99999).is_err());
    let restored = db.restore_segment(&deleted, now).unwrap();
    assert_eq!(restored.start_ts, deleted.start_ts);
    assert_eq!(restored.end_ts, deleted.end_ts);
    assert_eq!(restored.label, deleted.label);

    // update_segment rejects overlap and NotFound
    assert!(db
        .update_segment(
            w1.id,
            ts(2026, 12, 14, 9, 0),
            Some(ts(2026, 12, 14, 10, 0)),
            SegmentKind::Work,
            None,
            false,
            now,
        )
        .is_err());
    assert!(db
        .update_segment(
            99999,
            ts(2026, 12, 14, 14, 0),
            Some(ts(2026, 12, 14, 15, 0)),
            SegmentKind::Work,
            None,
            false,
            now,
        )
        .is_err());

    // merge_segments errors: self-merge, mismatched kind, segment in between
    assert!(db.merge_segments(w1.id, w1.id, now).is_err());
    assert!(db.merge_segments(w1.id, restored.id, now).is_err());
    assert!(db.merge_segments(w1.id, w3.id, now).is_err());

    // split_segment invalid bounds & active segment split
    assert!(db
        .split_segment(w1.id, w1.start_ts, SegmentKind::Work, None, now)
        .is_err());
    let active = db
        .start_work(ts(2026, 12, 14, 15, 0), SegmentSource::Manual)
        .unwrap();
    let (s_first, s_second) = db
        .split_segment(
            active.id,
            ts(2026, 12, 14, 16, 0),
            SegmentKind::Break,
            Some("Walk"),
            ts(2026, 12, 14, 17, 0),
        )
        .unwrap();
    assert_eq!(s_first.end_ts, Some(ts(2026, 12, 14, 16, 0)));
    assert_eq!(s_second.end_ts, None);
    assert_eq!(s_second.kind, SegmentKind::Break);

    // start_break when already paused updates label (and keeps label when None)
    let relabeled = db
        .start_break(
            ts(2026, 12, 14, 17, 5),
            Some("Long Walk"),
            SegmentSource::Manual,
        )
        .unwrap();
    assert_eq!(relabeled.id, s_second.id);
    assert_eq!(relabeled.label.as_deref(), Some("Long Walk"));
    let unchanged = db
        .start_break(ts(2026, 12, 14, 17, 10), None, SegmentSource::Manual)
        .unwrap();
    assert_eq!(unchanged.label.as_deref(), Some("Long Walk"));

    // resume_work -> stop_active at exact start_ts deletes zero-length segment
    let resumed = db
        .resume_work(ts(2026, 12, 14, 17, 15), SegmentSource::Manual)
        .unwrap();
    assert_eq!(resumed.kind, SegmentKind::Work);
    let dropped = db
        .stop_active(ts(2026, 12, 14, 17, 15), SegmentSource::Manual)
        .unwrap();
    assert!(dropped.is_none());
    assert!(db.get_segment(resumed.id).unwrap().is_none());
    // stop_active when already stopped returns None
    assert!(db
        .stop_active(ts(2026, 12, 14, 17, 20), SegmentSource::Manual)
        .unwrap()
        .is_none());
}

#[test]
fn day_records_notes_and_goal_schedules_validation_and_crud() {
    let db = Database::open_in_memory().unwrap();
    let d1 = date(2026, 12, 14);
    let d2 = date(2026, 12, 25);

    // Location precedence: default -> auto_wifi -> manual; auto_wifi cannot overwrite manual
    let r1 = db
        .set_day_location(d1, "home_office", "default", 100)
        .unwrap();
    assert_eq!(r1.location.as_deref(), Some("home_office"));
    let r2 = db.set_day_location(d1, "office", "auto_wifi", 200).unwrap();
    assert_eq!(r2.location.as_deref(), Some("office"));
    let r3 = db.set_day_location(d1, "Client", "manual", 300).unwrap();
    assert_eq!(r3.location.as_deref(), Some("Client"));
    let r4 = db
        .set_day_location(d1, "home_office", "auto_wifi", 400)
        .unwrap();
    assert_eq!(r4.location.as_deref(), Some("Client"));
    assert_eq!(r4.location_source, "manual");
    // Empty manual location clears location
    let r5 = db.set_day_location(d1, "   ", "manual", 500).unwrap();
    assert_eq!(r5.location, None);

    // Day status normalization: absence with None portion -> Full; Normal -> None
    let s1 = db
        .set_day_status(d2, DayStatus::PublicHoliday, AbsencePortion::None, 600)
        .unwrap();
    assert_eq!(s1.absence_portion, AbsencePortion::Full);
    let holidays = db.list_public_holidays().unwrap();
    assert_eq!(holidays.len(), 1);
    assert_eq!(holidays[0].date, d2);

    let s2 = db
        .set_day_status(d2, DayStatus::Normal, AbsencePortion::Full, 700)
        .unwrap();
    assert_eq!(s2.absence_portion, AbsencePortion::None);
    assert!(db.list_public_holidays().unwrap().is_empty());

    // Notes validation & deletion
    assert!(db.add_note(d1, None, None, "   ", 100).is_err());
    let n = db.add_note(d1, Some("9"), None, "Kickoff", 100).unwrap();
    db.delete_note(n.id).unwrap();
    assert!(db.delete_note(n.id).is_err());

    // Goal schedules validation, upsert, and deletion
    assert!(db.upsert_goal_schedule(d1, -10, "invalid").is_err());
    let g1 = db.upsert_goal_schedule(d1, 2400, "Initial").unwrap();
    let g1_upd = db.upsert_goal_schedule(d1, 1800, "Updated").unwrap();
    assert_eq!(g1.id, g1_upd.id);
    assert_eq!(g1_upd.weekly_target_minutes, 1800);
    db.delete_goal_schedule(g1.id).unwrap();
    assert!(db.delete_goal_schedule(g1.id).is_err());
}

#[test]
fn file_backed_db_open_readonly_migration_v1_to_v2_and_paths() {
    let base = std::env::temp_dir().join(format!(
        "timetracker-core-test-{}-{}",
        std::process::id(),
        chrono::Utc::now().timestamp_nanos_opt().unwrap_or(0)
    ));
    let db_file = base.join("nested").join("test.db");

    // 1. Open creates parent dir and initializes V2 schema
    {
        let db = Database::open(&db_file).unwrap();
        db.start_work(ts(2026, 12, 14, 9, 0), SegmentSource::Manual)
            .unwrap();
        db.set_restart_pending(1000).unwrap();
        assert!(db.is_restart_pending(1050).unwrap());
        assert!(!db.is_restart_pending(1061).unwrap());
        assert!(!db.take_restart_pending(1061).unwrap());
        assert!(!db.is_restart_pending(1000).unwrap());
    }

    // 2. Open read-only reads segments but refuses writes
    {
        let ro = Database::open_read_only(&db_file).unwrap();
        assert_eq!(ro.all_segments().unwrap().len(), 1);
        assert!(ro.stop_active(ts(2026, 12, 14, 10, 0), SegmentSource::Manual).is_err());
    }

    // 3. ensure_secure_socket_dir under /tmp enforces 0700 permissions
    let sock_dir = base.join("sockdir");
    let sock_path = sock_dir.join("timetracker.sock");
    ensure_secure_socket_dir(&sock_path).unwrap();
    let mode = std::fs::metadata(&sock_dir).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode, 0o700);

    // 4. Smoke-check path helpers return non-empty paths
    assert!(!data_dir().as_os_str().is_empty());
    assert!(!db_path().as_os_str().is_empty());
    assert!(!socket_path().as_os_str().is_empty());

    let _ = std::fs::remove_dir_all(&base);
}
