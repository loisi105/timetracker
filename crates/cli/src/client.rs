use std::path::Path;
use std::time::Duration;

use anyhow::{Context, Result};
use chrono::Utc;
use timetracker_core::{
    db_path, socket_path, DaemonSnapshot, Database, IpcRequest, IpcResponse, TrackerState,
};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::UnixStream;

const IPC_TIMEOUT: Duration = Duration::from_secs(3);

pub async fn send_request_to(sock: &Path, req: IpcRequest) -> Result<IpcResponse> {
    let mut stream = tokio::time::timeout(IPC_TIMEOUT, UnixStream::connect(sock))
        .await
        .context("timed out connecting to timetrackerd")?
        .with_context(|| format!("cannot connect to timetrackerd at {}", sock.display()))?;

    let mut payload = serde_json::to_string(&req)?;
    payload.push('\n');
    tokio::time::timeout(IPC_TIMEOUT, stream.write_all(payload.as_bytes()))
        .await
        .context("timed out sending IPC request")??;

    let mut reader = BufReader::new(stream);
    let mut line = String::new();
    let n = tokio::time::timeout(IPC_TIMEOUT, reader.read_line(&mut line))
        .await
        .context("timed out waiting for timetrackerd response")??;
    if n == 0 {
        anyhow::bail!("timetrackerd closed the connection without replying");
    }
    Ok(serde_json::from_str(&line)?)
}

pub async fn send_and_unwrap(req: IpcRequest) -> Result<DaemonSnapshot> {
    send_and_unwrap_to(&socket_path(), req).await
}

pub async fn send_and_unwrap_to(sock: &Path, req: IpcRequest) -> Result<DaemonSnapshot> {
    match send_request_to(sock, req).await? {
        IpcResponse::Snapshot(s) | IpcResponse::Ok { snapshot: s, .. } => Ok(s),
        IpcResponse::Error { message } => anyhow::bail!(message),
    }
}

/// Returns `(snapshot, daemon_online)`. When the daemon is offline, reads SQLite strictly read-only
/// and reports `Stopped` so the user is never misled into thinking tracking is active.
pub async fn fetch_snapshot_with_status() -> Result<(DaemonSnapshot, bool)> {
    fetch_snapshot_with_status_from(&socket_path(), &db_path()).await
}

pub async fn fetch_snapshot_with_status_from(
    sock: &Path,
    db_file: &Path,
) -> Result<(DaemonSnapshot, bool)> {
    if let Ok(snap) = send_and_unwrap_to(sock, IpcRequest::GetSnapshot).await {
        return Ok((snap, true));
    }
    let db = Database::open_read_only(db_file).with_context(|| {
        format!(
            "timetrackerd is offline and no database exists at {}",
            db_file.display()
        )
    })?;
    let mut snap = db.build_snapshot(Utc::now().timestamp())?;
    snap.state = TrackerState::Stopped;
    snap.active_segment = None;
    Ok((snap, false))
}

#[cfg(test)]
mod tests {
    use super::*;
    use timetracker_core::SegmentSource;
    use tokio::net::UnixListener;

    #[tokio::test]
    async fn send_and_unwrap_handles_ok_error_and_eof() {
        let dir = std::env::temp_dir().join(format!(
            "tt-cli-client-test-{}-{}",
            std::process::id(),
            Utc::now().timestamp_nanos_opt().unwrap_or(0)
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let sock = dir.join("daemon.sock");

        let listener = UnixListener::bind(&sock).unwrap();
        let sample_snap = Database::open_in_memory()
            .unwrap()
            .build_snapshot(Utc::now().timestamp())
            .unwrap();
        let ok_snap = sample_snap.clone();

        let srv = tokio::spawn(async move {
            // 1. Snapshot response
            if let Ok((mut s, _)) = listener.accept().await {
                let mut buf = String::new();
                let mut r = BufReader::new(&mut s);
                let _ = r.read_line(&mut buf).await;
                let mut out = serde_json::to_string(&IpcResponse::Snapshot(ok_snap)).unwrap();
                out.push('\n');
                let _ = s.write_all(out.as_bytes()).await;
            }
            // 2. Error response
            if let Ok((mut s, _)) = listener.accept().await {
                let mut buf = String::new();
                let mut r = BufReader::new(&mut s);
                let _ = r.read_line(&mut buf).await;
                let mut out = serde_json::to_string(&IpcResponse::Error {
                    message: "boom".to_string(),
                })
                .unwrap();
                out.push('\n');
                let _ = s.write_all(out.as_bytes()).await;
            }
            // 3. Read request then close cleanly without replying -> EOF
            if let Ok((mut s, _)) = listener.accept().await {
                let mut buf = String::new();
                let mut r = BufReader::new(&mut s);
                let _ = r.read_line(&mut buf).await;
                drop(s);
            }
        });

        let (snap, online) = fetch_snapshot_with_status_from(&sock, &dir.join("unused.db"))
            .await
            .unwrap();
        assert!(online);
        assert_eq!(snap.state, sample_snap.state);

        let err = send_and_unwrap_to(&sock, IpcRequest::Stop)
            .await
            .unwrap_err();
        assert!(err.to_string().contains("boom"));

        let eof_err = send_request_to(&sock, IpcRequest::GetSnapshot)
            .await
            .unwrap_err();
        assert!(eof_err.to_string().contains("without replying"));

        srv.abort();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn offline_fallback_reads_sqlite_readonly_and_forces_stopped_state() {
        let dir = std::env::temp_dir().join(format!(
            "tt-cli-offline-test-{}-{}",
            std::process::id(),
            Utc::now().timestamp_nanos_opt().unwrap_or(0)
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let missing_sock = dir.join("missing.sock");
        let db_file = dir.join("timetracker.db");

        // Missing both socket and DB -> error
        assert!(fetch_snapshot_with_status_from(&missing_sock, &db_file)
            .await
            .is_err());

        // Populate DB with an active work segment (as if daemon died unexpectedly)
        let now = Utc::now().timestamp();
        {
            let db = Database::open(&db_file).unwrap();
            db.start_work(now - 600, SegmentSource::Manual).unwrap();
        }

        let (snap, online) = fetch_snapshot_with_status_from(&missing_sock, &db_file)
            .await
            .unwrap();
        assert!(!online);
        assert_eq!(snap.state, TrackerState::Stopped);
        assert!(snap.active_segment.is_none());

        let _ = std::fs::remove_dir_all(&dir);
    }
}
