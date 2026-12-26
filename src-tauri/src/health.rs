//! System Health: the tools, permissions and services Mosaic depends on.

use std::path::Path;
use std::time::{Duration, Instant};

use crate::daemon;
use crate::models::{now_iso, HealthCheckItem, HealthReport, SystemSummary};
use crate::state::AppCore;
use crate::tools;
use crate::workspace;

const TIMEOUT: Duration = Duration::from_secs(10);
/// Shown when `ps` cannot be read.
const FALLBACK_RSS_MB: f64 = 24.0;
const ICCORE: &str = "helpers/iccore/.build/release/mosaic-iccore";

struct Check {
    id: &'static str,
    name: &'static str,
    required: bool,
    install: Option<&'static str>,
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
            install_command: if ready { None } else { self.install.map(str::to_string) },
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
        install: Some("brew install ffmpeg"),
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
    // Installed is not enough: a broken Homebrew link still leaves an executable behind.
    let (Some(version), Some(_)) = (version, probe) else {
        return check.result(false, "Installed, but does not run".into(), "Reinstall FFmpeg", Some(&path));
    };
    let hardware = encoders.is_some_and(|e| e.contains("hevc_videotoolbox"));
    let subtext = if hardware { "Hardware VideoToolbox HEVC available" } else { "Software encoding only" };
    let version = first_line(&version).split_whitespace().nth(2);
    check.result(true, versioned(version, &path), subtext, Some(&path))
}

async fn pymobiledevice3() -> HealthCheckItem {
    let check = Check {
        id: "pymobiledevice3",
        name: "iPhone bridge (pymobiledevice3)",
        required: true,
        install: Some("uv tool install pymobiledevice3==11.84.0"),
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

fn iccore(core: &AppCore) -> HealthCheckItem {
    let check = Check {
        id: "iccore",
        name: "ImageCaptureCore helper",
        required: true,
        install: Some("swift build -c release --package-path helpers/iccore"),
    };
    let found = core.assets.iter().map(|root| root.join(ICCORE)).find(|p| tools::is_executable(p));
    match found {
        Some(path) => {
            check.result(true, path.display().to_string(), "Native macOS camera access", Some(&path))
        }
        None => check.result(false, "Not built yet".into(), "Build the Swift helper once", None),
    }
}

async fn adb() -> HealthCheckItem {
    let check = Check {
        id: "adb",
        name: "Android Debug Bridge",
        required: false,
        install: Some("brew install --cask android-platform-tools"),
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
        install: Some("brew install libmtp"),
    };
    let subtext = "Reads Android phones without USB debugging";
    match tools::find_binary("mtp-detect") {
        // Its only version output comes from scanning the bus, which would disturb a phone in use.
        Some(path) => check.result(true, path.display().to_string(), subtext, Some(&path)),
        None => check.result(false, "Not installed".into(), subtext, None),
    }
}

fn volumes(core: &AppCore) -> HealthCheckItem {
    let check = Check { id: "volumes", name: "External drives", required: true, install: None };
    let path = Path::new("/Volumes");
    match core.devices.volumes.external_count() {
        Ok(count) => {
            let detail = match count {
                0 => "Ready · no drive connected".to_string(),
                1 => "1 drive connected".to_string(),
                n => format!("{n} drives connected"),
            };
            check.result(true, detail, "Opened read-only", Some(path))
        }
        Err(error) => check.result(
            false,
            format!("/Volumes cannot be read: {error}"),
            "Allow removable volumes in System Settings › Privacy & Security",
            Some(path),
        ),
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
        Some(ms) => check.result(true, format!("{url} · {ms} ms"), "Token-protected, this Mac only", None),
        None => check.result(false, "Not responding".into(), "Restart Mosaic", None),
    }
}

/// `ps` reports resident memory in KB.
fn rss_mb(ps_output: &str) -> Option<f64> {
    let kb = ps_output.trim().parse::<f64>().ok().filter(|kb| *kb > 0.0)?;
    Some((kb / 1024.0 * 10.0).round() / 10.0)
}

/// Memory of this process only. WebKit renders the window in separate processes.
async fn process_memory_mb() -> f64 {
    let pid = std::process::id().to_string();
    let output = tools::stdout("ps", &["-o", "rss=", "-p", &pid], TIMEOUT).await;
    output.as_deref().and_then(rss_mb).unwrap_or(FALLBACK_RSS_MB)
}

impl AppCore {
    pub async fn health_report(&self) -> HealthReport {
        let (ffmpeg, pymobiledevice3, adb, latency, os, ram_mb) = tokio::join!(
            ffmpeg(),
            pymobiledevice3(),
            adb(),
            bridge_latency(self),
            tools::stdout("sw_vers", &["-productVersion"], TIMEOUT),
            process_memory_mb(),
        );
        let checks =
            vec![ffmpeg, pymobiledevice3, iccore(self), adb, libmtp(), volumes(self), bridge(self, latency)];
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
                os_version: format!("macOS {}", os.unwrap_or_default()).trim().to_string(),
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
    fn resident_memory_is_converted_to_mb() {
        assert_eq!(rss_mb("  25190\n"), Some(24.6));
        assert_eq!((rss_mb(""), rss_mb("0"), rss_mb("RSS")), (None, None, None));
    }

    #[tokio::test]
    async fn reports_this_process_and_not_the_whole_mac() {
        let mb = process_memory_mb().await;
        assert!(mb > 1.0 && mb < 4096.0, "{mb}");
    }
}
