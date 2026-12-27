//! Everything that differs between macOS, Linux and Windows.
//!
//! Finding external drives lives in `devices/drives.rs`, inside the read-only device layer.

use std::fs::File;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use crate::devices::drives;

/// Shown when the memory of this process cannot be read.
const FALLBACK_RSS_MB: f64 = 24.0;

// ---------- Identity ----------

pub fn os_id() -> &'static str {
    if cfg!(target_os = "macos") {
        "macos"
    } else if cfg!(windows) {
        "windows"
    } else {
        "linux"
    }
}

/// `macOS 27.0.1`, `Ubuntu 26.04 LTS` or `Windows 11 (10.0.26100)`. Runs a tool the first time.
pub fn os_version() -> String {
    static VERSION: OnceLock<String> = OnceLock::new();
    VERSION.get_or_init(|| detect_version().unwrap_or_else(|| fallback_name().into())).clone()
}

fn fallback_name() -> &'static str {
    match os_id() {
        "macos" => "macOS",
        "windows" => "Windows",
        _ => "Linux",
    }
}

#[cfg(target_os = "macos")]
fn detect_version() -> Option<String> {
    let version = output("sw_vers", &["-productVersion"])?;
    (!version.is_empty()).then(|| format!("macOS {version}"))
}

#[cfg(windows)]
fn detect_version() -> Option<String> {
    parse_windows_version(&output("cmd", &["/C", "ver"])?)
}

#[cfg(not(any(target_os = "macos", windows)))]
fn detect_version() -> Option<String> {
    let release = ["/etc/os-release", "/usr/lib/os-release"];
    release.iter().find_map(|path| parse_os_release(&std::fs::read_to_string(path).ok()?))
}

#[cfg(any(not(any(target_os = "macos", windows)), test))]
fn parse_os_release(text: &str) -> Option<String> {
    let name = text.lines().find_map(|line| line.trim().strip_prefix("PRETTY_NAME="))?;
    let name = name.trim().trim_matches(['"', '\'']);
    (!name.is_empty()).then(|| name.to_string())
}

/// `Microsoft Windows [Version 10.0.26100.1742]`; the word before the number is localized.
#[cfg(any(windows, test))]
fn parse_windows_version(text: &str) -> Option<String> {
    let version = text.split(['[', ']', ' ']).find(|word| {
        word.contains('.') && word.split('.').all(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
    })?;
    let numbers: Vec<&str> = version.split('.').collect();
    let build = numbers.get(2).and_then(|n| n.parse::<u32>().ok()).unwrap_or(0);
    // Windows 11 still reports itself as 10.0.
    let name = if build >= 22000 { "11" } else { numbers[0] };
    Some(format!("Windows {name} ({})", numbers[..numbers.len().min(3)].join(".")))
}

pub fn volume_protocol() -> &'static str {
    match os_id() {
        "macos" => "macOS Volume",
        "windows" => "Windows Volume",
        _ => "Linux Volume",
    }
}

pub fn iphone_protocol() -> &'static str {
    if cfg!(target_os = "macos") {
        "AFC + ImageCaptureCore"
    } else {
        "AFC (USB)"
    }
}

/// Where external drives appear. Off macOS this only stands for "ask the system", because
/// drives have no single parent folder there.
pub fn volumes_root() -> PathBuf {
    if cfg!(target_os = "macos") {
        "/Volumes".into()
    } else if cfg!(windows) {
        r"\\.\".into()
    } else {
        "/media".into()
    }
}

/// What to do when the system refuses to let Mosaic read a drive or folder.
pub fn permission_hint() -> &'static str {
    match os_id() {
        "macos" => "Allow Mosaic under System Settings › Privacy & Security › Files and Folders.",
        "windows" => "Check that your Windows account may read this folder.",
        _ => "Check that your user may read this folder, for example with ls -ld.",
    }
}

// ---------- Memory ----------

/// Resident memory of this process only. Any web view renders the window in separate processes.
pub fn process_rss_mb() -> f64 {
    rss_kb().filter(|kb| *kb > 0.0).map_or(FALLBACK_RSS_MB, |kb| (kb / 1024.0 * 10.0).round() / 10.0)
}

