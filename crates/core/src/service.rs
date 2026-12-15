use chrono::{Local, TimeZone};

use crate::calc::local_date_of_ts;
use crate::db::Database;
use crate::error::Result;
use crate::ipc::IpcRequest;
use crate::model::{AwayEndOutcome, AwayResolution, SegmentKind, SegmentSource};

/// Outcome of executing a tracker command through the shared domain service.
#[derive(Debug, Clone)]
pub struct CommandOutcome {
    pub message: String,
    pub prompt_pending_id: Option<i64>,
    pub refresh_location: bool,
    pub mutated: bool,
}

/// Single-source-of-truth command handler shared by `timetrackerd` and offline GUI/CLI fallbacks.
pub fn execute_command_with_tz<Tz: TimeZone>(
    db: &Database,
    req: &IpcRequest,
    now_ts: i64,
    tz: &Tz,
) -> Result<CommandOutcome> {
    let today = local_date_of_ts(now_ts, tz);
    match req {
        IpcRequest::GetSnapshot | IpcRequest::Subscribe => Ok(CommandOutcome {
            message: "ok".to_string(),
            prompt_pending_id: None,
            refresh_location: false,
            mutated: false,
        }),
        IpcRequest::NotifyChange => Ok(CommandOutcome {
            message: "refreshed".to_string(),
            prompt_pending_id: None,
            refresh_location: false,
            mutated: true,
        }),
        IpcRequest::StartWork => {
            let (_, away) = db.start_work_with_away_tz(now_ts, SegmentSource::Manual, tz)?;
            Ok(CommandOutcome {
                message: "started work".to_string(),
                prompt_pending_id: away_prompt_id(away),
                refresh_location: false,
                mutated: true,
            })
        }
        IpcRequest::Pause { label } => {
            let (_, away) =
                db.start_break_with_away_tz(now_ts, label.as_deref(), SegmentSource::Manual, tz)?;
            Ok(CommandOutcome {
                message: "paused".to_string(),
                prompt_pending_id: away_prompt_id(away),
                refresh_location: false,
                mutated: true,
            })
        }
        IpcRequest::Resume => {
            let (_, away) = db.start_work_with_away_tz(now_ts, SegmentSource::Manual, tz)?;
            Ok(CommandOutcome {
                message: "resumed work".to_string(),
                prompt_pending_id: away_prompt_id(away),
                refresh_location: false,
                mutated: true,
            })
        }
        IpcRequest::Toggle { label } => {
            if db.active_open_away()?.is_some() {
                return handle_away_end(db, now_ts, tz);
            }
            match db.active_segment()?.map(|s| s.kind) {
                Some(SegmentKind::Work) => {
                    db.start_break(now_ts, label.as_deref(), SegmentSource::Manual)?;
                    Ok(CommandOutcome {
                        message: "paused".to_string(),
                        prompt_pending_id: None,
                        refresh_location: false,
                        mutated: true,
                    })
                }
                Some(SegmentKind::Break) => {
                    db.resume_work(now_ts, SegmentSource::Manual)?;
                    Ok(CommandOutcome {
                        message: "resumed work".to_string(),
                        prompt_pending_id: None,
                        refresh_location: false,
                        mutated: true,
                    })
                }
                None => {
                    db.start_work(now_ts, SegmentSource::Manual)?;
                    Ok(CommandOutcome {
                        message: "started work".to_string(),
                        prompt_pending_id: None,
                        refresh_location: false,
                        mutated: true,
                    })
                }
            }
        }
        IpcRequest::Stop => {
            let (_, away) = db.stop_active_with_away_tz(now_ts, SegmentSource::Manual, tz)?;
            Ok(CommandOutcome {
                message: "stopped".to_string(),
                prompt_pending_id: away_prompt_id(away),
                refresh_location: false,
                mutated: true,
            })
        }
        IpcRequest::SetLocation { date, location } => {
            let d = date.unwrap_or(today);
            db.set_day_location(d, location, "manual", now_ts)?;
            Ok(CommandOutcome {
                message: format!("location set to {location} for {d}"),
                prompt_pending_id: None,
                refresh_location: false,
                mutated: true,
            })
        }
        IpcRequest::SetDayStatus {
            date,
            status,
            portion,
        } => {
            let d = date.unwrap_or(today);
            db.set_day_status(d, *status, *portion, now_ts)?;
            Ok(CommandOutcome {
                message: format!("status set to {} for {d}", status.display_label()),
                prompt_pending_id: None,
                refresh_location: false,
                mutated: true,
            })
        }
        IpcRequest::AddNote {
            date,
            start_time,
            end_time,
            content,
        } => {
            let d = date.unwrap_or(today);
            db.add_note(
                d,
                start_time.as_deref(),
                end_time.as_deref(),
                content,
                now_ts,
            )?;
            Ok(CommandOutcome {
                message: format!("note added for {d}"),
                prompt_pending_id: None,
                refresh_location: false,
                mutated: true,
            })
        }
        IpcRequest::AwayStart { trigger } => {
            db.record_away_start(now_ts, trigger)?;
            Ok(CommandOutcome {
                message: format!("away started ({trigger})"),
                prompt_pending_id: None,
                refresh_location: false,
                mutated: true,
            })
        }
        IpcRequest::AwayEnd => handle_away_end(db, now_ts, tz),
        IpcRequest::ResolveAway {
            pending_id,
            resolution,
        } => {
            db.resolve_away(*pending_id, resolution, now_ts)?;
            Ok(CommandOutcome {
                message: format!("resolved away {pending_id}"),
                prompt_pending_id: None,
                refresh_location: matches!(resolution, AwayResolution::EndPreviousStartNew),
                mutated: true,
            })
        }
        IpcRequest::PrepareRestart => {
            // Never bump last_heartbeat_ts while an away interval is open (e.g. SSH upgrade while locked)
            if db.active_open_away()?.is_none() {
                db.update_heartbeat(now_ts)?;
            }
            db.set_restart_pending(now_ts)?;
            Ok(CommandOutcome {
                message: "prepared for daemon restart".to_string(),
                prompt_pending_id: None,
                refresh_location: false,
                mutated: true,
            })
        }
    }
}

pub fn execute_command(db: &Database, req: &IpcRequest, now_ts: i64) -> Result<CommandOutcome> {
    execute_command_with_tz(db, req, now_ts, &Local)
}

fn away_prompt_id(outcome: AwayEndOutcome) -> Option<i64> {
    match outcome {
        AwayEndOutcome::NeedsPrompt(p) => Some(p.id),
        AwayEndOutcome::AutoKeptWork | AwayEndOutcome::NotAway => None,
    }
}

fn handle_away_end<Tz: TimeZone>(db: &Database, now_ts: i64, tz: &Tz) -> Result<CommandOutcome> {
    let prompt_pending_id = match db.complete_away_end_with_tz(now_ts, tz)? {
        AwayEndOutcome::NeedsPrompt(p) => Some(p.id),
        AwayEndOutcome::AutoKeptWork | AwayEndOutcome::NotAway => None,
    };
    Ok(CommandOutcome {
        message: "away ended".to_string(),
        prompt_pending_id,
        refresh_location: true,
        mutated: true,
    })
}
