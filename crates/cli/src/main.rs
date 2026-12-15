mod client;
mod noctalia;
mod output;
mod waybar;

use std::path::PathBuf;
use std::process::Stdio;

use anyhow::{Context, Result};
use chrono::NaiveDate;
use clap::{CommandFactory, Parser, Subcommand, ValueEnum};
use clap_complete::Shell;
use timetracker_core::{AbsencePortion, AwayResolution, DayStatus, IpcRequest};

use crate::client::{fetch_snapshot_with_status, send_and_unwrap};
use crate::output::{print_status, run_export, run_import, ExportFormat};

#[derive(Parser)]
#[command(name = "tt", about = "Local time tracker CLI, Waybar & Noctalia companion")]
struct Cli {
    #[command(subcommand)]
    command: Commands,
}

#[derive(Subcommand)]
enum Commands {
    /// Show current tracker status, daily/weekly progress, and overtime balance
    Status {
        /// Output raw snapshot JSON
        #[arg(long)]
        json: bool,
    },
    /// Toggle between working and paused (starts work if stopped)
    Toggle {
        /// Optional break label if transitioning into pause
        label: Option<String>,
    },
    /// Start a work session
    Start,
    /// Pause work for a break
    Pause {
        /// Break reason (e.g. Lunch, Break)
        label: Option<String>,
    },
    /// Resume working from a break
    Resume,
    /// Stop the current workday
    Stop,
    /// Set work location (home_office, office, or custom label)
    Loc {
        location: String,
        #[arg(long)]
        date: Option<NaiveDate>,
    },
    /// Set day absence status (normal, sick, vacation, public-holiday)
    StatusDay {
        #[arg(value_enum)]
        status: DayStatusArg,
        #[arg(long, value_enum, default_value_t = PortionArg::Full)]
        portion: PortionArg,
        #[arg(long)]
        date: Option<NaiveDate>,
    },
    /// Add a day note or timestamped meeting annotation
    Note {
        content: String,
        #[arg(long)]
        start: Option<String>,
        #[arg(long)]
        end: Option<String>,
        #[arg(long)]
        date: Option<NaiveDate>,
    },
    /// Notify daemon that user went away (hook for lock/sleep scripts)
    AwayStart {
        #[arg(long, value_enum, default_value_t = TriggerArg::Lock)]
        trigger: TriggerArg,
    },
    /// Notify daemon that user returned from lock/sleep
    AwayEnd,
    /// Resolve a pending away prompt from the CLI
    ResolveAway {
        pending_id: i64,
        #[arg(value_enum)]
        action: ResolveActionArg,
        #[arg(long)]
        label: Option<String>,
    },
    /// Mark next daemon restart as intentional so active work/breaks are preserved
    PrepareRestart,
    /// Output JSON formatted for Waybar custom module
    Waybar {
        /// Stream live updates continuously
        #[arg(long)]
        watch: bool,
    },
    /// Output JSON formatted for the Noctalia Shell plugin
    Noctalia {
        /// Stream live updates continuously
        #[arg(long)]
        watch: bool,
    },
    /// Export monthly overview, custom date range, or full JSON backup
    Export {
        #[arg(value_enum)]
        format: ExportFormat,
        /// Month in YYYY-MM format (defaults to current month)
        #[arg(long)]
        month: Option<String>,
        /// Custom range start date (YYYY-MM-DD)
        #[arg(long)]
        from: Option<NaiveDate>,
        /// Custom range end date (YYYY-MM-DD)
        #[arg(long)]
        to: Option<NaiveDate>,
        /// Output file path (prints to stdout if omitted)
        #[arg(long, short)]
        out: Option<PathBuf>,
    },
    /// Restore a full JSON backup created by `tt export json`
    Import {
        /// Path to backup JSON file
        file: PathBuf,
    },
    /// Launch the native GTK4 desktop UI
    Gui {
        /// Open compact away classification modal (optionally for a specific pending ID)
        #[arg(long)]
        prompt: Option<Option<i64>>,
    },
    /// Generate shell completion script with command descriptions (fish, zsh, bash)
    Completions {
        #[arg(value_enum)]
        shell: Shell,
    },
}

#[derive(Clone, Copy, ValueEnum)]
enum DayStatusArg {
    Normal,
    Sick,
    Vacation,
    PublicHoliday,
}

impl From<DayStatusArg> for DayStatus {
    fn from(v: DayStatusArg) -> Self {
        match v {
            DayStatusArg::Normal => DayStatus::Normal,
            DayStatusArg::Sick => DayStatus::Sick,
            DayStatusArg::Vacation => DayStatus::Vacation,
            DayStatusArg::PublicHoliday => DayStatus::PublicHoliday,
        }
    }
}

