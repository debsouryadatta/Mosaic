//! Shared application state, independent of the Tauri runtime.

use std::collections::HashMap;
use std::io;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard, RwLock, Weak};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::cache::ThumbCache;
use crate::daemon::HelperDaemon;
use crate::devices::iphone::IphoneLayer;
use crate::devices::volume::VolumeLayer;
use crate::devices::DeviceManager;
use crate::models::{AppSettings, WorkspaceSummary};
use crate::thumbs::Thumbnailer;
use crate::urls::Urls;
use crate::workspace::{self, WorkspaceWatcher};

const DEVICE_POLL: Duration = Duration::from_secs(3);
const PREVIEW_IDLE: Duration = Duration::from_secs(300);
const MB: u64 = 1024 * 1024;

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

pub struct AppCore {
    me: Weak<AppCore>,
    pub urls: Arc<Urls>,
    pub devices: DeviceManager,
    pub assets: Vec<PathBuf>,
    pub pulling: tokio::sync::Mutex<()>,
    pub switching: tokio::sync::Mutex<()>,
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

fn sanitize(mut settings: AppSettings) -> AppSettings {
    let defaults = AppSettings::default();
    settings.thumbnail_cache_cap_mb = settings.thumbnail_cache_cap_mb.clamp(50, 500);
    if !settings.temp_warning_gb.is_finite() || settings.temp_warning_gb <= 0.0 {
        settings.temp_warning_gb = defaults.temp_warning_gb;
    }
    if !["dark-pure", "dark-carbon", "light-pure", "light-paper"].contains(&settings.theme.as_str()) {
        settings.theme = defaults.theme;
    }
    if settings.default_workspace_dir.trim().is_empty() {
        settings.default_workspace_dir = defaults.default_workspace_dir;
    }
    settings
}

impl AppCore {
    pub fn new(paths: Paths, emitter: Emitter) -> io::Result<Arc<Self>> {
        let mut config: Config = match workspace::read_json(&paths.config_file) {
            Ok(config) => config.unwrap_or_default(),
            Err(error) => {
                // Keep the unreadable file for the user instead of silently replacing it.
                eprintln!("mosaic: starting with default settings: {error}");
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
                    // The device list is unchanged, but listings now have more to show.
                    on_probed: Arc::new(move || {
                        let Some(core) = probed.upgrade() else { return };
                        tokio::spawn(async move {
                            let devices = core.devices.list().await;
                            core.send("devices:updated", serde_json::to_value(devices).unwrap_or_default());
                        });
                    }),
                    snapshot: RwLock::default(),
                    thumb_locks: (0..256).map(|_| tokio::sync::Mutex::default()).collect(),
                },
                urls,
                assets: paths.assets,
                pulling: tokio::sync::Mutex::default(),
                switching: tokio::sync::Mutex::default(),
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
            eprintln!("mosaic: could not save settings: {error}");
        }
    }

    pub async fn update_settings(&self, settings: AppSettings) -> AppSettings {
        let settings = sanitize(settings);
        let applied = settings.clone();
        self.blocking(move |core| {
            core.devices.cache.set_cap(applied.thumbnail_cache_cap_mb * MB);
            core.update_config(|config| config.settings = applied);
        })
        .await;
        self.publish_storage().await;
        settings
    }

    // ---------- Workspace ----------

    pub fn workspace(&self) -> Option<PathBuf> {
        self.workspace.read().unwrap_or_else(|e| e.into_inner()).clone()
    }

    pub fn require_workspace(&self) -> Result<PathBuf, String> {
        self.workspace().ok_or_else(|| "Open a workspace first.".to_string())
    }

    pub fn set_workspace(&self, root: Option<PathBuf>, watcher: Option<WorkspaceWatcher>) {
        self.devices.previews.set_temp_dir(root.as_ref().map(|root| root.join("temp_cache")));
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

    /// Stops the helper and, when the user asked for it, empties `temp_cache/`.
    pub async fn shutdown(&self) {
        let workspace = self.workspace();
        // Without the watcher our own last writes no longer trigger any work.
        lock(&self.watcher).take();
        let clean = async {
            if workspace.is_some() && self.settings().auto_clear_temp_on_quit {
                if let Err(error) = self.clear_storage("temp_cache").await {
                    eprintln!("mosaic: could not clear temporary files on quit: {error}");
                }
            }
        };
        tokio::join!(self.devices.iphone.shutdown(), clean);
        if let (Some(root), Some(bridge)) = (workspace, self.urls.bridge()) {
            workspace::remove_bridge_file(&root, bridge);
        }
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
        assert_eq!(settings, AppSettings { thumbnail_cache_cap_mb: 500, ..Default::default() });
    }
}
