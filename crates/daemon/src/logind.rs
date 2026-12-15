use std::sync::{Arc, Mutex};
use std::time::Duration;

use futures_util::StreamExt;
use timetracker_core::current_uid;
use tokio::sync::oneshot;
use tracing::{info, warn};
use zbus::{proxy, Connection, OwnedFd, OwnedObjectPath};

use crate::prompt::spawn_away_prompt;
use crate::state::{lock_core, DaemonCore};

#[proxy(
    interface = "org.freedesktop.login1.Manager",
    default_service = "org.freedesktop.login1",
    default_path = "/org/freedesktop/login1"
)]
trait LoginManager {
    #[zbus(signal)]
    fn prepare_for_shutdown(&self, start: bool) -> zbus::Result<()>;

    #[zbus(signal)]
    fn prepare_for_sleep(&self, start: bool) -> zbus::Result<()>;

    fn get_session(&self, session_id: &str) -> zbus::Result<OwnedObjectPath>;
    fn get_session_by_pid(&self, pid: u32) -> zbus::Result<OwnedObjectPath>;
    fn list_sessions(&self) -> zbus::Result<Vec<(String, u32, String, String, OwnedObjectPath)>>;

    fn inhibit(
        &self,
        what: &str,
        who: &str,
        why: &str,
        mode: &str,
    ) -> zbus::Result<OwnedFd>;
}

#[proxy(
    interface = "org.freedesktop.login1.Session",
    default_service = "org.freedesktop.login1"
)]
trait LoginSession {
    #[zbus(signal)]
    fn lock(&self) -> zbus::Result<()>;

    #[zbus(signal)]
    fn unlock(&self) -> zbus::Result<()>;

    #[zbus(property)]
    fn locked_hint(&self) -> zbus::Result<bool>;
}

/// Queries `org.freedesktop.login1.Session.LockedHint` once before daemon startup
/// (bounded by a short timeout so startup never stalls if system D-Bus is unavailable).
pub async fn query_initial_locked_hint() -> bool {
    let fut = async {
        let conn = Connection::system().await.ok()?;
        let manager = LoginManagerProxy::new(&conn).await.ok()?;
        let path = resolve_session_path(&manager).await?;
        let session = LoginSessionProxy::builder(&conn).path(path).build().await.ok()?;
        session.locked_hint().await.ok()
    };
    match tokio::time::timeout(Duration::from_secs(2), fut).await {
        Ok(Some(locked)) => {
            if locked {
                info!("initial logind Session.LockedHint is true (session starts locked)");
            }
            locked
        }
        _ => false,
    }
}

/// Supervises the systemd-logind D-Bus connection, reconnecting automatically if the bus restarts.
pub async fn run_logind_watcher(
    core: Arc<Mutex<DaemonCore>>,
    mut shutdown_tx: Option<oneshot::Sender<()>>,
) {
    loop {
        let should_exit = watch_once(Arc::clone(&core), &mut shutdown_tx).await;
        if should_exit {
            break;
        }
        warn!("systemd-logind watcher disconnected; retrying in 5s");
        tokio::time::sleep(Duration::from_secs(5)).await;
    }
}

