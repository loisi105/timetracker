mod logind;
mod prompt;
mod state;
mod wifi;

use std::os::unix::fs::PermissionsExt;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::Context;
use chrono::Local;
use timetracker_core::{
    current_uid, db_path, ensure_secure_socket_dir, socket_path, Database, IpcRequest, IpcResponse,
};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::{UnixListener, UnixStream};
use tokio::signal::unix::{signal, SignalKind};
use tokio::sync::oneshot;
use tracing::{error, info, warn};

use crate::logind::{query_initial_locked_hint, run_logind_watcher};
use crate::prompt::spawn_away_prompt;
use crate::state::{lock_core, DaemonCore};
use crate::wifi::detect_location_from_wifi;

const MAX_IPC_LINE_BYTES: u64 = 64 * 1024;
const IPC_READ_TIMEOUT: Duration = Duration::from_secs(5);

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "timetrackerd=info".into()),
        )
        .init();

    let db_file = db_path();
    info!(db = %db_file.display(), "starting timetrackerd");
    let db = Database::open(&db_file).context("failed to open SQLite database")?;

    let sock_file = socket_path();
    ensure_secure_socket_dir(&sock_file)?;

    if sock_file.exists() {
        if UnixStream::connect(&sock_file).await.is_ok() {
            anyhow::bail!(
                "another timetrackerd instance is already running at {}",
                sock_file.display()
            );
        }
        let _ = std::fs::remove_file(&sock_file);
    }

    let listener = UnixListener::bind(&sock_file)
        .with_context(|| format!("failed to bind Unix socket {}", sock_file.display()))?;
    std::fs::set_permissions(&sock_file, std::fs::Permissions::from_mode(0o600))?;
    info!(socket = %sock_file.display(), "listening on Unix socket");

    let initially_locked = query_initial_locked_hint().await;
    let core = Arc::new(Mutex::new(DaemonCore::new(db)));
    let startup_prompt = {
        let mut guard = lock_core(&core);
        guard.startup(initially_locked)?
    };
    if let Some(pid) = startup_prompt {
        spawn_away_prompt(Some(pid));
    }

    // Spawn non-blocking Wi-Fi check outside the mutex on startup
    spawn_wifi_check(Arc::clone(&core));

    let (shutdown_tx, mut shutdown_rx) = oneshot::channel::<()>();

    tokio::spawn(run_logind_watcher(Arc::clone(&core), Some(shutdown_tx)));

    // Single central 15s tick: broadcasts ONE snapshot to all subscribers, writes heartbeat every 30s
    let tick_core = Arc::clone(&core);
    tokio::spawn(async move {
        let mut interval = tokio::time::interval(Duration::from_secs(15));
        interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        interval.tick().await;
        let mut tick_count: u64 = 0;
        loop {
            interval.tick().await;
            tick_count += 1;
            if tick_count.is_multiple_of(2) {
                let prompt_id = {
                    let mut guard = lock_core(&tick_core);
                    guard.tick_heartbeat()
                };
                if let Some(pid) = prompt_id {
                    spawn_away_prompt(Some(pid));
                }
                spawn_wifi_check(Arc::clone(&tick_core));
            } else {
                let mut guard = lock_core(&tick_core);
                guard.broadcast_snapshot();
            }
        }
    });

    let ipc_core = Arc::clone(&core);
    let accept_task = tokio::spawn(async move {
        loop {
            match listener.accept().await {
                Ok((stream, _)) => {
                    let client_core = Arc::clone(&ipc_core);
                    tokio::spawn(async move {
                        if let Err(err) = handle_client(stream, client_core).await {
                            warn!(error = %err, "IPC client handler error");
                        }
                    });
                }
                Err(err) => {
                    error!(error = %err, "UnixListener accept error");
                    tokio::time::sleep(Duration::from_millis(200)).await;
                }
            }
        }
    });

    let mut sigterm = signal(SignalKind::terminate())?;
    let mut sigint = signal(SignalKind::interrupt())?;

    let is_system_shutdown = tokio::select! {
        _ = sigterm.recv() => { info!("received SIGTERM"); false }
        _ = sigint.recv() => { info!("received SIGINT"); false }
        _ = &mut shutdown_rx => { info!("received logind shutdown notification"); true }
    };

    accept_task.abort();
    {
        let mut guard = lock_core(&core);
        guard.shutdown(is_system_shutdown);
    }
    let _ = std::fs::remove_file(&sock_file);
    info!("timetrackerd exited cleanly");
    Ok(())
}

