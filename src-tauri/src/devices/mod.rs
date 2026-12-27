//! The read-only device layer.
//!
//! Nothing in this directory can create, change or remove a file. Layers hand out byte
//! streams and listings; the only code that writes (approved copies, the MTP preview clip,
//! thumbnails) lives outside `devices/` and only ever targets this Mac.

pub mod android;
pub mod iphone;
pub mod volume;

use std::collections::BTreeMap;
use std::path::{Component, Path};
use std::pin::Pin;
use std::sync::{Arc, RwLock};
use std::time::{Duration, SystemTime};

use axum::body::Body;
use axum::http::Response;
use sha2::{Digest, Sha256};
use tokio::io::AsyncRead;

use crate::cache::ThumbCache;
use crate::models::{system_time_iso, DeviceInfo, FolderNode, MediaItem};
use crate::preview::PreviewBuffer;
use crate::probe::{ffprobe, ProbeInfo, ProbeJob, Prober, MAX_BATCH};
use crate::range::StreamRequest;
use crate::thumbs::Thumbnailer;
use crate::urls::Urls;

use android::AndroidLayer;
use iphone::IphoneLayer;
use volume::VolumeLayer;

/// How long a listing waits for clip metadata before returning without it.
const PROBE_GRACE: Duration = Duration::from_millis(1200);

#[derive(Debug, Clone)]
pub struct DeviceError {
    pub status: u16,
    pub message: String,
}

impl DeviceError {
    pub fn new(status: u16, message: impl Into<String>) -> Self {
        Self { status, message: message.into() }
    }

    pub fn not_found() -> Self {
        Self::new(404, "That file is not available. The device may have been disconnected.")
    }
}

impl std::fmt::Display for DeviceError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for DeviceError {}

impl From<std::io::Error> for DeviceError {
    fn from(error: std::io::Error) -> Self {
        use std::io::ErrorKind::*;
        match error.kind() {
            NotFound => Self::not_found(),
            PermissionDenied => Self::new(403, "macOS denied access to that file."),
            InvalidData => Self::new(422, error.to_string()),
            TimedOut => Self::new(504, error.to_string()),
            _ => Self::new(500, error.to_string()),
        }
    }
}

pub type DeviceResult<T> = Result<T, DeviceError>;
pub type Reader = Pin<Box<dyn AsyncRead + Send>>;

/// `(kind, mime type)` for the formats Mosaic catalogs.
pub fn media_type(ext: &str) -> Option<(&'static str, &'static str)> {
    Some(match ext {
        "jpg" | "jpeg" => ("photo", "image/jpeg"),
        "heic" => ("photo", "image/heic"),
        "png" => ("photo", "image/png"),
        "webp" => ("photo", "image/webp"),
        "dng" => ("photo", "image/x-adobe-dng"),
        "mov" => ("video", "video/quicktime"),
        "mp4" => ("video", "video/mp4"),
        "m4v" => ("video", "video/x-m4v"),
        _ => return None,
    })
}

pub fn extension(path: &str) -> String {
    Path::new(path).extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default()
}

/// Same formula as `scripts/iphone_afc_helper.py` and `media-bridge`.
pub fn media_id(device_id: &str, relative_path: &str) -> String {
    hex::encode(Sha256::digest(format!("{device_id}\n{relative_path}")))[..24].to_string()
}

/// Accepts plain relative paths only: no `..`, no absolute paths, no hidden components.
pub fn check_relative(path: &str) -> DeviceResult<&Path> {
    let candidate = Path::new(path);
    let plain = candidate.components().all(|part| match part {
        Component::Normal(name) => !name.as_encoded_bytes().starts_with(b"."),
        _ => false,
    });
    if path.is_empty() || !plain || path.contains(['\0', '\n', '\\']) {
        return Err(DeviceError::new(400, "Invalid media path."));
    }
    Ok(candidate)
}

/// Like [`check_relative`], and the file must be a photo or video.
pub fn check_media_path(path: &str) -> DeviceResult<(&'static str, &'static str)> {
    check_relative(path)?;
    media_type(&extension(path)).ok_or_else(|| DeviceError::new(400, "Not a supported photo or video."))
}

