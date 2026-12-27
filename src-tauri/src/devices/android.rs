//! Android devices: ADB when USB debugging is on, libmtp otherwise.

use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::process::Stdio;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant, SystemTime};

use axum::body::Body;
use axum::http::Response;
use tokio::io::AsyncReadExt;
use tokio_util::io::ReaderStream;

use super::{check_media_path, DeviceError, DeviceResult, RawFile, Reader};
use crate::models::DeviceInfo;
use crate::range::{media_response, ByteRange, StreamRequest};
use crate::tools;

const CATALOG_TTL: Duration = Duration::from_secs(15);
/// Listing over MTP walks the whole phone, so it is only repeated when asked much later.
const MTP_CATALOG_TTL: Duration = Duration::from_secs(300);
const ROOT: &str = "/sdcard";
const FOLDERS: [&str; 2] = ["DCIM", "Movies"];
/// `dd` seeks in whole blocks; the extra leading bytes are dropped on this side.
const BLOCK: u64 = 64 * 1024;
const APPLE_VENDOR: u16 = 0x05ac;

#[derive(Debug, Clone, PartialEq)]
struct AdbDevice {
    serial: String,
    state: String,
    model: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct UsbDevice {
    vendor: u16,
    product: u16,
    serial: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
struct MtpDevice {
    id: String,
    name: String,
    serial: Option<String>,
}

#[derive(Default)]
struct Catalog {
    scanned_at: Option<Instant>,
    files: Arc<Vec<RawFile>>,
    /// MTP object ids by relative path.
    objects: HashMap<String, u32>,
}

#[derive(Default)]
struct MtpState {
    /// USB devices seen by the last detection, so libmtp only runs when something changed.
    seen: Vec<UsbDevice>,
    devices: Vec<MtpDevice>,
}

pub struct AndroidLayer {
    /// Tool name, or an absolute path in tests.
    adb: String,
    catalogs: Mutex<HashMap<String, Catalog>>,
    mtp: Mutex<MtpState>,
    /// libmtp claims the USB interface, so only one tool can talk to it at a time.
    mtp_bus: tokio::sync::Mutex<()>,
    scans: tokio::sync::Mutex<()>,
    background: Mutex<HashSet<String>>,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|e| e.into_inner())
}

impl Default for AndroidLayer {
    fn default() -> Self {
        Self {
            adb: "adb".into(),
            catalogs: Mutex::default(),
            mtp: Mutex::default(),
            mtp_bus: tokio::sync::Mutex::default(),
            scans: tokio::sync::Mutex::default(),
            background: Mutex::default(),
        }
    }
}

/// Quotes one argument for the phone's shell.
fn quote(argument: &str) -> String {
    format!("'{}'", argument.replace('\'', r"'\''"))
}

fn parse_adb_devices(output: &str) -> Vec<AdbDevice> {
    output
        .lines()
        .skip_while(|line| !line.starts_with("List of devices"))
        .skip(1)
        .filter_map(|line| {
            let mut words = line.split_whitespace();
            let (serial, state) = (words.next()?.to_string(), words.next()?.to_string());
            let model = words.find_map(|w| w.strip_prefix("model:")).map(|m| m.replace('_', " "));
            Some(AdbDevice { serial, state, model })
        })
        .collect()
}

/// Parses `size|mtime|path` lines and drops hidden files and system leftovers.
fn parse_adb_listing(output: &str) -> Vec<RawFile> {
    output
        .lines()
        .filter_map(|line| {
            let mut parts = line.trim_end_matches('\r').splitn(3, '|');
            let size = parts.next()?.parse().ok()?;
            let modified = parts.next()?.parse().ok()?;
            let relative_path = parts.next()?.strip_prefix(ROOT)?.strip_prefix('/')?;
            check_media_path(relative_path).ok()?;
            Some(RawFile {
                relative_path: relative_path.to_string(),
                text_source: false,
                size,
                created: None,
                modified: Some(SystemTime::UNIX_EPOCH + Duration::from_secs(modified)),
            })
        })
        .collect()
}

/// Every USB device, without disturbing any of them.
#[cfg(target_os = "macos")]
async fn usb_devices() -> Vec<UsbDevice> {
    let registry = tools::stdout("ioreg", &["-p", "IOUSB", "-l", "-w0"], Duration::from_secs(5)).await;
    parse_usb_registry(&registry.unwrap_or_default())
}

#[cfg(not(any(target_os = "macos", windows)))]
async fn usb_devices() -> Vec<UsbDevice> {
    read_usb_sysfs(Path::new("/sys/bus/usb/devices"))
}

/// libmtp is not packaged for Windows. Phones are read over ADB there.
#[cfg(windows)]
async fn usb_devices() -> Vec<UsbDevice> {
    Vec::new()
}

/// Linux describes every device in a folder of small text files. Hubs are left out.
#[cfg(any(not(any(target_os = "macos", windows)), test))]
fn read_usb_sysfs(root: &Path) -> Vec<UsbDevice> {
    const HUB: &str = "09";
    let mut found: Vec<_> = std::fs::read_dir(root)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|entry| {
            let read = |file: &str| {
                let text = std::fs::read_to_string(entry.path().join(file)).ok()?;
                Some(text.trim().to_string()).filter(|text| !text.is_empty())
            };
            let id = |file: &str| u16::from_str_radix(&read(file)?, 16).ok();
            let (vendor, product) = (id("idVendor")?, id("idProduct")?);
            let hub = read("bDeviceClass").as_deref() == Some(HUB);
            (!hub).then(|| UsbDevice { vendor, product, serial: read("serial") })
        })
        .collect();
    found.sort_by_key(|d| (d.vendor, d.product, d.serial.clone()));
    found
}

