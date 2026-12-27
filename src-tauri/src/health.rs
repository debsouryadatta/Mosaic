//! System Health: the tools, permissions and services Mosaic depends on.

use std::path::Path;
use std::time::{Duration, Instant};

use crate::daemon;
use crate::models::{now_iso, HealthCheckItem, HealthReport, SystemSummary};
use crate::platform;
use crate::state::AppCore;
use crate::tools;
use crate::workspace;

const TIMEOUT: Duration = Duration::from_secs(10);
#[cfg(target_os = "macos")]
const ICCORE: &str = "helpers/iccore/.build/release/mosaic-iccore";

/// Fedora's own ffmpeg-free cannot decode the HEVC video that iPhones record. `media-bridge
/// check-tools` gives the same command.
const RPM_FUSION_FFMPEG: &str = "$ sudo dnf install -y https://mirrors.rpmfusion.org/free/fedora/rpmfusion-free-release-$(rpm -E %fedora).noarch.rpm && sudo dnf install -y --allowerasing ffmpeg";

/// What a tool is called in each package manager. Empty where it is not packaged, and "$ " starts
/// a complete command.
#[derive(Default)]
struct Packages {
    brew: &'static str,
    apt: &'static str,
    dnf: &'static str,
    pacman: &'static str,
    winget: &'static str,
}

impl Packages {
    /// The command for this system, or `None` when there is nothing to install from.
    fn install(&self) -> Option<String> {
        let (command, package) = match platform::os_id() {
            "macos" => ("brew install", self.brew),
            "windows" => ("winget install", self.winget),
            _ => {
                let managers = [
                    ("apt", "sudo apt install", self.apt),
                    ("dnf", "sudo dnf install", self.dnf),
                    ("pacman", "sudo pacman -S", self.pacman),
                ];
                let found = managers.into_iter().find(|(tool, ..)| tools::find_binary(tool).is_some());
                found.map(|(_, command, package)| (command, package))?
            }
        };
        if let Some(complete) = package.strip_prefix("$ ") {
            return Some(complete.into());
        }
        (!package.is_empty()).then(|| format!("{command} {package}"))
    }
}

struct Check {
    id: &'static str,
    name: &'static str,
    required: bool,
    install: Option<String>,
}

impl Check {
    fn result(&self, ready: bool, detail: String, subtext: &str, path: Option<&Path>) -> HealthCheckItem {
        let status = match (ready, self.required) {
            (true, _) => "ready",
            (false, true) => "action_needed",
            (false, false) => "optional_missing",
        };
        HealthCheckItem {
            id: self.id.into(),
            name: self.name.into(),
            detail,
            subtext: Some(subtext.into()),
            required: self.required,
            status: status.into(),
            install_command: if ready { None } else { self.install.clone() },
            path: path.map(|p| p.to_string_lossy().into_owned()),
        }
    }
}

fn first_line(text: &str) -> &str {
    text.lines().next().unwrap_or_default()
}

/// `v9.0.2 · /opt/homebrew/bin/ffmpeg`
fn versioned(version: Option<&str>, path: &Path) -> String {
    match version {
        Some(version) => format!("v{version} · {}", path.display()),
        None => path.display().to_string(),
    }
}

async fn ffmpeg() -> HealthCheckItem {
    let check = Check {
        id: "ffmpeg",
        name: "FFmpeg & FFprobe",
        required: true,
        install: Packages {
            brew: "ffmpeg",
            apt: "ffmpeg",
            dnf: RPM_FUSION_FFMPEG,
            pacman: "ffmpeg",
            winget: "Gyan.FFmpeg",
        }
        .install(),
    };
    let (Some(path), Some(_)) = (tools::find_binary("ffmpeg"), tools::find_binary("ffprobe")) else {
        return check.result(
            false,
            "Not installed".into(),
            "Needed for thumbnails, clip details and rendering",
            None,
        );
    };
    let (version, encoders, probe) = tokio::join!(
        tools::stdout("ffmpeg", &["-version"], TIMEOUT),
        tools::stdout("ffmpeg", &["-hide_banner", "-encoders"], TIMEOUT),
        tools::stdout("ffprobe", &["-version"], TIMEOUT),
    );
    // Installed is not enough: a broken package link still leaves an executable behind.
    let (Some(version), Some(_)) = (version, probe) else {
        return check.result(false, "Installed, but does not run".into(), "Reinstall FFmpeg", Some(&path));
    };
    let subtext = describe_encoders(platform::os_id(), &encoders.unwrap_or_default(), |device| {
        Path::new(device).exists()
    });
    let version = first_line(&version).split_whitespace().nth(2);
    check.result(true, versioned(version, &path), &subtext, Some(&path))
}

