//! External drives and cards, plus local folders opened read-only.

use std::collections::{HashMap, HashSet};
use std::fs::Metadata;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, RwLock};
use std::time::{Duration, Instant};

use walkdir::WalkDir;

use super::drives::{self, Drive};
use super::{check_relative, is_junk, DeviceError, DeviceResult, RawFile};
use crate::models::DeviceInfo;
use crate::platform;

/// A listing older than this is rescanned on request.
const CATALOG_TTL: Duration = Duration::from_secs(10);
const SYSTEM_VOLUMES: [&str; 6] =
    ["Macintosh HD", "Macintosh HD - Data", "Recovery", "Preboot", "VM", "Update"];
const SKIPPED_FOLDERS: [&str; 4] =
    ["$RECYCLE.BIN", "System Volume Information", "Backups.backupdb", "node_modules"];

struct Catalog {
    scanned_at: Instant,
    files: Arc<Vec<RawFile>>,
    total_bytes: u64,
}

pub struct VolumeLayer {
    volumes_root: PathBuf,
    local_folders: RwLock<Vec<(String, PathBuf)>>,
    catalogs: Mutex<HashMap<String, Catalog>>,
    /// One scan per device at a time.
    scans: Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>,
    background: Mutex<HashSet<String>>,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|e| e.into_inner())
}

/// The filesystem a folder is on, where the system numbers them.
#[cfg_attr(not(unix), allow(unused_variables))]
fn filesystem(meta: &Metadata) -> Option<u64> {
    #[cfg(unix)]
    return Some(std::os::unix::fs::MetadataExt::dev(meta));
    #[cfg(not(unix))]
    None
}

/// Internal volumes, Time Machine and plain folders in `/Volumes` are not external drives.
fn is_external(path: &Path, name: &str, root_device: Option<u64>) -> bool {
    let time_machine =
        name.contains("TimeMachine") || name.contains("Time Machine") || name.starts_with("Backups of ");
    if name.starts_with('.') || SYSTEM_VOLUMES.contains(&name) || time_machine {
        return false;
    }
    // Follows no links: the boot volume appears as a symlink to `/`.
    let Ok(meta) = path.symlink_metadata() else { return false };
    meta.is_dir() && (root_device.is_none() || root_device != filesystem(&meta))
}

/// Avoid queuing a video probe for every TypeScript file on a backup drive.
/// Only a readable text prefix overrides the normal .ts video classification.
fn text_source(path: &Path) -> bool {
    if !path.extension().is_some_and(|ext| ext.eq_ignore_ascii_case("ts")) {
        return false;
    }
    let mut buf = [0; 512];
    let Ok(n) = std::fs::File::open(path).and_then(|mut f| f.read(&mut buf)) else {
        return false;
    };
    let bytes = &buf[..n];
    // A multibyte character can straddle the 512-byte boundary.
    !bytes.iter().any(|&b| b < 32 && !b.is_ascii_whitespace())
        && std::str::from_utf8(bytes).map_or_else(|e| e.error_len().is_none(), |_| true)
}

fn scan(root: &Path) -> std::io::Result<Vec<RawFile>> {
    // Surfaces missing folders and denied permissions, which WalkDir reports per entry.
    std::fs::read_dir(root)?;
    let walker = WalkDir::new(root).follow_links(false).same_file_system(true).into_iter();
    let visible = walker.filter_entry(|entry| {
        let name = entry.file_name().to_string_lossy();
        entry.depth() == 0 || !(name.starts_with('.') || SKIPPED_FOLDERS.contains(&name.as_ref()))
    });
    let mut files = Vec::new();
    for entry in visible.flatten() {
        if !entry.file_type().is_file() || is_junk(&entry.file_name().to_string_lossy()) {
            continue;
        }
        let Some(relative_path) = entry.path().strip_prefix(root).ok().and_then(platform::slashed) else {
            continue;
        };
        let Ok(meta) = entry.metadata() else { continue };
        files.push(RawFile {
            relative_path,
            text_source: text_source(entry.path()),
            size: meta.len(),
            created: meta.created().ok(),
            modified: meta.modified().ok(),
        });
    }
    Ok(files)
}

impl VolumeLayer {
    pub fn new(volumes_root: PathBuf) -> Self {
        Self {
            volumes_root,
            local_folders: RwLock::default(),
            catalogs: Mutex::default(),
            scans: Mutex::default(),
            background: Mutex::default(),
        }
    }

    fn locals(&self) -> Vec<(String, PathBuf)> {
        self.local_folders.read().unwrap_or_else(|e| e.into_inner()).clone()
    }

    /// Linux and Windows have no folder that holds every drive, so there the system is asked.
    fn asks_system(&self) -> bool {
        !cfg!(target_os = "macos") && self.volumes_root == platform::volumes_root()
    }

    fn root_device(&self) -> Option<u64> {
        filesystem(&self.volumes_root.metadata().ok()?)
    }

