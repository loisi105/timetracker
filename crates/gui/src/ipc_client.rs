use std::io::{BufRead, BufReader, ErrorKind, Write};
use std::os::unix::net::UnixStream;
use std::sync::mpsc;
use std::time::Duration;

use chrono::{Local, Utc};
use timetracker_core::{
    db_path, execute_command, socket_path, DaemonSnapshot, Database, IpcRequest, IpcResponse,
};

enum SocketError {
    DaemonOffline,
    Transport(String),
}

/// Sends an IPC request to `timetrackerd`.
/// Falls back to direct local execution via the shared `timetracker_core::execute_command`
/// ONLY when the daemon socket does not exist or refuses connections (never after a write
/// has already been transmitted to the daemon).
pub fn send_ipc(req: IpcRequest) -> anyhow::Result<DaemonSnapshot> {
    match try_send_socket(&req) {
        Ok(IpcResponse::Snapshot(s) | IpcResponse::Ok { snapshot: s, .. }) => Ok(s),
        Ok(IpcResponse::Error { message }) => anyhow::bail!(message),
        Err(SocketError::Transport(msg)) => anyhow::bail!(msg),
        Err(SocketError::DaemonOffline) => run_offline(req),
    }
}

fn run_offline(req: IpcRequest) -> anyhow::Result<DaemonSnapshot> {
    let db = Database::open(&db_path())?;
    let now = Utc::now().timestamp();
    let outcome = execute_command(&db, &req, now)?;
    if outcome.refresh_location {
        let today = Local::now().date_naive();
        if let Ok(settings) = db.get_settings() {
            if !settings.default_location.is_empty() {
                let _ = db.set_day_location(today, &settings.default_location, "default", now);
            }
        }
    }
    Ok(db.build_snapshot(now)?)
}

pub fn notify_daemon_refresh() {
    let _ = try_send_socket(&IpcRequest::NotifyChange);
}

fn try_send_socket(req: &IpcRequest) -> Result<IpcResponse, SocketError> {
    let sock = socket_path();
    let mut stream = match UnixStream::connect(&sock) {
        Ok(s) => s,
        Err(err)
            if matches!(
                err.kind(),
                ErrorKind::NotFound | ErrorKind::ConnectionRefused
            ) =>
        {
            return Err(SocketError::DaemonOffline);
        }
        Err(err) => return Err(SocketError::Transport(err.to_string())),
    };

    let _ = stream.set_read_timeout(Some(Duration::from_secs(4)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(4)));

    let mut payload =
        serde_json::to_string(req).map_err(|e| SocketError::Transport(e.to_string()))?;
    payload.push('\n');
    stream
        .write_all(payload.as_bytes())
        .map_err(|e| SocketError::Transport(format!("failed sending IPC request: {e}")))?;

    let mut reader = BufReader::new(stream);
    let mut line = String::new();
    let n = reader
        .read_line(&mut line)
        .map_err(|e| SocketError::Transport(format!("failed reading daemon reply: {e}")))?;
    if n == 0 {
        return Err(SocketError::Transport(
            "daemon closed IPC connection without replying".to_string(),
        ));
    }
    serde_json::from_str(&line).map_err(|e| SocketError::Transport(e.to_string()))
}

/// Spawns a lightweight background thread subscribed to `timetrackerd` live snapshot broadcasts.
/// Automatically reconnects with backoff if the daemon restarts.
pub fn spawn_snapshot_subscriber() -> mpsc::Receiver<DaemonSnapshot> {
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let sock = socket_path();
        loop {
            match UnixStream::connect(&sock) {
                Ok(mut stream) => {
                    let mut req = match serde_json::to_string(&IpcRequest::Subscribe) {
                        Ok(s) => s,
                        Err(_) => break,
                    };
                    req.push('\n');
                    if stream.write_all(req.as_bytes()).is_ok() {
                        let reader = BufReader::new(stream);
                        for line in reader.lines().map_while(Result::ok) {
                            if let Ok(IpcResponse::Snapshot(snap)) = serde_json::from_str(&line) {
                                if tx.send(snap).is_err() {
                                    return;
                                }
                            }
                        }
                    }
                    std::thread::sleep(Duration::from_secs(2));
                }
                Err(_) => {
                    std::thread::sleep(Duration::from_secs(3));
                }
            }
        }
    });
    rx
}