/// Hardware encoders this ffmpeg was built with. On Linux also requires the graphics device,
/// because distributions build in all of them. Windows offers no equally cheap check.
fn describe_encoders(os: &str, encoders: &str, exists: impl Fn(&str) -> bool) -> String {
    const DRI: &str = "/dev/dri/renderD128";
    if os == "macos" {
        let hardware = encoders.contains("hevc_videotoolbox");
        return if hardware { "Hardware VideoToolbox HEVC available" } else { "Software encoding only" }
            .into();
    }
    let known: &[(&str, &str, &str)] = if os == "windows" {
        &[("_nvenc", "NVENC", ""), ("_amf", "AMF", ""), ("_qsv", "QSV", "")]
    } else {
        &[("_nvenc", "NVENC", "/dev/nvidia0"), ("_vaapi", "VAAPI", DRI), ("_qsv", "QSV", DRI)]
    };
    let found: Vec<_> = known
        .iter()
        .filter(|(suffix, _, device)| encoders.contains(suffix) && (device.is_empty() || exists(device)))
        .map(|(_, name, _)| *name)
        .collect();
    match (found.is_empty(), os) {
        (true, _) => "Software encoding only".into(),
        (false, "windows") => format!("Includes {} for a matching graphics card", found.join(", ")),
        (false, _) => format!("Hardware encoding with {} available", found.join(", ")),
    }
}

async fn pymobiledevice3() -> HealthCheckItem {
    let check = Check {
        id: "pymobiledevice3",
        name: "iPhone bridge (pymobiledevice3)",
        required: true,
        install: Some(
            "uv tool install pymobiledevice3==11.84.0 --with starlette --with uvicorn --with pillow-heif"
                .into(),
        ),
    };
    let Some(python) = daemon::find_python() else {
        return check.result(false, "Not installed".into(), "Needed to browse iPhones over USB", None);
    };
    let script = "import importlib.metadata as m; print(m.version('pymobiledevice3'))";
    let version = tools::stdout(&python.to_string_lossy(), &["-I", "-c", script], TIMEOUT).await;
    let path = tools::find_binary("pymobiledevice3").unwrap_or(python);
    match version {
        Some(version) => {
            check.result(true, versioned(Some(&version), &path), "Read-only AFC over USB", Some(&path))
        }
        None => check.result(
            false,
            "Installed, but does not run".into(),
            "Reinstall pymobiledevice3",
            Some(&path),
        ),
    }
}

#[cfg(target_os = "macos")]
fn iccore(core: &AppCore) -> HealthCheckItem {
    let check = Check {
        id: "iccore",
        name: "ImageCaptureCore helper",
        required: true,
        install: Some("swift build -c release --package-path helpers/iccore".into()),
    };
    let found = core.assets.iter().map(|root| root.join(ICCORE)).find(|p| tools::is_executable(p));
    match found {
        Some(path) => {
            check.result(true, path.display().to_string(), "Native macOS camera access", Some(&path))
        }
        None => check.result(false, "Not built yet".into(), "Build the Swift helper once", None),
    }
}

/// The service that carries every iPhone connection on Linux. macOS and iTunes bring their own.
#[cfg(not(any(target_os = "macos", windows)))]
fn usbmuxd() -> HealthCheckItem {
    let package = "usbmuxd";
    let check = Check {
        id: "usbmuxd",
        name: "iPhone USB service (usbmuxd)",
        required: true,
        install: Packages { apt: package, dnf: package, pacman: package, ..Default::default() }.install(),
    };
    let socket = Path::new("/var/run/usbmuxd");
    let subtext = "Connects iPhones over USB";
    match tools::find_binary("usbmuxd") {
        _ if socket.exists() => check.result(true, "Running".into(), subtext, Some(socket)),
        // The system starts it when an iPhone is plugged in.
        Some(path) => check.result(true, path.display().to_string(), subtext, Some(&path)),
        None => check.result(false, "Not installed".into(), subtext, None),
    }
}

/// macOS decodes every photo format itself.
#[cfg(not(target_os = "macos"))]
fn photo_tools() -> HealthCheckItem {
    let check = Check {
        id: "photo_tools",
        name: "Photo formats",
        required: false,
        install: Packages {
            brew: "",
            apt: "imagemagick libheif-examples",
            dnf: "ImageMagick libheif-tools",
            pacman: "imagemagick libheif",
            winget: "ImageMagick.ImageMagick",
        }
        .install(),
    };
    let full = [tools::image_magick(), tools::heif_converter()].into_iter().flatten().next();
    match (full, tools::find_binary("ffmpeg")) {
        (Some(path), _) => check.result(
            true,
            path.display().to_string(),
            "Thumbnails for HEIC and other formats",
            Some(&path),
        ),
        (None, Some(path)) => {
            let subtext =
                "JPEG, PNG and WebP work. ImageMagick or libheif adds reliable HEIC and RAW thumbnails";
            check.result(true, "FFmpeg only".into(), subtext, Some(&path))
        }
        (None, None) => check.result(false, "Not installed".into(), "Needed for photo thumbnails", None),
    }
}