#[cfg(any(target_os = "macos", test))]
fn parse_usb_registry(output: &str) -> Vec<UsbDevice> {
    let mut found = Vec::new();
    for block in output.split("+-o ") {
        let value = |keys: &[&str]| {
            block.lines().find_map(|line| {
                let (key, value) = line.trim_matches([' ', '|']).split_once(" = ")?;
                keys.contains(&key.trim_matches('"')).then(|| value.trim_matches('"').to_string())
            })
        };
        let number = |key: &str| value(&[key]).and_then(|v| v.parse::<u16>().ok());
        if let (Some(vendor), Some(product)) = (number("idVendor"), number("idProduct")) {
            let serial = value(&["USB Serial Number", "kUSBSerialNumberString"]);
            found.push(UsbDevice { vendor, product, serial });
        }
    }
    found.sort_by_key(|d| (d.vendor, d.product, d.serial.clone()));
    found
}

/// Parses `Google Inc: Pixel (MTP) (18d1:4ee1) @ bus 0, dev 1`; the name is optional.
fn parse_mtp_detect(output: &str) -> Vec<(u16, u16, Option<String>)> {
    output
        .lines()
        .filter_map(|line| {
            let (device, _) = line.trim().split_once(" @ bus ")?;
            let ids = device.trim_end_matches(')');
            let (name, ids) = match ids.rsplit_once('(') {
                Some((name, ids)) => (Some(name.trim()), ids),
                None => (None, ids),
            };
            let (vendor, product) = ids.split_once(':')?;
            let name = name.map(|n| n.replacen(": ", " ", 1).replace(" (MTP)", ""));
            Some((
                u16::from_str_radix(vendor, 16).ok()?,
                u16::from_str_radix(product, 16).ok()?,
                name.filter(|n| !n.is_empty()),
            ))
        })
        .collect()
}

/// `id<TAB>name` lines, two spaces of indentation per level, one tree per storage.
fn parse_mtp_folders(output: &str) -> HashMap<u32, String> {
    let mut paths = HashMap::new();
    let mut stack: Vec<String> = Vec::new();
    for line in output.lines() {
        let Some((id, name)) = line.split_once('\t') else { continue };
        let Ok(id) = id.trim().parse::<u32>() else { continue };
        let depth = (name.len() - name.trim_start_matches(' ').len()) / 2;
        stack.truncate(depth);
        stack.push(name.trim_start_matches(' ').to_string());
        paths.insert(id, stack.join("/"));
    }
    paths
}

