//! Mosaic without a window: the same media bridge and workspace, driven by `media-bridge`.
//!
//! Prints exactly one JSON line to stdout, either `"ok": true` once it is ready or the reason it
//! could not start. The session token is only ever written to `.mosaic/bridge.json`.

use std::io::Write;
use std::sync::Arc;
use std::time::Duration;

use serde_json::{json, Value};

use crate::cli::{Options, USAGE};
use crate::http_server;
use crate::instance::{InstanceError, InstanceGuard};
use crate::state::{asset_roots, AppCore, Paths};

/// Why headless mode could not start.
struct Failure {
    code: &'static str,
    message: String,
    /// Details of the Mosaic that is already running.
    running: Option<Value>,
}

impl Failure {
    fn new(code: &'static str, message: impl ToString) -> Self {
        Self { code, message: message.to_string(), running: None }
    }

    fn to_json(&self) -> Value {
        let mut line = json!({ "ok": false, "error": self.code, "message": self.message });
        if let (Some(line), Some(Value::Object(running))) = (line.as_object_mut(), self.running.clone()) {
            line.extend(running);
        }
        line
    }
}

impl From<InstanceError> for Failure {
    fn from(error: InstanceError) -> Self {
        let running = match &error {
            InstanceError::Conflict(conflict) => serde_json::to_value(&conflict.0).ok(),
            InstanceError::Io(_) => return Self::new("startup_failed", error),
        };
        Self { running, ..Self::new("already_running", error) }
    }
}

/// The reader may have gone away, which must not stop Mosaic.
fn print_line(line: impl std::fmt::Display) {
    let mut stdout = std::io::stdout().lock();
    let _ = writeln!(stdout, "{line}").and_then(|()| stdout.flush());
}

/// Runs headless mode with the options of this process and returns its exit code.
pub fn run_cli() -> i32 {
    let options = Options::from_env();
    if options.help {
        print_line(USAGE);
        return 0;
    }
    if options.version {
        print_line(format!("mosaic {}", env!("CARGO_PKG_VERSION")));
        return 0;
    }
    if let Some(problem) = options.problem {
        print_line(Failure::new("invalid_arguments", problem).to_json());
        return 2;
    }
    let runtime = match tokio::runtime::Builder::new_multi_thread().enable_all().build() {
        Ok(runtime) => runtime,
        Err(error) => {
            print_line(Failure::new("startup_failed", error).to_json());
            return 1;
        }
    };
    let result = runtime.block_on(async {
        let paths = Paths::standard(asset_roots(None)).map_err(|e| Failure::new("startup_failed", e))?;
        run(paths, options.workspace, stop_requested()?, print_line).await
    });
    // Ends the remaining tasks. A scan of a slow drive must not hold up the exit.
    runtime.shutdown_timeout(Duration::from_secs(2));
    match result {
        Ok(()) => 0,
        Err(failure) => {
            print_line(failure.to_json());
            1
        }
    }
}

/// Runs until `stop` resolves or `POST /api/shutdown` arrives, then cleans up after itself.
async fn run(
    paths: Paths,
    workspace: Option<String>,
    stop: impl std::future::Future<Output = ()>,
    ready: impl FnOnce(Value),
) -> Result<(), Failure> {
    // First of all, so a refused start changes nothing that belongs to the running Mosaic.
    let instance = InstanceGuard::acquire(paths.config_dir(), "headless")?;
    let core = AppCore::new(paths, "headless", Arc::new(|_, _| {}))
        .map_err(|e| Failure::new("startup_failed", e))?;
    core.hold_instance(instance);
    let result = async {
        let bridge = http_server::start(&core).await.map_err(|e| Failure::new("startup_failed", e))?;
        core.open_startup_workspace(workspace).await.map_err(|e| Failure::new("workspace_unavailable", e))?;
        let poller = tokio::spawn(core.clone().poll_devices());
        ready(json!({
            "ok": true,
            "mode": core.mode,
            "pid": std::process::id(),
            "baseUrl": bridge.base_url,
            "port": bridge.port,
            "workspace": core.workspace(),
        }));
        tokio::select! {
            () = stop => {}
            () = core.stop_requested.notified() => {}
        }
        poller.abort();
        Ok(())
    }
    .await;
    // Also after a failed start, to give back the lock and the bridge file.
    core.shutdown().await;
    result
}

/// Resolves on Ctrl+C, a request to terminate, or when the terminal closes.
#[cfg(unix)]
fn stop_requested() -> Result<impl std::future::Future<Output = ()>, Failure> {
    use tokio::signal::unix::{signal, SignalKind};
    let listen = |kind| signal(kind).map_err(|e| Failure::new("startup_failed", e));
    let mut interrupt = listen(SignalKind::interrupt())?;
    let mut terminate = listen(SignalKind::terminate())?;
    // Listening would undo `nohup`.
    let hangup = (!crate::platform::ignores_hangup()).then(|| listen(SignalKind::hangup())).transpose()?;
    Ok(async move {
        let hangup = async {
            match hangup {
                Some(mut hangup) => hangup.recv().await,
                None => std::future::pending().await,
            }
        };
        tokio::select! {
            _ = interrupt.recv() => {}
            _ = terminate.recv() => {}
            _ = hangup => {}
        }
    })
}