/// A catalogued file, before URLs and clip metadata are attached.
#[derive(Debug, Clone, PartialEq)]
pub struct RawFile {
    pub relative_path: String,
    pub size: u64,
    pub created: Option<SystemTime>,
    pub modified: Option<SystemTime>,
}

impl RawFile {
    pub fn version(&self) -> String {
        file_version(self.size, self.modified)
    }

    fn folder(&self) -> &str {
        self.relative_path.rsplit_once('/').map_or("", |(folder, _)| folder)
    }

    fn into_item(self, device_id: &str) -> Option<MediaItem> {
        let ext = extension(&self.relative_path);
        let (kind, mime) = media_type(&ext)?;
        Some(MediaItem {
            id: media_id(device_id, &self.relative_path),
            device_id: device_id.to_string(),
            folder_path: self.folder().to_string(),
            filename: self.relative_path.rsplit('/').next().unwrap_or_default().to_string(),
            kind: kind.into(),
            ext,
            mime_type: mime.into(),
            size_bytes: self.size,
            created_at: self.created.or(self.modified).map(system_time_iso),
            modified_at: self.modified.map(system_time_iso),
            duration_sec: None,
            width: None,
            height: None,
            fps: None,
            codec: None,
            orientation: None,
            is_4k: None,
            thumb_url: String::new(),
            stream_url: String::new(),
            relative_path: self.relative_path,
        })
    }
}

pub fn file_version(size: u64, modified: Option<SystemTime>) -> String {
    let stamp = modified.and_then(|t| t.duration_since(SystemTime::UNIX_EPOCH).ok());
    format!("{size}-{}", stamp.unwrap_or_default().as_secs())
}

pub fn in_folder(relative_path: &str, folder: &str) -> bool {
    folder.is_empty() || relative_path.strip_prefix(folder).is_some_and(|rest| rest.starts_with('/'))
}

/// Builds the folder tree below a root node. Counts include nested folders.
pub fn folder_tree<'a>(root_name: &str, paths: impl Iterator<Item = &'a str>) -> FolderNode {
    #[derive(Default)]
    struct Folder {
        count: u64,
        children: BTreeMap<String, Folder>,
    }
    fn into_node(name: String, path: String, folder: Folder) -> FolderNode {
        let children = folder
            .children
            .into_iter()
            .map(|(name, child)| {
                let path = if path.is_empty() { name.clone() } else { format!("{path}/{name}") };
                into_node(name, path, child)
            })
            .collect();
        FolderNode { name, path, item_count: folder.count, children }
    }
    let mut root = Folder::default();
    for path in paths {
        root.count += 1;
        let mut folder = &mut root;
        let mut parts = path.split('/').peekable();
        while let Some(part) = parts.next() {
            if parts.peek().is_none() {
                break;
            }
            folder = folder.children.entry(part.to_string()).or_default();
            folder.count += 1;
        }
    }
    into_node(root_name.to_string(), String::new(), root)
}

pub struct DeviceManager {
    pub volumes: Arc<VolumeLayer>,
    pub iphone: Arc<IphoneLayer>,
    pub android: Arc<AndroidLayer>,
    pub previews: Arc<PreviewBuffer>,
    pub prober: Arc<Prober>,
    pub cache: Arc<ThumbCache>,
    pub thumbs: Thumbnailer,
    pub urls: Arc<Urls>,
    /// Called with the device id when metadata arrives after a listing already returned.
    pub on_probed: Arc<dyn Fn(&str) + Send + Sync>,
    pub snapshot: RwLock<Option<Vec<DeviceInfo>>>,
    /// Keeps parallel requests for one thumbnail from rendering it twice.
    pub thumb_locks: Vec<tokio::sync::Mutex<()>>,
}

impl DeviceManager {
    /// Polls every layer. Returns the list and whether it changed since the last poll.
    pub async fn refresh(&self) -> (Vec<DeviceInfo>, bool) {
        let (mut devices, volumes, android) =
            tokio::join!(self.iphone.poll(), self.volumes.poll(), self.android.poll());
        devices.extend(volumes);
        devices.extend(android);
        let mut snapshot = self.snapshot.write().unwrap_or_else(|e| e.into_inner());
        let changed = snapshot.as_ref() != Some(&devices);
        if changed {
            // A probe that failed because the cable came out deserves another try.
            self.prober.forget_failures();
            *snapshot = Some(devices.clone());
        }
        (devices, changed)
    }

