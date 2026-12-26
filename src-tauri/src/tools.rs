//! Finding and running the command line tools Mosaic builds on.

use std::io;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Output, Stdio};
use std::time::Duration;

use tokio::process::Command;

/// Resolves a tool from `PATH` plus the usual install locations: apps started from
/// Finder get a minimal `PATH` without Homebrew or `~/.local/bin`. Absolute paths pass through.
pub fn find_binary(name: &str) -> Option<PathBuf> {
    let mut dirs: Vec<PathBuf> =
        std::env::var_os("PATH").map(|p| std::env::split_paths(&p).collect()).unwrap_or_default();
    dirs.extend(["/opt/homebrew/bin", "/usr/local/bin", "/usr/bin", "/usr/sbin"].map(PathBuf::from));
    if let Some(home) = dirs::home_dir() {
        dirs.push(home.join(".local/bin"));
        dirs.push(home.join("Library/Android/sdk/platform-tools"));
    }
    if let Some(sdk) = std::env::var_os("ANDROID_HOME") {
        dirs.push(PathBuf::from(sdk).join("platform-tools"));
    }
    dirs.into_iter().map(|dir| dir.join(name)).find(|path| is_executable(path))
}

pub fn is_executable(path: &Path) -> bool {
    path.metadata().is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
}

pub fn command(name: &str) -> io::Result<Command> {
    let path = find_binary(name)
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, format!("{name} is not installed")))?;
    let mut command = Command::new(path);
    // libmtp refuses to print non-ASCII filenames without a UTF-8 locale.
    command.env("LANG", "en_US.UTF-8").stdin(Stdio::null()).kill_on_drop(true);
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
