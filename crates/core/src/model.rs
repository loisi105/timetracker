use chrono::NaiveDate;
use serde::{Deserialize, Serialize};
use std::fmt;
use std::str::FromStr;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SegmentKind {
    Work,
    Break,
}

impl SegmentKind {
    pub fn as_str(&self) -> &'static str {
        match self {
            SegmentKind::Work => "work",
            SegmentKind::Break => "break",
        }
    }
}

impl FromStr for SegmentKind {
    type Err = String;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "work" => Ok(SegmentKind::Work),
            "break" => Ok(SegmentKind::Break),
            other => Err(format!("unknown segment kind: {other}")),
        }
    }
}

impl fmt::Display for SegmentKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SegmentSource {
    AutoLogin,
    Manual,
    AwayPrompt,
    Shutdown,
    HeartbeatRecovery,
}

impl SegmentSource {
    pub fn as_str(&self) -> &'static str {
        match self {
            SegmentSource::AutoLogin => "auto_login",
            SegmentSource::Manual => "manual",
            SegmentSource::AwayPrompt => "away_prompt",
            SegmentSource::Shutdown => "shutdown",
            SegmentSource::HeartbeatRecovery => "heartbeat_recovery",
        }
    }
}

impl FromStr for SegmentSource {
    type Err = String;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "auto_login" => Ok(SegmentSource::AutoLogin),
            "manual" => Ok(SegmentSource::Manual),
            "away_prompt" => Ok(SegmentSource::AwayPrompt),
            "shutdown" => Ok(SegmentSource::Shutdown),
            "heartbeat_recovery" => Ok(SegmentSource::HeartbeatRecovery),
            other => Err(format!("unknown segment source: {other}")),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Segment {
    pub id: i64,
    pub start_ts: i64,
    pub end_ts: Option<i64>,
    pub kind: SegmentKind,
    pub label: Option<String>,
    pub source: SegmentSource,
    pub needs_review: bool,
    pub created_at: i64,
    pub updated_at: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum DayStatus {
    #[default]
    Normal,
    Sick,
    Vacation,
    PublicHoliday,
}

impl DayStatus {
    pub fn as_str(&self) -> &'static str {
        match self {
            DayStatus::Normal => "normal",
            DayStatus::Sick => "sick",
            DayStatus::Vacation => "vacation",
            DayStatus::PublicHoliday => "public_holiday",
        }
    }

    pub fn display_label(&self) -> &'static str {
        match self {
            DayStatus::Normal => "Workday",
            DayStatus::Sick => "Sick",
            DayStatus::Vacation => "Vacation",
            DayStatus::PublicHoliday => "Public Holiday",
        }
    }

    pub fn is_absence(&self) -> bool {
        !matches!(self, DayStatus::Normal)
    }
}

impl FromStr for DayStatus {
    type Err = String;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.to_lowercase().as_str() {
            "normal" | "workday" | "work" => Ok(DayStatus::Normal),
            "sick" | "krank" => Ok(DayStatus::Sick),
            "vacation" | "holiday_personal" | "urlaub" => Ok(DayStatus::Vacation),
            "public_holiday" | "holiday" | "feiertag" => Ok(DayStatus::PublicHoliday),
            other => Err(format!("unknown day status: {other}")),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum AbsencePortion {
    #[default]
    None,
    Full,
    Half,
    Remainder,
}

impl AbsencePortion {
    pub fn as_str(&self) -> &'static str {
        match self {
            AbsencePortion::None => "none",
            AbsencePortion::Full => "full",
            AbsencePortion::Half => "half",
            AbsencePortion::Remainder => "remainder",
        }
    }

    pub fn display_label(&self) -> &'static str {
        match self {
            AbsencePortion::None => "None",
            AbsencePortion::Full => "Full Day",
            AbsencePortion::Half => "Half Day",
            AbsencePortion::Remainder => "Remainder of Day",
        }
    }
}

