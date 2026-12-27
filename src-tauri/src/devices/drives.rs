//! Finding external drives and cards on Linux and Windows, and telling whether a folder is on
//! one. On macOS they all appear in `/Volumes`, which `volume.rs` lists directly.
//!
//! Only asks the system what is connected. Nothing on a drive is opened here.

use std::path::{Path, PathBuf};

/// An external drive that is ready to be read.
#[derive(Debug, Clone, PartialEq)]
pub struct Drive {
    /// Unique among the connected drives, and part of the device id `volume:<name>`.
    pub name: String,
    pub label: String,
    pub path: PathBuf,
}

#[cfg(target_os = "macos")]
pub fn on_external_drive(path: &Path) -> bool {
    path.starts_with("/Volumes")
}

#[cfg(target_os = "macos")]
pub fn connected() -> std::io::Result<Vec<Drive>> {
    Ok(Vec::new())
}

#[cfg(not(any(target_os = "macos", windows)))]
const SYSFS: &str = "/sys/class/block";

#[cfg(not(any(target_os = "macos", windows)))]
fn mounts() -> std::io::Result<Vec<linux::Mount>> {
    Ok(linux::parse_mounts(&std::fs::read_to_string("/proc/mounts")?))
}

#[cfg(not(any(target_os = "macos", windows)))]
pub fn on_external_drive(path: &Path) -> bool {
    linux::is_external(path, &mounts().unwrap_or_default(), Path::new(SYSFS))
}

#[cfg(not(any(target_os = "macos", windows)))]
pub fn connected() -> std::io::Result<Vec<Drive>> {
    let mut drives = linux::drives(&mounts()?, Path::new(SYSFS));
    // Containers mount single files, such as `/etc/hosts`.
    drives.retain(|drive| drive.path.is_dir());
    Ok(drives)
}

/// Works on the text of `/proc/mounts` and a sysfs folder, so it can be tested on any system.
#[cfg(any(not(any(target_os = "macos", windows)), test))]
mod linux {
    use super::*;

    /// Where desktops and people mount drives. Anything mounted here counts as external.
    const MEDIA_ROOTS: [&str; 3] = ["/media", "/run/media", "/mnt"];
    /// The disk behind any of these runs the system, even when it is a USB drive or an SD card.
    const SYSTEM_MOUNTS: [&str; 9] =
        ["/", "/boot", "/boot/efi", "/boot/firmware", "/efi", "/home", "/usr", "/var", "/sysroot"];
    const VIRTUAL_FILESYSTEMS: [&str; 26] = [
        "autofs",
        "binfmt_misc",
        "bpf",
        "configfs",
        "debugfs",
        "devpts",
        "devtmpfs",
        "efivarfs",
        "fuse.gvfsd-fuse",
        "fuse.lxcfs",
        "fuse.portal",
        "fuse.snapfuse",
        "fusectl",
        "hugetlbfs",
        "mqueue",
        "nsfs",
        "overlay",
        "proc",
        "pstore",
        "ramfs",
        "rpc_pipefs",
        "securityfs",
        "squashfs",
        "sysfs",
        "tmpfs",
        "tracefs",
    ];

    #[derive(Debug, Clone, PartialEq)]
    pub struct Mount {
        source: String,
        target: PathBuf,
        filesystem: String,
    }

    /// Spaces, tabs, newlines and backslashes are written as octal, e.g. `\040`.
    fn unescape(field: &str) -> String {
        let (bytes, mut out, mut at) = (field.as_bytes(), Vec::new(), 0);
        while at < bytes.len() {
            let code = bytes.get(at + 1..at + 4).filter(|_| bytes[at] == b'\\');
            let code = code.and_then(|digits| std::str::from_utf8(digits).ok());
            match code.and_then(|digits| u8::from_str_radix(digits, 8).ok()) {
                Some(byte) => {
                    out.push(byte);
                    at += 4;
                }
                None => {
                    out.push(bytes[at]);
                    at += 1;
                }
            }
        }
        String::from_utf8_lossy(&out).into_owned()
    }

    pub fn parse_mounts(text: &str) -> Vec<Mount> {
        text.lines()
            .filter_map(|line| {
                let mut fields = line.split(' ');
                Some(Mount {
                    source: unescape(fields.next()?),
                    target: unescape(fields.next()?).into(),
                    filesystem: fields.next()?.to_string(),
                })
            })
            .collect()
    }