#[cfg(target_os = "macos")]
fn rss_kb() -> Option<f64> {
    output("ps", &["-o", "rss=", "-p", &std::process::id().to_string()])?.parse().ok()
}

#[cfg(windows)]
fn rss_kb() -> Option<f64> {
    let filter = format!("PID eq {}", std::process::id());
    parse_tasklist(&output("tasklist", &["/FI", &filter, "/FO", "CSV", "/NH"])?)
}

#[cfg(not(any(target_os = "macos", windows)))]
fn rss_kb() -> Option<f64> {
    // SAFETY: `sysconf` only reads a system constant.
    let page = unsafe { libc::sysconf(libc::_SC_PAGESIZE) };
    parse_statm(&std::fs::read_to_string("/proc/self/statm").ok()?, u64::try_from(page).ok()?)
}

/// `size resident shared ...`, counted in pages.
#[cfg(any(not(any(target_os = "macos", windows)), test))]
fn parse_statm(text: &str, page_size: u64) -> Option<f64> {
    let pages: u64 = text.split_whitespace().nth(1)?.parse().ok()?;
    Some((pages * page_size) as f64 / 1024.0)
}

/// `"mosaic.exe","4242","Console","1","24,680 K"`; the thousands separator is localized.
#[cfg(any(windows, test))]
fn parse_tasklist(text: &str) -> Option<f64> {
    let memory = text.lines().find(|line| line.starts_with('"'))?.trim().rsplit("\",\"").next()?;
    memory.chars().filter(char::is_ascii_digit).collect::<String>().parse().ok()
}

// ---------- Processes ----------

/// Keeps Windows from opening a console window for every tool the desktop app runs.
#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

#[cfg_attr(not(windows), allow(unused_variables))]
pub fn hide_console(command: &mut tokio::process::Command) {
    #[cfg(windows)]
    command.creation_flags(CREATE_NO_WINDOW);
}

#[cfg(any(target_os = "macos", windows))]
fn output(program: &str, args: &[&str]) -> Option<String> {
    let mut command = std::process::Command::new(program);
    command.args(args).stdin(std::process::Stdio::null());
    #[cfg(windows)]
    std::os::windows::process::CommandExt::creation_flags(&mut command, CREATE_NO_WINDOW);
    let output = command.output().ok().filter(|output| output.status.success())?;
    Some(String::from_utf8_lossy(&output.stdout).trim().to_string())
}

/// Asks a process to stop. Windows has no such request for console programs, so there the
/// process and its children are ended right away.
pub fn terminate(pid: u32) {
    #[cfg(unix)]
    if let Ok(pid) = i32::try_from(pid) {
        // SAFETY: `kill` takes plain integers and has no memory effects in this process.
        unsafe { libc::kill(pid, libc::SIGTERM) };
    }
    #[cfg(windows)]
    let _ = output("taskkill", &["/PID", &pid.to_string(), "/T", "/F"]);
}

/// The command line of a process whose parent is gone, or `None` when it still has one.
#[cfg(unix)]
pub async fn orphan_command(pid: u32) -> Option<String> {
    let query = ["-o", "ppid=,command=", "-p", &pid.to_string()];
    let line = crate::tools::stdout("ps", &query, std::time::Duration::from_secs(3)).await?;
    let (parent, command) = line.trim().split_once(char::is_whitespace)?;
    // On Linux the user's systemd adopts orphans instead of process 1.
    let adopted =
        || std::fs::read_to_string(format!("/proc/{parent}/comm")).is_ok_and(|name| name.trim() == "systemd");
    (parent == "1" || adopted()).then(|| command.trim().to_string())
}

/// Windows never reparents, so this returns any command line. Only the one Mosaic that holds
/// the instance lock gets here, which means a helper from an earlier run has lost its owner.
#[cfg(windows)]
pub async fn orphan_command(pid: u32) -> Option<String> {
    let script = format!("(Get-CimInstance Win32_Process -Filter 'ProcessId={pid}').CommandLine");
    let args = ["-NoProfile", "-NonInteractive", "-Command", &script];
    crate::tools::stdout("powershell", &args, std::time::Duration::from_secs(10)).await
}