fn parse_mtp_files(output: &str, folders: &HashMap<u32, String>) -> (Vec<RawFile>, HashMap<String, u32>) {
    #[derive(Default)]
    struct Object {
        id: u32,
        name: String,
        size: Option<u64>,
        parent: u32,
    }
    let (mut objects, mut current): (Vec<Object>, Option<Object>) = (Vec::new(), None);
    for line in output.lines().map(str::trim) {
        if let Some(id) = line.strip_prefix("File ID: ") {
            objects.extend(current.take());
            current = id.parse().ok().map(|id| Object { id, ..Object::default() });
        } else if let Some(object) = &mut current {
            if let Some(name) = line.strip_prefix("Filename: ") {
                object.name = name.to_string();
            } else if let Some(size) = line.strip_prefix("File size ") {
                object.size = size.split(' ').next().and_then(|s| s.parse().ok());
            } else if let Some(parent) = line.strip_prefix("Parent ID: ") {
                object.parent = parent.parse().unwrap_or(0);
            }
        }
    }
    objects.extend(current);

    let (mut files, mut ids) = (Vec::new(), HashMap::new());
    for object in objects {
        let (Some(folder), Some(size)) = (folders.get(&object.parent), object.size) else { continue };
        let relative_path = format!("{folder}/{}", object.name);
        let top = folder.split('/').next().unwrap_or_default();
        if !FOLDERS.contains(&top) || check_media_path(&relative_path).is_err() {
            continue;
        }
        ids.insert(relative_path.clone(), object.id);
        files.push(RawFile { relative_path, text_source: false, size, created: None, modified: None });
    }
    (files, ids)
}

impl AndroidLayer {
    pub fn owns(device_id: &str) -> bool {
        device_id.starts_with("adb:") || Self::is_mtp(device_id)
    }

    pub fn is_mtp(device_id: &str) -> bool {
        device_id.starts_with("mtp:")
    }

    pub async fn poll(self: &Arc<Self>) -> Vec<DeviceInfo> {
        let adb = tools::stdout(&self.adb, &["devices", "-l"], Duration::from_secs(5)).await;
        let adb = parse_adb_devices(&adb.unwrap_or_default());
        let mut devices: Vec<_> = adb.iter().map(|device| self.describe_adb(device)).collect();
        for device in self.detect_mtp(&adb).await {
            devices.push(self.describe_mtp(&device));
        }
        lock(&self.catalogs).retain(|id, _| devices.iter().any(|d| &d.id == id));
        for device in &devices {
            if device.kind == "android_adb" && device.status == "ready" && device.item_count.is_none() {
                self.scan_in_background(&device.id);
            }
        }
        devices
    }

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

    fn counts(&self, device_id: &str) -> (Option<u64>, Option<u64>) {
        let catalogs = lock(&self.catalogs);
        let files = catalogs.get(device_id).map(|c| c.files.clone());
        (files.as_ref().map(|f| f.len() as u64), files.map(|f| f.iter().map(|f| f.size).sum()))
    }

    fn describe_adb(&self, device: &AdbDevice) -> DeviceInfo {
        let id = format!("adb:{}", device.serial);
        let (item_count, total_bytes) = self.counts(&id);
        let (status, message) = match device.state.as_str() {
            "device" => ("ready", None),
            "unauthorized" | "authorizing" => {
                ("locked", Some("Unlock the phone and tap Allow on the USB debugging prompt."))
            }
            "offline" => ("disconnected", Some("Reconnect the cable to wake this device.")),
            _ => ("error", Some("ADB cannot read this device right now.")),
        };
        DeviceInfo {
            id,
            name: device.model.clone().unwrap_or_else(|| "Android device".into()),
            kind: "android_adb".into(),
            protocol: "ADB".into(),
            status: status.into(),
            status_message: message.map(str::to_string),
            mount_path: Some(ROOT.into()),
            item_count,
            total_bytes,
            read_only: true,
        }
    }

    fn describe_mtp(&self, device: &MtpDevice) -> DeviceInfo {
        let (item_count, total_bytes) = self.counts(&device.id);
        DeviceInfo {
            id: device.id.clone(),
            name: device.name.clone(),
            kind: "android_mtp".into(),
            protocol: "MTP (Plug & Play)".into(),
            status: "mtp_fallback".into(),
            status_message: Some(
                "Connected over MTP. Clips are buffered one at a time; turn on USB debugging to stream directly."
                    .into(),
            ),
            mount_path: Some("/DCIM".into()),
            item_count,
            total_bytes,
            read_only: true,
        }
    }