impl FromStr for AbsencePortion {
    type Err = String;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.to_lowercase().as_str() {
            "none" => Ok(AbsencePortion::None),
            "full" => Ok(AbsencePortion::Full),
            "half" => Ok(AbsencePortion::Half),
            "remainder" | "rest" => Ok(AbsencePortion::Remainder),
            other => Err(format!("unknown absence portion: {other}")),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DayRecord {
    pub date: NaiveDate,
    pub status: DayStatus,
    pub absence_portion: AbsencePortion,
    pub location: Option<String>,
    pub location_source: String,
    pub day_note: String,
    pub updated_at: i64,
}

impl DayRecord {
    pub fn default_for_date(date: NaiveDate) -> Self {
        Self {
            date,
            status: DayStatus::Normal,
            absence_portion: AbsencePortion::None,
            location: None,
            location_source: "default".to_string(),
            day_note: String::new(),
            updated_at: 0,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Note {
    pub id: i64,
    pub date: NaiveDate,
    pub start_time: Option<String>,
    pub end_time: Option<String>,
    pub content: String,
    pub created_at: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GoalSchedule {
    pub id: i64,
    pub effective_from: NaiveDate,
    pub weekly_target_minutes: i64,
    pub note: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PendingAway {
    pub id: i64,
    pub away_start_ts: i64,
    pub away_end_ts: Option<i64>,
    pub trigger_kind: String,
    pub resolved: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AuditEntry {
    pub id: i64,
    pub ts: i64,
    pub event: String,
    pub payload: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AwayDefaultAction {
    KeepWork,
    MarkBreak,
    EndPreviousStartNew,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "snake_case")]
pub enum AwayResolution {
    KeepWork,
    MarkBreak { label: Option<String> },
    EndWorkday,
    EndPreviousStartNew,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum AwayEndOutcome {
    NotAway,
    AutoKeptWork,
    NeedsPrompt(PendingAway),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WifiLocationRule {
    pub ssid: String,
    pub location: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AppSettings {
    pub balance_start_date: Option<NaiveDate>,
    pub initial_balance_minutes: i64,
    pub default_location: String,
    pub break_presets: Vec<String>,
    pub wifi_location_rules: Vec<WifiLocationRule>,
    pub auto_start_on_login: bool,
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            balance_start_date: None,
            initial_balance_minutes: 0,
            default_location: "home_office".to_string(),
            break_presets: vec!["Lunch".to_string(), "Break".to_string()],
            wifi_location_rules: Vec::new(),
            auto_start_on_login: true,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TrackerState {
    Working,
    Paused,
    Stopped,
    Away,
}

impl TrackerState {
    pub fn display_label(&self) -> &'static str {
        match self {
            TrackerState::Working => "Working",
            TrackerState::Paused => "Paused",
            TrackerState::Stopped => "Stopped",
            TrackerState::Away => "Away",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DaemonSnapshot {
    pub now_ts: i64,
    pub state: TrackerState,
    pub active_segment: Option<Segment>,
    pub today_worked_secs: i64,
    pub today_break_secs: i64,
    pub today_target_secs: i64,
    pub today_credited_secs: i64,
    pub week_worked_secs: i64,
    pub week_credited_secs: i64,
    pub week_target_secs: i64,
    pub week_remaining_secs: i64,
    pub settled_overtime_secs: i64,
    pub live_overtime_secs: i64,
    pub today_location: Option<String>,
    #[serde(default)]
    pub break_presets: Vec<String>,
    pub pending_away: Vec<PendingAway>,
    pub needs_review_count: usize,
}

pub fn location_display_label(loc: &str) -> String {
    match loc {
        "home_office" | "home" => "Home Office".to_string(),
        "office" => "Office".to_string(),
        "" => "Unspecified".to_string(),
        other => {
            let mut chars = other.chars();
            match chars.next() {
                None => String::new(),
                Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
            }
        }
    }
}

pub fn normalize_location(raw: &str) -> String {
    let trimmed = raw.trim();
    match trimmed.to_lowercase().as_str() {
        "home" | "home_office" | "homeoffice" | "home office" | "remote" => {
            "home_office".to_string()
        }
        "office" | "büro" | "buero" => "office".to_string(),
        _ => trimmed.to_string(),
    }
}

pub fn format_duration_hm(total_secs: i64) -> String {
    let neg = total_secs < 0;
    let abs = total_secs.unsigned_abs();
    let total_mins = (abs + 30) / 60;
    let hours = total_mins / 60;
    let mins = total_mins % 60;
    if neg {
        format!("-{}h {:02}m", hours, mins)
    } else {
        format!("{}h {:02}m", hours, mins)
    }
}

pub fn format_duration_hms(total_secs: i64) -> String {
    let neg = total_secs < 0;
    let abs = total_secs.unsigned_abs();
    let hours = abs / 3600;
    let mins = (abs % 3600) / 60;
    let secs = abs % 60;
    if neg {
        format!("-{:02}:{:02}:{:02}", hours, mins, secs)
    } else {
        format!("{:02}:{:02}:{:02}", hours, mins, secs)
    }
}

pub fn format_signed_hm(total_secs: i64) -> String {
    let sign = if total_secs < 0 { "-" } else { "+" };
    let abs = total_secs.unsigned_abs();
    let total_mins = (abs + 30) / 60;
    let hours = total_mins / 60;
    let mins = total_mins % 60;
    format!("{}{}h {:02}m", sign, hours, mins)
}

/// Parse a wall-clock time typed by a user, accepting shorthand:
/// `13` / `9` (hour only), `1300` / `930` (HHMM / HMM), and `13:00` / `9:05` / `13.30`.
/// Returns `None` for anything else or out-of-range values.
pub fn parse_hm_flexible(raw: &str) -> Option<chrono::NaiveTime> {
    let s = raw.trim();
    let (h, m) = match s.find([':', '.']) {
        Some(i) => {
            let (h, m) = (&s[..i], &s[i + 1..]);
            if h.is_empty() || h.len() > 2 || m.len() != 2 {
                return None;
            }
            (h, m)
        }
        None => match s.len() {
            1 | 2 => (s, "00"),
            3 | 4 => s.split_at(s.len() - 2),
            _ => return None,
        },
    };
    if !(h.bytes().all(|b| b.is_ascii_digit()) && m.bytes().all(|b| b.is_ascii_digit())) {
        return None;
    }
    chrono::NaiveTime::from_hms_opt(h.parse().ok()?, m.parse().ok()?, 0)
}
