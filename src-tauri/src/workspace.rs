//! Workspace folders: bootstrapping, the shared JSON files, and live change events.

use std::collections::HashSet;
use std::fs;
use std::io::{self, ErrorKind};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use notify::{RecursiveMode, Watcher};
use serde::de::DeserializeOwned;
use serde::Serialize;
use serde_json::{json, Value};
use tokio::sync::mpsc;

use crate::models::{
    now_iso, AppSettings, BridgeInfo, SelectionFile, SelectionItem, StatusFile, WorkspaceInfo,
    WorkspaceSummary,
};
use crate::platform;
use crate::state::AppCore;
use crate::storage::{self, BUCKET_FOLDERS};

/// Everything Mosaic keeps in a workspace lives in this one folder. Only the agent guides,
/// which tools look for at the root, stay outside it.
pub const DATA_DIR: &str = ".mosaic";
const SELECTION_FILE: &str = "selection.json";
pub const STATUS_FILE: &str = "status.json";
const SETTINGS_FILE: &str = "settings.json";
/// Chooses the workspace when `--workspace` is not given.
const WORKSPACE_VARIABLE: &str = "MOSAIC_WORKSPACE";
const SKILL_FOLDERS: [&str; 2] = [".agents/skills/media-curator", ".claude/skills/media-curator"];
const MAX_RECENT: usize = 12;

const DEBOUNCE: Duration = Duration::from_millis(250);
/// During a long frame extraction events never pause, so changes are also flushed this often.
const MAX_DELAY: Duration = Duration::from_millis(1500);

// A missing bundle resource must never send an agent down a separate workflow.
const FALLBACK_AGENTS_MD: &str = include_str!("../../templates/AGENTS.md");
const FALLBACK_SKILL_MD: &str = include_str!("../../templates/SKILL.md");

// ---------- Layout ----------

pub fn data_dir(root: &Path) -> PathBuf {
    root.join(DATA_DIR)
}

pub fn temp_cache_dir(root: &Path) -> PathBuf {
    data_dir(root).join("temp_cache")
}

pub fn output_dir(root: &Path) -> PathBuf {
    data_dir(root).join("output")
}

pub fn selection_path(root: &Path) -> PathBuf {
    data_dir(root).join(SELECTION_FILE)
}

pub fn status_path(root: &Path) -> PathBuf {
    data_dir(root).join(STATUS_FILE)
}

pub fn manifest_path(root: &Path) -> PathBuf {
    data_dir(root).join("manifest.json")
}

/// The settings `media-bridge` has to follow, whether or not the app runs.
pub fn settings_path(root: &Path) -> PathBuf {
    data_dir(root).join(SETTINGS_FILE)
}

/// Holds the session token of the running app.
pub fn bridge_path(root: &Path) -> PathBuf {
    data_dir(root).join("bridge.json")
}

/// `media-bridge` takes the same lock around its own updates.
fn lock_path(root: &Path) -> PathBuf {
    data_dir(root).join("state.lock")
}

/// The `pulledLocalPath` of a copy, relative to the workspace root.
pub fn pulled_path(name: &str) -> String {
    format!("{DATA_DIR}/selected_media/{name}")
}

/// Creates the data folder if needed. It must be a real folder: a symlink could point at a device.
pub fn ensure_data_dir(root: &Path) -> io::Result<PathBuf> {
    let dir = data_dir(root);
    match fs::create_dir(&dir) {
        Err(e) if e.kind() != ErrorKind::AlreadyExists => return Err(e),
        _ => {}
    }
    if !dir.symlink_metadata()?.is_dir() {
        return Err(refuse("The .mosaic folder is a link or a file, so Mosaic will not use it."));
    }
    Ok(dir)
}

// ---------- JSON files ----------

/// Holds the cross-process lock until dropped. Not reentrant.
struct StateLock(fs::File);

impl StateLock {
    fn acquire(workspace: &Path) -> io::Result<Self> {
        ensure_data_dir(workspace)?;
        let mut options = fs::File::options();
        let options = options.read(true).write(true).create(true).truncate(false);
        let file = options.open(lock_path(workspace))?;
        platform::lock_exclusive(&file)?;
        Ok(Self(file))
    }
}

impl Drop for StateLock {
    fn drop(&mut self) {
        let _ = platform::unlock(&self.0);
    }
}

/// Replaces a file in one step, so readers never see half of it.
pub fn atomic_write(path: &Path, bytes: &[u8], mode: u32) -> io::Result<()> {
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    let suffix = hex::encode(rand::random::<[u8; 4]>());
    let temporary = path.with_file_name(format!(".{name}.{suffix}.tmp"));
    let written = (|| {
        let mut file = fs::File::create_new(&temporary)?;
        platform::set_mode_if_unix(&file, mode)?;
        io::Write::write_all(&mut file, bytes)?;
        file.sync_all()?;
        fs::rename(&temporary, path)
    })();
    if written.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    written
}

pub fn write_json<T: Serialize>(path: &Path, value: &T, mode: u32) -> io::Result<()> {
    let mut bytes = serde_json::to_vec_pretty(value)?;
    bytes.push(b'\n');
    atomic_write(path, &bytes, mode)
}