    async fn detect_mtp(&self, adb: &[AdbDevice]) -> Vec<MtpDevice> {
        if tools::find_binary("mtp-detect").is_none() {
            return Vec::new();
        }
        let candidates: Vec<_> = usb_devices()
            .await
            .into_iter()
            .filter(|usb| usb.vendor != APPLE_VENDOR)
            .filter(|usb| !adb.iter().any(|a| Some(&a.serial) == usb.serial.as_ref()))
            .collect();
        {
            let mut state = lock(&self.mtp);
            if state.seen == candidates {
                return state.devices.clone();
            }
            if candidates.is_empty() {
                *state = MtpState::default();
                return Vec::new();
            }
        }
        // A listing or download in progress owns the bus; try again on the next poll.
        let Ok(_bus) = self.mtp_bus.try_lock() else { return lock(&self.mtp).devices.clone() };
        let output = tools::stdout("mtp-detect", &[], Duration::from_secs(20)).await.unwrap_or_default();
        let devices: Vec<_> = parse_mtp_detect(&output)
            .into_iter()
            .filter_map(|(vendor, product, name)| {
                let usb = candidates.iter().find(|u| (u.vendor, u.product) == (vendor, product))?;
                let suffix = usb.serial.clone().unwrap_or_else(|| "0".into());
                Some(MtpDevice {
                    id: format!("mtp:{vendor:04x}-{product:04x}-{suffix}"),
                    name: name.unwrap_or_else(|| "Android device".into()),
                    serial: usb.serial.clone(),
                })
            })
            .collect();
        *lock(&self.mtp) = MtpState { seen: candidates, devices: devices.clone() };
        devices
    }

    pub async fn files(&self, device_id: &str) -> DeviceResult<Arc<Vec<RawFile>>> {
        let ttl = if Self::is_mtp(device_id) { MTP_CATALOG_TTL } else { CATALOG_TTL };
        let fresh = || {
            let catalogs = lock(&self.catalogs);
            let catalog = catalogs.get(device_id)?;
            catalog.scanned_at.is_some_and(|at| at.elapsed() < ttl).then(|| catalog.files.clone())
        };
        if let Some(files) = fresh() {
            return Ok(files);
        }
        let _scanning = self.scans.lock().await;
        if let Some(files) = fresh() {
            return Ok(files);
        }
        let (files, objects) = match device_id.strip_prefix("adb:") {
            Some(serial) => (self.list_adb(serial).await?, HashMap::new()),
            None => self.list_mtp(device_id).await?,
        };
        let files = Arc::new(files);
        let catalog = Catalog { scanned_at: Some(Instant::now()), files: files.clone(), objects };
        lock(&self.catalogs).insert(device_id.to_string(), catalog);
        Ok(files)
    }

    /// Looks a file up in the last listing, so only catalogued media can ever be opened.
    pub async fn file(&self, device_id: &str, relative_path: &str) -> DeviceResult<RawFile> {
        let known = |files: &[RawFile]| files.iter().find(|f| f.relative_path == relative_path).cloned();
        let cached = lock(&self.catalogs).get(device_id).map(|c| c.files.clone());
        if let Some(file) = cached.and_then(|files| known(&files)) {
            return Ok(file);
        }
        known(&self.files(device_id).await?).ok_or_else(DeviceError::not_found)
    }

    async fn list_adb(&self, serial: &str) -> DeviceResult<Vec<RawFile>> {
        let folders = FOLDERS.map(|f| quote(&format!("{ROOT}/{f}"))).join(" ");
        let script = format!(
            "find {folders} -name '.*' -prune -o -type f -exec stat -c '%s|%Y|%n' {{}} + 2>/dev/null"
        );
        let args = ["-s", serial, "exec-out", &script];
        let output = tools::run(&self.adb, &args, Duration::from_secs(120)).await?;
        let files = parse_adb_listing(&String::from_utf8_lossy(&output.stdout));
        // `find` also exits non-zero when only one of the two folders exists.
        if files.is_empty() && !output.status.success() {
            let reason = String::from_utf8_lossy(&output.stderr);
            if reason.contains("device") {
                return Err(DeviceError::new(503, "This Android device is not reachable."));
            }
        }
        Ok(files)
    }

    async fn list_mtp(&self, device_id: &str) -> DeviceResult<(Vec<RawFile>, HashMap<String, u32>)> {
        if !lock(&self.mtp).devices.iter().any(|d| d.id == device_id) {
            return Err(DeviceError::new(404, "That device is no longer connected."));
        }
        let _bus = self.mtp_bus.lock().await;
        let unreadable =
            || DeviceError::new(503, "Unlock the phone and choose File transfer in its USB options.");
        let limit = Duration::from_secs(300);
        let folders = tools::stdout("mtp-folders", &[], limit).await.ok_or_else(unreadable)?;
        let files = tools::stdout("mtp-files", &[], limit).await.ok_or_else(unreadable)?;
        Ok(parse_mtp_files(&files, &parse_mtp_folders(&folders)))
    }