#[derive(Clone, Copy, ValueEnum)]
enum PortionArg {
    Full,
    Half,
    Remainder,
}

impl From<PortionArg> for AbsencePortion {
    fn from(v: PortionArg) -> Self {
        match v {
            PortionArg::Full => AbsencePortion::Full,
            PortionArg::Half => AbsencePortion::Half,
            PortionArg::Remainder => AbsencePortion::Remainder,
        }
    }
}

#[derive(Clone, Copy, ValueEnum)]
enum TriggerArg {
    Lock,
    Sleep,
    Hibernate,
    ManualHook,
}

impl TriggerArg {
    fn as_str(&self) -> &'static str {
        match self {
            TriggerArg::Lock => "lock",
            TriggerArg::Sleep => "sleep",
            TriggerArg::Hibernate => "hibernate",
            TriggerArg::ManualHook => "manual_hook",
        }
    }
}

#[derive(Clone, Copy, ValueEnum)]
enum ResolveActionArg {
    Work,
    Break,
    End,
    Split,
}

#[tokio::main]
async fn main() -> Result<()> {
    let cli = Cli::parse();

    match cli.command {
        Commands::Status { json } => {
            let (snap, online) = fetch_snapshot_with_status().await?;
            if json {
                println!("{}", serde_json::to_string_pretty(&snap)?);
            } else {
                print_status(&snap, online);
            }
        }
        Commands::Toggle { label } => {
            print_status(&send_and_unwrap(IpcRequest::Toggle { label }).await?, true);
        }
        Commands::Start => {
            print_status(&send_and_unwrap(IpcRequest::StartWork).await?, true);
        }
        Commands::Pause { label } => {
            print_status(&send_and_unwrap(IpcRequest::Pause { label }).await?, true);
        }
        Commands::Resume => {
            print_status(&send_and_unwrap(IpcRequest::Resume).await?, true);
        }
        Commands::Stop => {
            print_status(&send_and_unwrap(IpcRequest::Stop).await?, true);
        }
        Commands::Loc { location, date } => {
            print_status(
                &send_and_unwrap(IpcRequest::SetLocation { date, location }).await?,
                true,
            );
        }
        Commands::StatusDay {
            status,
            portion,
            date,
        } => {
            print_status(
                &send_and_unwrap(IpcRequest::SetDayStatus {
                    date,
                    status: status.into(),
                    portion: portion.into(),
                })
                .await?,
                true,
            );
        }
        Commands::Note {
            content,
            start,
            end,
            date,
        } => {
            print_status(
                &send_and_unwrap(IpcRequest::AddNote {
                    date,
                    start_time: start,
                    end_time: end,
                    content,
                })
                .await?,
                true,
            );
        }
        Commands::AwayStart { trigger } => {
            let _ = send_and_unwrap(IpcRequest::AwayStart {
                trigger: trigger.as_str().to_string(),
            })
            .await?;
        }
        Commands::AwayEnd => {
            let _ = send_and_unwrap(IpcRequest::AwayEnd).await?;
        }
        Commands::ResolveAway {
            pending_id,
            action,
            label,
        } => {
            let resolution = match action {
                ResolveActionArg::Work => AwayResolution::KeepWork,
                ResolveActionArg::Break => AwayResolution::MarkBreak { label },
                ResolveActionArg::End => AwayResolution::EndWorkday,
                ResolveActionArg::Split => AwayResolution::EndPreviousStartNew,
            };
            print_status(
                &send_and_unwrap(IpcRequest::ResolveAway {
                    pending_id,
                    resolution,
                })
                .await?,
                true,
            );
        }
        Commands::PrepareRestart => {
            let _ = send_and_unwrap(IpcRequest::PrepareRestart).await?;
        }
        Commands::Waybar { watch } => {
            if watch {
                waybar::run_watch().await?;
            } else {
                waybar::print_once().await?;
            }
        }
        Commands::Noctalia { watch } => {
            if watch {
                noctalia::run_watch().await?;
            } else {
                noctalia::print_once().await?;
            }
        }
        Commands::Export {
            format,
            month,
            from,
            to,
            out,
        } => {
            run_export(format, month.as_deref(), from, to, out)?;
        }
        Commands::Import { file } => {
            run_import(file).await?;
        }
        Commands::Gui { prompt } => launch_gui(prompt)?,
        Commands::Completions { shell } => {
            use std::io::Write;
            let mut cmd = Cli::command();
            let mut buf = Vec::new();
            clap_complete::generate(shell, &mut cmd, "tt", &mut buf);
            let _ = std::io::stdout().write_all(&buf);
        }
    }

    Ok(())
}

