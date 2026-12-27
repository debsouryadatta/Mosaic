//! Shared application state, independent of the Tauri runtime.

use std::collections::HashMap;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, RwLock, Weak};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::cache::ThumbCache;
use crate::daemon::HelperDaemon;
use crate::devices::iphone::IphoneLayer;
use crate::devices::volume::VolumeLayer;
use crate::devices::DeviceManager;
use crate::instance::InstanceGuard;
use crate::models::{AppSettings, WorkspaceSummary};
use crate::platform;
use crate::thumbs::Thumbnailer;
use crate::urls::Urls;
use crate::workspace::{self, WorkspaceWatcher};

const DEVICE_POLL: Duration = Duration::from_secs(3);
const PREVIEW_IDLE: Duration = Duration::from_secs(300);
const MB: u64 = 1024 * 1024;
/// How long quitting waits for responses that are still being sent.
const SERVER_GRACE: Duration = Duration::from_millis(500);
/// Names Mosaic's folders for settings and cache. Same as `identifier` in `tauri.conf.json`.
const IDENTIFIER: &str = "com.mosaic.desktop";

pub type Emitter = Arc<dyn Fn(&str, Value) + Send + Sync>;

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Config {
    pub settings: AppSettings,
    pub recent_workspaces: Vec<WorkspaceSummary>,
    pub last_cleaned_at: Option<String>,
}

pub struct Paths {
    pub config_file: PathBuf,
    pub cache_dir: PathBuf,
    pub volumes_root: PathBuf,
    /// Folders that may contain `scripts/`, `templates/` and `helpers/`, best first.
    pub assets: Vec<PathBuf>,
}

impl Paths {
    /// Where the desktop app and headless mode both keep their files.
    pub fn standard(assets: Vec<PathBuf>) -> io::Result<Self> {
        let missing = |what| io::Error::other(format!("The system did not report a {what} folder"));
        Ok(Self {
            config_file: dirs::config_dir()
                .ok_or_else(|| missing("settings"))?
                .join(IDENTIFIER)
                .join("config.json"),
            cache_dir: dirs::cache_dir().ok_or_else(|| missing("cache"))?.join(IDENTIFIER),
            volumes_root: platform::volumes_root(),
            assets,
        })
    }

    pub fn config_dir(&self) -> &Path {
        self.config_file.parent().unwrap_or(Path::new("."))
    }
}

/// Folders that may hold `scripts/`, `templates/` and `helpers/`: the repository while
/// developing, the installed app once packaged. `bundle` is where Tauri keeps its resources.
pub fn asset_roots(bundle: Option<PathBuf>) -> Vec<PathBuf> {
    let repository = Path::new(env!("CARGO_MANIFEST_DIR")).parent().map(Path::to_path_buf);
    let program = std::env::current_exe().and_then(|path| path.canonicalize()).ok();
    let program = program.as_deref().and_then(Path::parent);
    let installed = ["../Resources", "../lib/Mosaic", "../lib/mosaic", "."];
    let installed = installed.iter().filter_map(|folder| Some(program?.join(folder)));
    let mut packaged: Vec<_> = bundle.into_iter().chain(installed).collect();
    packaged.retain(|root| root.join("scripts").is_dir());
    if cfg!(debug_assertions) {
        repository.into_iter().chain(packaged).collect()
    } else {
        packaged.into_iter().chain(repository).collect()
    }
}

pub struct AppCore {
    me: Weak<AppCore>,
    pub urls: Arc<Urls>,
    pub devices: DeviceManager,
    pub assets: Vec<PathBuf>,
    pub pulling: tokio::sync::Mutex<()>,
    pub switching: tokio::sync::Mutex<()>,
    /// Keeps the settings here and in the workspace in step.
    pub saving_settings: tokio::sync::Mutex<()>,
    /// `desktop` or `headless`.
    pub mode: &'static str,
    /// Set off by `POST /api/shutdown` in headless mode.
    pub stop_requested: Arc<tokio::sync::Notify>,
    /// Turns true once, to stop the media server.
    pub closing: tokio::sync::watch::Sender<bool>,
    pub server: Mutex<Option<tokio::task::JoinHandle<()>>>,
    instance: Mutex<Option<InstanceGuard>>,
    config_file: PathBuf,
    config: Mutex<Config>,
    workspace: RwLock<Option<PathBuf>>,
    watcher: Mutex<Option<WorkspaceWatcher>>,
    emitter: Emitter,
    /// Last payload per event, so a watcher echo of our own change is not sent twice.
    sent: Mutex<HashMap<String, Value>>,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|e| e.into_inner())
}

/// Whether the saved default can not be a workspace on this computer: it was removed together with
/// an earlier layout, comes from another system, or is on a device.
fn is_unusable_default(dir: &str) -> bool {
    if workspace::checked_location(dir).is_err() {
        return true;
    }
    let foreign = if cfg!(target_os = "macos") { "/home/" } else { "/Users/" };
    !Path::new(dir).is_dir() && (dir.ends_with("/Mosaic/workspace") || dir.starts_with(foreign))
}