    /// Copies one object from the phone to a file on this computer.
    pub async fn mtp_download(&self, device_id: &str, relative_path: &str, dest: &Path) -> DeviceResult<()> {
        self.file(device_id, relative_path).await?;
        let object = lock(&self.catalogs)
            .get(device_id)
            .and_then(|c| c.objects.get(relative_path).copied())
            .ok_or_else(DeviceError::not_found)?;
        let serial =
            lock(&self.mtp).devices.iter().find(|d| d.id == device_id).and_then(|d| d.serial.clone());
        let selector = serial.map(|s| format!("SN:{s}"));
        let object = object.to_string();
        let dest = dest.to_str().ok_or_else(|| DeviceError::new(500, "Invalid preview path."))?;
        let mut args: Vec<&str> = selector.as_deref().into_iter().collect();
        args.extend([object.as_str(), dest]);
        let _bus = self.mtp_bus.lock().await;
        let output = tools::run("mtp-getfile", &args, Duration::from_secs(1800)).await?;
        if !output.status.success() {
            return Err(DeviceError::new(502, "The phone did not send that file."));
        }
        Ok(())
    }

    /// Runs a read-only command on the phone and returns its output stream.
    fn read_from(&self, serial: &str, script: &str) -> DeviceResult<Reader> {
        let mut child = tools::command(&self.adb)?
            .args(["-s", serial, "exec-out", script])
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()?;
        let stdout = child.stdout.take().ok_or_else(DeviceError::not_found)?;
        Ok(Box::pin(ChildReader { stdout, _child: child }))
    }

    fn serial(device_id: &str) -> DeviceResult<&str> {
        device_id.strip_prefix("adb:").ok_or_else(DeviceError::not_found)
    }

    pub async fn reader(&self, device_id: &str, relative_path: &str) -> DeviceResult<(Reader, u64)> {
        let file = self.file(device_id, relative_path).await?;
        let script = format!("cat {} 2>/dev/null", quote(&format!("{ROOT}/{relative_path}")));
        Ok((self.read_from(Self::serial(device_id)?, &script)?, file.size))
    }

    pub async fn stream(
        &self,
        device_id: &str,
        relative_path: &str,
        mime: &str,
        request: StreamRequest,
    ) -> DeviceResult<Response<Body>> {
        let file = self.file(device_id, relative_path).await?;
        let etag = format!("\"{}\"", file.version());
        let range = request.resolve(file.size, &etag);
        let (start, length) = match range {
            ByteRange::Full => (0, file.size),
            ByteRange::Partial { start, end } => (start, end - start + 1),
            ByteRange::Unsatisfiable => (0, 0),
        };
        if request.head || length == 0 {
            return Ok(media_response(range, file.size, mime, &etag, Body::empty()));
        }
        let (script, lead) = dd_script(relative_path, start, length);
        let mut reader = self.read_from(Self::serial(device_id)?, &script)?;
        if lead > 0 {
            let mut skipped = vec![0; lead as usize];
            reader.read_exact(&mut skipped).await.map_err(|_| DeviceError::not_found())?;
        }
        let body = Body::from_stream(ReaderStream::with_capacity(reader.take(length), BLOCK as usize));
        Ok(media_response(range, file.size, mime, &etag, body))
    }
}

/// A `dd` that covers the range in whole blocks, and how many leading bytes to drop.
/// Block-aligned `skip` works on every Android version, unlike `iflag=skip_bytes`.
fn dd_script(relative_path: &str, start: u64, length: u64) -> (String, u64) {
    let (skip, lead) = (start / BLOCK, start % BLOCK);
    let count = (lead + length).div_ceil(BLOCK);
    let path = quote(&format!("{ROOT}/{relative_path}"));
    (format!("dd if={path} bs={BLOCK} skip={skip} count={count} 2>/dev/null"), lead)
}

/// Child output that kills the process when the client stops reading.
struct ChildReader {
    stdout: tokio::process::ChildStdout,
    _child: tokio::process::Child,
}

