//! Makes sure only one Mosaic runs at a time, whether as a window or headless.
//!
//! The lock on `instance.lock` decides. The system releases it when the process ends, even after
//! a crash, so it can never go stale. `instance.json` only describes who holds it.

use std::fs::{self, File};
use std::io;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::models::now_iso;
use crate::platform;
use crate::workspace::{read_json, write_json};

const LOCK_FILE: &str = "instance.lock";
const INFO_FILE: &str = "instance.json";

/// `instance.json`. Never holds the session token.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InstanceInfo {
    pub pid: u32,
    /// `desktop` or `headless`.
    pub mode: String,
    #[serde(default)]
    pub workspace: Option<String>,
    #[serde(default)]
    pub base_url: Option<String>,
    #[serde(default)]
    pub port: Option<u16>,
    #[serde(default)]
    pub started_at: String,
}

/// Another Mosaic is running. Its details are missing while it is still starting.
#[derive(Debug, Clone, PartialEq)]
pub struct InstanceConflict(pub Option<InstanceInfo>);

impl std::fmt::Display for InstanceConflict {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let Some(info) = &self.0 else { return f.write_str("Mosaic is already running.") };
        let mode = if info.mode == "headless" { "headless mode" } else { "desktop mode" };
        write!(f, "Mosaic is already running in {mode} (process {}", info.pid)?;
        if let Some(workspace) = &info.workspace {
            write!(f, ", workspace {workspace}")?;
        }
        if let Some(url) = &info.base_url {
            write!(f, ", {url}")?;
        }
        f.write_str("). Only one Mosaic can run at a time.")
    }
}

#[derive(Debug)]
pub enum InstanceError {
    Conflict(InstanceConflict),
    Io(io::Error),
}

impl std::fmt::Display for InstanceError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Conflict(conflict) => conflict.fmt(f),
            Self::Io(error) => write!(f, "Mosaic could not check whether it is already running: {error}"),
        }
    }
}

impl std::error::Error for InstanceError {}

impl From<io::Error> for InstanceError {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}

/// Held for as long as this process is the running Mosaic.
#[derive(Debug)]
pub struct InstanceGuard {
    lock: File,
    info_path: PathBuf,
    info: InstanceInfo,
}

impl InstanceGuard {
    /// `config_dir` is Mosaic's own settings folder. Returns at once when another Mosaic runs.
    pub fn acquire(config_dir: &Path, mode: &str) -> Result<Self, InstanceError> {
        fs::create_dir_all(config_dir)?;
        let info_path = config_dir.join(INFO_FILE);
        // Never deleted: locking a file that another process is replacing would lock nothing.
        let mut options = File::options();
        let options = options.read(true).write(true).create(true).truncate(false);
        let lock = options.open(config_dir.join(LOCK_FILE))?;
        if !platform::try_lock_exclusive(&lock)? {
            return Err(InstanceError::Conflict(InstanceConflict(read_json(&info_path).ok().flatten())));
        }
        let info = InstanceInfo {
            pid: std::process::id(),
            mode: mode.into(),
            workspace: None,
            base_url: None,
            port: None,
            started_at: now_iso(),
        };
        let mut guard = Self { lock, info_path, info };
        guard.update(|_| {})?;
        Ok(guard)
    }

    pub fn update(&mut self, change: impl FnOnce(&mut InstanceInfo)) -> io::Result<()> {
        change(&mut self.info);
        write_json(&self.info_path, &self.info, 0o600)
    }
}

impl Drop for InstanceGuard {
    fn drop(&mut self) {
        // Before unlocking, so this can never remove the file of the next Mosaic.
        let _ = fs::remove_file(&self.info_path);
        let _ = platform::unlock(&self.lock);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_second_instance_is_refused_until_the_first_ends() {
        let dir = tempfile::tempdir().unwrap();
        let config = dir.path().join("com.mosaic.desktop");
        let mut first = InstanceGuard::acquire(&config, "desktop").unwrap();
        first
            .update(|info| {
                info.workspace = Some("/ws".into());
                info.base_url = Some("http://127.0.0.1:4000".into());
                info.port = Some(4000);
            })
            .unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = config.join(INFO_FILE).metadata().unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
        }

        let InstanceError::Conflict(conflict) = InstanceGuard::acquire(&config, "headless").unwrap_err()
        else {
            panic!("expected a conflict");
        };
        let info = conflict.0.clone().unwrap();
        assert_eq!((info.pid, info.mode.as_str(), info.port), (std::process::id(), "desktop", Some(4000)));
        let message = conflict.to_string();
        for part in ["desktop mode", "/ws", "http://127.0.0.1:4000", &std::process::id().to_string()] {
            assert!(message.contains(part), "{message}");
        }
        assert!(config.join(INFO_FILE).exists(), "a refused start leaves the running one alone");

        drop(first);
        assert!(!config.join(INFO_FILE).exists());
        let second = InstanceGuard::acquire(&config, "headless").unwrap();
        assert_eq!(second.info.mode, "headless");
    }

    #[test]
    fn details_left_by_a_crash_do_not_block_a_start() {
        let dir = tempfile::tempdir().unwrap();
        for stale in ["{ half", r#"{"pid":1,"mode":"headless"}"#] {
            fs::write(dir.path().join(INFO_FILE), stale).unwrap();
            let guard = InstanceGuard::acquire(dir.path(), "desktop").unwrap();
            let info: InstanceInfo = read_json(&dir.path().join(INFO_FILE)).unwrap().unwrap();
            assert_eq!(info, guard.info);
        }
    }
}