fn sanitize(mut settings: AppSettings) -> AppSettings {
    let defaults = AppSettings::default();
    settings.thumbnail_cache_cap_mb = settings.thumbnail_cache_cap_mb.clamp(50, 500);
    if !settings.temp_warning_gb.is_finite() || settings.temp_warning_gb <= 0.0 {
        settings.temp_warning_gb = defaults.temp_warning_gb;
    }
    if !["dark-pure", "dark-carbon", "light-pure", "light-paper"].contains(&settings.theme.as_str()) {
        settings.theme = defaults.theme;
    }
    settings.default_workspace_dir = settings.default_workspace_dir.trim().to_string();
    if is_unusable_default(&settings.default_workspace_dir) {
        settings.default_workspace_dir = workspace::default_workspace_dir();
    }
    settings
}

impl AppCore {
    pub fn new(paths: Paths, mode: &'static str, emitter: Emitter) -> io::Result<Arc<Self>> {
        let mut config: Config = match workspace::read_json(&paths.config_file) {
            Ok(config) => config.unwrap_or_default(),
            Err(error) => {
                // Keep the unreadable file for the user instead of silently replacing it.
                log!("starting with default settings: {error}");
                let _ = std::fs::rename(&paths.config_file, paths.config_file.with_extension("json.bak"));
                Config::default()
            }
        };
        config.settings = sanitize(config.settings);
        let cap = config.settings.thumbnail_cache_cap_mb * MB;
        let cache = Arc::new(ThumbCache::open(paths.cache_dir.join("thumbs"), cap)?);
        let script = paths
            .assets
            .iter()
            .map(|root| root.join("scripts/iphone_afc_helper.py"))
            .find(|script| script.is_file());
        let daemon = HelperDaemon::new(script, paths.cache_dir.join("iphone-helper.pid"));
        let urls = Arc::new(Urls::default());

        Ok(Arc::new_cyclic(|me: &Weak<AppCore>| {
            let probed = me.clone();
            Self {
                me: me.clone(),
                devices: DeviceManager {
                    volumes: Arc::new(VolumeLayer::new(paths.volumes_root)),
                    iphone: Arc::new(IphoneLayer::new(daemon)),
                    android: Arc::default(),
                    previews: Arc::default(),
                    prober: Arc::default(),
                    cache,
                    thumbs: Thumbnailer::new(paths.cache_dir.join("scratch")),
                    urls: urls.clone(),
                    // Sent directly: `emit` would drop the second event for the same device.
                    on_probed: Arc::new(move |device_id| {
                        if let Some(core) = probed.upgrade() {
                            core.send("media:updated", json!({ "deviceId": device_id }));
                        }
                    }),
                    snapshot: RwLock::default(),
                    thumb_locks: (0..256).map(|_| tokio::sync::Mutex::default()).collect(),
                },
                urls,
                assets: paths.assets,
                pulling: tokio::sync::Mutex::default(),
                switching: tokio::sync::Mutex::default(),
                saving_settings: tokio::sync::Mutex::default(),
                mode,
                stop_requested: Arc::default(),
                closing: tokio::sync::watch::Sender::new(false),
                server: Mutex::default(),
                instance: Mutex::default(),
                config_file: paths.config_file,
                config: Mutex::new(config),
                workspace: RwLock::default(),
                watcher: Mutex::default(),
                emitter,
                sent: Mutex::default(),
            }
        }))
    }

    /// Runs filesystem work off the async threads.
    pub async fn blocking<T, F>(&self, work: F) -> T
    where
        T: Send + 'static,
        F: FnOnce(&AppCore) -> T + Send + 'static,
    {
        let core = self.me.upgrade().expect("AppCore is alive while one of its methods runs");
        match tokio::task::spawn_blocking(move || work(&core)).await {
            Ok(value) => value,
            Err(error) => std::panic::resume_unwind(error.into_panic()),
        }
    }

    // ---------- Events ----------

    fn send(&self, event: &str, payload: Value) {
        (self.emitter)(event, payload);
    }

    /// Emits only when the payload differs from the last one for this event.
    pub fn emit<T: Serialize>(&self, event: &str, payload: &T) {
        let Ok(payload) = serde_json::to_value(payload) else { return };
        {
            let mut sent = lock(&self.sent);
            if sent.get(event) == Some(&payload) {
                return;
            }
            sent.insert(event.to_string(), payload.clone());
        }
        self.send(event, payload);
    }

    // ---------- Settings ----------

