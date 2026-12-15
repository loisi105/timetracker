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

fn base_snapshot(state: TrackerState) -> DaemonSnapshot {
    DaemonSnapshot {
        now_ts: ts(2026, 12, 14, 14, 0),
        state,
        active_segment: None,
        today_worked_secs: 4 * 3600 + 30 * 60,
        today_break_secs: 30 * 60,
        today_target_secs: 8 * 3600,
        today_credited_secs: 0,
        week_worked_secs: 20 * 3600,
        week_credited_secs: 0,
        week_target_secs: 40 * 3600,
        week_remaining_secs: 20 * 3600,
        settled_overtime_secs: 3600,
        live_overtime_secs: -2 * 3600 - 30 * 60,
        today_location: Some("home_office".to_string()),
        break_presets: vec!["Lunch".to_string(), "Coffee".to_string()],
        pending_away: Vec::new(),
        needs_review_count: 0,
    }
}

#[test]
fn waybar_payload_covers_all_states_alerts_targets_and_location() {
    // Working with remaining target & location
    let working = base_snapshot(TrackerState::Working);
    let p = build_waybar_payload(&working);
    assert_eq!(p.alt, "working");
    assert_eq!(p.class, vec!["working"]);
    assert_eq!(p.text, "󰔛 4h 30m");
    assert!(p.tooltip.contains("Status: Working"));
    assert!(p.tooltip.contains("Today: 4h 30m worked / 0h 30m break (Target: 8h 00m)"));
    assert!(p.tooltip.contains("Week: 20h 00m / 40h 00m (20h 00m left)"));
    assert!(p.tooltip.contains("Balance: +1h 00m settled · -2h 30m live"));
    assert!(p.tooltip.contains("Location: Home Office"));

    // Paused with label & needs_review_count (no pending away)
    let mut paused = base_snapshot(TrackerState::Paused);
    paused.active_segment = Some(Segment {
        id: 1,
        start_ts: ts(2026, 12, 14, 12, 0),
        end_ts: None,
        kind: SegmentKind::Break,
        label: Some("Lunch".to_string()),
        source: SegmentSource::Manual,
        needs_review: false,
        created_at: 0,
        updated_at: 0,
    });
    paused.needs_review_count = 2;
    paused.week_worked_secs = 42 * 3600;
    paused.week_remaining_secs = 0;
    let p_paused = build_waybar_payload(&paused);
    assert_eq!(p_paused.alt, "paused");
    assert_eq!(p_paused.class, vec!["paused", "review"]);
    assert_eq!(p_paused.text, "󰏤 4h 30m (Lunch) 󰋼");
    assert!(p_paused.tooltip.contains("Week: 42h 00m / 40h 00m (+2h 00m overtime)"));
    assert!(p_paused.tooltip.contains("Needs review: 2 recovered segment(s)"));

    // Away with pending_away AND needs_review_count -> attention icon wins, tooltip lists both
    let mut away = base_snapshot(TrackerState::Away);
    away.pending_away.push(PendingAway {
        id: 7,
        away_start_ts: ts(2026, 12, 14, 12, 0),
        away_end_ts: Some(ts(2026, 12, 14, 12, 30)),
        trigger_kind: "lock".to_string(),
        resolved: false,
    });
    away.needs_review_count = 1;
    away.week_target_secs = 0;
    away.today_location = None;
    let p_away = build_waybar_payload(&away);
    assert_eq!(p_away.alt, "away");
    assert_eq!(p_away.class, vec!["away", "attention"]);
    assert_eq!(p_away.text, "󰒲 4h 30m 󰀨");
    assert!(p_away.tooltip.contains("Week: 20h 00m\n"));
    assert!(!p_away.tooltip.contains("Location:"));
    assert!(p_away
        .tooltip
        .contains("Action needed: 1 unclassified away interval(s)"));
    assert!(p_away
        .tooltip
        .contains("Needs review: 1 recovered segment(s)"));

    // Stopped
    let stopped = base_snapshot(TrackerState::Stopped);
    let p_stopped = build_waybar_payload(&stopped);
    assert_eq!(p_stopped.alt, "stopped");
    assert_eq!(p_stopped.class, vec!["stopped"]);
    assert_eq!(p_stopped.text, "󰓛 4h 30m");
}

