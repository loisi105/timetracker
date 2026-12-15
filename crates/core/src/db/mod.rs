mod away;
mod days;
mod queries;
mod segments;
pub(crate) mod tx;

use rusqlite::{params, Connection, OpenFlags, OptionalExtension};
use std::path::Path;

use crate::db::tx::ImmediateTx;
use crate::error::Result;
use crate::model::{AppSettings, AuditEntry};
use crate::paths::ensure_parent_dir;

const SCHEMA_V1: &str = r#"
CREATE TABLE IF NOT EXISTS segments (
    id            INTEGER PRIMARY KEY AUTOINCREMENT,
    start_ts      INTEGER NOT NULL,
    end_ts        INTEGER,
    kind          TEXT NOT NULL CHECK (kind IN ('work', 'break')),
    label         TEXT,
    source        TEXT NOT NULL,
    needs_review  INTEGER NOT NULL DEFAULT 0,
    created_at    INTEGER NOT NULL,
    updated_at    INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_segments_start ON segments(start_ts);
CREATE INDEX IF NOT EXISTS idx_segments_end ON segments(end_ts);

CREATE TABLE IF NOT EXISTS day_records (
    date             TEXT PRIMARY KEY,
    status           TEXT NOT NULL DEFAULT 'normal'
                     CHECK (status IN ('normal', 'sick', 'vacation', 'public_holiday')),
    absence_portion  TEXT NOT NULL DEFAULT 'none'
                     CHECK (absence_portion IN ('none', 'full', 'half', 'remainder')),
    location         TEXT,
    location_source  TEXT NOT NULL DEFAULT 'default',
    day_note         TEXT NOT NULL DEFAULT '',
    updated_at       INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS notes (
    id          INTEGER PRIMARY KEY AUTOINCREMENT,
    date        TEXT NOT NULL,
    start_time  TEXT,
    end_time    TEXT,
    content     TEXT NOT NULL,
    created_at  INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_notes_date ON notes(date);

CREATE TABLE IF NOT EXISTS goal_schedules (
    id                    INTEGER PRIMARY KEY AUTOINCREMENT,
    effective_from        TEXT NOT NULL UNIQUE,
    weekly_target_minutes INTEGER NOT NULL,
    note                  TEXT NOT NULL DEFAULT ''
);

CREATE TABLE IF NOT EXISTS pending_away (
    id             INTEGER PRIMARY KEY AUTOINCREMENT,
    away_start_ts  INTEGER NOT NULL,
    away_end_ts    INTEGER,
    trigger_kind   TEXT NOT NULL,
    resolved       INTEGER NOT NULL DEFAULT 0
);

CREATE TABLE IF NOT EXISTS settings (
    key    TEXT PRIMARY KEY,
    value  TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS audit_log (
    id       INTEGER PRIMARY KEY AUTOINCREMENT,
    ts       INTEGER NOT NULL,
    event    TEXT NOT NULL,
    payload  TEXT NOT NULL DEFAULT '{}'
);
"#;

const SCHEMA_V2: &str = r#"
-- Close any legacy duplicate open segments (keeping only the newest open segment)
UPDATE segments
SET end_ts = start_ts, needs_review = 1
WHERE end_ts IS NULL
  AND id NOT IN (
    SELECT id FROM segments WHERE end_ts IS NULL ORDER BY start_ts DESC, id DESC LIMIT 1
  );

-- Enforce at most ONE active (open) segment at the SQLite schema level
CREATE UNIQUE INDEX IF NOT EXISTS idx_one_active_segment ON segments((1)) WHERE end_ts IS NULL;

-- Flag any legacy overlapping closed segments for user review
UPDATE segments
SET needs_review = 1
WHERE id IN (
  SELECT a.id FROM segments a
  JOIN segments b ON a.id != b.id
    AND a.start_ts < COALESCE(b.end_ts, 9223372036854775807)
    AND b.start_ts < COALESCE(a.end_ts, 9223372036854775807)
);
"#;

pub struct Database {
    pub(crate) conn: Connection,
}

impl Database {
    pub fn open(path: &Path) -> Result<Self> {
        ensure_parent_dir(path)?;
        let conn = Connection::open(path)?;
        Self::init(conn)
    }

    /// Opens an existing SQLite database strictly read-only without running migrations or writes.
    pub fn open_read_only(path: &Path) -> Result<Self> {
        let conn = Connection::open_with_flags(
            path,
            OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )?;
        conn.execute_batch("PRAGMA busy_timeout = 3000;")?;
        Ok(Self { conn })
    }

    pub fn open_in_memory() -> Result<Self> {
        let conn = Connection::open_in_memory()?;
        Self::init(conn)
    }

    fn init(conn: Connection) -> Result<Self> {
        conn.execute_batch(
            "PRAGMA journal_mode = WAL;
             PRAGMA synchronous = NORMAL;
             PRAGMA busy_timeout = 5000;
             PRAGMA foreign_keys = ON;",
        )?;

        let version: i64 = conn.query_row("PRAGMA user_version;", [], |r| r.get(0))?;
        if version < 2 {
            let tx = ImmediateTx::begin(&conn)?;
            let current_v: i64 = conn.query_row("PRAGMA user_version;", [], |r| r.get(0))?;
            if current_v < 1 {
                conn.execute_batch(SCHEMA_V1)?;
            }
            if current_v < 2 {
                conn.execute_batch(SCHEMA_V2)?;
                conn.execute("PRAGMA user_version = 2;", [])?;
            }
            tx.commit()?;
        }

        let db = Self { conn };
        if db.get_setting_raw("app_settings")?.is_none() {
            db.save_settings(&AppSettings::default())?;
        }
        Ok(db)
    }

    pub(crate) fn get_setting_raw(&self, key: &str) -> Result<Option<String>> {
        let val = self
            .conn
            .query_row("SELECT value FROM settings WHERE key = ?1", [key], |r| {
                r.get::<_, String>(0)
            })
            .optional()?;
        Ok(val)
    }

    pub(crate) fn set_setting_raw(&self, key: &str, value: &str) -> Result<()> {
        self.conn.execute(
            "INSERT INTO settings (key, value) VALUES (?1, ?2)
             ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            params![key, value],
        )?;
        Ok(())
    }

    pub fn get_settings(&self) -> Result<AppSettings> {
        match self.get_setting_raw("app_settings")? {
            Some(raw) => Ok(serde_json::from_str(&raw)?),
            None => Ok(AppSettings::default()),
        }
    }

    pub fn save_settings(&self, settings: &AppSettings) -> Result<()> {
        let raw = serde_json::to_string(settings)?;
        self.set_setting_raw("app_settings", &raw)
    }

    pub fn update_heartbeat(&self, ts: i64) -> Result<()> {
        self.set_setting_raw("last_heartbeat_ts", &ts.to_string())
    }

    pub fn last_heartbeat(&self) -> Result<Option<i64>> {
        Ok(self
            .get_setting_raw("last_heartbeat_ts")?
            .and_then(|s| s.parse::<i64>().ok()))
    }

    /// Marks that the next daemon SIGTERM/restart is an intentional upgrade/restart
    /// so active work or break segments are preserved seamlessly across the restart.
    pub fn set_restart_pending(&self, ts: i64) -> Result<()> {
        self.set_setting_raw("daemon_restart_pending_ts", &ts.to_string())
    }

    /// Returns true if an intentional restart was requested recently (within 60s), clearing the flag.
    pub fn take_restart_pending(&self, now_ts: i64) -> Result<bool> {
        let tx = ImmediateTx::begin(&self.conn)?;
        let pending = self
            .get_setting_raw("daemon_restart_pending_ts")?
            .and_then(|s| s.parse::<i64>().ok());
        self.conn.execute(
            "DELETE FROM settings WHERE key = 'daemon_restart_pending_ts'",
            [],
        )?;
        tx.commit()?;
        Ok(pending.is_some_and(|ts| (now_ts - ts).abs() <= 60))
    }

    pub fn is_restart_pending(&self, now_ts: i64) -> Result<bool> {
        let pending = self
            .get_setting_raw("daemon_restart_pending_ts")?
            .and_then(|s| s.parse::<i64>().ok());
        Ok(pending.is_some_and(|ts| (now_ts - ts).abs() <= 60))
    }

    /// Persists whether `deferred_auto_start` was armed before an intentional daemon restart
    /// so restarting while locked never confuses an explicit `Stop` with a deferred login start.
    pub fn set_deferred_auto_start_pending(&self, pending: bool) -> Result<()> {
        if pending {
            self.set_setting_raw("deferred_auto_start_pending", "1")
        } else {
            self.conn.execute(
                "DELETE FROM settings WHERE key = 'deferred_auto_start_pending'",
                [],
            )?;
            Ok(())
        }
    }

    pub fn take_deferred_auto_start_pending(&self) -> Result<bool> {
        let tx = ImmediateTx::begin(&self.conn)?;
        let pending = self
            .get_setting_raw("deferred_auto_start_pending")?
            .as_deref()
            == Some("1");
        self.conn.execute(
            "DELETE FROM settings WHERE key = 'deferred_auto_start_pending'",
            [],
        )?;
        tx.commit()?;
        Ok(pending)
    }

    pub fn log_audit(&self, ts: i64, event: &str, payload: &serde_json::Value) -> Result<()> {
        self.conn.execute(
            "INSERT INTO audit_log (ts, event, payload) VALUES (?1, ?2, ?3)",
            params![ts, event, payload.to_string()],
        )?;
        Ok(())
    }

    pub fn all_audit_logs(&self) -> Result<Vec<AuditEntry>> {
        let mut stmt = self
            .conn
            .prepare("SELECT id, ts, event, payload FROM audit_log ORDER BY id ASC")?;
        let rows = stmt
            .query_map([], |r| {
                Ok(AuditEntry {
                    id: r.get(0)?,
                    ts: r.get(1)?,
                    event: r.get(2)?,
                    payload: r.get(3)?,
                })
            })?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        Ok(rows)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn migration_v1_to_v2_closes_duplicate_open_and_flags_overlaps() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(SCHEMA_V1).unwrap();
        conn.execute("PRAGMA user_version = 1;", []).unwrap();

        // Two overlapping closed segments (ids 1 & 2) + two duplicate open segments (ids 3 & 4)
        conn.execute(
            "INSERT INTO segments (id, start_ts, end_ts, kind, label, source, needs_review, created_at, updated_at)
             VALUES (1, 1000, 3000, 'work', NULL, 'manual', 0, 1000, 1000),
                    (2, 2000, 4000, 'work', NULL, 'manual', 0, 2000, 2000),
                    (3, 5000, NULL, 'work', NULL, 'auto_login', 0, 5000, 5000),
                    (4, 6000, NULL, 'work', NULL, 'auto_login', 0, 6000, 6000)",
            [],
        )
        .unwrap();

        let db = Database::init(conn).unwrap();
        let segs = db.all_segments().unwrap();
        assert_eq!(segs.len(), 4);

        // Overlapping closed segments flagged for review
        assert!(segs[0].needs_review);
        assert!(segs[1].needs_review);

        // Older duplicate open segment closed at its start_ts & flagged; newest stays active
        assert_eq!(segs[2].end_ts, Some(5000));
        assert!(segs[2].needs_review);
        assert_eq!(segs[3].end_ts, None);
    }
}
