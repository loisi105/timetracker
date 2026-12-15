use chrono::{Local, TimeZone, Utc};
use rusqlite::params;
use serde::{Deserialize, Serialize};

use crate::calc::{DaySummary, MonthSummary, RangeSummary};
use crate::db::tx::ImmediateTx;
use crate::db::Database;
use crate::error::Result;
use crate::model::{
    format_duration_hm, format_signed_hm, location_display_label, AppSettings, AuditEntry,
    DayRecord, DayStatus, GoalSchedule, Note, PendingAway, Segment,
};

fn fmt_hm<Tz: TimeZone>(ts: i64, tz: &Tz) -> String {
    Utc.timestamp_opt(ts, 0)
        .single()
        .map(|dt| dt.with_timezone(tz).time().format("%H:%M").to_string())
        .unwrap_or_default()
}

fn format_breaks_detail<Tz: TimeZone>(day: &DaySummary, tz: &Tz) -> String {
    day.break_slices
        .iter()
        .map(|b| {
            let start = fmt_hm(b.start_ts, tz);
            let end = fmt_hm(b.end_ts, tz);
            let dur = format_duration_hm(b.duration_secs);
            match b.label.as_deref() {
                Some(lbl) if !lbl.is_empty() => format!("{start}-{end} {lbl} ({dur})"),
                _ => format!("{start}-{end} ({dur})"),
            }
        })
        .collect::<Vec<_>>()
        .join("; ")
}

fn format_notes_detail(day: &DaySummary) -> String {
    let mut parts = Vec::new();
    if !day.day_note.trim().is_empty() {
        parts.push(day.day_note.trim().to_string());
    }
    for n in &day.notes {
        let prefix = match (&n.start_time, &n.end_time) {
            (Some(s), Some(e)) => format!("{s}-{e} "),
            (Some(s), None) => format!("{s} "),
            _ => String::new(),
        };
        parts.push(format!("{prefix}{}", n.content.trim()));
    }
    parts.join("; ")
}

/// Neutralizes CSV spreadsheet formula injection (leading `=`, `+`, `-`, `@`, `\t`, `\r`)
/// and RFC-4180 quotes values containing commas, quotes, or newlines.
fn csv_escape_text(s: &str) -> String {
    let neutralized = if s.starts_with(['=', '+', '-', '@', '\t', '\r']) {
        format!("'{s}")
    } else {
        s.to_string()
    };
    if neutralized.contains(',')
        || neutralized.contains('"')
        || neutralized.contains('\n')
        || neutralized.contains('\r')
    {
        format!("\"{}\"", neutralized.replace('"', "\"\""))
    } else {
        neutralized
    }
}

fn md_escape_cell(s: &str) -> String {
    s.replace("\r\n", "<br>")
        .replace(['\n', '\r'], "<br>")
        .replace('|', "\\|")
}

fn html_escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

pub fn export_range_csv_with_tz<Tz: TimeZone>(range: &RangeSummary, tz: &Tz) -> String {
    let mut out = String::from(
        "date,weekday,status,portion,location,first_start,last_end,worked_minutes,worked_hm,break_minutes,breaks_detail,target_minutes,credited_minutes,delta_minutes,notes\n",
    );

    for d in &range.days {
        let start = d
            .first_start_ts
            .map(|ts| fmt_hm(ts, tz))
            .unwrap_or_default();
        let end = d.last_end_ts.map(|ts| fmt_hm(ts, tz)).unwrap_or_default();
        let breaks = format_breaks_detail(d, tz);
        let notes = format_notes_detail(d);
        let loc = d
            .location
            .as_deref()
            .map(location_display_label)
            .unwrap_or_default();

        let row = [
            d.date.format("%Y-%m-%d").to_string(),
            d.date.format("%a").to_string(),
            d.status.as_str().to_string(),
            d.absence_portion.as_str().to_string(),
            csv_escape_text(&loc),
            start,
            end,
            ((d.worked_secs + 30) / 60).to_string(),
            format_duration_hm(d.worked_secs),
            ((d.break_secs + 30) / 60).to_string(),
            csv_escape_text(&breaks),
            ((d.target_secs + 30) / 60).to_string(),
            ((d.credited_secs + 30) / 60).to_string(),
            ((d.delta_secs + if d.delta_secs >= 0 { 30 } else { -30 }) / 60).to_string(),
            csv_escape_text(&notes),
        ]
        .join(",");

        out.push_str(&row);
        out.push('\n');
    }

    out
}

pub fn export_range_csv(range: &RangeSummary) -> String {
    export_range_csv_with_tz(range, &Local)
}