/// Whether the process was started with `nohup` and should outlive its terminal.
#[cfg(unix)]
pub fn ignores_hangup() -> bool {
    // SAFETY: with a null `act`, `sigaction` only fills in `current`.
    unsafe {
        let mut current: libc::sigaction = std::mem::zeroed();
        libc::sigaction(libc::SIGHUP, std::ptr::null(), &mut current) == 0
            && current.sa_sigaction == libc::SIG_IGN
    }
}

// ---------- File locks ----------

#[cfg(unix)]
fn flock(file: &File, operation: i32) -> io::Result<()> {
    use std::os::fd::AsRawFd;
    loop {
        // SAFETY: the descriptor belongs to `file`, which outlives the call.
        if unsafe { libc::flock(file.as_raw_fd(), operation) } == 0 {
            return Ok(());
        }
        let error = io::Error::last_os_error();
        if error.kind() != io::ErrorKind::Interrupted {
            return Err(error);
        }
    }
}

/// Waits for an exclusive lock that other processes respect. The system releases it when the
/// process ends, however that happens.
#[cfg(unix)]
pub fn lock_exclusive(file: &File) -> io::Result<()> {
    flock(file, libc::LOCK_EX)
}

/// `Ok(false)` when another process holds the lock.
#[cfg(unix)]
pub fn try_lock_exclusive(file: &File) -> io::Result<bool> {
    match flock(file, libc::LOCK_EX | libc::LOCK_NB) {
        Ok(()) => Ok(true),
        Err(error) if error.kind() == io::ErrorKind::WouldBlock => Ok(false),
        Err(error) => Err(error),
    }
}

#[cfg(unix)]
pub fn unlock(file: &File) -> io::Result<()> {
    flock(file, libc::LOCK_UN)
}

#[cfg(windows)]
mod win32 {
    use std::ffi::c_void;

    pub const LOCKFILE_FAIL_IMMEDIATELY: u32 = 1;
    pub const LOCKFILE_EXCLUSIVE_LOCK: u32 = 2;
    pub const ERROR_LOCK_VIOLATION: i32 = 33;
    pub const ERROR_IO_PENDING: i32 = 997;

    #[repr(C)]
    #[derive(Default)]
    pub struct Overlapped {
        pub internal: usize,
        pub internal_high: usize,
        pub offset: u32,
        pub offset_high: u32,
        pub event: usize,
    }

    #[link(name = "kernel32")]
    extern "system" {
        pub fn LockFileEx(
            file: *mut c_void,
            flags: u32,
            reserved: u32,
            bytes_low: u32,
            bytes_high: u32,
            overlapped: *mut Overlapped,
        ) -> i32;
        pub fn UnlockFileEx(
            file: *mut c_void,
            reserved: u32,
            bytes_low: u32,
            bytes_high: u32,
            overlapped: *mut Overlapped,
        ) -> i32;
    }
}

#[cfg(windows)]
fn lock_file(file: &File, flags: u32) -> io::Result<()> {
    use std::os::windows::io::AsRawHandle;
    let mut region = win32::Overlapped::default();
    // SAFETY: the handle belongs to `file` and `region` lives until the synchronous call returns.
    match unsafe { win32::LockFileEx(file.as_raw_handle(), flags, 0, u32::MAX, u32::MAX, &mut region) } {
        0 => Err(io::Error::last_os_error()),
        _ => Ok(()),
    }
}

#[cfg(windows)]
pub fn lock_exclusive(file: &File) -> io::Result<()> {
    lock_file(file, win32::LOCKFILE_EXCLUSIVE_LOCK)
}

#[cfg(windows)]
pub fn try_lock_exclusive(file: &File) -> io::Result<bool> {
    match lock_file(file, win32::LOCKFILE_EXCLUSIVE_LOCK | win32::LOCKFILE_FAIL_IMMEDIATELY) {
        Ok(()) => Ok(true),
        Err(error)
            if matches!(
                error.raw_os_error(),
                Some(win32::ERROR_LOCK_VIOLATION | win32::ERROR_IO_PENDING)
            ) =>
        {
            Ok(false)
        }
        Err(error) => Err(error),
    }
}

#[cfg(windows)]
pub fn unlock(file: &File) -> io::Result<()> {
    use std::os::windows::io::AsRawHandle;
    let mut region = win32::Overlapped::default();
    // SAFETY: as in `lock_file`.
    match unsafe { win32::UnlockFileEx(file.as_raw_handle(), 0, u32::MAX, u32::MAX, &mut region) } {
        0 => Err(io::Error::last_os_error()),
        _ => Ok(()),
    }
}