    pub async fn list(&self) -> Vec<DeviceInfo> {
        let known = self.snapshot.read().unwrap_or_else(|e| e.into_inner()).clone();
        match known {
            Some(devices) => devices,
            None => self.refresh().await.0,
        }
    }

    pub async fn media(&self, device_id: &str, folder: Option<&str>) -> DeviceResult<Vec<MediaItem>> {
        let folder = folder.unwrap_or_default().trim_matches('/');
        if !folder.is_empty() {
            check_relative(folder)?;
        }
        let mut items = if device_id.starts_with("iphone:") {
            self.iphone.media(device_id, folder).await?
        } else {
            let files = if AndroidLayer::owns(device_id) {
                self.android.files(device_id).await?
            } else {
                self.volumes.files(device_id).await?
            };
            let mut items: Vec<_> = files
                .iter()
                .filter(|file| in_folder(&file.relative_path, folder))
                .filter_map(|file| file.clone().into_item(device_id))
                .collect();
            items.sort_by(|a, b| (&b.created_at, &b.relative_path).cmp(&(&a.created_at, &a.relative_path)));
            items
        };
        for item in &mut items {
            item.stream_url = self.urls.stream(device_id, &item.relative_path);
            item.thumb_url = self.urls.thumb(device_id, &item.relative_path);
        }
        self.attach_metadata(device_id, &mut items).await;
        Ok(items)
    }

    async fn attach_metadata(&self, device_id: &str, items: &mut [MediaItem]) {
        let key = |item: &MediaItem| {
            let modified = item.modified_at.as_deref().unwrap_or_default();
            format!("{device_id}|{}|{}|{modified}", item.relative_path, item.size_bytes)
        };
        let jobs = items
            .iter()
            .filter(|item| item.kind == "video" && item.duration_sec.is_none())
            .filter(|item| self.prober.cached(&key(item)).is_none())
            .take(MAX_BATCH)
            .filter_map(|item| Some((key(item), self.probe_job(device_id, item)?)))
            .collect();
        if let Some(mut batch) = self.prober.spawn_batch(jobs) {
            if tokio::time::timeout(PROBE_GRACE, &mut batch).await.is_err() {
                let (notify, device_id) = (self.on_probed.clone(), device_id.to_string());
                tokio::spawn(async move {
                    let _ = batch.await;
                    notify(&device_id);
                });
            }
        }
        for item in items {
            if let Some(Some(info)) = self.prober.cached(&key(item)) {
                info.apply(item);
            }
        }
    }

    fn probe_job(&self, device_id: &str, item: &MediaItem) -> Option<ProbeJob> {
        let relative_path = item.relative_path.clone();
        if device_id.starts_with("iphone:") {
            let (iphone, device_id) = (self.iphone.clone(), device_id.to_string());
            return Some(Box::pin(async move { iphone.probe(&device_id, &relative_path).await }));
        }
        // MTP has no random access: probing would pull whole clips over the cable.
        if AndroidLayer::is_mtp(device_id) {
            return None;
        }
        if AndroidLayer::owns(device_id) {
            let url = item.stream_url.clone();
            return Some(Box::pin(async move { ffprobe(&url).await }));
        }
        let (volumes, device_id) = (self.volumes.clone(), device_id.to_string());
        Some(Box::pin(async move {
            let (path, _) = volumes.resolve(&device_id, &relative_path).await.ok()?;
            let info: Option<ProbeInfo> = ffprobe(path.to_str()?).await;
            info
        }))
    }

    pub async fn folders(&self, device_id: &str) -> DeviceResult<Vec<FolderNode>> {
        if device_id.starts_with("iphone:") {
            return self.iphone.folders(device_id).await;
        }
        let files = if AndroidLayer::owns(device_id) {
            self.android.files(device_id).await?
        } else {
            self.volumes.files(device_id).await?
        };
        let name = self.list().await.into_iter().find(|d| d.id == device_id).map(|d| d.name);
        let paths = files.iter().map(|file| file.relative_path.as_str());
        Ok(vec![folder_tree(name.as_deref().unwrap_or("All files"), paths)])
    }

