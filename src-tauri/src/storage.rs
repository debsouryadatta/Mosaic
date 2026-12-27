//! What Mosaic keeps on this computer, and the only code that deletes any of it.
//!
//! Every deletion starts from a bucket folder in `<workspace>/.mosaic/`. Connected devices
//! are not reachable from here: workspaces cannot live on them, and symlinks are unlinked
//! rather than followed.

use std::io::{self, ErrorKind};
use std::path::{Component, Path, PathBuf};

use serde_json::json;
use walkdir::WalkDir;

use crate::models::{
    now_iso, system_time_iso, OutputFile, StorageBucketSummary, StorageEntry, StorageInventory,
};
use crate::platform;
use crate::state::AppCore;
use crate::urls::Urls;
use crate::workspace;

pub const BUCKET_FOLDERS: [&str; 3] = ["temp_cache", "selected_media", "output"];
const VIDEO_EXTENSIONS: [&str; 4] = ["mp4", "mov", "m4v", "webm"];

fn invalid(message: &str) -> io::Error {
    io::Error::new(ErrorKind::InvalidInput, message)
}

/// Folder name for a bucket id. The IPC calls it `outputs`, the HTTP route `output`.
fn bucket_folder(bucket: &str) -> io::Result<&'static str> {
    match bucket {
        "temp_cache" => Ok("temp_cache"),
        "selected_media" => Ok("selected_media"),
        "output" | "outputs" => Ok("output"),
        _ => Err(invalid("Unknown storage bucket.")),
    }
}

/// The bucket directory. It and `.mosaic` must be real folders: a symlink could point at a device.
fn bucket_dir(workspace: &Path, bucket: &str) -> io::Result<PathBuf> {
    let data = workspace::data_dir(&platform::canonicalize(workspace)?);
    let dir = data.join(bucket_folder(bucket)?);
    for folder in [&data, &dir] {
        if !folder.symlink_metadata()?.is_dir() {
            return Err(invalid("This storage folder is a link, so Mosaic will not touch it."));
        }
    }
    Ok(dir)
}

pub fn ensure_bucket(workspace: &Path, bucket: &str) -> io::Result<PathBuf> {
    match bucket_dir(workspace, bucket) {
        Err(e) if e.kind() == ErrorKind::NotFound => {
            std::fs::create_dir_all(workspace::ensure_data_dir(workspace)?.join(bucket_folder(bucket)?))?;
            bucket_dir(workspace, bucket)
        }
        other => other,
    }
}

/// Resolves a path inside a bucket, refusing `..`, absolute paths and symlinks that lead out.
/// The returned path is not itself resolved, so deleting it removes a link, not its target.
pub fn resolve_entry(workspace: &Path, bucket: &str, relative_path: &str) -> io::Result<PathBuf> {
    let dir = bucket_dir(workspace, bucket)?;
    let relative = Path::new(relative_path);
    let plain = relative.components().all(|part| matches!(part, Component::Normal(_)));
    if relative_path.is_empty() || relative_path.contains('\0') || !plain {
        return Err(invalid("That path is outside the storage folder."));
    }
    let path = dir.join(relative);
    let real = platform::canonicalize(&path)?;
    if real == dir || !real.starts_with(&dir) {
        return Err(invalid("That path is outside the storage folder."));
    }
    Ok(path)
}

/// Deletes one file, link or folder tree, staying on the filesystem of its bucket.
fn remove(path: &Path, bucket: &Path) -> io::Result<()> {
    if !path.symlink_metadata()?.is_dir() {
        return platform::remove_file_or_link(path);
    }
    if !platform::same_filesystem(path, bucket)? {
        return Err(invalid("Another volume is mounted here, so Mosaic will not touch it."));
    }
    std::fs::remove_dir_all(path)
}