// ---------- Files and links ----------

/// Windows keeps new files private to the user's profile through inherited permissions.
#[cfg_attr(not(unix), allow(unused_variables))]
pub fn set_mode_if_unix(file: &File, mode: u32) -> io::Result<()> {
    #[cfg(unix)]
    file.set_permissions(std::os::unix::fs::PermissionsExt::from_mode(mode))?;
    Ok(())
}

/// Links `link` to its sibling `target`, or copies it where links need special privileges.
pub fn symlink_or_copy(target: &str, link: &Path) -> io::Result<()> {
    #[cfg(unix)]
    let linked = std::os::unix::fs::symlink(target, link);
    #[cfg(windows)]
    let linked = std::os::windows::fs::symlink_file(target, link);
    linked.or_else(|_| std::fs::copy(link.with_file_name(target), link).map(drop))
}

/// Whether a real folder is on the same filesystem as `other`, so that nothing is mounted there.
#[cfg(unix)]
pub fn same_filesystem(path: &Path, other: &Path) -> io::Result<bool> {
    use std::os::unix::fs::MetadataExt;
    Ok(path.symlink_metadata()?.dev() == other.symlink_metadata()?.dev())
}

/// A volume mounted in a folder is a reparse point on Windows, and so is every kind of link.
#[cfg(windows)]
pub fn same_filesystem(path: &Path, other: &Path) -> io::Result<bool> {
    use std::os::windows::fs::MetadataExt;
    const REPARSE_POINT: u32 = 0x400;
    if path.symlink_metadata()?.file_attributes() & REPARSE_POINT != 0 {
        return Ok(false);
    }
    let volume = |path: &Path| {
        canonicalize(path).map(|real| real.components().next().map(|c| c.as_os_str().to_owned()))
    };
    Ok(volume(path)? == volume(other)?)
}

/// Deletes a file, or a link without following it.
pub fn remove_file_or_link(path: &Path) -> io::Result<()> {
    #[cfg(windows)]
    if std::os::windows::fs::FileTypeExt::is_symlink_dir(&path.symlink_metadata()?.file_type()) {
        // Removes the link or junction itself, never what it points to.
        return std::fs::remove_dir(path);
    }
    std::fs::remove_file(path)
}

/// Resolves links. On Windows also drops the `\\?\` prefix, which other tools do not expect.
pub fn canonicalize(path: &Path) -> io::Result<PathBuf> {
    let real = path.canonicalize()?;
    #[cfg(windows)]
    if let Some(plain) = real.to_str().and_then(without_verbatim_prefix) {
        return Ok(plain.into());
    }
    Ok(real)
}