    /// The kernel's name for a device: `/dev/mapper/luks-1` is a link to `../dm-0`.
    fn device_name(source: &str) -> Option<String> {
        let link = Path::new(source).strip_prefix("/dev").ok()?;
        let real = Path::new(source).canonicalize().ok();
        let name = real.as_deref().and_then(Path::file_name).or(link.file_name())?;
        Some(name.to_str()?.to_string())
    }

    /// The sysfs folder of the whole disk that holds a device.
    fn disk(sysfs: &Path, device: &str) -> Option<PathBuf> {
        let real = sysfs.join(device).canonicalize().ok()?;
        if real.join("partition").exists() {
            return real.parent().map(Path::to_path_buf);
        }
        Some(real)
    }

    /// The disk itself, or the ones below an encrypted or logical volume.
    fn physical_disks(sysfs: &Path, device: &str, depth: u8) -> Vec<PathBuf> {
        let Some(disk) = disk(sysfs, device) else { return Vec::new() };
        let below = std::fs::read_dir(disk.join("slaves")).into_iter().flatten().flatten();
        let below: Vec<_> = below
            .filter(|_| depth > 0)
            .filter_map(|entry| entry.file_name().into_string().ok())
            .flat_map(|name| physical_disks(sysfs, &name, depth - 1))
            .collect();
        if below.is_empty() {
            vec![disk]
        } else {
            below
        }
    }

    fn is_removable(disk: &Path) -> bool {
        let reads = |file: &str, value: &str| {
            std::fs::read_to_string(disk.join(file)).is_ok_and(|text| text.trim() == value)
        };
        let on_usb = disk.components().any(|part| {
            let bus = part.as_os_str().to_str().and_then(|name| name.strip_prefix("usb"));
            bus.is_some_and(|number| !number.is_empty() && number.bytes().all(|b| b.is_ascii_digit()))
        });
        // USB disks report `removable` as 0, and so do built-in SD card slots.
        on_usb || reads("removable", "1") || reads("device/type", "SD")
    }

    fn external<'a>(mounts: &'a [Mount], sysfs: &Path) -> Vec<&'a Mount> {
        let disks = |mount: &Mount| {
            device_name(&mount.source).map(|name| physical_disks(sysfs, &name, 4)).unwrap_or_default()
        };
        let is_system = |target: &Path| SYSTEM_MOUNTS.iter().any(|system| target == Path::new(system));
        let system: Vec<_> = mounts.iter().filter(|m| is_system(&m.target)).flat_map(disks).collect();
        mounts
            .iter()
            .filter(|mount| {
                let virtual_filesystem = VIRTUAL_FILESYSTEMS.contains(&mount.filesystem.as_str())
                    || mount.filesystem.starts_with("cgroup");
                // WSL shows the Windows system drive as `/mnt/c`.
                let internal = ["/dev/loop", "/dev/zram", "C:"].iter().any(|s| mount.source.starts_with(s));
                let system_folder = is_system(&mount.target)
                    || ["/boot", "/snap"].iter().any(|folder| mount.target.starts_with(folder));
                !(virtual_filesystem || internal || system_folder)
            })
            .filter(|mount| {
                MEDIA_ROOTS.iter().any(|root| mount.target.starts_with(root))
                    || disks(mount).iter().any(|disk| is_removable(disk) && !system.contains(disk))
            })
            .collect()
    }

    pub fn drives(mounts: &[Mount], sysfs: &Path) -> Vec<Drive> {
        let mut found: Vec<(&Mount, Drive)> = Vec::new();
        for mount in external(mounts, sysfs) {
            let Some(name) = mount.target.file_name().and_then(|name| name.to_str()) else { continue };
            // The same drive can be mounted twice, and a folder can be mounted over.
            let device = mount.source.starts_with("/dev/");
            let known = found
                .iter()
                .any(|(other, drive)| drive.path == mount.target || (device && other.source == mount.source));
            if known || name.starts_with('.') {
                continue;
            }
            let taken = found.iter().any(|(_, drive)| drive.name == name);
            let source = mount.source.rsplit('/').next().unwrap_or_default();
            let name = if taken { format!("{name} ({source})") } else { name.to_string() };
            found.push((mount, Drive { label: name.clone(), name, path: mount.target.clone() }));
        }
        let mut drives: Vec<_> = found.into_iter().map(|(_, drive)| drive).collect();
        drives.sort_by(|a, b| a.name.cmp(&b.name));
        drives
    }

    pub fn is_external(path: &Path, mounts: &[Mount], sysfs: &Path) -> bool {
        // Phones and cameras opened in a file manager, at `/run/user/<id>/gvfs`.
        let mut parts = path.strip_prefix("/run/user").into_iter().flat_map(Path::components).skip(1);
        parts.next().is_some_and(|part| part.as_os_str() == "gvfs")
            || MEDIA_ROOTS.iter().any(|root| path.starts_with(root))
            || external(mounts, sysfs).iter().any(|mount| path.starts_with(&mount.target))
    }
}