    pub async fn stream(
        &self,
        device_id: &str,
        relative_path: &str,
        request: StreamRequest,
    ) -> DeviceResult<Response<Body>> {
        let (_, mime) = check_media_path(relative_path)?;
        if device_id.starts_with("iphone:") {
            return self.iphone.stream(device_id, relative_path, request).await;
        }
        if AndroidLayer::is_mtp(device_id) {
            let preview = self.preview_clip(device_id, relative_path).await?;
            let path = preview.path().to_path_buf();
            return Ok(crate::range::file_response(&path, mime, &request, preview).await?);
        }
        if AndroidLayer::owns(device_id) {
            return self.android.stream(device_id, relative_path, mime, request).await;
        }
        let (path, _) = self.volumes.resolve(device_id, relative_path).await?;
        Ok(crate::range::file_response(&path, mime, &request, ()).await?)
    }

    /// MTP cannot seek, so the one clip being watched is buffered in `.mosaic/temp_cache/mtp_preview/`.
    async fn preview_clip(
        &self,
        device_id: &str,
        relative_path: &str,
    ) -> DeviceResult<crate::preview::PreviewClip> {
        let file = self.android.file(device_id, relative_path).await?;
        let name = format!("{}.{}", media_id(device_id, relative_path), extension(relative_path));
        let android = self.android.clone();
        let (device_id, relative_path) = (device_id.to_string(), relative_path.to_string());
        self.previews
            .obtain(&name, file.size, move |dest| async move {
                android.mtp_download(&device_id, &relative_path, &dest).await
            })
            .await
    }

    /// Whole-file reader for approved copies. iPhones copy through the helper instead.
    pub async fn reader(&self, device_id: &str, relative_path: &str) -> DeviceResult<(Reader, u64)> {
        check_media_path(relative_path)?;
        if AndroidLayer::is_mtp(device_id) {
            let preview = self.preview_clip(device_id, relative_path).await?;
            let file = tokio::fs::File::open(preview.path()).await?;
            let size = file.metadata().await?.len();
            return Ok((Box::pin(file), size));
        }
        if AndroidLayer::owns(device_id) {
            return self.android.reader(device_id, relative_path).await;
        }
        let (path, meta) = self.volumes.resolve(device_id, relative_path).await?;
        Ok((Box::pin(tokio::fs::File::open(path).await?), meta.len()))
    }

    /// Identifies the current contents of a file, or `None` when the source is unreachable.
    async fn version(&self, device_id: &str, relative_path: &str) -> Option<String> {
        if device_id.starts_with("iphone:") {
            return self.iphone.known_version(device_id, relative_path);
        }
        if AndroidLayer::owns(device_id) {
            return Some(self.android.file(device_id, relative_path).await.ok()?.version());
        }
        let (_, meta) = self.volumes.resolve(device_id, relative_path).await.ok()?;
        Some(file_version(meta.len(), meta.modified().ok()))
    }

    pub async fn thumb(&self, device_id: &str, relative_path: &str) -> DeviceResult<Vec<u8>> {
        let (kind, _) = check_media_path(relative_path)?;
        let id = media_id(device_id, relative_path);
        let version = self.version(device_id, relative_path).await;
        let slot = usize::from_str_radix(&id[..4], 16).unwrap_or(0) % self.thumb_locks.len();
        let _rendering = self.thumb_locks[slot].lock().await;

        let (cache, key, wanted) = (self.cache.clone(), id.clone(), version.clone());
        let hit = tokio::task::spawn_blocking(move || cache.get(&key, wanted.as_deref())).await;
        if let Ok(Some(bytes)) = hit {
            return Ok(bytes);
        }
        let bytes = self.render_thumb(device_id, relative_path, kind).await?;
        let (cache, stored) = (self.cache.clone(), bytes.clone());
        let version = version.unwrap_or_default();
        // A full disk must not hide a thumbnail that was just rendered.
        let _ = tokio::task::spawn_blocking(move || cache.put(&id, &version, &stored)).await;
        Ok(bytes)
    }