#[test]
fn noctalia_payload_covers_all_states_progress_clamping_presets_and_offline() {
    // Working: half week progress, custom presets, home office label
    let working = base_snapshot(TrackerState::Working);
    let n = build_noctalia_payload(&working);
    assert!(n.online);
    assert_eq!(n.state, TrackerState::Working);
    assert_eq!(n.state_label, "Working");
    assert_eq!(n.glyph, "clock-play");
    assert_eq!(n.color_role, "primary");
    assert_eq!(n.break_label, None);
    assert_eq!(n.text, "4h 30m");
    assert!((n.week_progress - 0.5).abs() < 1e-9);
    assert_eq!(n.location_label, "Home Office");
    assert_eq!(n.break_presets, vec!["Lunch", "Coffee"]);

    // Paused with label, overtime > target (progress clamped to 1.0), empty presets -> defaults
    let mut paused = base_snapshot(TrackerState::Paused);
    paused.active_segment = Some(Segment {
        id: 2,
        start_ts: ts(2026, 12, 14, 12, 0),
        end_ts: None,
        kind: SegmentKind::Break,
        label: Some("Coffee".to_string()),
        source: SegmentSource::Manual,
        needs_review: false,
        created_at: 0,
        updated_at: 0,
    });
    paused.week_worked_secs = 50 * 3600;
    paused.week_remaining_secs = 0;
    paused.break_presets.clear();
    paused.today_location = None;
    let np = build_noctalia_payload(&paused);
    assert_eq!(np.glyph, "clock-pause");
    assert_eq!(np.color_role, "tertiary");
    assert_eq!(np.break_label.as_deref(), Some("Coffee"));
    assert_eq!(np.week_progress, 1.0);
    assert_eq!(np.location_label, "Unspecified");
    assert_eq!(np.break_presets, AppSettings::default().break_presets);

    // Stopped with zero target -> progress 0.0
    let mut stopped = base_snapshot(TrackerState::Stopped);
    stopped.week_target_secs = 0;
    let ns = build_noctalia_payload(&stopped);
    assert_eq!(ns.glyph, "clock-stop");
    assert_eq!(ns.color_role, "on_surface_variant");
    assert_eq!(ns.week_progress, 0.0);

    // Away without pending prompt
    let away = base_snapshot(TrackerState::Away);
    let na = build_noctalia_payload(&away);
    assert_eq!(na.glyph, "clock-exclamation");
    assert_eq!(na.color_role, "secondary");

    // Pending away overrides glyph and color_role
    let mut alert = base_snapshot(TrackerState::Working);
    alert.pending_away.push(PendingAway {
        id: 1,
        away_start_ts: 100,
        away_end_ts: Some(1000),
        trigger_kind: "sleep".to_string(),
        resolved: false,
    });
    let nal = build_noctalia_payload(&alert);
    assert_eq!(nal.glyph, "alert-triangle");
    assert_eq!(nal.color_role, "error");
    assert_eq!(nal.pending_away_count, 1);

    // Offline payload
    let off = offline_noctalia_payload();
    assert!(!off.online);
    assert_eq!(off.state, TrackerState::Stopped);
    assert_eq!(off.state_label, "Offline");
    assert_eq!(off.text, "Offline");
    assert_eq!(off.glyph, "clock-stop");
    assert_eq!(off.color_role, "on_surface_variant");
    assert_eq!(off.week_progress, 0.0);
    assert_eq!(off.location_label, "Unspecified");
    assert_eq!(off.break_presets, vec!["Lunch", "Break"]);
}