pub fn clear_bucket(workspace: &Path, bucket: &str) -> io::Result<()> {
    let dir = match bucket_dir(workspace, bucket) {
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(()),
        other => other?,
    };
    let mut first_error = None;
    for entry in std::fs::read_dir(&dir)? {
        match remove(&entry?.path(), &dir) {
            // Already gone, e.g. an agent cleaned up at the same moment.
            Err(e) if e.kind() != ErrorKind::NotFound => {
                first_error.get_or_insert(e);
            }
            _ => {}
        }
    }
    first_error.map_or(Ok(()), Err)
}

pub fn delete_entry(workspace: &Path, bucket: &str, relative_path: &str) -> io::Result<()> {
    let path = resolve_entry(workspace, bucket, relative_path)?;
    remove(&path, &bucket_dir(workspace, bucket)?)
}

/// `(bytes, files)` below a path, without following symlinks.
pub fn measure(path: &Path) -> (u64, u64) {
    WalkDir::new(path)
        .follow_links(false)
        .follow_root_links(false)
        .into_iter()
        .flatten()
        .filter(|entry| !entry.file_type().is_dir())
        .filter_map(|entry| entry.metadata().ok())
        .fold((0, 0), |(bytes, count), meta| (bytes + meta.len(), count + 1))
}

fn category(folder: &str, name: &str) -> String {
    match folder {
        "selected_media" => "selected".into(),
        "output" => "output".into(),
        _ => {
            let name = name.to_lowercase();
            let known = [("frame", "frames"), ("audio", "audio"), (crate::preview::FOLDER, "mtp_preview")];
            let hit = known.iter().find(|(part, _)| name.contains(part)).map(|(_, category)| *category);
            hit.or(name.ends_with(".wav").then_some("audio")).unwrap_or("other").into()
        }
    }
}

fn summarize(workspace: &Path, folder: &str, urls: &Urls) -> StorageBucketSummary {
    let dir = workspace::data_dir(workspace).join(folder);
    let mut summary = StorageBucketSummary {
        path: dir.to_string_lossy().into_owned(),
        entries: Some(Vec::new()),
        ..Default::default()
    };
    let Ok(children) = bucket_dir(workspace, folder).and_then(std::fs::read_dir) else { return summary };
    let mut entries = Vec::new();
    for child in children.flatten() {
        let name = child.file_name().to_string_lossy().into_owned();
        let Ok(meta) = child.path().symlink_metadata() else { continue };
        let (bytes, count) = measure(&child.path());
        // Bookkeeping dotfiles count towards the total but are not worth a row.
        summary.bytes += bytes;
        if name.starts_with('.') {
            continue;
        }
        summary.item_count += count;
        entries.push(StorageEntry {
            relative_path: name.clone(),
            bytes,
            kind: if meta.is_dir() { "dir" } else { "file" }.into(),
            category: category(folder, &name),
            modified_at: meta.modified().ok().map(system_time_iso),
            stream_url: meta.is_file().then(|| urls.local(folder, &name)),
            name,
        });
    }
    entries.sort_by(|a, b| b.bytes.cmp(&a.bytes).then_with(|| a.name.cmp(&b.name)));
    summary.entries = Some(entries);
    summary
}

/// Finished videos in `output/`, newest first, before clip metadata is attached.
fn find_outputs(workspace: &Path, urls: &Urls) -> Vec<OutputFile> {
    let Ok(dir) = bucket_dir(workspace, "output") else { return Vec::new() };
    let visible = WalkDir::new(&dir)
        .follow_links(false)
        .into_iter()
        .filter_entry(|e| e.depth() == 0 || !e.file_name().as_encoded_bytes().starts_with(b"."));
    let mut outputs: Vec<_> = visible
        .flatten()
        .filter(|entry| entry.file_type().is_file())
        .filter_map(|entry| {
            let relative = platform::slashed(entry.path().strip_prefix(&dir).ok()?)?;
            if !VIDEO_EXTENSIONS.contains(&crate::devices::extension(&relative).as_str()) {
                return None;
            }
            let meta = entry.metadata().ok()?;
            Some(OutputFile {
                name: entry.file_name().to_string_lossy().into_owned(),
                path: entry.path().to_string_lossy().into_owned(),
                size_bytes: meta.len(),
                duration_sec: None,
                width: None,
                height: None,
                fps: None,
                codec: None,
                aspect: "other".into(),
                modified_at: system_time_iso(meta.modified().ok()?),
                stream_url: urls.local("output", &relative),
            })
        })
        .collect();
    outputs.sort_by(|a, b| (&b.modified_at, &a.name).cmp(&(&a.modified_at, &b.name)));
    outputs
}