    async fn render_thumb(&self, device_id: &str, relative_path: &str, kind: &str) -> DeviceResult<Vec<u8>> {
        if device_id.starts_with("iphone:") {
            return self.iphone.thumb(device_id, relative_path).await;
        }
        if !AndroidLayer::owns(device_id) {
            let (path, _) = self.volumes.resolve(device_id, relative_path).await?;
            return Ok(match (kind, path.to_str()) {
                ("video", Some(input)) => self.thumbs.video(input).await?,
                _ => self.thumbs.photo(&path).await?,
            });
        }
        if kind == "video" {
            if AndroidLayer::is_mtp(device_id) {
                return Err(DeviceError::new(422, "Video thumbnails need USB debugging on this device."));
            }
            return Ok(self.thumbs.video(&self.urls.stream(device_id, relative_path)).await?);
        }
        // sips needs a real file, so the photo passes through a scratch file on this Mac.
        let scratch = self.thumbs.scratch(&extension(relative_path))?;
        if AndroidLayer::is_mtp(device_id) {
            self.android.mtp_download(device_id, relative_path, scratch.path()).await?;
        } else {
            let (reader, _) = self.android.reader(device_id, relative_path).await?;
            crate::pull::spool(reader, scratch.path()).await?;
        }
        Ok(self.thumbs.photo(scratch.path()).await?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The read-only guarantee, enforced on the source itself.
    #[test]
    fn device_layer_contains_no_mutating_calls() {
        let sources = [
            include_str!("mod.rs"),
            include_str!("volume.rs"),
            include_str!("iphone.rs"),
            include_str!("android.rs"),
        ];
        // Split so this list does not match itself.
        let forbidden = [
            ("remove_", "file"),
            ("remove_", "dir"),
            ("fs::", "rename"),
            ("fs::", "write"),
            ("fs::", "copy"),
            ("create_", "dir"),
            ("File::", "create"),
            ("Open", "Options"),
            ("set_", "permissions"),
            ("set_", "len"),
            ("set_", "modified"),
            ("Async", "Write"),
            ("adb ", "push"),
            ("\"pu", "sh\""),
            ("\"insta", "ll\""),
            ("\"rm", " "),
            ("mtp-", "del"),
            ("mtp-", "send"),
            ("mtp-", "thumb"),
            ("mtp-", "format"),
            ("mtp-", "new"),
            ("mtp-", "reset"),
            ("mtp-", "connect"),
            ("mtp-", "empty"),
            ("mtp-", "album"),
        ];
        for source in sources {
            // Test fixtures may write to temporary folders; shipped code may not.
            let source = source.split("#[cfg(test)]").next().unwrap();
            for (head, tail) in forbidden {
                let needle = format!("{head}{tail}");
                assert!(!source.contains(&needle), "devices/ must stay read-only, found `{needle}`");
            }
        }
    }

    #[test]
    fn rejects_paths_that_could_escape_the_device() {
        for bad in
            ["", "/etc/passwd", "../x.mov", "a/../../x.mov", "a/./.hidden.mov", ".Trashes/a.mov", "a\\b.mov"]
        {
            assert!(check_relative(bad).is_err(), "{bad:?}");
        }
        assert!(check_media_path("DCIM/100APPLE/IMG 1.MOV").is_ok());
        assert!(check_media_path("notes.txt").is_err());
    }

    #[test]
    fn media_id_matches_the_python_helper() {
        // hashlib.sha256(b"iphone:abc\nDCIM/100APPLE/IMG_0001.MOV").hexdigest()[:24]
        assert_eq!(media_id("iphone:abc", "DCIM/100APPLE/IMG_0001.MOV"), "14896d1c4a4e37e07a35af31");
    }

    #[test]
    fn folder_tree_counts_include_children() {
        let tree = folder_tree("Drive", ["a/1.mov", "a/b/2.mov", "3.mov"].into_iter());
        assert_eq!((tree.path.as_str(), tree.item_count), ("", 3));
        assert_eq!((tree.children[0].path.as_str(), tree.children[0].item_count), ("a", 2));
        assert_eq!(
            (tree.children[0].children[0].path.as_str(), tree.children[0].children[0].item_count),
            ("a/b", 1)
        );
        assert!(in_folder("a/b/2.mov", "a") && !in_folder("ab/2.mov", "a"));
    }
}