#[cfg(windows)]
pub use windows::{connected, on_external_drive};

#[cfg(windows)]
mod windows {
    use std::ffi::c_void;
    use std::path::{Component, Prefix};
    use std::ptr::{null, null_mut};

    use super::*;

    const DRIVE_REMOVABLE: u32 = 2;
    const DRIVE_FIXED: u32 = 3;
    const SEM_FAILCRITICALERRORS: u32 = 1;
    const SHARE_READ_WRITE: u32 = 3;
    const OPEN_EXISTING: u32 = 3;
    const IOCTL_STORAGE_QUERY_PROPERTY: u32 = 0x002D_1400;
    /// FireWire, USB and SD in `STORAGE_BUS_TYPE`.
    const EXTERNAL_BUSES: [u32; 3] = [4, 7, 12];
    /// `BusType` in `STORAGE_DEVICE_DESCRIPTOR`.
    const BUS_TYPE_INDEX: usize = 7;

    #[link(name = "kernel32")]
    extern "system" {
        fn GetLogicalDrives() -> u32;
        fn GetDriveTypeW(root: *const u16) -> u32;
        fn SetThreadErrorMode(mode: u32, old: *mut u32) -> i32;
        fn GetVolumeInformationW(
            root: *const u16,
            label: *mut u16,
            label_length: u32,
            serial: *mut u32,
            component_length: *mut u32,
            flags: *mut u32,
            filesystem: *mut u16,
            filesystem_length: u32,
        ) -> i32;
        fn CreateFileW(
            name: *const u16,
            access: u32,
            share: u32,
            security: *const c_void,
            disposition: u32,
            flags: u32,
            template: *mut c_void,
        ) -> *mut c_void;
        fn DeviceIoControl(
            device: *mut c_void,
            code: u32,
            input: *const c_void,
            input_length: u32,
            output: *mut c_void,
            output_length: u32,
            returned: *mut u32,
            overlapped: *mut c_void,
        ) -> i32;
        fn CloseHandle(handle: *mut c_void) -> i32;
    }

    fn wide(text: &str) -> Vec<u16> {
        text.encode_utf16().chain([0]).collect()
    }

    /// How the disk behind a drive letter is attached. Opens it without any access rights, which
    /// allows this question and nothing else.
    fn bus_type(letter: char) -> Option<u32> {
        let name = wide(&format!(r"\\.\{letter}:"));
        // Zeroed, it asks for the standard query of the device descriptor.
        let query = [0u32; 3];
        let mut descriptor = [0u32; 256];
        let mut returned = 0;
        // SAFETY: every pointer refers to a live buffer of the given size, and the handle is
        // checked before it is used and closed exactly once.
        unsafe {
            let disk = CreateFileW(name.as_ptr(), 0, SHARE_READ_WRITE, null(), OPEN_EXISTING, 0, null_mut());
            if disk as isize == -1 {
                return None;
            }
            let answered = DeviceIoControl(
                disk,
                IOCTL_STORAGE_QUERY_PROPERTY,
                query.as_ptr().cast(),
                size_of_val(&query) as u32,
                descriptor.as_mut_ptr().cast(),
                size_of_val(&descriptor) as u32,
                &mut returned,
                null_mut(),
            );
            CloseHandle(disk);
            (answered != 0 && returned as usize >= (BUS_TYPE_INDEX + 1) * 4)
                .then(|| descriptor[BUS_TYPE_INDEX])
        }
    }