fn aspect(width: u32, height: u32) -> &'static str {
    let ratio = f64::from(width) / f64::from(height.max(1));
    let near = |target: f64| (ratio / target - 1.0).abs() < 0.02;
    if near(9.0 / 16.0) {
        "9:16"
    } else if near(16.0 / 9.0) {
        "16:9"
    } else {
        "other"
    }
}

impl AppCore {
    pub async fn inventory(&self) -> StorageInventory {
        self.blocking(|core| {
            let workspace = core.workspace();
            let bucket = |folder| match &workspace {
                Some(path) => summarize(path, folder, &core.urls),
                None => StorageBucketSummary { entries: Some(Vec::new()), ..Default::default() },
            };
            let cache = &core.devices.cache;
            let (bytes, item_count) = cache.stats();
            let thumbnail_cache = StorageBucketSummary {
                path: cache.dir().to_string_lossy().into_owned(),
                bytes,
                cap_bytes: Some(cache.cap_bytes()),
                item_count,
                entries: None,
            };
            let (temp_cache, selected_media, outputs) =
                (bucket("temp_cache"), bucket("selected_media"), bucket("output"));
            let state_files_bytes = workspace.iter().flat_map(|ws| {
                [
                    workspace::manifest_path(ws),
                    workspace::selection_path(ws),
                    workspace::status_path(ws),
                    workspace::settings_path(ws),
                ]
            });
            let state_files_bytes =
                state_files_bytes.filter_map(|f| f.metadata().ok()).map(|m| m.len()).sum();
            StorageInventory {
                workspace_path: workspace.as_ref().map(|p| p.to_string_lossy().into_owned()),
                total_local_bytes: thumbnail_cache.bytes
                    + temp_cache.bytes
                    + selected_media.bytes
                    + outputs.bytes
                    + state_files_bytes,
                thumbnail_cache,
                temp_cache,
                selected_media,
                outputs,
                state_files_bytes,
                last_cleaned_at: core.config().last_cleaned_at.clone(),
            }
        })
        .await
    }

    pub async fn outputs(&self) -> Vec<OutputFile> {
        let Some(workspace) = self.workspace() else { return Vec::new() };
        let mut outputs = self.blocking(move |core| find_outputs(&workspace, &core.urls)).await;
        let prober = &self.devices.prober;
        futures_util::future::join_all(outputs.iter_mut().map(|output| async move {
            let key = format!("output|{}|{}|{}", output.path, output.size_bytes, output.modified_at);
            let Some(info) = prober.probe(&key, &output.path).await else { return };
            if let (Some(width), Some(height)) = (info.width, info.height) {
                output.aspect = aspect(width, height).into();
            }
            output.duration_sec = info.duration_sec;
            (output.width, output.height) = (info.width, info.height);
            output.fps = info.fps;
            output.codec = info.codec;
        }))
        .await;
        outputs
    }