#[cfg(windows)]
fn stop_requested() -> Result<impl std::future::Future<Output = ()>, Failure> {
    use tokio::signal::windows;
    let failed = |e: std::io::Error| Failure::new("startup_failed", e);
    let mut interrupt = windows::ctrl_c().map_err(failed)?;
    let mut interrupt_group = windows::ctrl_break().map_err(failed)?;
    let mut close = windows::ctrl_close().map_err(failed)?;
    let mut shutdown = windows::ctrl_shutdown().map_err(failed)?;
    Ok(async move {
        tokio::select! {
            _ = interrupt.recv() => {}
            _ = interrupt_group.recv() => {}
            _ = close.recv() => {}
            _ = shutdown.recv() => {}
        }
    })
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::*;
    use crate::workspace::{bridge_path, read_json, temp_cache_dir};

    fn paths(dir: &Path) -> Paths {
        Paths {
            config_file: dir.join("config/config.json"),
            cache_dir: dir.join("cache"),
            volumes_root: dir.join("no-volumes"),
            assets: Vec::new(),
        }
    }

    struct Running {
        ready: Value,
        task: tokio::task::JoinHandle<Result<(), Failure>>,
        stop: tokio::sync::oneshot::Sender<()>,
    }

    async fn start(dir: &Path, workspace: &Path) -> Running {
        let (tell, told) = tokio::sync::oneshot::channel();
        let (stop, stopped) = tokio::sync::oneshot::channel::<()>();
        let run = run(
            paths(dir),
            Some(workspace.to_str().unwrap().into()),
            async move { stopped.await.unwrap_or(()) },
            move |line| tell.send(line).unwrap(),
        );
        let task = tokio::spawn(run);
        Running { ready: told.await.unwrap(), task, stop }
    }

    #[tokio::test]
    async fn serves_a_workspace_and_leaves_nothing_behind() {
        let dir = tempfile::tempdir().unwrap();
        let ws = dir.path().join("ws");
        for by_request in [true, false] {
            let running = start(dir.path(), &ws).await;
            let ws = crate::platform::canonicalize(&ws).unwrap();
            assert_eq!((&running.ready["ok"], &running.ready["mode"]), (&json!(true), &json!("headless")));
            assert_eq!(running.ready["workspace"], ws.to_str().unwrap());
            let bridge: Value = read_json(&bridge_path(&ws)).unwrap().unwrap();
            assert_eq!((&bridge["mode"], &bridge["pid"]), (&json!("headless"), &running.ready["pid"]));
            let token = bridge["token"].as_str().unwrap();
            assert!(!running.ready.to_string().contains(token), "the token is never printed");
            let instance: Value = read_json(&dir.path().join("config/instance.json")).unwrap().unwrap();
            assert_eq!(instance["baseUrl"], running.ready["baseUrl"]);
            assert_eq!(instance["workspace"], running.ready["workspace"]);
            assert!(!instance.to_string().contains(token));
            std::fs::write(temp_cache_dir(&ws).join("a.wav"), b"x").unwrap();

            let refused = run(paths(dir.path()), None, std::future::pending(), |_| {}).await;
            let refused = refused.err().unwrap().to_json();
            assert_eq!((&refused["ok"], &refused["error"]), (&json!(false), &json!("already_running")));
            assert_eq!(refused["baseUrl"], running.ready["baseUrl"]);
            assert_eq!(read_json::<Value>(&bridge_path(&ws)).unwrap().unwrap(), bridge, "left alone");

            let base = running.ready["baseUrl"].as_str().unwrap();
            let client = reqwest::Client::builder().no_proxy().build().unwrap();
            if by_request {
                let request = client.post(format!("{base}/api/shutdown")).bearer_auth(token);
                let response = request.send().await.unwrap();
                assert_eq!(response.status(), 200);
                assert_eq!(response.json::<Value>().await.unwrap(), json!({ "ok": true, "stopping": true }));
            } else {
                running.stop.send(()).unwrap();
            }
            let ended = tokio::time::timeout(Duration::from_secs(10), running.task).await;
            assert!(ended.expect("stops promptly").unwrap().is_ok());
            assert!(!bridge_path(&ws).exists());
            assert!(!dir.path().join("config/instance.json").exists());
            assert_eq!(std::fs::read_dir(temp_cache_dir(&ws)).unwrap().count(), 0);
            assert!(client.get(format!("{base}/health")).send().await.is_err(), "no longer listening");
        }
    }

    #[tokio::test]
    async fn an_unusable_workspace_fails_and_gives_back_the_lock() {
        let dir = tempfile::tempdir().unwrap();
        let bad = dir.path().join("DCIM/ws").to_string_lossy().into_owned();
        let failed = run(paths(dir.path()), Some(bad), std::future::pending(), |_| panic!("not ready")).await;
        let failed = failed.err().unwrap().to_json();
        assert_eq!(failed["error"], "workspace_unavailable");
        assert!(!dir.path().join("DCIM").exists());
        assert!(InstanceGuard::acquire(&dir.path().join("config"), "desktop").is_ok());
    }
}