    pub fn config(&self) -> MutexGuard<'_, Config> {
        lock(&self.config)
    }

    pub fn settings(&self) -> AppSettings {
        self.config().settings.clone()
    }

    pub fn update_config(&self, change: impl FnOnce(&mut Config)) {
        let mut config = self.config();
        change(&mut config);
        let saved = self
            .config_file
            .parent()
            .map_or(Ok(()), std::fs::create_dir_all)
            .and_then(|()| workspace::write_json(&self.config_file, &*config, 0o600));
        if let Err(error) = saved {
            log!("could not save settings: {error}");
        }
    }

    /// Puts settings into effect and saves them. The caller holds `saving_settings`.
    pub fn apply_settings(&self, settings: AppSettings) -> AppSettings {
        let settings = sanitize(settings);
        self.devices.cache.set_cap(settings.thumbnail_cache_cap_mb * MB);
        self.update_config(|config| config.settings = settings.clone());
        settings
    }

    // ---------- Single instance ----------

    /// Keeps the lock until [`Self::shutdown`].
    pub fn hold_instance(&self, guard: InstanceGuard) {
        *lock(&self.instance) = Some(guard);
    }

    /// Tells a second Mosaic where this one can be reached.
    pub fn describe_instance(&self) {
        let workspace = self.workspace().map(|root| root.to_string_lossy().into_owned());
        let bridge = self.urls.bridge();
        let mut instance = lock(&self.instance);
        let Some(instance) = instance.as_mut() else { return };
        let updated = instance.update(|info| {
            info.workspace = workspace;
            info.base_url = bridge.map(|b| b.base_url.clone());
            info.port = bridge.map(|b| b.port);
        });
        if let Err(error) = updated {
            log!("could not update instance.json: {error}");
        }
    }

    // ---------- Workspace ----------

    pub fn workspace(&self) -> Option<PathBuf> {
        self.workspace.read().unwrap_or_else(|e| e.into_inner()).clone()
    }

    pub fn require_workspace(&self) -> Result<PathBuf, String> {
        self.workspace().ok_or_else(|| "Open a workspace first.".to_string())
    }

    pub fn set_workspace(&self, root: Option<PathBuf>, watcher: Option<WorkspaceWatcher>) {
        self.devices.previews.set_temp_dir(root.as_deref().map(workspace::temp_cache_dir));
        *self.workspace.write().unwrap_or_else(|e| e.into_inner()) = root;
        *lock(&self.watcher) = watcher;
    }

    // ---------- Background work and shutdown ----------

    pub async fn refresh_devices(&self) {
        let (devices, _) = self.devices.refresh().await;
        self.emit("devices:updated", &devices);
    }

    pub async fn poll_devices(self: Arc<Self>) {
        let mut tick = tokio::time::interval(DEVICE_POLL);
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            tick.tick().await;
            self.refresh_devices().await;
            if self.devices.previews.sweep(PREVIEW_IDLE).await {
                self.publish_storage().await;
            }
        }
    }

    async fn stop_server(&self) {
        let _ = self.closing.send(true);
        let Some(mut server) = lock(&self.server).take() else { return };
        // A paused player keeps its request open for as long as it likes.
        if tokio::time::timeout(SERVER_GRACE, &mut server).await.is_err() {
            server.abort();
        }
    }

    /// Stops the server and the helper, empties `.mosaic/temp_cache/` when the user asked for it,
    /// and lets the next Mosaic start.
    pub async fn shutdown(&self) {
        let workspace = self.workspace();
        // Without the watcher our own last writes no longer trigger any work.
        lock(&self.watcher).take();
        let clean = async {
            if workspace.is_some() && self.settings().auto_clear_temp_on_quit {
                if let Err(error) = self.clear_storage("temp_cache").await {
                    log!("could not clear temporary files on quit: {error}");
                }
            }
        };
        tokio::join!(self.devices.iphone.shutdown(), clean, self.stop_server());
        if let (Some(root), Some(bridge)) = (workspace, self.urls.bridge()) {
            workspace::remove_bridge_file(&root, bridge);
        }
        lock(&self.instance).take();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_are_kept_within_contract_limits() {
        let settings = sanitize(AppSettings {
            thumbnail_cache_cap_mb: 9000,
            temp_warning_gb: f64::NAN,
            theme: "neon".into(),
            default_workspace_dir: " ".into(),
            ..Default::default()
        });
        let default_workspace_dir = workspace::default_workspace_dir();
        assert!(!default_workspace_dir.is_empty());
        let expected =
            AppSettings { thumbnail_cache_cap_mb: 500, default_workspace_dir, ..Default::default() };
        assert_eq!(settings, expected);
    }

    #[test]
    fn an_unusable_default_workspace_is_replaced() {
        let dir = tempfile::tempdir().unwrap();
        let cleaned = |path: &str| {
            let settings = AppSettings { default_workspace_dir: path.into(), ..Default::default() };
            sanitize(settings).default_workspace_dir
        };
        let foreign = if cfg!(target_os = "macos") { "/home/me/Videos" } else { "/Users/me/Movies" };
        for bad in ["", "relative", "/nowhere/Mosaic/workspace", "/tmp/DCIM/ws", foreign] {
            assert_eq!(cleaned(bad), workspace::default_workspace_dir(), "{bad:?}");
        }
        let planned = dir.path().join("made later").to_string_lossy().into_owned();
        assert_eq!(cleaned(&planned), planned);
        let old = dir.path().join("Mosaic/workspace");
        std::fs::create_dir_all(&old).unwrap();
        assert_eq!(cleaned(old.to_str().unwrap()), old.to_str().unwrap(), "still in use");
    }

    #[test]
    fn folders_match_the_desktop_bundle() {
        let config: Value = serde_json::from_str(include_str!("../tauri.conf.json")).unwrap();
        assert_eq!(config["identifier"], IDENTIFIER);
    }
}
