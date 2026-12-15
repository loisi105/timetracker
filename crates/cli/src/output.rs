use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use anyhow::Result;
use chrono::{Datelike, Local, NaiveDate, Utc};
use clap::ValueEnum;
use timetracker_core::{
    db_path, export_json_backup, export_month_csv, export_month_html, export_month_markdown,
    export_range_csv, export_range_html, export_range_markdown, format_duration_hm,
    format_signed_hm, import_json_backup, location_display_label, socket_path, DaemonSnapshot,
    Database, IpcRequest,
};

use crate::client::send_request_to;

#[derive(Clone, Copy, ValueEnum)]
pub enum ExportFormat {
    Csv,
    Md,
    Html,
    Json,
}

pub fn format_status(snap: &DaemonSnapshot, online: bool) -> String {
    let mut out = String::new();
    let label = snap
        .active_segment
        .as_ref()
        .and_then(|s| s.label.as_deref())
        .map(|l| format!(" ({l})"))
        .unwrap_or_default();

    let state_txt = if online {
        format!("{}{}", snap.state.display_label(), label)
    } else {
        "Offline (timetrackerd not running)".to_string()
    };

    let _ = writeln!(out, "State:    {state_txt}");
    let _ = writeln!(
        out,
        "Today:    {} worked | {} break | target {}",
        format_duration_hm(snap.today_worked_secs),
        format_duration_hm(snap.today_break_secs),
        format_duration_hm(snap.today_target_secs),
    );
    let week_eff = snap.week_worked_secs + snap.week_credited_secs;
    let _ = writeln!(
        out,
        "Week:     {} / {} (remaining {})",
        format_duration_hm(week_eff),
        format_duration_hm(snap.week_target_secs),
        format_duration_hm(snap.week_remaining_secs),
    );
    let _ = writeln!(
        out,
        "Overtime: {} settled | {} live",
        format_signed_hm(snap.settled_overtime_secs),
        format_signed_hm(snap.live_overtime_secs),
    );
    if let Some(loc) = snap.today_location.as_deref() {
        let _ = writeln!(out, "Location: {}", location_display_label(loc));
    }
    if !snap.pending_away.is_empty() {
        let _ = writeln!(
            out,
            "Pending:  {} away prompt(s) awaiting classification",
            snap.pending_away.len()
        );
    }
    if snap.needs_review_count > 0 {
        let _ = writeln!(
            out,
            "Review:   {} crash-recovered segment(s) need review",
            snap.needs_review_count
        );
    }
    out
}

pub fn print_status(snap: &DaemonSnapshot, online: bool) {
    print!("{}", format_status(snap, online));
}

pub fn render_export(
    db: &Database,
    format: ExportFormat,
    month: Option<&str>,
    from: Option<NaiveDate>,
    to: Option<NaiveDate>,
    now_ts: i64,
) -> Result<String> {
    let content = match format {
        ExportFormat::Json => export_json_backup(db)?,
        _ if from.is_some() || to.is_some() => {
            let today = Local::now().date_naive();
            let start = from.unwrap_or(today);
            let end = to.unwrap_or(today);
            let range = db.range_summary(start, end, now_ts)?;
            match format {
                ExportFormat::Csv => export_range_csv(&range),
                ExportFormat::Md => export_range_markdown(&range),
                ExportFormat::Html => export_range_html(&range),
                ExportFormat::Json => unreachable!(),
            }
        }
        _ => {
            let (year, m) = parse_year_month(month)?;
            let ms = db.month_summary(year, m, now_ts)?;
            match format {
                ExportFormat::Csv => export_month_csv(&ms),
                ExportFormat::Md => export_month_markdown(&ms),
                ExportFormat::Html => export_month_html(&ms),
                ExportFormat::Json => unreachable!(),
            }
        }
    };
    Ok(content)
}

