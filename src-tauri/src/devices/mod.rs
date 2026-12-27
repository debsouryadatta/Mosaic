//! The read-only device layer.
//!
//! Nothing in this directory can create, change or remove a file. Layers hand out byte
//! streams and listings; the only code that writes (approved copies, the MTP preview clip,
//! thumbnails) lives outside `devices/` and only ever targets this computer.

pub mod android;
pub mod drives;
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
use crate::range::{StreamRequest, SVG_MIME};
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
            PermissionDenied => Self::new(403, "The system denied access to that file."),
            InvalidData => Self::new(422, error.to_string()),
            TimedOut => Self::new(504, error.to_string()),
            _ => Self::new(500, error.to_string()),
        }
    }
}

pub type DeviceResult<T> = Result<T, DeviceError>;
pub type Reader = Pin<Box<dyn AsyncRead + Send>>;

/// `(kind, mime type)` for a lowercase extension. `scripts/iphone_afc_helper.py` and
/// `media-bridge` carry the same table; `scripts/tests/test_bridge.py` compares all three.
pub fn media_type(ext: &str) -> (&'static str, &'static str) {
    match ext {
        "jpg" | "jpeg" => ("photo", "image/jpeg"),
        "heic" => ("photo", "image/heic"),
        "heif" => ("photo", "image/heif"),
        "png" => ("photo", "image/png"),
        "webp" => ("photo", "image/webp"),
        "gif" => ("photo", "image/gif"),
        "bmp" => ("photo", "image/bmp"),
        "tif" | "tiff" => ("photo", "image/tiff"),
        "dng" => ("photo", "image/x-adobe-dng"),
        "cr2" => ("photo", "image/x-canon-cr2"),
        "cr3" => ("photo", "image/x-canon-cr3"),
        "nef" => ("photo", "image/x-nikon-nef"),
        "arw" => ("photo", "image/x-sony-arw"),
        "orf" => ("photo", "image/x-olympus-orf"),
        "rw2" => ("photo", "image/x-panasonic-rw2"),
        "raw" => ("photo", "image/x-panasonic-raw"),
        "avif" => ("photo", "image/avif"),
        "svg" => ("photo", SVG_MIME),
        "mov" => ("video", "video/quicktime"),
        "mp4" => ("video", "video/mp4"),
        "m4v" => ("video", "video/x-m4v"),
        "mkv" => ("video", "video/x-matroska"),
        "avi" => ("video", "video/x-msvideo"),
        "webm" => ("video", "video/webm"),
        "mts" | "m2ts" | "ts" => ("video", "video/mp2t"),
        "3gp" => ("video", "video/3gpp"),
        "wmv" => ("video", "video/x-ms-wmv"),
        "flv" => ("video", "video/x-flv"),
        "mp3" => ("audio", "audio/mpeg"),
        "m4a" => ("audio", "audio/mp4"),
        "wav" => ("audio", "audio/wav"),
        "aac" => ("audio", "audio/aac"),
        "flac" => ("audio", "audio/flac"),
        "ogg" => ("audio", "audio/ogg"),
        "opus" => ("audio", "audio/opus"),
        "aiff" | "aif" => ("audio", "audio/aiff"),
        "alac" => ("audio", "audio/alac"),
        "wma" => ("audio", "audio/x-ms-wma"),
        "caf" => ("audio", "audio/x-caf"),
        "amr" => ("audio", "audio/amr"),
        "mid" | "midi" => ("audio", "audio/midi"),
        "pdf" => ("other", "application/pdf"),
        "txt" | "log" => ("other", "text/plain"),
        "json" => ("other", "application/json"),
        "zip" => ("other", "application/zip"),
        "csv" => ("other", "text/csv"),
        "md" | "markdown" => ("other", "text/markdown"),
        // Deliberately covers HTML and XML: a browser would run scripts in them.
        _ => ("other", "application/octet-stream"),
    }
}

/// Only pictures can be drawn; asking for any other thumbnail would waste an ffmpeg run.
fn has_thumbnail(kind: &str) -> bool {
    matches!(kind, "photo" | "video")
}

