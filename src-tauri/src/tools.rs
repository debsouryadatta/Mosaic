//! Finding and running the command line tools Mosaic builds on.

use std::io;
use std::path::{Path, PathBuf};
use std::process::{Output, Stdio};
use std::time::Duration;

use tokio::process::Command;

use crate::platform;

/// Resolves a tool from `PATH` plus the usual install locations: apps started from Finder or a
/// desktop launcher get a minimal `PATH`. Absolute paths pass through.
pub fn find_binary(name: &str) -> Option<PathBuf> {
    let mut dirs: Vec<PathBuf> =
        std::env::var_os("PATH").map(|p| std::env::split_paths(&p).collect()).unwrap_or_default();
    dirs.extend(install_dirs(&dirs::home_dir().unwrap_or_default()));
    if let Some(sdk) = std::env::var_os("ANDROID_HOME") {
        dirs.push(PathBuf::from(sdk).join("platform-tools"));
    }
    dirs.into_iter().flat_map(|dir| candidates(&dir, name)).find(|path| is_executable(path))
}

#[cfg(target_os = "macos")]
fn install_dirs(home: &Path) -> Vec<PathBuf> {
    let mut dirs: Vec<_> =
        ["/opt/homebrew/bin", "/usr/local/bin", "/usr/bin", "/usr/sbin"].map(PathBuf::from).into();
    dirs.extend([".local/bin", "Library/Android/sdk/platform-tools"].map(|dir| home.join(dir)));
    dirs
}

#[cfg(not(any(target_os = "macos", windows)))]
fn install_dirs(home: &Path) -> Vec<PathBuf> {
    let mut dirs: Vec<_> = ["/usr/local/bin", "/usr/bin", "/usr/sbin", "/snap/bin"].map(PathBuf::from).into();
    dirs.extend([".local/bin", "Android/Sdk/platform-tools"].map(|dir| home.join(dir)));
    dirs
}

#[cfg(windows)]
fn install_dirs(home: &Path) -> Vec<PathBuf> {
    let mut dirs = vec![home.join(r".local\bin"), home.join(r"scoop\shims")];
    if let Some(local) = dirs::data_local_dir() {
        dirs.push(local.join(r"Android\Sdk\platform-tools"));
        dirs.push(local.join(r"Microsoft\WinGet\Links"));
    }
    if let Some(data) = std::env::var_os("ProgramData") {
        dirs.push(PathBuf::from(data).join(r"chocolatey\bin"));
    }
    let programs = std::env::var_os("ProgramFiles").map_or_else(|| r"C:\Program Files".into(), PathBuf::from);
    dirs.push(programs.join(r"ffmpeg\bin"));
    // ImageMagick installs into a folder named after its version.
    let installed = std::fs::read_dir(programs).into_iter().flatten().flatten();
    dirs.extend(
        installed.filter(|e| e.file_name().to_string_lossy().starts_with("ImageMagick")).map(|e| e.path()),
    );
    dirs
}

#[cfg(not(windows))]
fn candidates(dir: &Path, name: &str) -> Vec<PathBuf> {
    vec![dir.join(name)]
}

#[cfg(windows)]
const EXTENSIONS: [&str; 3] = ["exe", "cmd", "bat"];

#[cfg(windows)]
fn candidates(dir: &Path, name: &str) -> Vec<PathBuf> {
    let path = dir.join(name);
    if is_executable(&path) {
        return vec![path];
    }
    EXTENSIONS.iter().map(|ext| dir.join(format!("{name}.{ext}"))).collect()
}

#[cfg(unix)]
pub fn is_executable(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    path.metadata().is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
}

#[cfg(windows)]
pub fn is_executable(path: &Path) -> bool {
    let ext = path.extension().unwrap_or_default();
    path.is_file() && EXTENSIONS.iter().any(|known| ext.eq_ignore_ascii_case(known))
}

/// ImageMagick 7, or version 6 under its old name. Windows has an unrelated `convert.exe`.
pub fn image_magick() -> Option<PathBuf> {
    find_binary("magick").or_else(|| find_binary("convert").filter(|_| !cfg!(windows)))
}

/// libheif renamed its converter in version 1.19.
pub fn heif_converter() -> Option<PathBuf> {
    find_binary("heif-dec").or_else(|| find_binary("heif-convert"))
}

pub fn command(name: &str) -> io::Result<Command> {
    let path = find_binary(name)
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, format!("{name} is not installed")))?;
    let mut command = Command::new(path);
    // libmtp refuses to print non-ASCII filenames without a UTF-8 locale. Linux always has
    // `C.UTF-8`, but often not the English one.
    let locale = if cfg!(target_os = "macos") { "en_US.UTF-8" } else { "C.UTF-8" };
    command.env("LANG", locale).stdin(Stdio::null()).kill_on_drop(true);
    platform::hide_console(&mut command);
    Ok(command)
}

/// Runs to completion and captures output. The child is killed on timeout or cancellation.
pub async fn run(name: &str, args: &[&str], timeout: Duration) -> io::Result<Output> {
    let mut command = command(name)?;
    command.args(args);
    tokio::time::timeout(timeout, command.output())
        .await
        .map_err(|_| io::Error::new(io::ErrorKind::TimedOut, format!("{name} timed out")))?
}

/// Trimmed stdout of a successful run.
pub async fn stdout(name: &str, args: &[&str], timeout: Duration) -> Option<String> {
    let output = run(name, args, timeout).await.ok()?;
    output.status.success().then(|| String::from_utf8_lossy(&output.stdout).trim().to_string())
}