fn spawn_wifi_check(core: Arc<Mutex<DaemonCore>>) {
    let today = Local::now().date_naive();
    let rules = {
        let guard = lock_core(&core);
        guard.wifi_rules_if_needed(today)
    };
    let Some(rules) = rules else {
        return;
    };
    tokio::spawn(async move {
        let detected = tokio::task::spawn_blocking(move || detect_location_from_wifi(&rules))
            .await
            .ok()
            .flatten();
        if let Some(loc) = detected {
            let mut guard = lock_core(&core);
            guard.apply_wifi_location(today, &loc);
        }
    });
}

async fn handle_client(stream: UnixStream, core: Arc<Mutex<DaemonCore>>) -> anyhow::Result<()> {
    // Fail-closed: reject connections unless peer UID explicitly matches our UID
    match stream.peer_cred() {
        Ok(cred) if cred.uid() == current_uid() => {}
        Ok(cred) => {
            warn!(peer_uid = cred.uid(), "rejected IPC connection from foreign UID");
            return Ok(());
        }
        Err(err) => {
            warn!(error = %err, "rejected IPC connection: failed to read peer credentials");
            return Ok(());
        }
    }

    let (reader, mut writer) = stream.into_split();
    let mut limited = BufReader::new(reader.take(MAX_IPC_LINE_BYTES));
    let mut line = String::new();

    match tokio::time::timeout(IPC_READ_TIMEOUT, limited.read_line(&mut line)).await {
        Ok(Ok(0)) => return Ok(()),
        Ok(Ok(_)) => {}
        Ok(Err(e)) => return Err(e.into()),
        Err(_) => {
            warn!("IPC client timed out while sending request");
            return Ok(());
        }
    }

    let req: IpcRequest = match serde_json::from_str(&line) {
        Ok(r) => r,
        Err(err) => {
            let resp = IpcResponse::Error {
                message: format!("invalid request JSON: {err}"),
            };
            let mut out = serde_json::to_string(&resp)?;
            out.push('\n');
            writer.write_all(out.as_bytes()).await?;
            return Ok(());
        }
    };

    if matches!(req, IpcRequest::Subscribe) {
        let (initial, mut rx) = {
            let mut guard = lock_core(&core);
            (guard.snapshot()?, guard.tx.subscribe())
        };

        let mut out = serde_json::to_string(&IpcResponse::Snapshot(initial))?;
        out.push('\n');
        writer.write_all(out.as_bytes()).await?;

        // Subscribers passively forward centrally computed broadcasts (zero per-subscriber DB load)
        loop {
            match rx.recv().await {
                Ok(snap) => {
                    let mut out = serde_json::to_string(&IpcResponse::Snapshot(snap))?;
                    out.push('\n');
                    if writer.write_all(out.as_bytes()).await.is_err() {
                        break;
                    }
                }
                Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
            }
        }
        return Ok(());
    }

    let (resp, prompt_id) = {
        let mut guard = lock_core(&core);
        guard.handle_request(req)
    };

    let mut out = serde_json::to_string(&resp)?;
    out.push('\n');
    writer.write_all(out.as_bytes()).await?;

    if let Some(pid) = prompt_id {
        spawn_away_prompt(Some(pid));
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use timetracker_core::TrackerState;

    #[tokio::test]
    async fn unix_socket_ipc_round_trip_and_subscribe() {
        let dir = std::env::temp_dir().join(format!("tt-ipc-test-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let sock = dir.join("test.sock");
        let _ = std::fs::remove_file(&sock);

        let listener = UnixListener::bind(&sock).unwrap();
        let db = Database::open_in_memory().unwrap();
        let core = Arc::new(Mutex::new(DaemonCore::new(db)));
        {
            let mut g = lock_core(&core);
            g.startup(false).unwrap();
        }

        let accept_core = Arc::clone(&core);
        let srv = tokio::spawn(async move {
            for _ in 0..3 {
                if let Ok((stream, _)) = listener.accept().await {
                    let c = Arc::clone(&accept_core);
                    tokio::spawn(async move {
                        let _ = handle_client(stream, c).await;
                    });
                }
            }
        });

        // 1. Pause Lunch over Unix socket
        let mut s1 = UnixStream::connect(&sock).await.unwrap();
        let mut req = serde_json::to_string(&IpcRequest::Pause {
            label: Some("Lunch".to_string()),
        })
        .unwrap();
        req.push('\n');
        s1.write_all(req.as_bytes()).await.unwrap();
        let mut r1 = BufReader::new(s1);
        let mut line = String::new();
        r1.read_line(&mut line).await.unwrap();
        let resp: IpcResponse = serde_json::from_str(&line).unwrap();
        match resp {
            IpcResponse::Ok { snapshot, .. } => {
                assert_eq!(snapshot.state, TrackerState::Paused);
                assert_eq!(
                    snapshot.active_segment.as_ref().and_then(|s| s.label.as_deref()),
                    Some("Lunch")
                );
            }
            other => panic!("unexpected response: {other:?}"),
        }

        // 2. Subscribe receives initial snapshot + live update on Resume
        let mut sub = UnixStream::connect(&sock).await.unwrap();
        let mut sub_req = serde_json::to_string(&IpcRequest::Subscribe).unwrap();
        sub_req.push('\n');
        sub.write_all(sub_req.as_bytes()).await.unwrap();
        let mut sub_reader = BufReader::new(sub);
        let mut init_line = String::new();
        sub_reader.read_line(&mut init_line).await.unwrap();
        let init_resp: IpcResponse = serde_json::from_str(&init_line).unwrap();
        assert!(matches!(init_resp, IpcResponse::Snapshot(s) if s.state == TrackerState::Paused));

        let mut s2 = UnixStream::connect(&sock).await.unwrap();
        let mut res_req = serde_json::to_string(&IpcRequest::Resume).unwrap();
        res_req.push('\n');
        s2.write_all(res_req.as_bytes()).await.unwrap();

        let mut push_line = String::new();
        tokio::time::timeout(Duration::from_secs(2), sub_reader.read_line(&mut push_line))
            .await
            .unwrap()
            .unwrap();
        let push_resp: IpcResponse = serde_json::from_str(&push_line).unwrap();
        assert!(matches!(push_resp, IpcResponse::Snapshot(s) if s.state == TrackerState::Working));

        srv.abort();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn unix_socket_ipc_handles_invalid_json_eof_and_get_snapshot() {
        let dir = std::env::temp_dir().join(format!("tt-ipc-err-test-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let sock = dir.join("test.sock");
        let _ = std::fs::remove_file(&sock);

        let listener = UnixListener::bind(&sock).unwrap();
        let db = Database::open_in_memory().unwrap();
        let core = Arc::new(Mutex::new(DaemonCore::new(db)));

        let accept_core = Arc::clone(&core);
        let srv = tokio::spawn(async move {
            for _ in 0..3 {
                if let Ok((stream, _)) = listener.accept().await {
                    let c = Arc::clone(&accept_core);
                    tokio::spawn(async move {
                        let _ = handle_client(stream, c).await;
                    });
                }
            }
        });

        // 1. Invalid JSON -> IpcResponse::Error
        let mut s1 = UnixStream::connect(&sock).await.unwrap();
        s1.write_all(b"{not-valid-json\n").await.unwrap();
        let mut r1 = BufReader::new(s1);
        let mut line = String::new();
        r1.read_line(&mut line).await.unwrap();
        let resp: IpcResponse = serde_json::from_str(&line).unwrap();
        assert!(matches!(resp, IpcResponse::Error { message } if message.contains("invalid request JSON")));

        // 2. Immediate EOF -> server closes cleanly without panicking
        let s2 = UnixStream::connect(&sock).await.unwrap();
        drop(s2);

        // 3. GetSnapshot -> IpcResponse::Snapshot
        let mut s3 = UnixStream::connect(&sock).await.unwrap();
        let mut req = serde_json::to_string(&IpcRequest::GetSnapshot).unwrap();
        req.push('\n');
        s3.write_all(req.as_bytes()).await.unwrap();
        let mut r3 = BufReader::new(s3);
        let mut snap_line = String::new();
        r3.read_line(&mut snap_line).await.unwrap();
        let snap_resp: IpcResponse = serde_json::from_str(&snap_line).unwrap();
        assert!(matches!(snap_resp, IpcResponse::Snapshot(s) if s.state == TrackerState::Stopped));

        srv.abort();
        let _ = std::fs::remove_dir_all(&dir);
    }
}