#[test]
fn service_execute_command_covers_all_ipc_requests() {
    let db = Database::open_in_memory().unwrap();
    let tz = cet();
    let today = NaiveDate::from_ymd_opt(2026, 12, 14).unwrap();

    // GetSnapshot & Subscribe: non-mutating
    let snap_out =
        execute_command_with_tz(&db, &IpcRequest::GetSnapshot, ts(2026, 12, 14, 8, 0), &tz)
            .unwrap();
    assert!(!snap_out.mutated);
    assert_eq!(snap_out.message, "ok");

    let sub_out =
        execute_command_with_tz(&db, &IpcRequest::Subscribe, ts(2026, 12, 14, 8, 0), &tz).unwrap();
    assert!(!sub_out.mutated);

    // NotifyChange: mutating refresh
    let notify_out =
        execute_command_with_tz(&db, &IpcRequest::NotifyChange, ts(2026, 12, 14, 8, 0), &tz)
            .unwrap();
    assert!(notify_out.mutated);
    assert_eq!(notify_out.message, "refreshed");

    // Toggle when stopped -> starts work
    let t1 = execute_command_with_tz(
        &db,
        &IpcRequest::Toggle { label: None },
        ts(2026, 12, 14, 9, 0),
        &tz,
    )
    .unwrap();
    assert_eq!(t1.message, "started work");
    assert_eq!(db.active_segment().unwrap().unwrap().kind, SegmentKind::Work);

    // Toggle when working -> pauses with label
    let t2 = execute_command_with_tz(
        &db,
        &IpcRequest::Toggle {
            label: Some("Coffee".to_string()),
        },
        ts(2026, 12, 14, 10, 0),
        &tz,
    )
    .unwrap();
    assert_eq!(t2.message, "paused");
    let active_break = db.active_segment().unwrap().unwrap();
    assert_eq!(active_break.kind, SegmentKind::Break);
    assert_eq!(active_break.label.as_deref(), Some("Coffee"));

    // Toggle when paused -> resumes work
    let t3 = execute_command_with_tz(
        &db,
        &IpcRequest::Toggle { label: None },
        ts(2026, 12, 14, 10, 15),
        &tz,
    )
    .unwrap();
    assert_eq!(t3.message, "resumed work");
    assert_eq!(db.active_segment().unwrap().unwrap().kind, SegmentKind::Work);

    // Pause + Resume explicit commands
    let p_out = execute_command_with_tz(
        &db,
        &IpcRequest::Pause {
            label: Some("Lunch".to_string()),
        },
        ts(2026, 12, 14, 12, 0),
        &tz,
    )
    .unwrap();
    assert_eq!(p_out.message, "paused");

    let r_out =
        execute_command_with_tz(&db, &IpcRequest::Resume, ts(2026, 12, 14, 13, 0), &tz).unwrap();
    assert_eq!(r_out.message, "resumed work");

    // SetLocation (default date -> today, and explicit date)
    let loc_out = execute_command_with_tz(
        &db,
        &IpcRequest::SetLocation {
            date: None,
            location: "Büro".to_string(),
        },
        ts(2026, 12, 14, 13, 5),
        &tz,
    )
    .unwrap();
    assert!(loc_out.mutated);
    assert_eq!(
        db.get_day_record(today).unwrap().location.as_deref(),
        Some("office")
    );

    // SetDayStatus
    let st_out = execute_command_with_tz(
        &db,
        &IpcRequest::SetDayStatus {
            date: Some(NaiveDate::from_ymd_opt(2026, 12, 15).unwrap()),
            status: DayStatus::Vacation,
            portion: AbsencePortion::Half,
        },
        ts(2026, 12, 14, 13, 10),
        &tz,
    )
    .unwrap();
    assert!(st_out.message.contains("Vacation"));
    let rec_next = db
        .get_day_record(NaiveDate::from_ymd_opt(2026, 12, 15).unwrap())
        .unwrap();
    assert_eq!(rec_next.status, DayStatus::Vacation);
    assert_eq!(rec_next.absence_portion, AbsencePortion::Half);

    // AddNote
    let note_out = execute_command_with_tz(
        &db,
        &IpcRequest::AddNote {
            date: None,
            start_time: Some("14".to_string()),
            end_time: Some("1430".to_string()),
            content: "Design review".to_string(),
        },
        ts(2026, 12, 14, 13, 15),
        &tz,
    )
    .unwrap();
    assert!(note_out.message.contains("2026-12-14"));
    let notes = db.notes_in_range(today, today).unwrap();
    assert_eq!(notes.len(), 1);
    assert_eq!(notes[0].start_time.as_deref(), Some("14:00"));
    assert_eq!(notes[0].end_time.as_deref(), Some("14:30"));

    // AwayStart + Toggle while open away -> short away auto-kept (prompt_pending_id None)
    execute_command_with_tz(
        &db,
        &IpcRequest::AwayStart {
            trigger: "lock".to_string(),
        },
        ts(2026, 12, 14, 15, 0),
        &tz,
    )
    .unwrap();
    let short_toggle = execute_command_with_tz(
        &db,
        &IpcRequest::Toggle { label: None },
        ts(2026, 12, 14, 15, 3),
        &tz,
    )
    .unwrap();
    assert_eq!(short_toggle.message, "away ended");
    assert_eq!(short_toggle.prompt_pending_id, None);
    assert!(short_toggle.refresh_location);

    // Overnight away -> Toggle ends away with prompt, ResolveAway(EndPreviousStartNew) sets refresh_location
    execute_command_with_tz(
        &db,
        &IpcRequest::AwayStart {
            trigger: "sleep".to_string(),
        },
        ts(2026, 12, 14, 18, 0),
        &tz,
    )
    .unwrap();
    // PrepareRestart while open away must NOT bump heartbeat
    db.update_heartbeat(ts(2026, 12, 14, 18, 0)).unwrap();
    execute_command_with_tz(
        &db,
        &IpcRequest::PrepareRestart,
        ts(2026, 12, 14, 22, 0),
        &tz,
    )
    .unwrap();
    assert_eq!(db.last_heartbeat().unwrap(), Some(ts(2026, 12, 14, 18, 0)));
    assert!(db.take_restart_pending(ts(2026, 12, 14, 22, 0) + 10).unwrap());

    let wake_out = execute_command_with_tz(
        &db,
        &IpcRequest::AwayEnd,
        ts(2026, 12, 15, 9, 0),
        &tz,
    )
    .unwrap();
    let pid = wake_out.prompt_pending_id.expect("overnight away prompts");
    let res_out = execute_command_with_tz(
        &db,
        &IpcRequest::ResolveAway {
            pending_id: pid,
            resolution: AwayResolution::EndPreviousStartNew,
        },
        ts(2026, 12, 15, 9, 1),
        &tz,
    )
    .unwrap();
    assert!(res_out.refresh_location);
    assert!(res_out.mutated);

    // PrepareRestart when NOT away DOES bump heartbeat
    execute_command_with_tz(
        &db,
        &IpcRequest::PrepareRestart,
        ts(2026, 12, 15, 9, 30),
        &tz,
    )
    .unwrap();
    assert_eq!(db.last_heartbeat().unwrap(), Some(ts(2026, 12, 15, 9, 30)));
}
