//! Lifecycle of the `iphone_afc_helper.py` child process.

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use serde::Deserialize;
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::process::{Child, Command};
use tokio::sync::Mutex;

use crate::devices::{DeviceError, DeviceResult};
use crate::tools;

const START_TIMEOUT: Duration = Duration::from_secs(20);
const MAX_BACKOFF: Duration = Duration::from_secs(60);
const SCRIPT_NAME: &str = "iphone_afc_helper.py";

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Endpoint {
    pub base_url: String,
    pub token: String,
}

#[derive(Default)]
struct State {
    running: Option<(Child, Endpoint)>,
    failures: u32,
    retry_at: Option<Instant>,
}

pub struct HelperDaemon {
    script: Option<PathBuf>,
    pid_file: PathBuf,
    state: Mutex<State>,
    stopped: AtomicBool,
}

/// The interpreter that owns pymobiledevice3, from its launcher's shebang.
pub fn find_python() -> Option<PathBuf> {
    let from_shebang = tools::find_binary("pymobiledevice3").and_then(|launcher| {
        let bytes = std::fs::read(launcher).ok()?;
        let line = bytes.strip_prefix(b"#!")?.split(|b| *b == b'\n').next()?;
        Some(PathBuf::from(std::str::from_utf8(line).ok()?.trim()))
    });
    let fallback = dirs::home_dir().map(|h| h.join(".local/share/uv/tools/pymobiledevice3/bin/python"));
    [from_shebang, fallback].into_iter().flatten().find(|path| tools::is_executable(path))
}

impl HelperDaemon {
    pub fn new(script: Option<PathBuf>, pid_file: PathBuf) -> Self {
        Self { script, pid_file, state: Mutex::default(), stopped: AtomicBool::new(false) }
    }

    /// Returns the live endpoint, starting or restarting the helper when needed.
    pub async fn endpoint(&self) -> DeviceResult<Endpoint> {
        let mut state = self.state.lock().await;
        if self.stopped.load(Ordering::SeqCst) {
            return Err(DeviceError::new(503, "Mosaic is closing."));
        }
        if let Some((child, endpoint)) = &mut state.running {
            if matches!(child.try_wait(), Ok(None)) {
                return Ok(endpoint.clone());
            }
            state.running = None;
        }
        if state.retry_at.is_some_and(|at| Instant::now() < at) {
            return Err(DeviceError::new(503, "The iPhone bridge is restarting."));
        }
        match self.start().await {
            Ok((child, endpoint)) => {
                state.failures = 0;
                state.retry_at = None;
                state.running = Some((child, endpoint.clone()));
                Ok(endpoint)
            }
            Err(error) => {
                let delay = Duration::from_secs(3 << state.failures.min(5)).min(MAX_BACKOFF);
                state.failures += 1;
                state.retry_at = Some(Instant::now() + delay);
                Err(error)
            }
        }
    }

    async fn start(&self) -> DeviceResult<(Child, Endpoint)> {
        let unavailable = |message: &str| DeviceError::new(503, message);
        let script =
            self.script.as_ref().ok_or_else(|| unavailable("The iPhone bridge script is missing."))?;
        let python = find_python().ok_or_else(|| unavailable("pymobiledevice3 is not installed."))?;
        self.stop_orphan().await;

        // Port 0 lets the helper pick a free port and report it, which cannot race. The token
        // travels in the environment because arguments are visible to every user through `ps`.
        let mut child = Command::new(python)
            .arg(script)
            .args(["--serve", "--port", "0"])
            .env("MOSAIC_HELPER_TOKEN", hex::encode(rand::random::<[u8; 32]>()))
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .map_err(|e| unavailable(&format!("Could not start the iPhone bridge: {e}")))?;
        if let Some(pid) = child.id() {
            let _ = std::fs::write(&self.pid_file, pid.to_string());
        }
        let stdout = child.stdout.take().ok_or_else(|| unavailable("The iPhone bridge has no output."))?;
        let mut lines = BufReader::new(stdout).lines();
        let ready = tokio::time::timeout(START_TIMEOUT, async {
            while let Ok(Some(line)) = lines.next_line().await {
                if let Ok(endpoint) = serde_json::from_str::<Endpoint>(&line) {
                    return Some(endpoint);
                }
            }
            None
        })
        .await;
        match ready {
            Ok(Some(endpoint)) => Ok((child, endpoint)),
            _ => Err(unavailable("The iPhone bridge did not start.")),
        }
    }

    /// Stops a helper left behind by a crashed Mosaic. Only a process that is running our
    /// script *and* has lost its parent qualifies, so a second Mosaic window is unaffected.
    async fn stop_orphan(&self) {
        let Some(pid) = read_pid(&self.pid_file) else { return };
        let query = ["-o", "ppid=,command=", "-p", &pid.to_string()];
        let Some(line) = tools::stdout("ps", &query, Duration::from_secs(3)).await else { return };
        if line.starts_with("1 ") && line.contains(SCRIPT_NAME) {
            signal(pid, libc::SIGTERM);
        }
    }

    pub async fn shutdown(&self) {
        self.stopped.store(true, Ordering::SeqCst);
        let mut state = self.state.lock().await;
        if let Some((mut child, _)) = state.running.take() {
            if let Some(pid) = child.id() {
                signal(pid as i32, libc::SIGTERM);
            }
            // The helper closes its device sessions on SIGTERM; do not wait on it forever.
            if tokio::time::timeout(Duration::from_secs(3), child.wait()).await.is_err() {
                let _ = child.kill().await;
            }
            let _ = std::fs::remove_file(&self.pid_file);
        }
    }
}

fn read_pid(path: &Path) -> Option<i32> {
    std::fs::read_to_string(path).ok()?.trim().parse().ok().filter(|pid| *pid > 1)
}

fn signal(pid: i32, signal: i32) {
    // SAFETY: `kill` takes plain integers and has no memory effects in this process.
    unsafe {
        libc::kill(pid, signal);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Runs only where the helper and pymobiledevice3 are installed; needs no iPhone.
    #[tokio::test]
    async fn starts_restarts_and_stops_the_real_helper() {
        let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("../scripts").join(SCRIPT_NAME);
        if !script.exists() || find_python().is_none() {
            eprintln!("skipped: iPhone helper is not available");
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let daemon = HelperDaemon::new(Some(script), dir.path().join("helper.pid"));
        let first = daemon.endpoint().await.unwrap();
        assert_eq!(first.token.len(), 64);
        assert_eq!(daemon.endpoint().await.unwrap().base_url, first.base_url, "stays warm");

        let pid = read_pid(&daemon.pid_file).unwrap();
        signal(pid, libc::SIGKILL);
        tokio::time::sleep(Duration::from_millis(300)).await;
        let second = daemon.endpoint().await.unwrap();
        assert_ne!(second.token, first.token, "restarted after a crash");

        let pid = read_pid(&daemon.pid_file).unwrap();
        daemon.shutdown().await;
        assert_eq!(unsafe { libc::kill(pid, 0) }, -1, "no helper survives shutdown");
        assert!(daemon.endpoint().await.is_err(), "never restarts while quitting");
    }

    #[tokio::test]
    async fn missing_script_backs_off_instead_of_failing_hard() {
        let dir = tempfile::tempdir().unwrap();
        let daemon = HelperDaemon::new(None, dir.path().join("helper.pid"));
        assert!(daemon.endpoint().await.unwrap_err().message.contains("missing"));
        assert!(daemon.endpoint().await.unwrap_err().message.contains("restarting"));
    }
}