impl tokio::io::AsyncRead for ChildReader {
    fn poll_read(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
        buf: &mut tokio::io::ReadBuf<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        std::pin::Pin::new(&mut self.stdout).poll_read(cx, buf)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_adb_devices_with_daemon_noise() {
        let devices = parse_adb_devices(
            "* daemon started successfully\nList of devices attached\n\
             R5CT1 device usb:1-1 product:x model:SM_S918B device:dm3q transport_id:1\n\
             ABC unauthorized usb:1-2 transport_id:2\n\n",
        );
        assert_eq!(devices.len(), 2);
        assert_eq!(devices[0].model.as_deref(), Some("SM S918B"));
        assert_eq!(devices[1].state, "unauthorized");
    }

    #[test]
    fn parses_adb_listing_and_skips_unsafe_entries() {
        let files = parse_adb_listing(
            "1024|1735000000|/sdcard/DCIM/Camera/it's | one.mp4\r\n\
             5|1|/sdcard/DCIM/.thumbnails/a.jpg\n7|1|/data/secret.mp4\nfind: error\n\
             9|1|/sdcard/DCIM/memo.amr\n4|1|/sdcard/DCIM/Thumbs.db\n",
        );
        assert_eq!(files.len(), 2);
        assert_eq!(files[1].relative_path, "DCIM/memo.amr");
        assert_eq!(files[0].relative_path, "DCIM/Camera/it's | one.mp4");
        assert_eq!(files[0].size, 1024);
    }

    #[test]
    fn shell_quoting_holds_against_injection() {
        assert_eq!(quote("a'; reboot; '"), r"'a'\''; reboot; '\'''");
    }

    #[test]
    fn dd_covers_the_requested_range() {
        let (script, lead) = dd_script("DCIM/a.mp4", BLOCK * 3 + 10, 100);
        assert_eq!(lead, 10);
        assert_eq!(script, "dd if='/sdcard/DCIM/a.mp4' bs=65536 skip=3 count=1 2>/dev/null");
        let (script, _) = dd_script("DCIM/a.mp4", BLOCK - 1, 2);
        assert!(script.contains("skip=0 count=2"), "crosses a block boundary: {script}");
    }

    #[test]
    fn parses_mtp_tools() {
        let detected = parse_mtp_detect(
            "   Found 2 device(s):\n   Google Inc: Pixel 8 (MTP) (18d1:4ee1) @ bus 0, dev 1\n   04e8:6860 @ bus 1, dev 2\n",
        );
        assert_eq!(detected[0], (0x18d1, 0x4ee1, Some("Google Inc Pixel 8".into())));
        assert_eq!(detected[1], (0x04e8, 0x6860, None));

        let folders = parse_mtp_folders("Storage: Internal\n1\tDCIM\n2\t  Camera\n3\tMusic\n");
        assert_eq!(folders[&2], "DCIM/Camera");
        let (files, ids) = parse_mtp_files(
            "File ID: 10\n   Filename: a.mp4\n   File size 42 (0x2A) bytes\n   Parent ID: 2\n   Filetype: MP4\n\
             File ID: 11\n   Filename: b.mp4\n   File size 42 (0x2A) bytes\n   Parent ID: 3\n",
            &folders,
        );
        assert_eq!(files.len(), 1, "only DCIM and Movies are listed");
        assert_eq!(ids["DCIM/Camera/a.mp4"], 10);
    }

    /// Runs the real phone-side commands through a stand-in `adb` that maps `/sdcard` to a
    /// temporary folder and, on macOS, translates GNU-style `stat`.
    #[cfg(unix)]
    #[tokio::test]
    async fn lists_and_streams_ranges_over_adb() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let sdcard = dir.path().join("sdcard");
        std::fs::create_dir_all(sdcard.join("DCIM/Camera")).unwrap();
        let bytes: Vec<u8> = (0..BLOCK * 3 + 123).map(|i| (i % 253) as u8).collect();
        std::fs::write(sdcard.join("DCIM/Camera/it's 1.mp4"), &bytes).unwrap();
        std::fs::create_dir(sdcard.join("DCIM/.thumbnails")).unwrap();
        for name in ["DCIM/.thumbnails/1.jpg", "DCIM/.nomedia", "DCIM/memo.amr", "DCIM/notes"] {
            std::fs::write(sdcard.join(name), b"123").unwrap();
        }
        let adb = dir.path().join("adb");
        let script = format!(
            "#!/bin/sh\nif [ \"$1\" = devices ]; then printf 'List of devices attached\\nS1 device model:Pixel_8\\n'; exit; fi\n\
             [ \"$1 $2 $3\" = '-s S1 exec-out' ] || exit 1\n\
             script=$(printf '%s' \"$4\" | sed -e \"s#'/sdcard#'{0}#g\" {1})\n\
             if [ \"${{4#find}}\" != \"$4\" ]; then sh -c \"$script\" | sed 's#{0}#/sdcard#'; else exec sh -c \"$script\"; fi\n",
            sdcard.display(),
            if cfg!(target_os = "macos") {
                "-e \"s#stat -c '%s|%Y|%n'#stat -f '%z|%m|%N'#\""
            } else {
                ""
            }
        );
        std::fs::write(&adb, script).unwrap();
        std::fs::set_permissions(&adb, std::fs::Permissions::from_mode(0o755)).unwrap();

        let layer = Arc::new(AndroidLayer { adb: adb.to_string_lossy().into(), ..Default::default() });
        let device = layer.poll().await.remove(0);
        assert_eq!(
            (device.id.as_str(), device.name.as_str(), device.status.as_str()),
            ("adb:S1", "Pixel 8", "ready")
        );
        let files = layer.files("adb:S1").await.unwrap();
        let path = "DCIM/Camera/it's 1.mp4";
        let mut listed: Vec<_> = files.iter().map(|f| (f.relative_path.as_str(), f.size)).collect();
        listed.sort();
        assert_eq!(listed, [(path, bytes.len() as u64), ("DCIM/memo.amr", 3), ("DCIM/notes", 3)]);

        let total = bytes.len();
        for (start, end) in [(0, 0), (10, 99), (65_535, 65_536), (100_000, total - 1), (total - 1, total - 1)]
        {
            let request = StreamRequest { range: Some(format!("bytes={start}-{end}")), ..Default::default() };
            let response = layer.stream("adb:S1", path, "video/mp4", request).await.unwrap();
            assert_eq!(response.status(), 206);
            assert_eq!(response.headers()["content-range"], format!("bytes {start}-{end}/{total}").as_str());
            let body = axum::body::to_bytes(response.into_body(), usize::MAX).await.unwrap();
            assert!(body == bytes[start..=end], "{start}-{end}: got {} bytes", body.len());
        }
        let (mut reader, size) = layer.reader("adb:S1", path).await.unwrap();
        let mut copy = Vec::new();
        reader.read_to_end(&mut copy).await.unwrap();
        assert!(copy == bytes && size == total as u64);
        assert_eq!(layer.file("adb:S1", "DCIM/Camera/other.mp4").await.unwrap_err().status, 404);
    }