pub fn export_month_csv_with_tz<Tz: TimeZone>(month: &MonthSummary, tz: &Tz) -> String {
    export_range_csv_with_tz(&month.to_range_summary(), tz)
}

pub fn export_month_csv(month: &MonthSummary) -> String {
    export_month_csv_with_tz(month, &Local)
}

pub fn export_range_markdown_with_tz<Tz: TimeZone>(range: &RangeSummary, tz: &Tz) -> String {
    let mut out = format!("# Timesheet — {}\n\n", range.title);
    out.push_str("## Summary\n\n");
    out.push_str(&format!(
        "- **Worked:** {}\n",
        format_duration_hm(range.worked_secs)
    ));
    out.push_str(&format!(
        "- **Credited Absence:** {}\n",
        format_duration_hm(range.credited_secs)
    ));
    out.push_str(&format!(
        "- **Target:** {}\n",
        format_duration_hm(range.target_secs)
    ));
    out.push_str(&format!(
        "- **Delta:** {}\n",
        format_signed_hm(range.delta_secs)
    ));
    out.push_str(&format!(
        "- **Absences:** Sick {:.1}d · Vacation {:.1}d · Public Holiday {:.1}d\n",
        range.sick_days, range.vacation_days, range.public_holiday_days
    ));
    out.push_str(&format!(
        "- **Location:** Home Office {}d · Office {}d · Other {}d\n\n",
        range.home_office_days, range.office_days, range.other_location_days
    ));

    out.push_str("| Date | Day | Status | Location | Span | Breaks | Worked | Delta | Notes |\n");
    out.push_str("| --- | --- | --- | --- | --- | --- | --- | --- | --- |\n");

    for d in &range.days {
        let span = match (d.first_start_ts, d.last_end_ts) {
            (Some(s), Some(e)) => format!("{}–{}", fmt_hm(s, tz), fmt_hm(e, tz)),
            _ => "—".to_string(),
        };
        let status = if d.status == DayStatus::Normal {
            "—".to_string()
        } else {
            format!(
                "{} ({})",
                d.status.display_label(),
                d.absence_portion.as_str()
            )
        };
        let loc = d
            .location
            .as_deref()
            .map(location_display_label)
            .unwrap_or_else(|| "—".to_string());
        let breaks = md_escape_cell(&format_breaks_detail(d, tz));
        let notes = md_escape_cell(&format_notes_detail(d));

        out.push_str(&format!(
            "| {} | {} | {} | {} | {} | {} | {} | {} | {} |\n",
            d.date.format("%Y-%m-%d"),
            d.date.format("%a"),
            status,
            md_escape_cell(&loc),
            span,
            if breaks.is_empty() { "—" } else { &breaks },
            format_duration_hm(d.worked_secs),
            format_signed_hm(d.delta_secs),
            if notes.is_empty() { "—" } else { &notes },
        ));
    }

    out
}

pub fn export_range_markdown(range: &RangeSummary) -> String {
    export_range_markdown_with_tz(range, &Local)
}

pub fn export_month_markdown_with_tz<Tz: TimeZone>(month: &MonthSummary, tz: &Tz) -> String {
    export_range_markdown_with_tz(&month.to_range_summary(), tz)
}

pub fn export_month_markdown(month: &MonthSummary) -> String {
    export_month_markdown_with_tz(month, &Local)
}