    fn is_external_letter(letter: char) -> bool {
        let system = std::env::var("SystemDrive").unwrap_or_else(|_| "C:".into());
        if system.starts_with(|c: char| c.eq_ignore_ascii_case(&letter)) {
            return false;
        }
        let root = wide(&format!(r"{letter}:\"));
        // SAFETY: `root` is a live, zero-terminated string.
        match unsafe { GetDriveTypeW(root.as_ptr()) } {
            DRIVE_REMOVABLE => true,
            DRIVE_FIXED => bus_type(letter).is_some_and(|bus| EXTERNAL_BUSES.contains(&bus)),
            _ => false,
        }
    }

    /// The volume label, which may be empty. `None` for a card reader without a card.
    fn label(letter: char) -> Option<String> {
        let root = wide(&format!(r"{letter}:\"));
        let mut label = [0u16; 261];
        // SAFETY: `root` is zero-terminated, `label` has the given length and null skips the rest.
        // The error mode only keeps this thread from showing an "insert a disk" dialog.
        let ready = unsafe {
            let mut previous = 0;
            SetThreadErrorMode(SEM_FAILCRITICALERRORS, &mut previous);
            let ready = GetVolumeInformationW(
                root.as_ptr(),
                label.as_mut_ptr(),
                label.len() as u32,
                null_mut(),
                null_mut(),
                null_mut(),
                null_mut(),
                0,
            );
            SetThreadErrorMode(previous, null_mut());
            ready
        };
        let length = label.iter().position(|unit| *unit == 0).unwrap_or(label.len());
        (ready != 0).then(|| String::from_utf16_lossy(&label[..length]))
    }

    pub fn connected() -> std::io::Result<Vec<Drive>> {
        // SAFETY: takes no arguments and only returns a bit per drive letter.
        let mask = unsafe { GetLogicalDrives() };
        if mask == 0 {
            return Err(std::io::Error::last_os_error());
        }
        let letters = ('A'..='Z').enumerate().filter(|(bit, _)| mask & (1 << bit) != 0);
        Ok(letters
            .filter(|(_, letter)| is_external_letter(*letter))
            .filter_map(|(_, letter)| {
                let label = label(letter)?;
                let label = if label.is_empty() { "Drive".to_string() } else { label };
                Some(Drive {
                    name: format!("{letter}:"),
                    label: format!("{label} ({letter}:)"),
                    path: format!(r"{letter}:\").into(),
                })
            })
            .collect())
    }

    pub fn on_external_drive(path: &Path) -> bool {
        match path.components().next() {
            Some(Component::Prefix(prefix)) => match prefix.kind() {
                Prefix::Disk(letter) | Prefix::VerbatimDisk(letter) => is_external_letter(letter as char),
                // A volume without a drive letter, or a raw device.
                Prefix::Verbatim(_) | Prefix::DeviceNS(_) => true,
                Prefix::UNC(..) | Prefix::VerbatimUNC(..) => false,
            },
            _ => false,
        }
    }
}

#[cfg(test)]
mod tests {
    #[cfg(unix)]
    use super::linux::*;
    use super::*;

    const MOUNTS: &str = r"/dev/nvme0n1p2 / ext4 rw 0 0
proc /proc proc rw 0 0
/dev/nvme0n1p1 /boot/efi vfat rw 0 0
/dev/nvme0n1p3 /home ext4 rw 0 0
/dev/loop3 /snap/core/1 squashfs ro 0 0
/dev/loop9 /media/me/image ext4 ro 0 0
tmpfs /run/user/1000 tmpfs rw 0 0
tmpfs /mnt/wslg tmpfs rw 0 0
C:\134 /mnt/c 9p rw 0 0
cgroup2 /mnt/cgroup cgroup2 rw 0 0
/dev/sda1 /media/me/SAN\040DISK exfat rw 0 0
/dev/sda1 /var/lib/mirror exfat rw 0 0
/dev/sdb1 /run/media/me/CARD vfat rw 0 0
/dev/sdc1 /mnt/CARD vfat rw 0 0
/dev/dm-0 /srv/backup ext4 rw 0 0
/dev/mmcblk0p1 /opt/camera vfat rw 0 0
/dev/nvme0n1p4 /data ext4 rw 0 0
nas:/photos /mnt/nas nfs rw 0 0
";

    /// A stand-in for `/sys/class/block`: an internal disk, USB disks, an SD card slot and an
    /// encrypted volume on a USB disk.
    #[cfg(unix)]
    fn sysfs() -> (tempfile::TempDir, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let class = dir.path().join("class");
        std::fs::create_dir(&class).unwrap();
        let disk = |bus: &str, name: &str, partitions: &[&str]| {
            let folder = dir.path().join("devices").join(bus).join("block").join(name);
            std::fs::create_dir_all(folder.join("slaves")).unwrap();
            std::fs::write(folder.join("removable"), "0\n").unwrap();
            std::os::unix::fs::symlink(&folder, class.join(name)).unwrap();
            for partition in partitions {
                std::fs::create_dir(folder.join(partition)).unwrap();
                std::fs::write(folder.join(partition).join("partition"), "1\n").unwrap();
                std::os::unix::fs::symlink(folder.join(partition), class.join(partition)).unwrap();
            }
            folder
        };
        disk("pci0/nvme", "nvme0n1", &["nvme0n1p1", "nvme0n1p2", "nvme0n1p3", "nvme0n1p4"]);
        disk("pci0/usb1/1-1", "sda", &["sda1"]);
        disk("pci0/usb1/1-2", "sdb", &["sdb1"]);
        disk("pci0/usb2/2-1", "sdc", &["sdc1"]);
        disk("pci0/usb2/2-2", "sdd", &["sdd1"]);
        let card = disk("pci0/mmc", "mmcblk0", &["mmcblk0p1"]);
        std::fs::create_dir(card.join("device")).unwrap();
        std::fs::write(card.join("device/type"), "SD\n").unwrap();
        let encrypted = disk("virtual", "dm-0", &[]);
        std::fs::create_dir(encrypted.join("slaves/sdd1")).unwrap();
        (dir, class)
    }

    #[cfg(unix)]
    #[test]
    fn linux_drives_come_from_mounts_and_exclude_the_system() {
        let (_dir, sysfs) = sysfs();
        let found = drives(&parse_mounts(MOUNTS), &sysfs);
        let found: Vec<_> = found.iter().map(|d| (d.name.as_str(), d.path.to_str().unwrap())).collect();
        assert_eq!(
            found,
            [
                ("CARD", "/run/media/me/CARD"),
                ("CARD (sdc1)", "/mnt/CARD"),
                ("SAN DISK", "/media/me/SAN DISK"),
                ("backup", "/srv/backup"),
                ("camera", "/opt/camera"),
                ("nas", "/mnt/nas"),
            ]
        );
    }

    #[cfg(unix)]
    #[test]
    fn linux_workspaces_are_refused_on_anything_external() {
        let (_dir, sysfs) = sysfs();
        let mounts = parse_mounts(MOUNTS);
        let external = |path: &str| is_external(Path::new(path), &mounts, &sysfs);
        for path in [
            "/media/me/SAN DISK/ws",
            "/media/anything",
            "/run/media/me/CARD/ws",
            "/mnt/c/Users/me/ws",
            "/run/user/1000/gvfs/gphoto2:host=x/ws",
            "/srv/backup/ws",
            "/opt/camera/ws",
            "/var/lib/mirror/ws",
        ] {
            assert!(external(path), "{path}");
        }
        for path in ["/home/me/ws", "/data/ws", "/srv/other", "/run/user/1000/ws", "/mntx/ws", "/tmp/ws"] {
            assert!(!external(path), "{path}");
        }
    }

    /// A Raspberry Pi runs from an SD card, and some computers from a USB disk.
    #[cfg(unix)]
    #[test]
    fn a_removable_system_disk_is_not_external() {
        let (_dir, sysfs) = sysfs();
        let mounts = parse_mounts(
            "/dev/mmcblk0p1 / ext4 rw 0 0\n/dev/mmcblk0p1 /srv ext4 rw 0 0\n/dev/sda1 /media/pi/USB vfat rw 0 0\n",
        );
        assert!(!is_external(Path::new("/home/pi/ws"), &mounts, &sysfs));
        assert!(!is_external(Path::new("/srv/ws"), &mounts, &sysfs));
        assert_eq!(drives(&mounts, &sysfs).len(), 1);
    }

    #[test]
    fn looking_for_drives_works_on_this_system() {
        assert!(connected().is_ok());
        assert!(!on_external_drive(&dirs::home_dir().unwrap()));
    }
}