    fn external(&self) -> std::io::Result<Vec<Drive>> {
        if self.asks_system() {
            return drives::connected();
        }
        let root_device = self.root_device();
        let mut found: Vec<_> = std::fs::read_dir(&self.volumes_root)?
            .flatten()
            .filter_map(|entry| Some((entry.file_name().into_string().ok()?, entry.path())))
            .filter(|(name, path)| is_external(path, name, root_device))
            .map(|(name, path)| Drive { label: name.clone(), name, path })
            .collect();
        found.sort_by(|a, b| a.name.cmp(&b.name));
        Ok(found)
    }

    /// Number of external drives, or an error when the system does not list them.
    pub fn external_count(&self) -> std::io::Result<usize> {
        Ok(self.external()?.len())
    }

    fn root(&self, device_id: &str) -> DeviceResult<PathBuf> {
        let root = match device_id.strip_prefix("volume:") {
            Some(name) if self.asks_system() => {
                let drives = drives::connected().unwrap_or_default();
                drives.into_iter().find(|drive| drive.name == name).map(|drive| drive.path)
            }
            Some(name) => {
                let path = self.volumes_root.join(check_relative(name)?);
                let root_device = self.root_device();
                let direct_child = !name.contains('/');
                (direct_child && is_external(&path, name, root_device)).then_some(path)
            }
            None => self.locals().into_iter().find(|(id, _)| id == device_id).map(|(_, path)| path),
        };
        root.ok_or_else(|| DeviceError::new(404, "That device is no longer connected."))
    }

    /// Turns a device path into a real file, refusing anything a symlink moves off the device.
    pub async fn resolve(&self, device_id: &str, relative_path: &str) -> DeviceResult<(PathBuf, Metadata)> {
        super::check_media_path(relative_path)?;
        let root = self.root(device_id)?;
        let path = root.join(relative_path);
        // An idle hard drive can take seconds to spin up.
        tokio::task::spawn_blocking(move || {
            let (root, path) = (platform::canonicalize(&root)?, platform::canonicalize(&path)?);
            let meta = path.metadata()?;
            if !path.starts_with(&root) || !meta.is_file() {
                return Err(DeviceError::not_found());
            }
            Ok((path, meta))
        })
        .await
        .map_err(|e| DeviceError::new(500, e.to_string()))?
    }

    pub async fn files(&self, device_id: &str) -> DeviceResult<Arc<Vec<RawFile>>> {
        let fresh = || {
            let catalogs = lock(&self.catalogs);
            let catalog = catalogs.get(device_id)?;
            (catalog.scanned_at.elapsed() < CATALOG_TTL).then(|| catalog.files.clone())
        };
        let root = self.root(device_id)?;
        if let Some(files) = fresh() {
            return Ok(files);
        }
        let gate = lock(&self.scans).entry(device_id.to_string()).or_default().clone();
        let _scanning = gate.lock().await;
        // Whoever held the gate may have just finished this scan.
        if let Some(files) = fresh() {
            return Ok(files);
        }
        let files = tokio::task::spawn_blocking(move || scan(&root))
            .await
            .map_err(|e| DeviceError::new(500, e.to_string()))??;
        let files = Arc::new(files);
        let catalog = Catalog {
            scanned_at: Instant::now(),
            total_bytes: files.iter().map(|f| f.size).sum(),
            files: files.clone(),
        };
        lock(&self.catalogs).insert(device_id.to_string(), catalog);
        Ok(files)
    }

    fn describe(&self, id: &str, name: &str, path: &Path) -> DeviceInfo {
        let local = !id.starts_with("volume:");
        let counts = lock(&self.catalogs).get(id).map(|c| (c.files.len() as u64, c.total_bytes));
        let (status, message) = match std::fs::read_dir(path) {
            Ok(_) => ("ready", None),
            Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied => {
                ("error", Some(platform::permission_hint()))
            }
            Err(_) => ("disconnected", Some("This folder is no longer available.")),
        };
        DeviceInfo {
            id: id.into(),
            name: name.into(),
            kind: if local { "local_folder" } else { "volume" }.into(),
            protocol: if local { "Local Folder" } else { platform::volume_protocol() }.into(),
            status: status.into(),
            status_message: message.map(str::to_string),
            mount_path: Some(path.to_string_lossy().into_owned()),
            item_count: counts.map(|c| c.0),
            total_bytes: counts.map(|c| c.1),
            read_only: true,
        }
    }