    #[test]
    fn reads_usb_devices_from_sysfs() {
        let dir = tempfile::tempdir().unwrap();
        let device = |folder: &str, files: &[(&str, &str)]| {
            let folder = dir.path().join(folder);
            std::fs::create_dir(&folder).unwrap();
            for (name, text) in files {
                std::fs::write(folder.join(name), text).unwrap();
            }
        };
        device("usb1", &[("idVendor", "1d6b\n"), ("idProduct", "0002\n"), ("bDeviceClass", "09\n")]);
        device("1-2", &[("idVendor", "18d1\n"), ("idProduct", "4ee1\n"), ("serial", "3A1\n")]);
        device("1-3", &[("idVendor", "04e8\n"), ("idProduct", "6860\n"), ("bDeviceClass", "00\n")]);
        device("1-2:1.0", &[("bInterfaceClass", "06\n")]);
        assert_eq!(
            read_usb_sysfs(dir.path()),
            [
                UsbDevice { vendor: 0x04e8, product: 0x6860, serial: None },
                UsbDevice { vendor: 0x18d1, product: 0x4ee1, serial: Some("3A1".into()) },
            ]
        );
        assert_eq!(read_usb_sysfs(&dir.path().join("missing")), []);
    }

    #[test]
    fn parses_usb_registry() {
        let devices = parse_usb_registry(
            "+-o Root  <class IORegistryEntry>\n  +-o Pixel 8@01100000  <class IOUSBHostDevice>\n    | {\n    |   \"idProduct\" = 20193\n    |   \"idVendor\" = 6353\n    |   \"USB Serial Number\" = \"3A1\"\n    | }\n",
        );
        assert_eq!(devices, vec![UsbDevice { vendor: 6353, product: 20193, serial: Some("3A1".into()) }]);
    }
}