async fn watch_once(
    core: Arc<Mutex<DaemonCore>>,
    shutdown_tx: &mut Option<oneshot::Sender<()>>,
) -> bool {
    let conn = match Connection::system().await {
        Ok(c) => c,
        Err(err) => {
            warn!(error = %err, "could not connect to system D-Bus; logind hooks unavailable");
            return false;
        }
    };

    let manager = match LoginManagerProxy::new(&conn).await {
        Ok(p) => p,
        Err(err) => {
            warn!(error = %err, "could not bind org.freedesktop.login1.Manager proxy");
            return false;
        }
    };

    let session_path = resolve_session_path(&manager).await;
    if let Some(ref path) = session_path {
        info!(session = %path.as_str(), "bound systemd-logind session watcher");
    } else {
        warn!("could not resolve systemd-logind session path; sleep/shutdown hooks still active");
    }

    // Hold a sleep delay inhibitor so logind waits until we persist away_start before freezing
    let sleep_inhibitor: Arc<Mutex<Option<OwnedFd>>> =
        Arc::new(Mutex::new(acquire_sleep_inhibitor(&manager).await));

    let sleep_core = Arc::clone(&core);
    let sleep_mgr = manager.clone();
    let sleep_inh = Arc::clone(&sleep_inhibitor);
    let sleep_task = tokio::spawn(async move {
        let Ok(mut sleep_stream) = sleep_mgr.receive_prepare_for_sleep().await else {
            warn!("failed to subscribe to PrepareForSleep");
            return;
        };
        while let Some(sig) = sleep_stream.next().await {
            if let Ok(args) = sig.args() {
                info!(sleeping = args.start, "logind PrepareForSleep signal");
                let prompt_id = {
                    let mut guard = lock_core(&sleep_core);
                    guard.on_sleep_change(args.start)
                };
                if args.start {
                    // DB write finished; release delay inhibitor so kernel can suspend immediately
                    if let Ok(mut guard) = sleep_inh.lock() {
                        guard.take();
                    }
                } else {
                    // Re-acquire sleep delay inhibitor for the next suspend cycle
                    let next_fd = acquire_sleep_inhibitor(&sleep_mgr).await;
                    if let Ok(mut guard) = sleep_inh.lock() {
                        *guard = next_fd;
                    }
                    if let Some(pid) = prompt_id {
                        spawn_away_prompt(Some(pid));
                    }
                }
            }
        }
    });

    let lock_task = session_path.map(|path| {
        let lock_core_ref = Arc::clone(&core);
        let conn_clone = conn.clone();
        tokio::spawn(async move {
            let Ok(session) = LoginSessionProxy::builder(&conn_clone)
                .path(path)
                .build()
                .await
            else {
                warn!("failed to build LoginSessionProxy");
                return;
            };

            let mut lock_stream = session.receive_lock().await.ok();
            let mut unlock_stream = session.receive_unlock().await.ok();
            let mut hint_stream = session.receive_locked_hint_changed().await;

            // Reconcile current LockedHint after subscribing (covers initial connect and every reconnect)
            if let Ok(locked) = session.locked_hint().await {
                let prompt_id = {
                    let mut guard = lock_core(&lock_core_ref);
                    guard.sync_lock_state(locked)
                };
                if let Some(pid) = prompt_id {
                    spawn_away_prompt(Some(pid));
                }
            }

            loop {
                tokio::select! {
                    Some(_) = async {
                        match lock_stream.as_mut() {
                            Some(s) => s.next().await,
                            None => std::future::pending().await,
                        }
                    } => {
                        info!("logind Session.Lock signal");
                        let mut guard = lock_core(&lock_core_ref);
                        guard.on_lock_change(true);
                    }
                    Some(_) = async {
                        match unlock_stream.as_mut() {
                            Some(s) => s.next().await,
                            None => std::future::pending().await,
                        }
                    } => {
                        info!("logind Session.Unlock signal");
                        let prompt_id = {
                            let mut guard = lock_core(&lock_core_ref);
                            guard.on_lock_change(false)
                        };
                        if let Some(pid) = prompt_id {
                            spawn_away_prompt(Some(pid));
                        }
                    }
                    Some(prop) = hint_stream.next() => {
                        if let Ok(locked) = prop.get().await {
                            info!(locked, "logind Session.LockedHint changed");
                            let prompt_id = {
                                let mut guard = lock_core(&lock_core_ref);
                                guard.on_lock_change(locked)
                            };
                            if let Some(pid) = prompt_id {
                                spawn_away_prompt(Some(pid));
                            }
                        }
                    }
                    else => break,
                }
            }
        })
    });

    let Ok(mut shutdown_stream) = manager.receive_prepare_for_shutdown().await else {
        warn!("failed to subscribe to PrepareForShutdown");
        sleep_task.abort();
        if let Some(t) = lock_task {
            t.abort();
        }
        return false;
    };

    let mut triggered_shutdown = false;
    while let Some(sig) = shutdown_stream.next().await {
        if let Ok(args) = sig.args() {
            if args.start {
                info!("logind PrepareForShutdown(true) received — stopping active session");
                if let Some(tx) = shutdown_tx.take() {
                    let _ = tx.send(());
                }
                triggered_shutdown = true;
                break;
            }
        }
    }

    sleep_task.abort();
    if let Some(t) = lock_task {
        t.abort();
    }
    triggered_shutdown
}

async fn acquire_sleep_inhibitor(manager: &LoginManagerProxy<'_>) -> Option<OwnedFd> {
    match manager
        .inhibit(
            "sleep",
            "TimeTracker",
            "Record away timestamp before suspend or hibernation",
            "delay",
        )
        .await
    {
        Ok(fd) => {
            info!("acquired systemd-logind sleep delay inhibitor");
            Some(fd)
        }
        Err(err) => {
            warn!(error = %err, "could not acquire sleep delay inhibitor (wall-clock gap fallback active)");
            None
        }
    }
}

async fn resolve_session_path(manager: &LoginManagerProxy<'_>) -> Option<OwnedObjectPath> {
    if let Ok(session_id) = std::env::var("XDG_SESSION_ID") {
        if !session_id.trim().is_empty() {
            if let Ok(path) = manager.get_session(session_id.trim()).await {
                return Some(path);
            }
        }
    }
    if let Ok(path) = manager.get_session_by_pid(std::process::id()).await {
        return Some(path);
    }
    if let Ok(path) = manager.get_session("auto").await {
        return Some(path);
    }
    let uid = current_uid();
    if let Ok(sessions) = manager.list_sessions().await {
        // Prefer a session attached to a seat (graphical session) belonging to our UID
        if let Some((_, _, _, _, path)) = sessions.iter().find(|(_, u, _, seat, _)| *u == uid && !seat.is_empty()) {
            return Some(path.clone());
        }
        if let Some((_, _, _, _, path)) = sessions.iter().find(|(_, u, _, _, _)| *u == uid) {
            return Some(path.clone());
        }
    }
    None
}