    pub async fn poll(self: &Arc<Self>) -> Vec<DeviceInfo> {
        let layer = self.clone();
        let devices = tokio::task::spawn_blocking(move || {
            let mut devices = Vec::new();
            for drive in layer.external().unwrap_or_default() {
                devices.push(layer.describe(&format!("volume:{}", drive.name), &drive.label, &drive.path));
            }
            for (id, path) in layer.locals() {
                devices.push(layer.describe(&id, &folder_name(&path), &path));
            }
            devices
        })
        .await
        .unwrap_or_default();
        lock(&self.catalogs).retain(|id, _| devices.iter().any(|d| &d.id == id));
        for device in &devices {
            if device.status == "ready" && device.item_count.is_none() {
                self.scan_in_background(&device.id);
            }
        }
        devices
    }

    /// Counts for a new drive show up in a later poll, so a slow drive never delays the list.
    fn scan_in_background(self: &Arc<Self>, device_id: &str) {
        if !lock(&self.background).insert(device_id.to_string()) {
            return;
        }
        let (layer, id) = (self.clone(), device_id.to_string());
        tokio::spawn(async move {
            let _ = layer.files(&id).await;
            lock(&layer.background).remove(&id);
        });
    }

    pub async fn add_local_folder(&self, path: &Path) -> DeviceResult<DeviceInfo> {
        let path =
            platform::canonicalize(path).map_err(|_| DeviceError::new(404, "That folder does not exist."))?;
        // The root of the system disk is too broad, but the root of a Windows drive is a card.
        let whole_system = path.parent().is_none() && !drives::on_external_drive(&path);
        if !path.is_dir() || whole_system {
            return Err(DeviceError::new(400, "Choose a folder on this computer or on a drive."));
        }
        // The same id `media-bridge` uses when it reads a folder without the app.
        let id = format!("local:{}", path.display());
        {
            let mut folders = self.local_folders.write().unwrap_or_else(|e| e.into_inner());
            if !folders.iter().any(|(known, _)| *known == id) {
                folders.push((id.clone(), path.clone()));
            }
        }
        // Small folders come back with counts; big ones fill them in on a later poll.
        let _ = tokio::time::timeout(Duration::from_secs(2), self.files(&id)).await;
        Ok(self.describe(&id, &folder_name(&path), &path))
    }
}

fn folder_name(path: &Path) -> String {
    path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "Folder".into())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(unix)]
    use std::os::unix::fs::symlink;

    #[test]
    fn typescript_is_not_a_video_but_transport_streams_are() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("index.ts"), "export const x = '🎥';\n").unwrap();
        std::fs::write(dir.path().join("movie.TS"), [0x47, 0x40, 0, 0x10, 0xff]).unwrap();
        let items: Vec<_> =
            scan(dir.path()).unwrap().into_iter().map(|f| f.into_item("local:test")).collect();
        assert!(items
            .iter()
            .any(|i| i.filename == "index.ts" && i.kind == "other" && i.mime_type == "text/plain"));
        assert!(items
            .iter()
            .any(|i| i.filename == "movie.TS" && i.kind == "video" && i.mime_type == "video/mp2t"));
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn catalogs_every_file_and_refuses_symlink_escapes() {
        let outside = tempfile::tempdir().unwrap();
        std::fs::write(outside.path().join("secret.mov"), b"secret").unwrap();
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("DCIM/.hidden")).unwrap();
        let listed = ["DCIM/README", "DCIM/a.MOV", "DCIM/notes.txt", "c.jpg", "song.mp3"];
        let junk =
            ["DCIM/._a.MOV", "DCIM/.hidden/b.mov", ".DS_Store", "Thumbs.db", "Desktop.ini", "DCIM/a.THM"];
        for name in listed.iter().chain(&junk) {
            std::fs::write(dir.path().join(name), b"12345").unwrap();
        }
        symlink(outside.path().join("secret.mov"), dir.path().join("link.mov")).unwrap();

        let layer = Arc::new(VolumeLayer::new("/nonexistent".into()));
        let device = layer.add_local_folder(dir.path()).await.unwrap();
        assert_eq!((device.item_count, device.total_bytes), (Some(5), Some(25)));
        assert!(device.read_only);
        let mut names: Vec<_> =
            layer.files(&device.id).await.unwrap().iter().map(|f| f.relative_path.clone()).collect();
        names.sort();
        assert_eq!(names, listed);
        assert!(layer.resolve(&device.id, "DCIM/a.MOV").await.is_ok());
        assert_eq!(layer.resolve(&device.id, "link.mov").await.unwrap_err().status, 404);
        assert_eq!(layer.resolve(&device.id, "../x.mov").await.unwrap_err().status, 400);
        assert_eq!(layer.poll().await, vec![device]);
    }

    #[test]
    fn boot_volume_and_plain_folders_are_not_external() {
        let layer = VolumeLayer::new(platform::volumes_root());
        let names: Vec<_> = layer.external().unwrap().into_iter().map(|drive| drive.name).collect();
        assert!(!names.iter().any(|n| SYSTEM_VOLUMES.contains(&n.as_str())), "{names:?}");
        assert!(layer.root("volume:Macintosh HD").is_err());
        assert!(layer.root("volume:..").is_err());
    }
}