/// `Ok(None)` when the file does not exist. Unreadable JSON is an error, never a default,
/// so nothing downstream can overwrite a file it failed to understand.
pub fn read_json<T: DeserializeOwned>(path: &Path) -> io::Result<Option<T>> {
    match fs::read(path) {
        Ok(bytes) => serde_json::from_slice(&bytes).map(Some).map_err(|e| {
            let name = path.file_name().unwrap_or_default().to_string_lossy();
            io::Error::new(ErrorKind::InvalidData, format!("{name} is not valid: {e}"))
        }),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}

/// Edits a state file in place, keeping fields this app does not know about.
pub fn patch_json(workspace: &Path, name: &str, change: impl FnOnce(&mut Value)) -> io::Result<()> {
    let _lock = StateLock::acquire(workspace)?;
    let path = data_dir(workspace).join(name);
    let mut value = match read_json::<Value>(&path)? {
        Some(value) if value.is_object() => value,
        Some(_) => return Err(io::Error::new(ErrorKind::InvalidData, format!("{name} is not an object"))),
        None if name == SELECTION_FILE => serde_json::to_value(SelectionFile::default())?,
        None if name == SETTINGS_FILE => json!({ "version": 1 }),
        None => serde_json::to_value(StatusFile::default())?,
    };
    let before = value.clone();
    change(&mut value);
    if value == before {
        return Ok(());
    }
    write_json(&path, &value, 0o644)
}

fn selection_items(selection: &mut Value) -> impl Iterator<Item = &mut Value> {
    selection["items"].as_array_mut().into_iter().flatten().filter(|item| item.is_object())
}

pub fn record_pull(workspace: &Path, item: &SelectionItem, local_path: &str, sha256: &str) -> io::Result<()> {
    patch_json(workspace, SELECTION_FILE, |selection| {
        for entry in selection_items(selection) {
            if entry["deviceId"] == item.device_id.as_str()
                && entry["relativePath"] == item.relative_path.as_str()
            {
                entry["pulledLocalPath"] = json!(local_path);
                entry["sha256"] = json!(sha256);
            }
        }
        selection["updatedAt"] = json!(now_iso());
    })
}

/// Clears `pulledLocalPath` for one deleted entry, or for every item whose copy is gone.
pub fn forget_pulled(workspace: &Path, removed: Option<&str>) -> io::Result<()> {
    patch_json(workspace, SELECTION_FILE, |selection| {
        let mut changed = false;
        for entry in selection_items(selection) {
            let Some(local) = entry["pulledLocalPath"].as_str() else { continue };
            let deleted = match removed {
                Some(name) => Path::new(local).starts_with(pulled_path(name)),
                None => workspace.join(local).symlink_metadata().is_err(),
            };
            if deleted {
                entry["pulledLocalPath"] = Value::Null;
                changed = true;
            }
        }
        if changed {
            selection["updatedAt"] = json!(now_iso());
        }
    })
}

/// Saves the user's edits on top of the file on disk. Fields the UI does not know survive,
/// and so do copies recorded after the UI loaded its version.
pub fn save_selection(workspace: &Path, selection: &SelectionFile) -> io::Result<SelectionFile> {
    let mut saved = serde_json::to_value(selection)?;
    saved["updatedAt"] = json!(now_iso());
    saved["updatedBy"] = json!("user");
    patch_json(workspace, SELECTION_FILE, |current| {
        for item in selection_items(&mut saved) {
            let Some(old) = selection_items(current).find(|old| old["mediaId"] == item["mediaId"]) else {
                continue;
            };
            if item["pulledLocalPath"].is_null() && !old["pulledLocalPath"].is_null() {
                item["pulledLocalPath"] = old["pulledLocalPath"].clone();
                item["sha256"] = old["sha256"].clone();
            }
            keep_unknown_fields(item, old);
        }
        keep_unknown_fields(&mut saved, current);
        *current = saved.clone();
    })?;
    Ok(serde_json::from_value(saved)?)
}

/// Apply one user gesture to the pending IDs shown at click time. Recheck under the
/// bridge lock so a concurrent proposal, removal or note cannot be overwritten.
fn approve_pending(workspace: &Path, media_ids: HashSet<String>) -> io::Result<(SelectionFile, usize)> {
    let _lock = StateLock::acquire(workspace)?;
    let path = selection_path(workspace);
    let mut file = read_json::<Value>(&path)?.ok_or_else(|| refuse("No picks to review."))?;
    if !file["items"].is_array() {
        return Err(refuse("Invalid selection.json. Expected a list of picks."));
    }
    let mut count = 0;
    for item in selection_items(&mut file) {
        if item["status"] == "ai_pick"
            && item["mediaId"].as_str().is_some_and(|id| !id.is_empty() && media_ids.contains(id))
        {
            item["status"] = json!("approved");
            count += 1;
        }
    }
    if count > 0 {
        file["updatedAt"] = json!(now_iso());
        file["updatedBy"] = json!("user");
    }
    // Validate before writing. Preserve any extra fields, including those inside highlights.
    let selection = serde_json::from_value(file.clone())?;
    if count > 0 {
        write_json(&path, &file, 0o644)?;
    }
    Ok((selection, count))
}

/// The project's own auto-approval setting, or `None` when it has not been written yet.
fn read_auto_approve(workspace: &Path) -> io::Result<Option<bool>> {
    let settings: Option<Value> = read_json(&settings_path(workspace))?;
    Ok(settings.and_then(|settings| settings["autoApprove"].as_bool()))
}

/// Leaves the file alone when it already says so.
fn write_auto_approve(workspace: &Path, auto_approve: bool, updated_by: &str) -> io::Result<()> {
    let write = || {
        patch_json(workspace, SETTINGS_FILE, |settings| {
            if settings["autoApprove"] != auto_approve {
                settings["autoApprove"] = json!(auto_approve);
                settings["updatedAt"] = json!(now_iso());
                settings["updatedBy"] = json!(updated_by);
            }
        })
    };
    match write() {
        // Unlike picks, there is nothing to lose here, and a damaged file must not keep the
        // choice from reaching `media-bridge`.
        Err(e) if e.kind() == ErrorKind::InvalidData => {
            fs::remove_file(settings_path(workspace))?;
            write()
        }
        result => result,
    }
}

fn keep_unknown_fields(new: &mut Value, old: &Value) {
    if let (Some(new), Some(old)) = (new.as_object_mut(), old.as_object()) {
        for (key, value) in old {
            new.entry(key.as_str()).or_insert_with(|| value.clone());
        }
    }
}

// ---------- Bootstrapping ----------

fn refuse(message: &str) -> io::Error {
    io::Error::new(ErrorKind::InvalidInput, message)
}

/// Checks where a workspace would really land before anything is created there.
pub fn checked_location(path: &str) -> io::Result<PathBuf> {
    let home = dirs::home_dir().unwrap_or_default();
    let path = match path.trim().strip_prefix("~") {
        Some(rest) if rest.is_empty() || rest.starts_with(std::path::is_separator) => {
            home.join(rest.trim_start_matches(std::path::is_separator))
        }
        _ => PathBuf::from(path.trim()),
    };
    if !path.is_absolute() || path.components().any(|c| matches!(c, std::path::Component::ParentDir)) {
        return Err(refuse("Choose a workspace folder with a full path."));
    }
    let existing = path.ancestors().find(|p| p.exists()).unwrap_or(Path::new("/"));
    let rest = path.strip_prefix(existing).unwrap_or(Path::new("")).to_path_buf();
    let real = platform::canonicalize(existing)?.join(rest);
    if platform::is_external_or_restricted_workspace_path(&real) {
        return Err(refuse(
            "Workspaces must live on this computer. Mosaic never writes to external drives or camera folders.",
        ));
    }
    if real.components().any(|c| c.as_os_str() == DATA_DIR) {
        return Err(refuse("Choose the project folder, not the .mosaic folder inside it."));
    }
    if real.parent().is_none() || platform::canonicalize(&home).is_ok_and(|home| home.starts_with(&real)) {
        return Err(refuse("Choose a dedicated folder for this workspace."));
    }
    // `join("")` leaves a trailing slash behind.
    Ok(real.components().collect())
}

/// The project folder to start with when the user has not opened one yet: `MOSAIC_WORKSPACE`, the
/// folder Mosaic was started in, the repository it was built from, or `~/Mosaic`.
pub fn default_workspace_dir() -> String {
    let program = std::env::current_exe().ok();
    pick_default(
        std::env::var(WORKSPACE_VARIABLE).ok(),
        std::env::current_dir().ok(),
        program.as_deref().and_then(Path::parent),
        Path::new(env!("CARGO_MANIFEST_DIR")),
        &dirs::home_dir().unwrap_or_default(),
    )
}

fn pick_default(
    requested: Option<String>,
    started_in: Option<PathBuf>,
    program_dir: Option<&Path>,
    crate_dir: &Path,
    home: &Path,
) -> String {
    // Installed programs often start in their own folder, and `cargo` and `tauri dev` in
    // `src-tauri/`. Neither is a project the user chose.
    let same = |a: &Path, b: &Path| {
        platform::canonicalize(a).is_ok_and(|a| platform::canonicalize(b).is_ok_and(|b| a == b))
    };
    let started_in = started_in
        .filter(|dir| !program_dir.is_some_and(|program| same(dir, program)) && !same(dir, crate_dir));
    let repository = crate_dir.parent().filter(|dir| dir.is_dir()).map(Path::to_path_buf);
    let folders = [started_in, repository].into_iter().flatten();
    requested
        .filter(|path| !path.trim().is_empty())
        .into_iter()
        .chain(folders.map(|dir| dir.to_string_lossy().into_owned()))
        .find_map(|path| checked_location(&path).ok())
        .unwrap_or_else(|| home.join("Mosaic"))
        .to_string_lossy()
        .into_owned()
}

fn write_if_missing(path: &Path, contents: impl FnOnce() -> io::Result<Vec<u8>>) -> io::Result<()> {
    if path.symlink_metadata().is_ok() {
        return Ok(());
    }
    atomic_write(path, &contents()?, 0o644)
}

fn template(assets: &[PathBuf], candidates: &[&str], fallback: &str) -> Vec<u8> {
    assets
        .iter()
        .flat_map(|root| candidates.iter().map(move |name| root.join("templates").join(name)))
        .find_map(|path| fs::read(path).ok().filter(|bytes| !bytes.is_empty()))
        .unwrap_or_else(|| fallback.as_bytes().to_vec())
}

/// Creates whatever a workspace is missing. Existing files are never overwritten.
pub fn bootstrap(path: &str, assets: &[PathBuf]) -> io::Result<WorkspaceInfo> {
    let root = checked_location(path)?;
    fs::create_dir_all(&root)?;
    let root = platform::canonicalize(&root)?;
    for bucket in BUCKET_FOLDERS {
        storage::ensure_bucket(&root, bucket)?;
    }
    write_if_missing(&root.join("AGENTS.md"), || Ok(template(assets, &["AGENTS.md"], FALLBACK_AGENTS_MD)))?;
    let claude = root.join("CLAUDE.md");
    if claude.symlink_metadata().is_err() {
        platform::symlink_or_copy("AGENTS.md", &claude)?;
    }
    let skill = template(
        assets,
        &["SKILL.md", "media-curator/SKILL.md", "skills/media-curator/SKILL.md"],
        FALLBACK_SKILL_MD,
    );
    for folder in SKILL_FOLDERS {
        fs::create_dir_all(root.join(folder))?;
        write_if_missing(&root.join(folder).join("SKILL.md"), || Ok(skill.clone()))?;
    }

    let name = root.file_name().unwrap_or_default().to_string_lossy().into_owned();
    let pretty = |value: Value| Ok(serde_json::to_vec_pretty(&value)?);
    write_if_missing(&manifest_path(&root), || {
        pretty(json!({ "version": 1, "name": name, "createdAt": now_iso() }))
    })?;
    write_if_missing(&selection_path(&root), || pretty(serde_json::to_value(SelectionFile::default())?))?;
    write_if_missing(&status_path(&root), || pretty(serde_json::to_value(StatusFile::default())?))?;
    Ok(info(&root))
}

pub fn info(root: &Path) -> WorkspaceInfo {
    let manifest: Option<Value> = read_json(&manifest_path(root)).ok().flatten();
    WorkspaceInfo {
        name: root.file_name().unwrap_or_default().to_string_lossy().into_owned(),
        path: root.to_string_lossy().into_owned(),
        created_at: manifest.and_then(|m| m["createdAt"].as_str().map(str::to_string)),
    }
}

pub fn scaffold_ready(root: &Path) -> bool {
    let guides = ["AGENTS.md", "CLAUDE.md"].map(|file| root.join(file));
    let state = [manifest_path(root), selection_path(root), status_path(root)];
    guides.iter().chain(&state).all(|file| file.is_file())
        && SKILL_FOLDERS.iter().all(|folder| root.join(folder).join("SKILL.md").is_file())
}

fn write_bridge_file(root: &Path, bridge: &BridgeInfo, mode: &str) -> io::Result<()> {
    let mut value = serde_json::to_value(bridge)?;
    value["workspacePath"] = json!(root);
    value["mode"] = json!(mode);
    value["pid"] = json!(std::process::id());
    // Holds the session token: readable by this user only.
    write_json(&bridge_path(root), &value, 0o600)
}

/// Removes the bridge file unless another Mosaic instance has replaced it.
pub fn remove_bridge_file(root: &Path, bridge: &BridgeInfo) {
    let path = bridge_path(root);
    if let Ok(Some(value)) = read_json::<Value>(&path) {
        if value["token"] == bridge.token.as_str() {
            let _ = fs::remove_file(path);
        }
    }
}

// ---------- Watching ----------

#[derive(Debug, Clone, Copy, Default, PartialEq)]
struct Changes {
    selection: bool,
    status: bool,
    outputs: bool,
    storage: bool,
    settings: bool,
}

impl Changes {
    fn merge(&mut self, other: Changes) {
        self.selection |= other.selection;
        self.status |= other.status;
        self.outputs |= other.outputs;
        self.storage |= other.storage;
        self.settings |= other.settings;
    }
}

fn classify(data: &Path, path: &Path) -> Changes {
    let first = path.strip_prefix(data).ok().and_then(|p| p.components().next());
    let storage = Changes { storage: true, ..Changes::default() };
    match first.and_then(|c| c.as_os_str().to_str()) {
        Some(SELECTION_FILE) => Changes { selection: true, ..storage },
        Some(STATUS_FILE) => Changes { status: true, ..storage },
        Some(SETTINGS_FILE) => Changes { settings: true, ..storage },
        Some("output") => Changes { outputs: true, ..storage },
        Some("temp_cache" | "selected_media" | "manifest.json") => storage,
        _ => Changes::default(),
    }
}

/// Watches the data folder of a workspace until dropped. The rest of the folder can be a large
/// code repository whose changes do not concern Mosaic.
pub struct WorkspaceWatcher {
    _watcher: notify::RecommendedWatcher,
    task: tokio::task::JoinHandle<()>,
}

impl Drop for WorkspaceWatcher {
    fn drop(&mut self) {
        self.task.abort();
    }
}

fn watch(core: &Arc<AppCore>, root: &Path) -> notify::Result<WorkspaceWatcher> {
    let (sender, mut receiver) = mpsc::unbounded_channel::<Changes>();
    let data = data_dir(root);
    let watched = data.clone();
    let mut watcher = notify::recommended_watcher(move |event: notify::Result<notify::Event>| {
        let Ok(event) = event else { return };
        if event.kind.is_access() {
            return;
        }
        let mut changes = Changes::default();
        if event.need_rescan() {
            changes = Changes { selection: true, status: true, outputs: true, storage: true, settings: true };
        }
        for path in &event.paths {
            changes.merge(classify(&watched, path));
        }
        if changes != Changes::default() {
            let _ = sender.send(changes);
        }
    })?;
    watcher.watch(&data, RecursiveMode::Recursive)?;

    let (core, root) = (Arc::downgrade(core), root.to_path_buf());
    let mut render = RenderMonitor::new(&root);
    let task = tokio::spawn(async move {
        while let Some(mut changes) = receiver.recv().await {
            let deadline = tokio::time::Instant::now() + MAX_DELAY;
            loop {
                let quiet = (tokio::time::Instant::now() + DEBOUNCE).min(deadline);
                match tokio::time::timeout_at(quiet, receiver.recv()).await {
                    Ok(Some(more)) => changes.merge(more),
                    Ok(None) => return,
                    Err(_) => break,
                }
            }
            let Some(core) = core.upgrade() else { return };
            core.workspace_changed(&root, changes, &mut render).await;
        }
    });
    Ok(WorkspaceWatcher { _watcher: watcher, task })
}

/// Decides when a render has just finished.
///
/// Only an explicit `completed` in `status.json` counts. A new file in `output/` alone does
/// not: ffmpeg may still be writing it from the very frames a cleanup would delete.
struct RenderMonitor {
    completed: bool,
    updated_at: String,
    newest_output: Option<SystemTime>,
}

fn newest_output(root: &Path) -> Option<SystemTime> {
    fs::read_dir(output_dir(root)).ok()?.flatten().filter_map(|e| e.metadata().ok()?.modified().ok()).max()
}

impl RenderMonitor {
    /// Starts from the current state, so opening a finished workspace is not a new render.
    fn new(root: &Path) -> Self {
        let status: StatusFile = read_json(&status_path(root)).ok().flatten().unwrap_or_default();
        Self {
            completed: status.state == "completed",
            updated_at: status.updated_at,
            newest_output: newest_output(root),
        }
    }

    fn just_finished(&mut self, root: &Path, status: &StatusFile) -> bool {
        let completed = status.state == "completed";
        let output = newest_output(root);
        // Back-to-back renders can go completed -> completed between two debounced reads.
        let another = status.updated_at != self.updated_at && output > self.newest_output;
        let finished = completed && (!self.completed || another);
        self.completed = completed;
        self.updated_at.clone_from(&status.updated_at);
        if completed {
            self.newest_output = output;
        }
        finished
    }
}

impl AppCore {
    async fn workspace_changed(&self, root: &Path, changes: Changes, render: &mut RenderMonitor) {
        if changes.settings {
            self.adopt_workspace_settings().await;
        }
        if changes.selection {
            self.publish_selection().await;
        }
        // Output and completion events can arrive together. Temp cleanup below publishes
        // storage and status only, so announce finished videos before that early return.
        if changes.outputs {
            self.publish_outputs().await;
        }
        if changes.status {
            if let Some(status) = self.publish_status().await {
                let finished = render.just_finished(root, &status);
                if finished && self.settings().auto_clear_temp_after_render {
                    if let Err(error) = self.clear_storage("temp_cache").await {
                        log!("could not clear temporary files: {error}");
                    }
                    return;
                }
            }
        }
        if changes.storage {
            self.publish_storage().await;
        }
    }

    pub async fn open_workspace(self: &Arc<Self>, path: &str) -> Result<WorkspaceInfo, String> {
        let _switching = self.switching.lock().await;
        let path = path.to_string();
        let info = self
            .blocking(move |core| bootstrap(&path, &core.assets))
            .await
            .map_err(|e| format!("Could not open that workspace. {e}"))?;
        let root = PathBuf::from(&info.path);
        let previous = self.workspace();
        if let Some(bridge) = self.urls.bridge() {
            if let Some(old) = previous.filter(|old| *old != root) {
                remove_bridge_file(&old, bridge);
            }
            write_bridge_file(&root, bridge, self.mode)
                .map_err(|e| format!("Could not write bridge.json: {e}"))?;
        }
        let watcher = watch(self, &root).map_err(|e| format!("Could not watch that workspace: {e}"))?;
        self.set_workspace(Some(root.clone()), Some(watcher));
        self.update_config(|config| {
            config.recent_workspaces.retain(|recent| recent.path != info.path);
            config.recent_workspaces.insert(
                0,
                WorkspaceSummary {
                    name: info.name.clone(),
                    path: info.path.clone(),
                    last_opened_at: Some(now_iso()),
                    pick_count: None,
                    output_count: None,
                },
            );
            config.recent_workspaces.truncate(MAX_RECENT);
        });
        self.describe_instance();
        self.share_settings_with_workspace().await;
        self.publish_selection().await;
        self.publish_status().await;
        self.publish_outputs().await;
        self.publish_storage().await;
        Ok(info)
    }

    /// Opens the workspace this run starts with. Only a folder that was asked for by name can
    /// fail: the others are guesses, and without one Mosaic starts on its welcome screen.
    pub async fn open_startup_workspace(self: &Arc<Self>, requested: Option<String>) -> Result<(), String> {
        if let Some(path) = requested {
            return self.open_workspace(&path).await.map(drop);
        }
        let named = std::env::var(WORKSPACE_VARIABLE).ok().filter(|path| !path.trim().is_empty());
        // Never recreates a folder the user removed.
        let exists = |path: &String| Path::new(path).is_dir();
        let recent = self.config().recent_workspaces.iter().map(|w| w.path.clone()).find(exists);
        let default = Some(default_workspace_dir()).filter(exists);
        for path in [named, recent, default].into_iter().flatten() {
            match self.open_workspace(&path).await {
                Ok(_) => return Ok(()),
                Err(error) => log!("{error}"),
            }
        }
        Ok(())
    }

    // ---------- Settings ----------

    /// Saves settings here and in the open workspace, and tells the window. Only the fields in
    /// `changes` are touched, so a caller that does not know a setting cannot reset it.
    pub async fn patch_settings(
        &self,
        changes: Value,
        updated_by: &'static str,
    ) -> Result<AppSettings, String> {
        let Value::Object(changes) = changes else { return Err("Expected an object of settings.".into()) };
        let _saving = self.saving_settings.lock().await;
        let mut settings = serde_json::to_value(self.settings()).map_err(|e| e.to_string())?;
        if let Some(settings) = settings.as_object_mut() {
            settings.extend(changes);
        }
        let settings = serde_json::from_value(settings).map_err(|e| format!("Invalid settings: {e}"))?;
        Ok(self.save_settings(settings, updated_by).await)
    }

    async fn save_settings(&self, settings: AppSettings, updated_by: &'static str) -> AppSettings {
        let settings = self
            .blocking(move |core| {
                let settings = core.apply_settings(settings);
                if let Some(root) = core.workspace() {
                    if let Err(error) = write_auto_approve(&root, settings.auto_approve, updated_by) {
                        log!("could not save the workspace settings: {error}");
                    }
                }
                settings
            })
            .await;
        self.emit("settings:updated", &settings);
        self.publish_storage().await;
        settings
    }

    /// After opening a workspace: its own choice wins, and a new one starts with the current one.
    async fn share_settings_with_workspace(&self) {
        let _saving = self.saving_settings.lock().await;
        self.blocking(|core| {
            let Some(root) = core.workspace() else { return };
            match read_auto_approve(&root) {
                Ok(Some(auto_approve)) => core.set_auto_approve(auto_approve),
                Ok(None) => {
                    if let Err(error) = write_auto_approve(&root, core.settings().auto_approve, "user") {
                        log!("could not save the workspace settings: {error}");
                    }
                }
                Err(error) => log!("{error}"),
            }
        })
        .await;
        self.emit("settings:updated", &self.settings());
    }

    /// After `media-bridge` or an agent changed `.mosaic/settings.json`.
    async fn adopt_workspace_settings(&self) {
        for _ in 0..3 {
            let _saving = self.saving_settings.lock().await;
            let read = self.blocking(|core| {
                let found = read_auto_approve(&core.workspace().unwrap_or_default());
                if let Ok(Some(auto_approve)) = found {
                    core.set_auto_approve(auto_approve);
                }
                found.is_ok()
            });
            if read.await {
                self.emit("settings:updated", &self.settings());
                return;
            }
            drop(_saving);
            // Half written; see `publish_selection`.
            tokio::time::sleep(Duration::from_millis(150)).await;
        }
    }

    fn set_auto_approve(&self, auto_approve: bool) {
        if self.settings().auto_approve != auto_approve {
            self.update_config(|config| config.settings.auto_approve = auto_approve);
        }
    }

    /// Recent workspaces that still exist, with live counts.
    pub async fn recent_workspaces(&self) -> Vec<WorkspaceSummary> {
        self.blocking(|core| {
            let mut recent = core.config().recent_workspaces.clone();
            recent.retain(|workspace| Path::new(&workspace.path).is_dir());
            for workspace in &mut recent {
                let root = Path::new(&workspace.path);
                let selection: Option<SelectionFile> = read_json(&selection_path(root)).ok().flatten();
                workspace.pick_count = selection
                    .map(|s| s.items.iter().filter(|item| item.status != "removed_by_user").count() as u64);
                workspace.output_count = fs::read_dir(output_dir(root)).ok().map(|files| {
                    let visible = |f: &fs::DirEntry| !f.file_name().as_encoded_bytes().starts_with(b".");
                    files.flatten().filter(visible).count() as u64
                });
            }
            recent
        })
        .await
    }

    pub async fn selection(&self) -> Result<SelectionFile, String> {
        let path = selection_path(&self.require_workspace()?);
        let selection = self.blocking(move |_| read_json(&path)).await.map_err(|e| e.to_string())?;
        Ok(selection.unwrap_or_default())
    }

    pub async fn save_selection(&self, selection: SelectionFile) -> Result<SelectionFile, String> {
        let workspace = self.require_workspace()?;
        let saved = self
            .blocking(move |_| save_selection(&workspace, &selection))
            .await
            .map_err(|e| e.to_string())?;
        self.emit("selection:updated", &saved);
        Ok(saved)
    }

    pub async fn approve_pending(
        &self,
        media_ids: HashSet<String>,
    ) -> Result<(SelectionFile, usize), String> {
        let workspace = self.require_workspace()?;
        let (saved, count) = self
            .blocking(move |_| approve_pending(&workspace, media_ids))
            .await
            .map_err(|e| e.to_string())?;
        if count > 0 {
            self.emit("selection:updated", &saved);
        }
        Ok((saved, count))
    }

    pub async fn status(&self) -> Result<StatusFile, String> {
        let path = status_path(&self.require_workspace()?);
        let status = self.blocking(move |_| read_json(&path)).await.map_err(|e| e.to_string())?;
        Ok(status.unwrap_or_default())
    }

    /// An agent may write its files in place, so a half-written one is read again shortly.
    pub async fn publish_selection(&self) {
        for _ in 0..3 {
            if let Ok(selection) = self.selection().await {
                self.emit("selection:updated", &selection);
                return;
            }
            tokio::time::sleep(Duration::from_millis(150)).await;
        }
    }

    pub async fn publish_status(&self) -> Option<StatusFile> {
        for _ in 0..3 {
            if let Ok(status) = self.status().await {
                self.emit("status:updated", &status);
                return Some(status);
            }
            tokio::time::sleep(Duration::from_millis(150)).await;
        }
        None
    }

    pub async fn publish_outputs(&self) {
        let outputs = self.outputs().await;
        self.emit("outputs:updated", &outputs);
    }

    pub async fn publish_storage(&self) -> crate::models::StorageInventory {
        let inventory = self.inventory().await;
        self.emit("storage:updated", &inventory);
        inventory
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(unix)]
    use std::os::unix::fs::symlink;

    #[test]
    fn bootstraps_without_overwriting_anything() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("My Trip");
        let info = bootstrap(path.to_str().unwrap(), &[]).unwrap();
        let root = PathBuf::from(&info.path);
        assert_eq!(info.name, "My Trip");
        assert!(info.created_at.is_some());
        assert!(scaffold_ready(&root));
        assert!(BUCKET_FOLDERS.iter().all(|folder| root.join(".mosaic").join(folder).is_dir()));
        let mut names: Vec<_> =
            fs::read_dir(&root).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).collect();
        names.sort();
        assert_eq!(
            names,
            [".agents", ".claude", ".mosaic", "AGENTS.md", "CLAUDE.md"],
            "nothing else at the root"
        );
        #[cfg(unix)]
        assert_eq!(fs::read_link(root.join("CLAUDE.md")).unwrap(), Path::new("AGENTS.md"));

        fs::write(root.join("AGENTS.md"), "mine").unwrap();
        fs::write(selection_path(&root), r#"{"items":[{"mediaId":"a"}]}"#).unwrap();
        fs::write(temp_cache_dir(&root).join("keep.wav"), "x").unwrap();
        bootstrap(path.to_str().unwrap(), &[]).unwrap();
        #[cfg(unix)]
        assert_eq!(fs::read_to_string(root.join("CLAUDE.md")).unwrap(), "mine");
        assert!(fs::read_to_string(selection_path(&root)).unwrap().contains("mediaId"));
        assert!(temp_cache_dir(&root).join("keep.wav").exists());
    }

    #[cfg(unix)]
    #[test]
    fn a_data_folder_that_is_a_symlink_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let (root, outside) = (dir.path().join("ws"), dir.path().join("device"));
        fs::create_dir_all(&root).unwrap();
        fs::create_dir(&outside).unwrap();
        symlink(&outside, data_dir(&root)).unwrap();
        assert!(bootstrap(root.to_str().unwrap(), &[]).is_err());
        assert!(save_selection(&root, &SelectionFile::default()).is_err());
        assert_eq!(fs::read_dir(&outside).unwrap().count(), 0);
    }

    #[test]
    fn only_changes_in_the_data_folder_matter() {
        assert!(classify(Path::new("/ws/.mosaic"), Path::new("/ws/.mosaic/settings.json")).settings);
        let root = Path::new("/ws");
        let of = |path: &str| classify(&data_dir(root), &root.join(path));
        assert!(of(".mosaic/selection.json").selection && of(".mosaic/status.json").status);
        assert!(of(".mosaic/output/a.mp4").outputs && of(".mosaic/temp_cache/frames/1.jpg").storage);
        for ignored in
            ["src/main.rs", "output/a.mp4", "selection.json", ".mosaic/state.lock", ".mosaic/bridge.json"]
        {
            assert_eq!(of(ignored), Changes::default(), "{ignored}");
        }
    }

    #[test]
    fn prefers_repository_templates() {
        let dir = tempfile::tempdir().unwrap();
        let assets = dir.path().join("assets");
        fs::create_dir_all(assets.join("templates")).unwrap();
        fs::write(assets.join("templates/AGENTS.md"), "from template").unwrap();
        let info = bootstrap(dir.path().join("ws").to_str().unwrap(), &[assets]).unwrap();
        assert_eq!(fs::read_to_string(Path::new(&info.path).join("AGENTS.md")).unwrap(), "from template");
    }

    #[test]
    fn refuses_devices_and_broad_folders() {
        let home = dirs::home_dir().unwrap();
        for bad in [
            "/",
            "~",
            "relative/path",
            "/tmp/../Volumes/x",
            "/tmp/DCIM/ws",
            "/tmp/dcim/ws",
            "/tmp/ws/.mosaic",
            home.parent().unwrap().to_str().unwrap(),
        ] {
            assert!(checked_location(bad).is_err(), "{bad}");
        }
        let drives: &[&str] = match platform::os_id() {
            "macos" => &["/Volumes/SANDISK/ws"],
            "linux" => &["/media/me/SANDISK/ws", "/run/media/me/SANDISK/ws", "/mnt/SANDISK/ws"],
            _ => &[],
        };
        for drive in drives {
            let error = checked_location(drive).unwrap_err().to_string();
            assert!(error.contains("this computer"), "{drive}: {error}");
        }
        assert!(checked_location(home.to_str().unwrap()).is_err());
        assert_eq!(
            checked_location("~/some-new-mosaic").unwrap(),
            platform::canonicalize(&home).unwrap().join("some-new-mosaic")
        );
        assert!(!Path::new("/Volumes/SANDISK").exists(), "checking must not create anything");
    }

    #[test]
    fn the_default_workspace_is_the_project_mosaic_started_in() {
        let dir = tempfile::tempdir().unwrap();
        let base = platform::canonicalize(dir.path()).unwrap();
        let folder = |name: &str| {
            fs::create_dir_all(base.join(name)).unwrap();
            base.join(name)
        };
        let (project, repository, home) = (folder("project"), folder("repo"), folder("home"));
        let (crate_dir, program) = (folder("repo/src-tauri"), folder("program"));
        let pick = |requested: Option<&Path>, started_in: &Path, crate_dir: &Path| {
            let requested = requested.map(|path| path.to_string_lossy().into_owned());
            PathBuf::from(pick_default(requested, Some(started_in.into()), Some(&program), crate_dir, &home))
        };
        let requested = base.join("not yet there");
        assert_eq!(pick(Some(&requested), &project, &crate_dir), requested);
        assert_eq!(pick(None, &project, &crate_dir), project);
        for unusable in ["", "  ", "relative", "/", "/tmp/DCIM/x"] {
            assert_eq!(pick(Some(Path::new(unusable)), &project, &crate_dir), project, "{unusable:?}");
        }
        // Opened from Finder, installed, or run by cargo.
        for elsewhere in [Path::new("/"), &program, &crate_dir] {
            assert_eq!(pick(None, elsewhere, &crate_dir), repository, "{elsewhere:?}");
        }
        assert_eq!(pick(None, Path::new("/"), &base.join("gone/src-tauri")), home.join("Mosaic"));
        assert!(!requested.exists() && !home.join("Mosaic").exists(), "choosing creates nothing");
    }

    #[test]
    fn auto_approval_is_stored_with_the_project() {
        let dir = tempfile::tempdir().unwrap();
        ensure_data_dir(dir.path()).unwrap();
        let file = settings_path(dir.path());
        let read = || read_json::<Value>(&file).unwrap().unwrap();
        assert_eq!(read_auto_approve(dir.path()).unwrap(), None);
        write_auto_approve(dir.path(), true, "user").unwrap();
        let first = read();
        assert_eq!(
            (&first["version"], &first["autoApprove"], &first["updatedBy"]),
            (&json!(1), &json!(true), &json!("user"))
        );
        assert!(first["updatedAt"].is_string());
        write_auto_approve(dir.path(), true, "agent").unwrap();
        assert_eq!(read(), first, "nothing changed");

        fs::write(&file, r#"{"version":1,"autoApprove":true,"extra":7}"#).unwrap();
        write_auto_approve(dir.path(), false, "agent").unwrap();
        assert_eq!(read_auto_approve(dir.path()).unwrap(), Some(false));
        assert_eq!((&read()["extra"], &read()["updatedBy"]), (&json!(7), &json!("agent")));

        fs::write(&file, "{ half").unwrap();
        assert!(read_auto_approve(dir.path()).is_err());
        write_auto_approve(dir.path(), false, "user").unwrap();
        assert_eq!(read_auto_approve(dir.path()).unwrap(), Some(false), "a choice always gets through");
    }

    #[test]
    fn saving_keeps_unknown_fields_and_newer_pulls() {
        let dir = tempfile::tempdir().unwrap();
        let file = ensure_data_dir(dir.path()).unwrap().join("selection.json");
        let on_disk = json!({ "agentNotes": "x", "items": [{
            "mediaId": "a", "score": 9, "pulledLocalPath": ".mosaic/selected_media/a.mov", "sha256": "ff"
        }]});
        fs::write(&file, on_disk.to_string()).unwrap();
        let edited = SelectionFile {
            items: vec![SelectionItem {
                media_id: "a".into(),
                status: "approved".into(),
                ..Default::default()
            }],
            ..Default::default()
        };
        let saved = save_selection(dir.path(), &edited).unwrap();
        assert_eq!(saved.items[0].pulled_local_path.as_deref(), Some(".mosaic/selected_media/a.mov"));
        let value: Value = read_json(&file).unwrap().unwrap();
        assert_eq!((&value["agentNotes"], &value["items"][0]["score"]), (&json!("x"), &json!(9)));
        assert_eq!(value["items"][0]["status"], "approved");
    }

    #[test]
    fn approve_pending_only_changes_the_requested_pending_items_once() {
        let dir = tempfile::tempdir().unwrap();
        let file = ensure_data_dir(dir.path()).unwrap().join("selection.json");
        let mut expected = json!({"updatedBy": "agent", "coveragePercent": 91.2, "extra": 42, "items": [
            {"mediaId":"a", "status":"ai_pick", "userNote":"keep", "order":2, "role":"Hook",
             "highlights":[{"startSec":1.5,"endSec":3.0,"crop":0.3}]},
            {"mediaId":"b", "status":"approved", "pulledLocalPath":"a.mov", "sha256":"abc"},
            {"mediaId":"c", "status":"removed_by_user"},
            {"mediaId":"d", "status":"added_by_user"},
            {"mediaId":"e", "status":"ai_pick", "kind":"audio", "order":1},
            {"mediaId":"new", "status":"ai_pick"}
        ]});
        write_json(&file, &expected, 0o644).unwrap();
        let ids = || ["a", "b", "c", "d", "e", "gone"].into_iter().map(String::from).collect();
        let (saved, count) = approve_pending(dir.path(), ids()).unwrap();
        assert_eq!(count, 2);
        expected["updatedBy"] = json!("user");
        expected["updatedAt"] = json!(saved.updated_at);
        expected["items"][0]["status"] = json!("approved");
        expected["items"][4]["status"] = json!("approved");
        assert_eq!(read_json::<Value>(&file).unwrap().unwrap(), expected);
        assert_eq!(approve_pending(dir.path(), ids()).unwrap(), (saved, 0));
        assert_eq!(read_json::<Value>(&file).unwrap().unwrap(), expected);
    }

    #[test]
    fn a_corrupt_state_file_is_never_overwritten() {
        let dir = tempfile::tempdir().unwrap();
        let file = ensure_data_dir(dir.path()).unwrap().join("selection.json");
        fs::write(&file, "{ half").unwrap();
        assert!(save_selection(dir.path(), &SelectionFile::default()).is_err());
        assert!(approve_pending(dir.path(), HashSet::new()).is_err());
        assert_eq!(fs::read_to_string(&file).unwrap(), "{ half");
        let invalid = r#"{"items":[{"mediaId":"a","status":"ai_pick","highlights":"oops"}]}"#;
        fs::write(&file, invalid).unwrap();
        assert!(approve_pending(dir.path(), HashSet::from(["a".into()])).is_err());
        assert_eq!(fs::read_to_string(&file).unwrap(), invalid);
    }

    #[test]
    fn only_a_finished_render_triggers_cleanup() {
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir_all(output_dir(dir.path())).unwrap();
        let status = |state: &str, at: &str| StatusFile {
            state: state.into(),
            updated_at: at.into(),
            ..Default::default()
        };
        fs::write(status_path(dir.path()), r#"{"state":"completed","updatedAt":"1"}"#).unwrap();
        let mut monitor = RenderMonitor::new(dir.path());
        assert!(!monitor.just_finished(dir.path(), &status("completed", "1")), "was already done");
        assert!(!monitor.just_finished(dir.path(), &status("rendering", "2")));
        fs::write(output_dir(dir.path()).join("a.mp4"), "x").unwrap();
        assert!(!monitor.just_finished(dir.path(), &status("rendering", "3")), "still writing");
        assert!(monitor.just_finished(dir.path(), &status("completed", "4")));
        assert!(!monitor.just_finished(dir.path(), &status("completed", "5")), "only a status edit");
        std::thread::sleep(Duration::from_millis(20));
        fs::write(output_dir(dir.path()).join("b.mp4"), "x").unwrap();
        assert!(monitor.just_finished(dir.path(), &status("completed", "6")), "second render");
    }
}
