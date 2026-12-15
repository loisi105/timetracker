use chrono::NaiveDate;
use serde::{Deserialize, Serialize};

use crate::model::{
    format_duration_hm, format_signed_hm, location_display_label, AbsencePortion, AwayResolution,
    DaemonSnapshot, DayStatus, TrackerState,
};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "cmd", rename_all = "snake_case")]
pub enum IpcRequest {
    GetSnapshot,
    Subscribe,
    StartWork,
    Pause {
        label: Option<String>,
    },
    Resume,
    Toggle {
        label: Option<String>,
    },
    Stop,
    SetLocation {
        date: Option<NaiveDate>,
        location: String,
    },
    SetDayStatus {
        date: Option<NaiveDate>,
        status: DayStatus,
        portion: AbsencePortion,
    },
    AddNote {
        date: Option<NaiveDate>,
        start_time: Option<String>,
        end_time: Option<String>,
        content: String,
    },
    AwayStart {
        trigger: String,
    },
    AwayEnd,
    ResolveAway {
        pending_id: i64,
        resolution: AwayResolution,
    },
    PrepareRestart,
    NotifyChange,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum IpcResponse {
    Snapshot(DaemonSnapshot),
    Ok {
        message: String,
        snapshot: DaemonSnapshot,
    },
    Error {
        message: String,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WaybarPayload {
    pub text: String,
    pub tooltip: String,
    pub class: Vec<String>,
    pub alt: String,
}

pub fn build_waybar_payload(snap: &DaemonSnapshot) -> WaybarPayload {
    let worked = format_duration_hm(snap.today_worked_secs);
    let mut classes = Vec::new();

    let (icon, alt, state_class) = match snap.state {
        TrackerState::Working => ("󰔛", "working", "working"),
        TrackerState::Paused => ("󰏤", "paused", "paused"),
        TrackerState::Stopped => ("󰓛", "stopped", "stopped"),
        TrackerState::Away => ("󰒲", "away", "away"),
    };
    classes.push(state_class.to_string());

    let mut suffix = String::new();
    if snap.state == TrackerState::Paused {
        if let Some(lbl) = snap
            .active_segment
            .as_ref()
            .and_then(|s| s.label.as_deref())
        {
            suffix = format!(" ({})", lbl);
        }
    }

    let alert = if !snap.pending_away.is_empty() {
        classes.push("attention".to_string());
        " 󰀨"
    } else if snap.needs_review_count > 0 {
        classes.push("review".to_string());
        " 󰋼"
    } else {
        ""
    };

    let text = format!("{icon} {worked}{suffix}{alert}");

    let mut lines = Vec::new();
    lines.push(format!("Status: {}", snap.state.display_label()));
    lines.push(format!(
        "Today: {} worked / {} break (Target: {})",
        format_duration_hm(snap.today_worked_secs),
        format_duration_hm(snap.today_break_secs),
        format_duration_hm(snap.today_target_secs),
    ));
    let week_done = snap.week_worked_secs + snap.week_credited_secs;
    if snap.week_target_secs > 0 {
        let rem = if snap.week_remaining_secs > 0 {
            format!("{} left", format_duration_hm(snap.week_remaining_secs))
        } else {
            format!(
                "{} overtime",
                format_signed_hm(week_done - snap.week_target_secs)
            )
        };
        lines.push(format!(
            "Week: {} / {} ({})",
            format_duration_hm(week_done),
            format_duration_hm(snap.week_target_secs),
            rem
        ));
    } else {
        lines.push(format!("Week: {}", format_duration_hm(week_done)));
    }
    lines.push(format!(
        "Balance: {} settled · {} live",
        format_signed_hm(snap.settled_overtime_secs),
        format_signed_hm(snap.live_overtime_secs),
    ));
    if let Some(loc) = snap.today_location.as_deref() {
        lines.push(format!("Location: {}", location_display_label(loc)));
    }
    if !snap.pending_away.is_empty() {
        lines.push(format!(
            "Action needed: {} unclassified away interval(s)",
            snap.pending_away.len()
        ));
    }
    if snap.needs_review_count > 0 {
        lines.push(format!(
            "Needs review: {} recovered segment(s)",
            snap.needs_review_count
        ));
    }

    WaybarPayload {
        text,
        tooltip: lines.join("\n"),
        class: classes,
        alt: alt.to_string(),
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NoctaliaPayload {
    pub online: bool,
    pub state: TrackerState,
    pub state_label: String,
    pub break_label: Option<String>,
    pub glyph: String,
    pub text: String,
    pub color_role: String,
    pub today_worked: String,
    pub today_break: String,
    pub today_target: String,
    pub week_done: String,
    pub week_target: String,
    pub week_remaining: String,
    pub week_progress: f64,
    pub settled_overtime: String,
    pub live_overtime: String,
    pub location: Option<String>,
    pub location_label: String,
    pub break_presets: Vec<String>,
    pub pending_away_count: usize,
    pub needs_review_count: usize,
}

pub fn build_noctalia_payload(snap: &DaemonSnapshot) -> NoctaliaPayload {
    let break_label = if snap.state == TrackerState::Paused {
        snap.active_segment.as_ref().and_then(|s| s.label.clone())
    } else {
        None
    };

    let (glyph, color_role) = if !snap.pending_away.is_empty() {
        ("alert-triangle", "error")
    } else {
        match snap.state {
            TrackerState::Working => ("clock-play", "primary"),
            TrackerState::Paused => ("clock-pause", "tertiary"),
            TrackerState::Stopped => ("clock-stop", "on_surface_variant"),
            TrackerState::Away => ("clock-exclamation", "secondary"),
        }
    };

    let today_worked = format_duration_hm(snap.today_worked_secs);
    let week_done_secs = snap.week_worked_secs + snap.week_credited_secs;
    let week_progress = if snap.week_target_secs > 0 {
        (week_done_secs as f64 / snap.week_target_secs as f64).clamp(0.0, 1.0)
    } else {
        0.0
    };

    let break_presets = if snap.break_presets.is_empty() {
        crate::model::AppSettings::default().break_presets
    } else {
        snap.break_presets.clone()
    };

    NoctaliaPayload {
        online: true,
        state: snap.state,
        state_label: snap.state.display_label().to_string(),
        break_label,
        glyph: glyph.to_string(),
        text: today_worked.clone(),
        color_role: color_role.to_string(),
        today_worked,
        today_break: format_duration_hm(snap.today_break_secs),
        today_target: format_duration_hm(snap.today_target_secs),
        week_done: format_duration_hm(week_done_secs),
        week_target: format_duration_hm(snap.week_target_secs),
        week_remaining: format_duration_hm(snap.week_remaining_secs),
        week_progress,
        settled_overtime: format_signed_hm(snap.settled_overtime_secs),
        live_overtime: format_signed_hm(snap.live_overtime_secs),
        location: snap.today_location.clone(),
        location_label: snap
            .today_location
            .as_deref()
            .map(location_display_label)
            .unwrap_or_else(|| "Unspecified".to_string()),
        break_presets,
        pending_away_count: snap.pending_away.len(),
        needs_review_count: snap.needs_review_count,
    }
}

pub fn offline_noctalia_payload() -> NoctaliaPayload {
    NoctaliaPayload {
        online: false,
        state: TrackerState::Stopped,
        state_label: "Offline".to_string(),
        break_label: None,
        glyph: "clock-stop".to_string(),
        text: "Offline".to_string(),
        color_role: "on_surface_variant".to_string(),
        today_worked: "0h 00m".to_string(),
        today_break: "0h 00m".to_string(),
        today_target: "0h 00m".to_string(),
        week_done: "0h 00m".to_string(),
        week_target: "0h 00m".to_string(),
        week_remaining: "0h 00m".to_string(),
        week_progress: 0.0,
        settled_overtime: "+0h 00m".to_string(),
        live_overtime: "+0h 00m".to_string(),
        location: None,
        location_label: "Unspecified".to_string(),
        break_presets: vec!["Lunch".to_string(), "Break".to_string()],
        pending_away_count: 0,
        needs_review_count: 0,
    }
}
