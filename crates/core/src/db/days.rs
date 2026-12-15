use chrono::NaiveDate;
use rusqlite::{params, OptionalExtension};
use std::collections::HashMap;
use std::str::FromStr;

use crate::db::tx::ImmediateTx;
use crate::db::Database;
use crate::error::{CoreError, Result};
use crate::model::{
    normalize_location, parse_hm_flexible, AbsencePortion, DayRecord, DayStatus, GoalSchedule, Note,
};

fn validate_optional_hm(raw: Option<&str>, field: &str) -> Result<Option<String>> {
    let Some(s) = raw.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(None);
    };
    let parsed = parse_hm_flexible(s).ok_or_else(|| {
        CoreError::InvalidInput(format!("invalid {field} '{s}' (expected HH:MM)"))
    })?;
    Ok(Some(parsed.format("%H:%M").to_string()))
}

impl Database {
    // -------------------------------------------------------------------------
    // Day Records
    // -------------------------------------------------------------------------

    fn row_to_day_record(row: &rusqlite::Row<'_>) -> rusqlite::Result<DayRecord> {
        let date_str: String = row.get(0)?;
        let status_str: String = row.get(1)?;
        let portion_str: String = row.get(2)?;
        Ok(DayRecord {
            date: NaiveDate::parse_from_str(&date_str, "%Y-%m-%d")
                .unwrap_or_else(|_| NaiveDate::from_ymd_opt(1970, 1, 1).unwrap()),
            status: DayStatus::from_str(&status_str).unwrap_or(DayStatus::Normal),
            absence_portion: AbsencePortion::from_str(&portion_str).unwrap_or(AbsencePortion::None),
            location: row.get(3)?,
            location_source: row.get(4)?,
            day_note: row.get(5)?,
            updated_at: row.get(6)?,
        })
    }

    pub fn get_day_record(&self, date: NaiveDate) -> Result<DayRecord> {
        let date_str = date.format("%Y-%m-%d").to_string();
        let rec = self
            .conn
            .query_row(
                "SELECT date, status, absence_portion, location, location_source, day_note, updated_at
                 FROM day_records WHERE date = ?1",
                [date_str],
                Self::row_to_day_record,
            )
            .optional()?;
        Ok(rec.unwrap_or_else(|| DayRecord::default_for_date(date)))
    }

    pub fn upsert_day_record(&self, rec: &DayRecord) -> Result<()> {
        let date_str = rec.date.format("%Y-%m-%d").to_string();
        let portion = if rec.status.is_absence() {
            if rec.absence_portion == AbsencePortion::None {
                AbsencePortion::Full
            } else {
                rec.absence_portion
            }
        } else {
            AbsencePortion::None
        };
        self.conn.execute(
            "INSERT INTO day_records (date, status, absence_portion, location, location_source, day_note, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
             ON CONFLICT(date) DO UPDATE SET
               status = excluded.status,
               absence_portion = excluded.absence_portion,
               location = excluded.location,
               location_source = excluded.location_source,
               day_note = excluded.day_note,
               updated_at = excluded.updated_at",
            params![
                date_str,
                rec.status.as_str(),
                portion.as_str(),
                rec.location,
                rec.location_source,
                rec.day_note,
                rec.updated_at,
            ],
        )?;
        Ok(())
    }

    pub fn set_day_location(
        &self,
        date: NaiveDate,
        location: &str,
        source: &str,
        now_ts: i64,
    ) -> Result<DayRecord> {
        let tx = ImmediateTx::begin(&self.conn)?;
        let mut rec = self.get_day_record(date)?;
        if source != "manual" && rec.location_source == "manual" && rec.location.is_some() {
            tx.commit()?;
            return Ok(rec);
        }
        let norm = normalize_location(location);
        rec.location = (!norm.is_empty()).then_some(norm);
        rec.location_source = source.to_string();
        rec.updated_at = now_ts;
        self.upsert_day_record(&rec)?;
        tx.commit()?;
        Ok(rec)
    }