fn launch_gui(prompt: Option<Option<i64>>) -> Result<()> {
    let bin = resolve_gui_binary();
    let mut cmd = std::process::Command::new(&bin);
    if let Some(maybe_id) = prompt {
        cmd.arg("--prompt");
        if let Some(id) = maybe_id {
            cmd.arg(id.to_string());
        }
    }
    // Hyprland places a new window on the workspace recorded in this token, which we
    // inherit from whoever launched `tt` (e.g. Noctalia, started via exec-once at login).
    // Without it, the window opens on the currently active workspace.
    cmd.env_remove("HL_INITIAL_WORKSPACE_TOKEN");
    cmd.stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .with_context(|| format!("failed to launch {}", bin.display()))?;
    Ok(())
}

fn resolve_gui_binary() -> PathBuf {
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            let sibling = dir.join("timetracker-gui");
            if sibling.exists() {
                return sibling;
            }
        }
    }
    PathBuf::from("timetracker-gui")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cli_arg_enums_convert_accurately() {
        assert_eq!(DayStatus::from(DayStatusArg::Normal), DayStatus::Normal);
        assert_eq!(DayStatus::from(DayStatusArg::Sick), DayStatus::Sick);
        assert_eq!(DayStatus::from(DayStatusArg::Vacation), DayStatus::Vacation);
        assert_eq!(
            DayStatus::from(DayStatusArg::PublicHoliday),
            DayStatus::PublicHoliday
        );

        assert_eq!(AbsencePortion::from(PortionArg::Full), AbsencePortion::Full);
        assert_eq!(AbsencePortion::from(PortionArg::Half), AbsencePortion::Half);
        assert_eq!(
            AbsencePortion::from(PortionArg::Remainder),
            AbsencePortion::Remainder
        );

        assert_eq!(TriggerArg::Lock.as_str(), "lock");
        assert_eq!(TriggerArg::Sleep.as_str(), "sleep");
        assert_eq!(TriggerArg::Hibernate.as_str(), "hibernate");
        assert_eq!(TriggerArg::ManualHook.as_str(), "manual_hook");
    }

    #[test]
    fn cli_parses_subcommands_and_flags() {
        let cli = Cli::try_parse_from(["tt", "status", "--json"]).unwrap();
        assert!(matches!(cli.command, Commands::Status { json: true }));

        let cli = Cli::try_parse_from(["tt", "toggle", "Lunch"]).unwrap();
        assert!(matches!(
            cli.command,
            Commands::Toggle { label: Some(ref l) } if l == "Lunch"
        ));

        let cli = Cli::try_parse_from([
            "tt",
            "status-day",
            "public-holiday",
            "--portion",
            "remainder",
            "--date",
            "2026-12-25",
        ])
        .unwrap();
        assert!(matches!(
            cli.command,
            Commands::StatusDay {
                status: DayStatusArg::PublicHoliday,
                portion: PortionArg::Remainder,
                date: Some(d),
            } if d == NaiveDate::from_ymd_opt(2026, 12, 25).unwrap()
        ));

        let cli = Cli::try_parse_from([
            "tt",
            "note",
            "Sprint planning",
            "--start",
            "10:00",
            "--end",
            "11:00",
        ])
        .unwrap();
        assert!(matches!(
            cli.command,
            Commands::Note {
                ref content,
                start: Some(ref s),
                end: Some(ref e),
                date: None,
            } if content == "Sprint planning" && s == "10:00" && e == "11:00"
        ));

        let cli = Cli::try_parse_from([
            "tt",
            "resolve-away",
            "42",
            "break",
            "--label",
            "Doctor",
        ])
        .unwrap();
        assert!(matches!(
            cli.command,
            Commands::ResolveAway {
                pending_id: 42,
                action: ResolveActionArg::Break,
                label: Some(ref l),
            } if l == "Doctor"
        ));

        let cli = Cli::try_parse_from([
            "tt",
            "export",
            "html",
            "--from",
            "2026-12-01",
            "--to",
            "2026-12-15",
            "-o",
            "report.html",
        ])
        .unwrap();
        assert!(matches!(
            cli.command,
            Commands::Export {
                format: ExportFormat::Html,
                month: None,
                from: Some(_),
                to: Some(_),
                out: Some(ref p),
            } if p == &PathBuf::from("report.html")
        ));

        let cli = Cli::try_parse_from(["tt", "away-start", "--trigger", "manual-hook"]).unwrap();
        assert!(matches!(
            cli.command,
            Commands::AwayStart {
                trigger: TriggerArg::ManualHook
            }
        ));

        let cli = Cli::try_parse_from(["tt", "gui", "--prompt", "7"]).unwrap();
        assert!(matches!(
            cli.command,
            Commands::Gui {
                prompt: Some(Some(7))
            }
        ));

        assert!(Cli::try_parse_from(["tt", "unknown-cmd"]).is_err());
    }
}