pub fn run_export(
    format: ExportFormat,
    month: Option<&str>,
    from: Option<NaiveDate>,
    to: Option<NaiveDate>,
    out: Option<PathBuf>,
) -> Result<()> {
    run_export_from_db_path(&db_path(), format, month, from, to, out)
}

fn run_export_from_db_path(
    db_file: &Path,
    format: ExportFormat,
    month: Option<&str>,
    from: Option<NaiveDate>,
    to: Option<NaiveDate>,
    out: Option<PathBuf>,
) -> Result<()> {
    let db = Database::open_read_only(db_file)?;
    let content = render_export(&db, format, month, from, to, Utc::now().timestamp())?;

    if let Some(path) = out {
        std::fs::write(&path, content)?;
        eprintln!("Exported to {}", path.display());
    } else {
        print!("{content}");
    }
    Ok(())
}

pub async fn run_import(file: PathBuf) -> Result<()> {
    run_import_into(&db_path(), &socket_path(), &file).await
}

async fn run_import_into(db_file: &Path, sock: &Path, file: &Path) -> Result<()> {
    let raw = std::fs::read_to_string(file)?;
    let db = Database::open(db_file)?;
    import_json_backup(&db, &raw)?;
    let _ = send_request_to(sock, IpcRequest::NotifyChange).await;
    println!("Restored backup from {}", file.display());
    Ok(())
}

fn parse_year_month(raw: Option<&str>) -> Result<(i32, u32)> {
    let Some(s) = raw else {
        let today = Local::now().date_naive();
        return Ok((today.year(), today.month()));
    };
    let parts: Vec<&str> = s.split('-').collect();
    if parts.len() != 2 {
        anyhow::bail!("month must be in YYYY-MM format");
    }
    let y: i32 = parts[0].parse()?;
    let m: u32 = parts[1].parse()?;
    if !(1..=12).contains(&m) {
        anyhow::bail!("month must be between 01 and 12");
    }
    Ok((y, m))
}

#[cfg(test)]
mod tests {
    use super::*;
    use timetracker_core::{PendingAway, Segment, SegmentKind, SegmentSource, TrackerState};

    fn sample_snapshot() -> DaemonSnapshot {
        DaemonSnapshot {
            now_ts: 1_700_000_000,
            state: TrackerState::Paused,
            active_segment: Some(Segment {
                id: 1,
                start_ts: 1_700_000_000,
                end_ts: None,
                kind: SegmentKind::Break,
                label: Some("Lunch".to_string()),
                source: SegmentSource::Manual,
                needs_review: false,
                created_at: 0,
                updated_at: 0,
            }),
            today_worked_secs: 3 * 3600,
            today_break_secs: 30 * 60,
            today_target_secs: 8 * 3600,
            today_credited_secs: 0,
            week_worked_secs: 15 * 3600,
            week_credited_secs: 4 * 3600,
            week_target_secs: 40 * 3600,
            week_remaining_secs: 21 * 3600,
            settled_overtime_secs: 3600,
            live_overtime_secs: -4 * 3600,
            today_location: Some("office".to_string()),
            break_presets: vec!["Lunch".to_string()],
            pending_away: vec![PendingAway {
                id: 4,
                away_start_ts: 100,
                away_end_ts: Some(1000),
                trigger_kind: "lock".to_string(),
                resolved: false,
            }],
            needs_review_count: 2,
        }
    }

    #[test]
    fn format_status_renders_online_and_offline_details() {
        let snap = sample_snapshot();
        let online = format_status(&snap, true);
        assert!(online.contains("State:    Paused (Lunch)"));
        assert!(online.contains("Today:    3h 00m worked | 0h 30m break | target 8h 00m"));
        assert!(online.contains("Week:     19h 00m / 40h 00m (remaining 21h 00m)"));
        assert!(online.contains("Overtime: +1h 00m settled | -4h 00m live"));
        assert!(online.contains("Location: Office"));
        assert!(online.contains("Pending:  1 away prompt(s) awaiting classification"));
        assert!(online.contains("Review:   2 crash-recovered segment(s) need review"));

        let offline = format_status(&snap, false);
        assert!(offline.contains("State:    Offline (timetrackerd not running)"));
    }