    /// Clears one bucket, or every local bucket for `all_local`. Views are refreshed even when
    /// something could not be deleted, so they always show what is really on disk.
    pub async fn clear_storage(&self, bucket: &str) -> Result<StorageInventory, String> {
        let buckets: &[&str] = match bucket {
            "thumbnail_cache" => &["thumbnail_cache"],
            "temp_cache" => &["temp_cache"],
            "selected_media" => &["selected_media"],
            "outputs" | "output" => &["output"],
            "all_local" => &["thumbnail_cache", "temp_cache", "selected_media", "output"],
            _ => return Err("Unknown storage bucket.".into()),
        };
        let workspace = self.workspace();
        if workspace.is_none() && !buckets.contains(&"thumbnail_cache") {
            return Err("Open a workspace first.".into());
        }
        let result = self
            .blocking(move |core| {
                let mut first_error = None;
                for bucket in buckets {
                    let cleared = match (*bucket, &workspace) {
                        ("thumbnail_cache", _) => core.devices.cache.purge(),
                        (folder, Some(workspace)) => {
                            let cleared = clear_bucket(workspace, folder);
                            sync_state_files(workspace, folder, None, cleared.is_ok());
                            cleared
                        }
                        (_, None) => Ok(()),
                    };
                    if let Err(error) = cleared {
                        first_error.get_or_insert(error.to_string());
                    }
                }
                core.update_config(|config| config.last_cleaned_at = Some(now_iso()));
                first_error.map_or(Ok(()), Err)
            })
            .await;
        let inventory = self.publish_buckets(buckets).await;
        result.map(|()| inventory)
    }

    pub async fn delete_storage_entry(
        &self,
        bucket: &str,
        relative_path: String,
    ) -> Result<StorageInventory, String> {
        let folder = bucket_folder(bucket).map_err(|e| e.to_string())?;
        let workspace = self.require_workspace()?;
        self.blocking(move |core| {
            delete_entry(&workspace, folder, &relative_path)?;
            sync_state_files(&workspace, folder, Some(&relative_path), false);
            core.update_config(|config| config.last_cleaned_at = Some(now_iso()));
            Ok(())
        })
        .await
        .map_err(|e: io::Error| match e.kind() {
            ErrorKind::NotFound => "That file no longer exists.".to_string(),
            _ => e.to_string(),
        })?;
        Ok(self.publish_buckets(&[folder]).await)
    }

    async fn publish_buckets(&self, buckets: &[&str]) -> StorageInventory {
        if buckets.contains(&"temp_cache") {
            self.publish_status().await;
        }
        if buckets.contains(&"selected_media") {
            self.publish_selection().await;
        }
        if buckets.contains(&"output") {
            self.publish_outputs().await;
        }
        self.publish_storage().await
    }
}

