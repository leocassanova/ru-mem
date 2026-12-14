// =============================================================================
// open-mem (Rust) — Advisory Write Lock
// Mirrors src/db/advisory-lock.ts
// =============================================================================

use anyhow::{bail, Result};
use std::fs::{File, OpenOptions};
use std::io::Write;
use std::path::Path;
use std::time::{Duration, Instant};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProcessRole {
    Plugin,
    Daemon,
    PlatformWorkerClaude,
    PlatformWorkerCursor,
    Maintenance,
}

impl ProcessRole {
    pub fn as_str(&self) -> &'static str {
        match self {
            ProcessRole::Plugin => "plugin",
            ProcessRole::Daemon => "daemon",
            ProcessRole::PlatformWorkerClaude => "platform-worker-claude",
            ProcessRole::PlatformWorkerCursor => "platform-worker-cursor",
            ProcessRole::Maintenance => "maintenance",
        }
    }
}

pub struct WriteLockHandle {
    lock_path: String,
    _file: File,
}

impl WriteLockHandle {
    pub fn release(self) {
        let _ = std::fs::remove_file(&self.lock_path);
    }
}

impl Drop for WriteLockHandle {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.lock_path);
    }
}

pub struct AcquireOptions {
    pub role: ProcessRole,
    pub timeout_ms: u64,
    pub retry_interval_ms: u64,
}

impl Default for AcquireOptions {
    fn default() -> Self {
        Self {
            role: ProcessRole::Plugin,
            timeout_ms: 5000,
            retry_interval_ms: 50,
        }
    }
}

pub fn acquire_write_lock(lock_path: &Path, options: AcquireOptions) -> Result<WriteLockHandle> {
    let start = Instant::now();
    let timeout = Duration::from_millis(options.timeout_ms);
    let interval = Duration::from_millis(options.retry_interval_ms.max(10));

    let path_str = lock_path.to_string_lossy().to_string();
    if let Some(parent) = lock_path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }

    loop {
        match OpenOptions::new().write(true).create_new(true).open(lock_path) {
            Ok(mut file) => {
                let pid = std::process::id();
                let metadata = serde_json::json!({
                    "pid": pid,
                    "role": options.role.as_str(),
                    "hostname": std::env::var("HOSTNAME").unwrap_or_else(|_| "localhost".into()),
                    "acquiredAt": chrono::Utc::now().to_rfc3339(),
                });
                let _ = file.write_all(metadata.to_string().as_bytes());
                let _ = file.flush();
                return Ok(WriteLockHandle {
                    lock_path: path_str,
                    _file: file,
                });
            }
            Err(_) => {
                if start.elapsed() >= timeout {
                    bail!("Timed out acquiring advisory write lock after {}ms (path={})", options.timeout_ms, path_str);
                }
                std::thread::sleep(interval);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_advisory_lock_acquire_release() {
        let path = std::env::temp_dir().join(format!("om-lock-test-{}.lock", std::process::id()));
        let _ = std::fs::remove_file(&path);

        let handle = acquire_write_lock(&path, AcquireOptions::default()).unwrap();
        assert!(path.exists());

        // Second acquire should timeout quickly
        let res = acquire_write_lock(&path, AcquireOptions { timeout_ms: 100, retry_interval_ms: 10, ..Default::default() });
        assert!(res.is_err());

        handle.release();
        assert!(!path.exists());
    }
}