/// Files the OS or a camera leaves behind: hidden files (`.DS_Store`, `._IMG_1.MOV`), Windows
/// folder settings, custom Finder icons and camera thumbnail sidecars.
pub fn is_junk(filename: &str) -> bool {
    filename.starts_with('.')
        || ["thumbs.db", "desktop.ini", "icon\r"].iter().any(|junk| filename.eq_ignore_ascii_case(junk))
        || extension(filename) == "thm"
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

/// Like [`check_relative`], and the file must be one a listing would show.
pub fn check_media_path(path: &str) -> DeviceResult<(&'static str, &'static str)> {
    check_relative(path)?;
    if is_junk(path.rsplit('/').next().unwrap_or_default()) {
        return Err(DeviceError::new(400, "System files are not available."));
    }
    Ok(media_type(&extension(path)))
}

/// A catalogued file, before URLs and clip metadata are attached.
#[derive(Debug, Clone, PartialEq)]
pub struct RawFile {
    pub relative_path: String,
    /// A local .ts file may be TypeScript instead of an MPEG transport stream.
    pub text_source: bool,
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

    fn into_item(self, device_id: &str) -> MediaItem {
        let ext = extension(&self.relative_path);
        let (kind, mime) = if self.text_source { ("other", "text/plain") } else { media_type(&ext) };
        MediaItem {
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
        }
    }
}

pub fn file_version(size: u64, modified: Option<SystemTime>) -> String {
    let stamp = modified.and_then(|t| t.duration_since(SystemTime::UNIX_EPOCH).ok());
    format!("{size}-{}", stamp.unwrap_or_default().as_secs())
}

pub fn in_folder(relative_path: &str, folder: &str) -> bool {
    folder.is_empty() || relative_path.strip_prefix(folder).is_some_and(|rest| rest.starts_with('/'))
}

/// Builds the folder tree below a root node from `(path, size)` pairs. Counts and sizes include
/// nested folders.
pub fn folder_tree<'a>(root_name: &str, files: impl Iterator<Item = (&'a str, u64)>) -> FolderNode {
    #[derive(Default)]
    struct Folder {
        count: u64,
        bytes: u64,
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
        FolderNode { name, path, item_count: folder.count, total_bytes: folder.bytes, children }
    }
    let mut root = Folder::default();
    for (path, size) in files {
        root.count += 1;
        root.bytes += size;
        let mut folder = &mut root;
        let mut parts = path.split('/').peekable();
        while let Some(part) = parts.next() {
            if parts.peek().is_none() {
                break;
            }
            folder = folder.children.entry(part.to_string()).or_default();
            folder.count += 1;
            folder.bytes += size;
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
                .map(|file| file.clone().into_item(device_id))
                .collect();
            items.sort_by(|a, b| (&b.created_at, &b.relative_path).cmp(&(&a.created_at, &a.relative_path)));
            items
        };
        for item in &mut items {
            item.stream_url = self.urls.stream(device_id, &item.relative_path);
            item.thumb_url = if has_thumbnail(&item.kind) {
                self.urls.thumb(device_id, &item.relative_path)
            } else {
                String::new()
            };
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
            .filter(|item| matches!(item.kind.as_str(), "video" | "audio") && item.duration_sec.is_none())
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
        let files = files.iter().map(|file| (file.relative_path.as_str(), file.size));
        Ok(vec![folder_tree(name.as_deref().unwrap_or("All files"), files)])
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
        if !has_thumbnail(kind) {
            return Err(DeviceError::new(404, "This kind of file has no thumbnail."));
        }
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
        // Photo tools need a real file, so the photo passes through a scratch file on this computer.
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
            include_str!("drives.rs"),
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
            // Helpers of this app that write.
            ("symlink_or_", "copy"),
            ("set_mode_", "if_unix"),
            ("atomic_", "write"),
            ("write_", "json"),
            ("fs::", "symlink"),
            ("fs::", "hard_link"),
            // Linux
            ("libc::", "unlink"),
            ("libc::", "rename"),
            ("libc::", "open"),
            ("libc::", "mount"),
            ("libc::", "umount"),
            ("mk", "fs"),
            ("ud", "isksctl"),
            // Windows
            ("Delete", "File"),
            ("Remove", "Directory"),
            ("Create", "Directory"),
            ("Move", "File"),
            ("Copy", "File"),
            ("Replace", "File"),
            ("Write", "File"),
            ("SetFile", "Attributes"),
            ("SetEndOf", "File"),
            ("SetVolume", "Label"),
            ("DeleteVolume", "MountPoint"),
            ("Format", "Ex"),
            ("GENERIC_", "WRITE"),
            ("GENERIC_", "ALL"),
            ("Remove-", "Item"),
            ("Set-", "Content"),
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

    /// Windows drives are opened once, to ask how they are attached, and without any rights.
    #[test]
    fn raw_drives_are_only_queried() {
        let source = include_str!("drives.rs").split("#[cfg(test)]").next().unwrap();
        let calls: Vec<_> = source.lines().filter(|line| line.contains("= CreateFileW(")).collect();
        assert_eq!(calls.len(), 1);
        assert!(calls[0].contains("CreateFileW(name.as_ptr(), 0, "), "no access rights: {}", calls[0]);
        assert_eq!(source.matches("IOCTL_").count(), 2, "one definition and one use");
        assert!(source.contains("IOCTL_STORAGE_QUERY_PROPERTY: u32 = 0x002D_1400"));
    }

    #[test]
    fn rejects_paths_that_could_escape_the_device() {
        for bad in
            ["", "/etc/passwd", "../x.mov", "a/../../x.mov", "a/./.hidden.mov", ".Trashes/a.mov", "a\\b.mov"]
        {
            assert!(check_relative(bad).is_err(), "{bad:?}");
        }
        assert!(check_media_path("DCIM/100APPLE/IMG 1.MOV").is_ok());
        assert_eq!(check_media_path("a/README").unwrap(), ("other", "application/octet-stream"));
        for junk in ["a/.DS_Store", "a/._x.mp3", "a/Thumbs.db", "a/DESKTOP.INI", "a/IMG_1.THM", "a/Icon\r"] {
            assert_eq!(check_media_path(junk).unwrap_err().status, 400, "{junk:?}");
        }
    }

    #[test]
    fn classifies_every_kind_of_file() {
        let kinds = [
            (
                "photo",
                "jpg jpeg heic heif png webp gif bmp tif tiff dng cr2 cr3 nef arw orf rw2 raw avif svg",
                "image/",
            ),
            ("video", "mov mp4 m4v mkv avi webm mts m2ts 3gp ts wmv flv", "video/"),
            ("audio", "mp3 m4a wav aac flac ogg opus aiff aif alac wma caf amr mid midi", "audio/"),
            ("other", "pdf txt json zip csv md html xml aae docx", ""),
        ];
        for (kind, extensions, prefix) in kinds {
            for ext in extensions.split(' ') {
                let (found, mime) = media_type(ext);
                assert!(found == kind && mime.starts_with(prefix), "{ext}: {found} {mime}");
            }
        }
        assert_eq!(media_type("html").1, "application/octet-stream", "never rendered as a page");
        assert_eq!(check_media_path("Music/SONG.MP3").unwrap(), ("audio", "audio/mpeg"));
    }

    #[test]
    fn media_id_matches_the_python_helper() {
        // hashlib.sha256(b"iphone:abc\nDCIM/100APPLE/IMG_0001.MOV").hexdigest()[:24]
        assert_eq!(media_id("iphone:abc", "DCIM/100APPLE/IMG_0001.MOV"), "14896d1c4a4e37e07a35af31");
    }

    #[test]
    fn folder_tree_counts_and_sizes_include_children() {
        let files = [("a/1.mov", 1), ("a/b/2.mp3", 20), ("a/b/c/3.pdf", 300), ("4.mov", 4000)];
        let tree = folder_tree("Drive", files.into_iter());
        let totals = |node: &FolderNode| (node.path.clone(), node.item_count, node.total_bytes);
        assert_eq!(totals(&tree), ("".into(), 4, 4321));
        let a = &tree.children[0];
        assert_eq!(totals(a), ("a".into(), 3, 321));
        assert_eq!(totals(&a.children[0]), ("a/b".into(), 2, 320));
        assert_eq!(totals(&a.children[0].children[0]), ("a/b/c".into(), 1, 300));
        assert_eq!(serde_json::to_value(&tree).unwrap()["totalBytes"], 4321);
        let old: FolderNode = serde_json::from_str(r#"{"name":"a","path":"a"}"#).unwrap();
        assert_eq!(old.total_bytes, 0);
        assert!(in_folder("a/b/2.mov", "a") && !in_folder("ab/2.mov", "a"));
    }
}