/// Brings `status.json` and `selection.json` in line after a deletion. An unreadable state
/// file is left alone: the media is already gone, and overwriting it could lose approvals.
fn sync_state_files(workspace: &Path, folder: &str, removed: Option<&str>, emptied: bool) {
    let result = match folder {
        "temp_cache" => {
            let bytes = measure(&workspace::temp_cache_dir(workspace)).0;
            workspace::patch_json(workspace, workspace::STATUS_FILE, |status| {
                status["tempCacheBytes"] = json!(bytes);
                if emptied {
                    status["tempClearedAt"] = json!(now_iso());
                }
                status["updatedAt"] = json!(now_iso());
            })
        }
        "selected_media" => workspace::forget_pulled(workspace, removed),
        _ => Ok(()),
    };
    if let Err(error) = result {
        log!("could not update workspace state after cleanup: {error}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    #[cfg(unix)]
    use std::os::unix::fs::symlink;

    /// A workspace and its `.mosaic` folder.
    fn workspace() -> (tempfile::TempDir, PathBuf, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap().join("ws");
        let data = root.join(".mosaic");
        for folder in BUCKET_FOLDERS {
            fs::create_dir_all(data.join(folder)).unwrap();
        }
        (dir, root, data)
    }

    #[cfg(unix)]
    #[test]
    fn traversal_and_symlink_escapes_are_refused() {
        let (dir, ws, data) = workspace();
        let outside = dir.path().join("precious.mov");
        fs::write(&outside, b"keep").unwrap();
        fs::write(data.join("selection.json"), b"{}").unwrap();
        fs::write(ws.join("AGENTS.md"), b"guide").unwrap();
        fs::create_dir(data.join("temp_cache/frames")).unwrap();
        symlink(dir.path(), data.join("temp_cache/escape")).unwrap();
        symlink(&outside, data.join("temp_cache/link.mov")).unwrap();
        let absolute = outside.to_string_lossy().into_owned();

        for bad in [
            "",
            ".",
            "..",
            "../selection.json",
            "frames/../../selection.json",
            "/",
            &absolute,
            "escape/precious.mov",
            "escape",
            "link.mov",
            "a\0b",
            "../temp_cache",
            "../../AGENTS.md",
        ] {
            assert!(delete_entry(&ws, "temp_cache", bad).is_err(), "{bad:?} must be refused");
        }
        for bucket in ["", "..", "thumbnail_cache", "all_local", "/Volumes"] {
            assert!(delete_entry(&ws, bucket, "frames").is_err(), "{bucket:?}");
        }
        assert!(outside.exists() && data.join("selection.json").exists() && ws.join("AGENTS.md").exists());
        delete_entry(&ws, "temp_cache", "frames").unwrap();
        assert!(!data.join("temp_cache/frames").exists());
    }

    #[cfg(unix)]
    #[test]
    fn clearing_unlinks_symlinks_without_following_them() {
        let (dir, ws, data) = workspace();
        let outside = dir.path().join("device");
        fs::create_dir(&outside).unwrap();
        fs::write(outside.join("IMG_1.MOV"), b"original").unwrap();
        symlink(&outside, data.join("temp_cache/device")).unwrap();
        fs::create_dir_all(data.join("temp_cache/frames/a")).unwrap();
        fs::write(data.join("temp_cache/frames/a/1.jpg"), b"x").unwrap();

        clear_bucket(&ws, "temp_cache").unwrap();
        assert_eq!(fs::read_dir(data.join("temp_cache")).unwrap().count(), 0);
        assert!(outside.join("IMG_1.MOV").exists());
    }

    #[cfg(unix)]
    #[test]
    fn a_bucket_that_is_a_symlink_is_never_cleared() {
        let (dir, ws, data) = workspace();
        let outside = dir.path().join("device");
        fs::create_dir(&outside).unwrap();
        fs::write(outside.join("IMG_1.MOV"), b"original").unwrap();
        fs::remove_dir(data.join("selected_media")).unwrap();
        symlink(&outside, data.join("selected_media")).unwrap();

        assert!(clear_bucket(&ws, "selected_media").is_err());
        assert!(ensure_bucket(&ws, "selected_media").is_err());
        assert!(resolve_entry(&ws, "selected_media", "IMG_1.MOV").is_err());
        assert!(outside.join("IMG_1.MOV").exists());
    }

    #[cfg(unix)]
    #[test]
    fn a_data_folder_that_is_a_symlink_is_never_cleared() {
        let (dir, ws, data) = workspace();
        let outside = dir.path().join("elsewhere");
        fs::rename(&data, &outside).unwrap();
        fs::write(outside.join("output/reel.mp4"), b"keep").unwrap();
        symlink(&outside, &data).unwrap();

        assert!(clear_bucket(&ws, "output").is_err());
        assert!(ensure_bucket(&ws, "output").is_err());
        assert!(delete_entry(&ws, "output", "reel.mp4").is_err());
        assert!(outside.join("output/reel.mp4").exists());
    }

    #[test]
    fn folders_outside_the_data_folder_are_left_alone() {
        let (_dir, ws, data) = workspace();
        fs::create_dir(ws.join("output")).unwrap();
        fs::write(ws.join("output/build.bin"), b"theirs").unwrap();
        fs::write(data.join("output/reel.mp4"), b"ours").unwrap();
        clear_bucket(&ws, "output").unwrap();
        assert!(ws.join("output/build.bin").exists() && !data.join("output/reel.mp4").exists());
    }

    #[test]
    fn aspect_ratios() {
        assert_eq!(aspect(1080, 1920), "9:16");
        assert_eq!(aspect(3840, 2160), "16:9");
        assert_eq!(aspect(1080, 1080), "other");
    }
}