pub fn export_range_html_with_tz<Tz: TimeZone>(range: &RangeSummary, tz: &Tz) -> String {
    let mut rows = String::new();
    for d in &range.days {
        let span = match (d.first_start_ts, d.last_end_ts) {
            (Some(s), Some(e)) => format!("{}–{}", fmt_hm(s, tz), fmt_hm(e, tz)),
            _ => "—".to_string(),
        };
        let status = if d.status == DayStatus::Normal {
            "".to_string()
        } else {
            format!(
                "<span class=\"badge {}\">{} ({})</span>",
                d.status.as_str(),
                d.status.display_label(),
                d.absence_portion.as_str()
            )
        };
        let loc = d
            .location
            .as_deref()
            .map(|l| html_escape(&location_display_label(l)))
            .unwrap_or_else(|| "—".to_string());
        let breaks = html_escape(&format_breaks_detail(d, tz));
        let notes = html_escape(&format_notes_detail(d)).replace('\n', "<br>");
        let delta_cls = if d.delta_secs < 0 { "neg" } else { "pos" };

        rows.push_str(&format!(
            "<tr><td>{} <span class=\"muted\">{}</span></td><td>{}</td><td>{}</td><td class=\"mono\">{}</td><td>{}</td><td class=\"mono\">{}</td><td class=\"mono {}\">{}</td><td>{}</td></tr>\n",
            d.date.format("%Y-%m-%d"),
            d.date.format("%a"),
            status,
            loc,
            span,
            if breaks.is_empty() { "—" } else { &breaks },
            format_duration_hm(d.worked_secs),
            delta_cls,
            format_signed_hm(d.delta_secs),
            if notes.is_empty() { "—" } else { &notes },
        ));
    }

    let safe_title = html_escape(&range.title);
    format!(
        r#"<!DOCTYPE html>
<html lang="en">
<head>
<meta charset="utf-8" />
<title>Timesheet {safe_title}</title>
<style>
  :root {{ color-scheme: light; font-family: Inter, system-ui, -apple-system, sans-serif; }}
  body {{ margin: 28px; color: #09090b; background: #fff; font-size: 13px; }}
  h1 {{ margin: 0 0 14px; font-size: 20px; font-weight: 600; letter-spacing: -0.02em; }}
  .grid {{ display: grid; grid-template-columns: repeat(4, 1fr); gap: 10px; margin-bottom: 18px; }}
  .card {{ border: 1px solid #e4e4e7; border-radius: 8px; padding: 10px 12px; }}
  .card .k {{ color: #71717a; font-size: 11px; text-transform: uppercase; letter-spacing: 0.04em; }}
  .card .v {{ font-size: 16px; font-weight: 600; margin-top: 4px; font-variant-numeric: tabular-nums; }}
  table {{ width: 100%; border-collapse: collapse; }}
  th, td {{ text-align: left; padding: 6px 8px; border-bottom: 1px solid #e4e4e7; vertical-align: top; }}
  th {{ font-size: 11px; text-transform: uppercase; color: #71717a; letter-spacing: 0.04em; }}
  .mono {{ font-variant-numeric: tabular-nums; white-space: nowrap; }}
  .muted {{ color: #71717a; }}
  .pos {{ color: #15803d; }}
  .neg {{ color: #b91c1c; }}
  .badge {{ display: inline-block; padding: 1px 6px; border-radius: 999px; font-size: 11px; background: #f4f4f5; }}
  .badge.sick {{ background: #fee2e2; color: #991b1b; }}
  .badge.vacation {{ background: #dbeafe; color: #1e40af; }}
  .badge.public_holiday {{ background: #ede9fe; color: #5b21b6; }}
  @media print {{ body {{ margin: 12px; }} }}
</style>
</head>
<body>
  <h1>Timesheet — {safe_title}</h1>
  <div class="grid">
    <div class="card"><div class="k">Worked / Target</div><div class="v">{} / {}</div></div>
    <div class="card"><div class="k">Delta</div><div class="v">{}</div></div>
    <div class="card"><div class="k">Absences</div><div class="v">Sick {:.1}d · Vac {:.1}d · Hol {:.1}d</div></div>
    <div class="card"><div class="k">Location</div><div class="v">Home {}d · Office {}d</div></div>
  </div>
  <table>
    <thead>
      <tr><th>Date</th><th>Status</th><th>Location</th><th>Span</th><th>Breaks</th><th>Worked</th><th>Delta</th><th>Notes</th></tr>
    </thead>
    <tbody>
      {}
    </tbody>
  </table>
</body>
</html>
"#,
        format_duration_hm(range.worked_secs),
        format_duration_hm(range.target_secs),
        format_signed_hm(range.delta_secs),
        range.sick_days,
        range.vacation_days,
        range.public_holiday_days,
        range.home_office_days,
        range.office_days,
        rows,
    )
}

pub fn export_range_html(range: &RangeSummary) -> String {
    export_range_html_with_tz(range, &Local)
}

pub fn export_month_html_with_tz<Tz: TimeZone>(month: &MonthSummary, tz: &Tz) -> String {
    export_range_html_with_tz(&month.to_range_summary(), tz)
}

pub fn export_month_html(month: &MonthSummary) -> String {
    export_month_html_with_tz(month, &Local)
}

#[derive(Debug, Serialize, Deserialize)]
pub struct JsonBackup {
    pub version: u32,
    pub settings: AppSettings,
    #[serde(default)]
    pub last_heartbeat_ts: Option<i64>,
    pub goal_schedules: Vec<GoalSchedule>,
    pub day_records: Vec<DayRecord>,
    pub segments: Vec<Segment>,
    pub notes: Vec<Note>,
    #[serde(default)]
    pub pending_away: Vec<PendingAway>,
    #[serde(default)]
    pub audit_log: Vec<AuditEntry>,
}

pub fn export_json_backup(db: &Database) -> Result<String> {
    let mut records: Vec<DayRecord> = db.all_day_records()?.into_values().collect();
    records.sort_by_key(|r| r.date);
    let backup = JsonBackup {
        version: 2,
        settings: db.get_settings()?,
        last_heartbeat_ts: db.last_heartbeat()?,
        goal_schedules: db.list_goal_schedules()?,
        day_records: records,
        segments: db.all_segments()?,
        notes: db.all_notes()?,
        pending_away: db.all_pending_away()?,
        audit_log: db.all_audit_logs()?,
    };
    Ok(serde_json::to_string_pretty(&backup)?)
}

/// Restores a complete JSON backup into `db` atomically, validating non-overlapping segments
/// and preserving original row IDs so audit_log references remain intact.
pub fn import_json_backup(db: &Database, raw_json: &str) -> Result<()> {
    let backup: JsonBackup = serde_json::from_str(raw_json)?;
    validate_backup_segments(&backup.segments)?;

    let tx = ImmediateTx::begin(&db.conn)?;

    db.conn.execute_batch(
        "DELETE FROM segments;
         DELETE FROM day_records;
         DELETE FROM notes;
         DELETE FROM goal_schedules;
         DELETE FROM pending_away;
         DELETE FROM audit_log;",
    )?;

    db.save_settings(&backup.settings)?;
    if let Some(hb) = backup.last_heartbeat_ts {
        db.update_heartbeat(hb)?;
    } else {
        db.conn
            .execute("DELETE FROM settings WHERE key = 'last_heartbeat_ts'", [])?;
    }

    for g in &backup.goal_schedules {
        db.conn.execute(
            "INSERT INTO goal_schedules (id, effective_from, weekly_target_minutes, note) VALUES (?1, ?2, ?3, ?4)",
            params![g.id, g.effective_from.format("%Y-%m-%d").to_string(), g.weekly_target_minutes, g.note],
        )?;
    }
    for r in &backup.day_records {
        db.upsert_day_record(r)?;
    }
    for s in &backup.segments {
        db.conn.execute(
            "INSERT INTO segments (id, start_ts, end_ts, kind, label, source, needs_review, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
            params![
                s.id,
                s.start_ts,
                s.end_ts,
                s.kind.as_str(),
                s.label,
                s.source.as_str(),
                if s.needs_review { 1 } else { 0 },
                s.created_at,
                s.updated_at,
            ],
        )?;
    }
    for n in &backup.notes {
        db.conn.execute(
            "INSERT INTO notes (id, date, start_time, end_time, content, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![
                n.id,
                n.date.format("%Y-%m-%d").to_string(),
                n.start_time,
                n.end_time,
                n.content,
                n.created_at,
            ],
        )?;
    }
    for p in &backup.pending_away {
        db.conn.execute(
            "INSERT INTO pending_away (id, away_start_ts, away_end_ts, trigger_kind, resolved)
             VALUES (?1, ?2, ?3, ?4, ?5)",
            params![
                p.id,
                p.away_start_ts,
                p.away_end_ts,
                p.trigger_kind,
                if p.resolved { 1 } else { 0 },
            ],
        )?;
    }
    for a in &backup.audit_log {
        db.conn.execute(
            "INSERT INTO audit_log (id, ts, event, payload) VALUES (?1, ?2, ?3, ?4)",
            params![a.id, a.ts, a.event, a.payload],
        )?;
    }

    tx.commit()?;
    Ok(())
}

fn validate_backup_segments(segments: &[Segment]) -> Result<()> {
    let mut sorted: Vec<&Segment> = segments.iter().collect();
    sorted.sort_by_key(|s| (s.start_ts, s.id));

    let mut open_count = 0usize;
    for (idx, seg) in sorted.iter().enumerate() {
        if let Some(end) = seg.end_ts {
            if end < seg.start_ts {
                return Err(crate::error::CoreError::InvalidInput(format!(
                    "backup segment {} has end_ts before start_ts",
                    seg.id
                )));
            }
        } else {
            open_count += 1;
            if open_count > 1 || idx + 1 < sorted.len() {
                return Err(crate::error::CoreError::InvalidInput(
                    "backup contains multiple active segments or an open segment before a later segment"
                        .to_string(),
                ));
            }
        }
        if let Some(prev) = idx.checked_sub(1).map(|i| sorted[i]) {
            if let Some(prev_end) = prev.end_ts {
                if seg.start_ts < prev_end {
                    return Err(crate::error::CoreError::InvalidInput(format!(
                        "backup segments {} and {} overlap",
                        prev.id, seg.id
                    )));
                }
            }
        }
    }
    Ok(())
}
