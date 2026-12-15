use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

use crate::error::Result;

pub fn data_dir() -> PathBuf {
    if let Ok(dir) = std::env::var("TIMETRACKER_DATA_DIR") {
        return PathBuf::from(dir);
    }
    dirs::data_local_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join("timetracker")
}

pub fn db_path() -> PathBuf {
    if let Ok(path) = std::env::var("TIMETRACKER_DB") {
        return PathBuf::from(path);
    }
    data_dir().join("timetracker.db")
}

pub fn current_uid() -> u32 {
    // SAFETY: geteuid has no preconditions and cannot fail.
    unsafe { libc::geteuid() }
}

pub fn socket_path() -> PathBuf {
    if let Ok(path) = std::env::var("TIMETRACKER_SOCKET") {
        return PathBuf::from(path);
    }
    if let Ok(runtime_dir) = std::env::var("XDG_RUNTIME_DIR") {
        if !runtime_dir.trim().is_empty() {
            return PathBuf::from(runtime_dir).join("timetracker.sock");
        }
    }
    PathBuf::from(format!(
        "/tmp/timetracker-{}/timetracker.sock",
        current_uid()
    ))
}

pub fn ensure_parent_dir(path: &Path) -> Result<()> {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent)?;
        }
    }
    Ok(())
}

/// Ensures the socket parent directory exists and is restricted to the current user (0700)
/// when falling back outside XDG_RUNTIME_DIR.
pub fn ensure_secure_socket_dir(sock_path: &Path) -> Result<()> {
    if let Some(parent) = sock_path.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent)?;
            if parent.starts_with("/tmp") {
                std::fs::set_permissions(parent, std::fs::Permissions::from_mode(0o700))?;
            }
        }
    }
    Ok(())
}