    #[test]
    fn parse_year_month_validates_format_and_bounds() {
        assert_eq!(parse_year_month(Some("2026-03")).unwrap(), (2026, 3));
        assert_eq!(parse_year_month(Some("2026-12")).unwrap(), (2026, 12));
        let (y, m) = parse_year_month(None).unwrap();
        let today = Local::now().date_naive();
        assert_eq!((y, m), (today.year(), today.month()));

        assert!(parse_year_month(Some("2026")).is_err());
        assert!(parse_year_month(Some("2026-00")).is_err());
        assert!(parse_year_month(Some("2026-13")).is_err());
        assert!(parse_year_month(Some("abcd-05")).is_err());
    }

    #[tokio::test]
    async fn export_all_formats_and_roundtrip_import_via_files() {
        let dir = std::env::temp_dir().join(format!(
            "tt-cli-export-test-{}-{}",
            std::process::id(),
            Utc::now().timestamp_nanos_opt().unwrap_or(0)
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let db_src = dir.join("src.db");
        let db_dst = dir.join("dst.db");
        let json_out = dir.join("backup.json");
        let csv_out = dir.join("out.csv");

        let now = Utc::now().timestamp();
        {
            let db = Database::open(&db_src).unwrap();
            db.upsert_goal_schedule(
                NaiveDate::from_ymd_opt(2026, 1, 1).unwrap(),
                40 * 60,
                "FT",
            )
            .unwrap();
            db.start_work(now - 3600, SegmentSource::Manual).unwrap();
            db.stop_active(now - 1800, SegmentSource::Manual).unwrap();

            // Monthly exports (csv, md, html)
            assert!(render_export(&db, ExportFormat::Csv, Some("2026-12"), None, None, now)
                .unwrap()
                .starts_with("date,weekday,"));
            assert!(render_export(&db, ExportFormat::Md, Some("2026-12"), None, None, now)
                .unwrap()
                .contains("# Timesheet — 2026-12"));
            assert!(render_export(&db, ExportFormat::Html, Some("2026-12"), None, None, now)
                .unwrap()
                .contains("<title>Timesheet 2026-12</title>"));

            // Custom range exports (csv, md, html)
            let d1 = NaiveDate::from_ymd_opt(2026, 12, 14).unwrap();
            let d2 = NaiveDate::from_ymd_opt(2026, 12, 15).unwrap();
            assert!(render_export(&db, ExportFormat::Csv, None, Some(d1), Some(d2), now)
                .unwrap()
                .contains("2026-12-14"));
            assert!(render_export(&db, ExportFormat::Md, None, Some(d1), Some(d2), now)
                .unwrap()
                .contains("2026-12-14 to 2026-12-15"));
            assert!(render_export(&db, ExportFormat::Html, None, Some(d1), Some(d2), now)
                .unwrap()
                .contains("2026-12-14 to 2026-12-15"));
        }

        // Write CSV & JSON via run_export_from_db_path, then restore JSON via run_import_into
        run_export_from_db_path(
            &db_src,
            ExportFormat::Csv,
            Some("2026-12"),
            None,
            None,
            Some(csv_out.clone()),
        )
        .unwrap();
        assert!(std::fs::read_to_string(&csv_out).unwrap().contains("2026-12-01"));

        run_export_from_db_path(
            &db_src,
            ExportFormat::Json,
            None,
            None,
            None,
            Some(json_out.clone()),
        )
        .unwrap();
        run_import_into(&db_dst, &dir.join("no.sock"), &json_out)
            .await
            .unwrap();

        let restored_db = Database::open_read_only(&db_dst).unwrap();
        assert_eq!(restored_db.all_segments().unwrap().len(), 1);
        assert_eq!(restored_db.list_goal_schedules().unwrap().len(), 1);

        let _ = std::fs::remove_dir_all(&dir);
    }
}
