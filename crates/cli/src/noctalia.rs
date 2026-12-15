use std::path::Path;
use std::time::Duration;

use anyhow::Result;
use timetracker_core::{
    build_noctalia_payload, db_path, offline_noctalia_payload, socket_path, IpcRequest,
    IpcResponse,
};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::UnixStream;

use crate::client::fetch_snapshot_with_status_from;

pub async fn render_once_from(sock: &Path, db_file: &Path) -> Result<String> {
    let payload = match fetch_snapshot_with_status_from(sock, db_file).await {
        Ok((snap, true)) => build_noctalia_payload(&snap),
        _ => offline_noctalia_payload(),
    };
    Ok(serde_json::to_string(&payload)?)
}

pub async fn print_once() -> Result<()> {
    println!("{}", render_once_from(&socket_path(), &db_path()).await?);
    Ok(())
}

pub async fn run_watch() -> Result<()> {
    let sock = socket_path();
    loop {
        match UnixStream::connect(&sock).await {
            Ok(mut stream) => {
                let mut req = serde_json::to_string(&IpcRequest::Subscribe)?;
                req.push('\n');
                if stream.write_all(req.as_bytes()).await.is_ok() {
                    let mut lines = BufReader::new(stream).lines();
                    while let Ok(Some(line)) = lines.next_line().await {
                        if let Ok(IpcResponse::Snapshot(snap)) = serde_json::from_str(&line) {
                            let payload = build_noctalia_payload(&snap);
                            println!("{}", serde_json::to_string(&payload)?);
                        }
                    }
                }
                println!("{}", serde_json::to_string(&offline_noctalia_payload())?);
                tokio::time::sleep(Duration::from_secs(2)).await;
            }
            Err(_) => {
                println!("{}", serde_json::to_string(&offline_noctalia_payload())?);
                tokio::time::sleep(Duration::from_secs(3)).await;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Utc;
    use timetracker_core::{Database, NoctaliaPayload};
    use tokio::net::UnixListener;

    #[tokio::test]
    async fn render_once_from_handles_online_and_offline() {
        let dir = std::env::temp_dir().join(format!(
            "tt-cli-noctalia-test-{}-{}",
            std::process::id(),
            Utc::now().timestamp_nanos_opt().unwrap_or(0)
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let sock = dir.join("daemon.sock");
        let db_file = dir.join("missing.db");

        // Offline -> offline payload JSON
        let offline_json = render_once_from(&sock, &db_file).await.unwrap();
        let offline: NoctaliaPayload = serde_json::from_str(&offline_json).unwrap();
        assert!(!offline.online);
        assert_eq!(offline.text, "Offline");

        // Online -> live snapshot payload JSON
        let listener = UnixListener::bind(&sock).unwrap();
        let snap = Database::open_in_memory()
            .unwrap()
            .build_snapshot(Utc::now().timestamp())
            .unwrap();
        let srv = tokio::spawn(async move {
            if let Ok((mut s, _)) = listener.accept().await {
                let mut buf = String::new();
                let mut r = BufReader::new(&mut s);
                let _ = r.read_line(&mut buf).await;
                let mut out = serde_json::to_string(&IpcResponse::Snapshot(snap)).unwrap();
                out.push('\n');
                let _ = s.write_all(out.as_bytes()).await;
            }
        });

        let online_json = render_once_from(&sock, &db_file).await.unwrap();
        let online: NoctaliaPayload = serde_json::from_str(&online_json).unwrap();
        assert!(online.online);
        assert_eq!(online.state_label, "Stopped");

        srv.abort();
        let _ = std::fs::remove_dir_all(&dir);
    }
}