/// Extras an agent can use while editing. Nothing in Mosaic itself depends on them.
async fn editing_tools() -> HealthCheckItem {
    let filters = tools::stdout("ffmpeg", &["-hide_banner", "-filters"], TIMEOUT).await.unwrap_or_default();
    let has_filter = |name: &str| filters.lines().any(|line| line.split_whitespace().nth(1) == Some(name));
    let has = |name: &str| tools::find_binary(name).is_some();
    // Every Mac and PC comes with fonts. A Linux server may have none.
    let fonts = cfg!(any(target_os = "macos", windows)) || has("fc-list");
    let known = [
        ("Whisper", has("whisper-cli") || has("whisper")),
        ("ImageMagick", tools::image_magick().is_some()),
        ("SoX", has("sox")),
        ("fonts", fonts),
        ("FFmpeg drawtext", has_filter("drawtext")),
        ("FFmpeg subtitles", has_filter("subtitles")),
    ];
    let list = |wanted: bool| {
        let names = known.iter().filter(|(_, found)| *found == wanted).map(|(name, _)| *name);
        names.collect::<Vec<_>>().join(", ")
    };
    let (found, missing) = (list(true), list(false));
    let check = Check {
        id: "editing_tools",
        name: "Editing extras",
        required: false,
        install: Packages {
            brew: "whisper-cpp imagemagick sox",
            apt: "imagemagick sox fontconfig",
            dnf: "ImageMagick sox fontconfig",
            pacman: "imagemagick sox fontconfig",
            winget: "ImageMagick.ImageMagick",
        }
        .install()
        // A package cannot add filters to the ffmpeg that is already installed.
        .filter(|_| missing.split(", ").any(|name| !name.starts_with("FFmpeg"))),
    };
    let subtext = if missing.is_empty() {
        "Transcription, titles, captions and audio".to_string()
    } else {
        format!("Optional for captions, titles and audio. Missing: {missing}")
    };
    let detail = if found.is_empty() { "None found".to_string() } else { found };
    check.result(missing.is_empty(), detail, &subtext, None)
}

async fn adb() -> HealthCheckItem {
    let check = Check {
        id: "adb",
        name: "Android Debug Bridge",
        required: false,
        install: Packages {
            brew: "--cask android-platform-tools",
            apt: "adb",
            dnf: "android-tools",
            pacman: "android-tools",
            winget: "Google.PlatformTools",
        }
        .install(),
    };
    let Some(path) = tools::find_binary("adb") else {
        return check.result(false, "Not installed".into(), "Streams Android clips directly over USB", None);
    };
    let version = tools::stdout("adb", &["version"], TIMEOUT).await;
    let version = version.as_deref().and_then(|v| v.lines().find_map(|l| l.strip_prefix("Version ")));
    let version = version.and_then(|v| v.split('-').next());
    check.result(true, versioned(version, &path), "Streams Android clips directly over USB", Some(&path))
}

fn libmtp() -> HealthCheckItem {
    let check = Check {
        id: "libmtp",
        name: "Android MTP fallback (libmtp)",
        required: false,
        install: Packages {
            brew: "libmtp",
            apt: "mtp-tools",
            dnf: "libmtp-examples",
            pacman: "libmtp",
            winget: "",
        }
        .install(),
    };
    let subtext = if cfg!(windows) {
        "Not available on Windows. Turn on USB debugging to read Android phones"
    } else {
        "Reads Android phones without USB debugging"
    };
    match tools::find_binary("mtp-detect") {
        // Its only version output comes from scanning the bus, which would disturb a phone in use.
        Some(path) => check.result(true, path.display().to_string(), subtext, Some(&path)),
        None => check.result(false, "Not installed".into(), subtext, None),
    }
}

fn volumes(core: &AppCore) -> HealthCheckItem {
    let check = Check { id: "volumes", name: "External drives", required: true, install: None };
    let folder = platform::volumes_root();
    let path = cfg!(target_os = "macos").then_some(folder.as_path());
    match core.devices.volumes.external_count() {
        Ok(count) => {
            let detail = match count {
                0 => "Ready · no drive connected".to_string(),
                1 => "1 drive connected".to_string(),
                n => format!("{n} drives connected"),
            };
            check.result(true, detail, "Opened read-only", path)
        }
        Err(error) => {
            let subtext = if cfg!(target_os = "macos") {
                "Allow removable volumes in System Settings › Privacy & Security"
            } else {
                "Mosaic could not ask the system for connected drives"
            };
            check.result(false, format!("Drives cannot be read: {error}"), subtext, path)
        }
    }
}