    pub fn set_day_status(
        &self,
        date: NaiveDate,
        status: DayStatus,
        portion: AbsencePortion,
        now_ts: i64,
    ) -> Result<DayRecord> {
        let tx = ImmediateTx::begin(&self.conn)?;
        let mut rec = self.get_day_record(date)?;
        rec.status = status;
        rec.absence_portion = if status.is_absence() {
            if portion == AbsencePortion::None {
                AbsencePortion::Full
            } else {
                portion
            }
        } else {
            AbsencePortion::None
        };
        rec.updated_at = now_ts;
        self.upsert_day_record(&rec)?;
        tx.commit()?;
        Ok(rec)
    }

    pub fn set_day_note(&self, date: NaiveDate, note: &str, now_ts: i64) -> Result<DayRecord> {
        let tx = ImmediateTx::begin(&self.conn)?;
        let mut rec = self.get_day_record(date)?;
        rec.day_note = note.to_string();
        rec.updated_at = now_ts;
        self.upsert_day_record(&rec)?;
        tx.commit()?;
        Ok(rec)
    }

    pub fn list_public_holidays(&self) -> Result<Vec<DayRecord>> {
        let mut stmt = self.conn.prepare(
            "SELECT date, status, absence_portion, location, location_source, day_note, updated_at
             FROM day_records WHERE status = 'public_holiday' ORDER BY date ASC",
        )?;
        let rows = stmt
            .query_map([], Self::row_to_day_record)?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    pub fn all_day_records(&self) -> Result<HashMap<NaiveDate, DayRecord>> {
        let mut stmt = self.conn.prepare(
            "SELECT date, status, absence_portion, location, location_source, day_note, updated_at
             FROM day_records",
        )?;
        let rows = stmt
            .query_map([], Self::row_to_day_record)?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        Ok(rows.into_iter().map(|r| (r.date, r)).collect())
    }

    pub fn day_records_in_range(
        &self,
        start: NaiveDate,
        end: NaiveDate,
    ) -> Result<HashMap<NaiveDate, DayRecord>> {
        let mut stmt = self.conn.prepare(
            "SELECT date, status, absence_portion, location, location_source, day_note, updated_at
             FROM day_records WHERE date >= ?1 AND date <= ?2",
        )?;
        let rows = stmt
            .query_map(
                params![
                    start.format("%Y-%m-%d").to_string(),
                    end.format("%Y-%m-%d").to_string()
                ],
                Self::row_to_day_record,
            )?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        Ok(rows.into_iter().map(|r| (r.date, r)).collect())
    }

    // -------------------------------------------------------------------------
    // Notes
    // -------------------------------------------------------------------------

    fn row_to_note(row: &rusqlite::Row<'_>) -> rusqlite::Result<Note> {
        let date_str: String = row.get(1)?;
        Ok(Note {
            id: row.get(0)?,
            date: NaiveDate::parse_from_str(&date_str, "%Y-%m-%d")
                .unwrap_or_else(|_| NaiveDate::from_ymd_opt(1970, 1, 1).unwrap()),
            start_time: row.get(2)?,
            end_time: row.get(3)?,
            content: row.get(4)?,
            created_at: row.get(5)?,
        })
    }

    pub fn add_note(
        &self,
        date: NaiveDate,
        start_time: Option<&str>,
        end_time: Option<&str>,
        content: &str,
        now_ts: i64,
    ) -> Result<Note> {
        let trimmed = content.trim();
        if trimmed.is_empty() {
            return Err(CoreError::InvalidInput(
                "note content cannot be empty".to_string(),
            ));
        }
        let st = validate_optional_hm(start_time, "start time")?;
        let et = validate_optional_hm(end_time, "end time")?;

        self.conn.execute(
            "INSERT INTO notes (date, start_time, end_time, content, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5)",
            params![date.format("%Y-%m-%d").to_string(), st, et, trimmed, now_ts],
        )?;
        let id = self.conn.last_insert_rowid();
        let note = self.conn.query_row(
            "SELECT id, date, start_time, end_time, content, created_at FROM notes WHERE id = ?1",
            [id],
            Self::row_to_note,
        )?;
        Ok(note)
    }

    pub fn delete_note(&self, id: i64) -> Result<()> {
        let changed = self.conn.execute("DELETE FROM notes WHERE id = ?1", [id])?;
        if changed == 0 {
            return Err(CoreError::NotFound(format!("note {id}")));
        }
        Ok(())
    }

    pub fn notes_in_range(&self, start: NaiveDate, end: NaiveDate) -> Result<Vec<Note>> {
        let mut stmt = self.conn.prepare(
            "SELECT id, date, start_time, end_time, content, created_at
             FROM notes
             WHERE date >= ?1 AND date <= ?2
             ORDER BY date ASC, COALESCE(start_time, '99:99') ASC, id ASC",
        )?;
        let rows = stmt
            .query_map(
                params![
                    start.format("%Y-%m-%d").to_string(),
                    end.format("%Y-%m-%d").to_string()
                ],
                Self::row_to_note,
            )?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    pub fn all_notes(&self) -> Result<Vec<Note>> {
        let mut stmt = self.conn.prepare(
            "SELECT id, date, start_time, end_time, content, created_at
             FROM notes ORDER BY date ASC, COALESCE(start_time, '99:99') ASC, id ASC",
        )?;
        let rows = stmt
            .query_map([], Self::row_to_note)?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    // -------------------------------------------------------------------------
    // Goal Schedules
    // -------------------------------------------------------------------------

    pub fn list_goal_schedules(&self) -> Result<Vec<GoalSchedule>> {
        let mut stmt = self.conn.prepare(
            "SELECT id, effective_from, weekly_target_minutes, note
             FROM goal_schedules ORDER BY effective_from ASC",
        )?;
        let rows = stmt
            .query_map([], |r| {
                let d: String = r.get(1)?;
                Ok(GoalSchedule {
                    id: r.get(0)?,
                    effective_from: NaiveDate::parse_from_str(&d, "%Y-%m-%d")
                        .unwrap_or_else(|_| NaiveDate::from_ymd_opt(1970, 1, 1).unwrap()),
                    weekly_target_minutes: r.get(2)?,
                    note: r.get(3)?,
                })
            })?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    pub fn upsert_goal_schedule(
        &self,
        effective_from: NaiveDate,
        weekly_target_minutes: i64,
        note: &str,
    ) -> Result<GoalSchedule> {
        if weekly_target_minutes < 0 {
            return Err(CoreError::InvalidInput(
                "weekly target minutes cannot be negative".to_string(),
            ));
        }
        let date_str = effective_from.format("%Y-%m-%d").to_string();
        self.conn.execute(
            "INSERT INTO goal_schedules (effective_from, weekly_target_minutes, note)
             VALUES (?1, ?2, ?3)
             ON CONFLICT(effective_from) DO UPDATE SET
               weekly_target_minutes = excluded.weekly_target_minutes,
               note = excluded.note",
            params![date_str, weekly_target_minutes, note.trim()],
        )?;
        let schedule = self.conn.query_row(
            "SELECT id, effective_from, weekly_target_minutes, note
             FROM goal_schedules WHERE effective_from = ?1",
            [date_str],
            |r| {
                let d: String = r.get(1)?;
                Ok(GoalSchedule {
                    id: r.get(0)?,
                    effective_from: NaiveDate::parse_from_str(&d, "%Y-%m-%d")
                        .unwrap_or(effective_from),
                    weekly_target_minutes: r.get(2)?,
                    note: r.get(3)?,
                })
            },
        )?;
        Ok(schedule)
    }

    pub fn delete_goal_schedule(&self, id: i64) -> Result<()> {
        let changed = self
            .conn
            .execute("DELETE FROM goal_schedules WHERE id = ?1", [id])?;
        if changed == 0 {
            return Err(CoreError::NotFound(format!("goal_schedule {id}")));
        }
        Ok(())
    }
}