#[cfg(any(windows, test))]
fn without_verbatim_prefix(path: &str) -> Option<String> {
    if let Some(share) = path.strip_prefix(r"\\?\UNC\") {
        return Some(format!(r"\\{share}"));
    }
    let rest = path.strip_prefix(r"\\?\")?;
    (rest.as_bytes().get(1) == Some(&b':')).then(|| rest.to_string())
}

/// A relative path as the contracts write it, with `/` on every system.
pub fn slashed(path: &Path) -> Option<String> {
    let path = path.to_str()?;
    Some(if cfg!(windows) { path.replace('\\', "/") } else { path.to_string() })
}

// ---------- Read-only guard ----------

/// Mosaic writes only on this computer. This is true for everything it must stay away from:
/// external drives, cards, phones mounted as folders, and any camera folder.
///
/// Expects a path with its links resolved, see [`canonicalize`].
pub fn is_external_or_restricted_workspace_path(path: &Path) -> bool {
    path.components().any(|part| part.as_os_str().eq_ignore_ascii_case("DCIM"))
        || drives::on_external_drive(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn describes_this_system() {
        assert!(["macos", "linux", "windows"].contains(&os_id()));
        assert!(volume_protocol().to_lowercase().starts_with(os_id()));
        assert!(os_version().len() > "macOS".len(), "{}", os_version());
        assert_eq!(iphone_protocol().contains("ImageCaptureCore"), cfg!(target_os = "macos"));
    }

    #[test]
    fn reports_this_process_and_not_the_whole_system() {
        let mb = process_rss_mb();
        assert!(mb > 1.0 && mb < 4096.0, "{mb}");
        assert_eq!(parse_statm("5000 1000 300 1 0 700 0\n", 4096), Some(4000.0));
        assert_eq!(parse_statm("", 4096), None);
        let row = |memory: &str| format!("\r\n\"mosaic.exe\",\"4242\",\"Console\",\"1\",\"{memory}\"\r\n");
        assert_eq!(parse_tasklist(&row("24,680 K")), Some(24680.0));
        assert_eq!(parse_tasklist(&row("24.680 K")), Some(24680.0));
        assert_eq!(parse_tasklist("INFO: No tasks are running"), None);
    }

    #[test]
    fn parses_system_versions() {
        let release = "NAME=\"Ubuntu\"\nPRETTY_NAME=\"Ubuntu 26.04 LTS\"\nID=ubuntu\n";
        assert_eq!(parse_os_release(release).as_deref(), Some("Ubuntu 26.04 LTS"));
        assert_eq!(parse_os_release("ID=x"), None);
        let windows = |text| parse_windows_version(text).unwrap_or_default();
        assert_eq!(windows("Microsoft Windows [Version 10.0.26100.1742]"), "Windows 11 (10.0.26100)");
        assert_eq!(windows("Microsoft Windows [versión 10.0.19045.1]"), "Windows 10 (10.0.19045)");
        assert_eq!(windows("nothing"), "");
    }

    #[test]
    fn verbatim_windows_paths_are_simplified() {
        assert_eq!(without_verbatim_prefix(r"\\?\C:\Users\a").as_deref(), Some(r"C:\Users\a"));
        assert_eq!(without_verbatim_prefix(r"\\?\UNC\nas\media").as_deref(), Some(r"\\nas\media"));
        assert_eq!(without_verbatim_prefix(r"\\?\Volume{1}\x"), None);
        assert_eq!(without_verbatim_prefix("/tmp/a"), None);
    }

    #[test]
    fn locks_exclude_each_other_until_released() {
        let dir = tempfile::tempdir().unwrap();
        let open = || {
            let mut options = File::options();
            options.read(true).write(true).create(true).truncate(false).open(dir.path().join("lock")).unwrap()
        };
        let (first, second) = (open(), open());
        lock_exclusive(&first).unwrap();
        assert!(!try_lock_exclusive(&second).unwrap());
        unlock(&first).unwrap();
        assert!(try_lock_exclusive(&second).unwrap());
        drop(second);
        assert!(try_lock_exclusive(&first).unwrap(), "closing the file releases the lock");
    }

    #[test]
    fn links_fall_back_to_copies() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("AGENTS.md"), "guide").unwrap();
        let link = dir.path().join("CLAUDE.md");
        symlink_or_copy("AGENTS.md", &link).unwrap();
        assert_eq!(std::fs::read_to_string(&link).unwrap(), "guide");
        remove_file_or_link(&link).unwrap();
        assert!(dir.path().join("AGENTS.md").exists() && !link.exists());
        assert!(same_filesystem(dir.path(), dir.path()).unwrap());
    }

    #[test]
    fn workspaces_never_land_on_devices() {
        let restricted = |path: &str| is_external_or_restricted_workspace_path(Path::new(path));
        let camera = std::env::temp_dir().join("DCIM").join("ws");
        assert!(is_external_or_restricted_workspace_path(&camera));
        assert!(is_external_or_restricted_workspace_path(&std::env::temp_dir().join("dcim")));
        assert!(!is_external_or_restricted_workspace_path(&dirs::home_dir().unwrap().join("Mosaic")));
        if cfg!(target_os = "macos") {
            assert!(restricted("/Volumes/SANDISK/ws") && restricted("/Volumes"));
            assert!(!restricted("/VolumesBackup"));
        }
        if cfg!(target_os = "linux") {
            for path in
                ["/media/me/CARD/ws", "/run/media/me/CARD", "/mnt/usb", "/run/user/1000/gvfs/mtp:host=x"]
            {
                assert!(restricted(path), "{path}");
            }
            assert!(!restricted("/run/user/1000/ws"));
        }
    }
}