/// Best of three round trips; the first one also pays for opening the connection.
async fn bridge_latency(core: &AppCore) -> Option<f64> {
    let url = format!("{}/health", core.urls.bridge()?.base_url);
    let client = reqwest::Client::builder().no_proxy().timeout(Duration::from_secs(2)).build().ok()?;
    let mut best: Option<f64> = None;
    for _ in 0..3 {
        let started = Instant::now();
        let response = client.get(&url).send().await.ok()?;
        if !response.status().is_success() || response.bytes().await.is_err() {
            return None;
        }
        let elapsed = started.elapsed().as_secs_f64() * 1000.0;
        best = Some(best.map_or(elapsed, |b| b.min(elapsed)));
    }
    best.map(|ms| (ms * 100.0).round() / 100.0)
}

fn bridge(core: &AppCore, latency: Option<f64>) -> HealthCheckItem {
    let check = Check { id: "bridge", name: "Local media bridge", required: true, install: None };
    let url = core.urls.bridge().map(|b| b.base_url.clone()).unwrap_or_default();
    match latency {
        Some(ms) => {
            check.result(true, format!("{url} · {ms} ms"), "Token-protected, this computer only", None)
        }
        None => check.result(false, "Not responding".into(), "Restart Mosaic", None),
    }
}

impl AppCore {
    pub async fn health_report(&self) -> HealthReport {
        let (ffmpeg, pymobiledevice3, adb, editing_tools, latency, (os_version, ram_mb)) = tokio::join!(
            ffmpeg(),
            pymobiledevice3(),
            adb(),
            editing_tools(),
            bridge_latency(self),
            self.blocking(|_| (platform::os_version(), platform::process_rss_mb())),
        );
        let checks = vec![
            ffmpeg,
            pymobiledevice3,
            #[cfg(target_os = "macos")]
            iccore(self),
            #[cfg(not(any(target_os = "macos", windows)))]
            usbmuxd(),
            #[cfg(not(target_os = "macos"))]
            photo_tools(),
            adb,
            libmtp(),
            volumes(self),
            editing_tools,
            bridge(self, latency),
        ];
        let count =
            |test: &dyn Fn(&HealthCheckItem) -> bool| checks.iter().filter(|c| test(c)).count() as u32;
        HealthReport {
            checked_at: now_iso(),
            required_ready: count(&|c| c.required && c.status == "ready"),
            required_total: count(&|c| c.required),
            overall_ready: count(&|c| c.status == "ready"),
            overall_total: checks.len() as u32,
            system_summary: SystemSummary {
                arch: if cfg!(target_arch = "aarch64") { "arm64" } else { std::env::consts::ARCH }.into(),
                os: platform::os_id().into(),
                os_version,
                mode: self.mode.into(),
                ram_mb,
                bridge_url: self.urls.bridge().map(|b| b.base_url.clone()).unwrap_or_default(),
                bridge_latency_ms: latency.unwrap_or(0.0),
                workspace_files_ready: self.workspace().is_some_and(|root| workspace::scaffold_ready(&root)),
            },
            checks,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hardware_encoders_are_named_per_system() {
        let all = " V....D hevc_videotoolbox\n V....D h264_nvenc\n V....D h264_vaapi\n V....D hevc_amf\n";
        let describe =
            |os, encoders, device: &'static str| describe_encoders(os, encoders, |path| path == device);
        assert_eq!(describe("macos", all, ""), "Hardware VideoToolbox HEVC available");
        assert_eq!(describe("linux", all, "/dev/dri/renderD128"), "Hardware encoding with VAAPI available");
        assert_eq!(describe("linux", all, ""), "Software encoding only", "built in, but no graphics card");
        assert!(describe("windows", all, "").contains("NVENC, AMF"));
        for os in ["macos", "linux", "windows"] {
            assert_eq!(describe(os, "libx264", "/dev/nvidia0"), "Software encoding only");
        }
    }

    #[test]
    fn install_commands_fit_this_system() {
        let command = Packages { brew: "x", apt: "x", dnf: "x", pacman: "x", winget: "x" }.install();
        match platform::os_id() {
            "macos" => assert_eq!(command.as_deref(), Some("brew install x")),
            "windows" => assert_eq!(command.as_deref(), Some("winget install x")),
            _ => assert!(command.map_or(true, |command| command.starts_with("sudo "))),
        }
        assert_eq!(Packages::default().install(), None);
        let complete =
            Packages { brew: "$ a b", apt: "$ a b", dnf: "$ a b", pacman: "$ a b", winget: "$ a b" };
        assert!(complete.install().map_or(true, |command| command == "a b"));
        let cli = include_str!("../../scripts/media-bridge").replace("\"\n    \"", "");
        assert!(cli.contains(RPM_FUSION_FFMPEG), "media-bridge suggests another FFmpeg on Fedora");
    }
}
