//! Where models are kept: the data folder, or a faster or second drive the user picked at setup.

use std::path::{Path, PathBuf};

use serde_json::{Value, json};

const RECORD: &str = "model-location.json";
/// A drive with less than this free is never recommended.
const MIN_FREE_BYTES: u64 = 20_000_000_000;
/// A second drive of the same speed needs this much free before beating a roomier system drive.
const PLENTY_FREE_BYTES: u64 = 100_000_000_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Speed {
    Hdd,
    Unknown,
    Ssd,
    Nvme,
}

impl Speed {
    fn name(self) -> &'static str {
        match self {
            Self::Hdd => "hdd",
            Self::Unknown => "unknown",
            Self::Ssd => "ssd",
            Self::Nvme => "nvme",
        }
    }
}

/// One place models could go.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Candidate {
    pub path: PathBuf,
    pub speed: Speed,
    /// The drive the data folder is on.
    pub system: bool,
    /// USB and other drives that can be unplugged. Listed, never recommended.
    pub external: bool,
    pub free_bytes: u64,
}

fn default_dir(data_dir: &Path) -> PathBuf {
    data_dir.join("models")
}

fn read_record(data_dir: &Path) -> Option<Value> {
    let text = std::fs::read_to_string(data_dir.join(RECORD)).ok()?;
    serde_json::from_str(&text).ok()
}

fn write_record(data_dir: &Path, record: &Value) -> Result<(), String> {
    let text = |error: std::io::Error| error.to_string();
    std::fs::create_dir_all(data_dir).map_err(text)?;
    let staged = data_dir.join(format!("{RECORD}.tmp"));
    std::fs::write(&staged, record.to_string()).map_err(text)?;
    std::fs::rename(&staged, data_dir.join(RECORD)).map_err(text)
}

fn saved_record(data_dir: &Path) -> Option<(PathBuf, bool)> {
    let value = read_record(data_dir)?;
    let path = PathBuf::from(value.get("path")?.as_str()?);
    let had_files = value
        .get("hadFiles")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    path.is_absolute().then_some((path, had_files))
}

fn saved(data_dir: &Path) -> Option<PathBuf> {
    saved_record(data_dir).map(|(path, _)| path)
}

/// Whether a choice was saved.
pub fn chosen(data_dir: &Path) -> bool {
    saved(data_dir).is_some()
}

/// The models folder for this run. A saved folder whose drive is gone falls back to the data folder, and the choice is
/// kept for when the drive returns.
pub fn resolve(data_dir: &Path) -> PathBuf {
    saved(data_dir)
        .filter(|dir| dir.is_dir())
        .unwrap_or_else(|| default_dir(data_dir))
}

/// Whether the saved folder is the one in use, which it is not while its drive is gone.
pub fn saved_is_present(data_dir: &Path) -> bool {
    saved(data_dir).is_some_and(|dir| dir.is_dir())
}

/// Whether the folder already holds something, so switching away would hide it.
/// Hidden files and the ones a file manager leaves behind do not count.
pub fn holds_models(dir: &Path) -> bool {
    std::fs::read_dir(dir).is_ok_and(|entries| {
        entries.flatten().any(|entry| {
            let name = entry.file_name().to_string_lossy().to_ascii_lowercase();
            !(name.starts_with('.') || name == "desktop.ini" || name == "thumbs.db")
        })
    })
}

/// Whether switching away from `current` is refused. A folder that already held files when picked
/// stays changeable until a download begins in it.
pub fn is_locked(data_dir: &Path, current: &Path) -> bool {
    let picked_with_files =
        saved_record(data_dir).is_some_and(|(path, had_files)| had_files && path == current);
    holds_models(current) && !picked_with_files
}

/// Locks a folder that already held files when picked, once a download begins in it.
pub fn mark_downloaded(data_dir: &Path) {
    let Some(mut record) = read_record(data_dir) else {
        return;
    };
    if record.get("hadFiles").and_then(Value::as_bool) != Some(true) {
        return;
    }
    if let Some(map) = record.as_object_mut() {
        map.remove("hadFiles");
    }
    let _ = write_record(data_dir, &record);
}

/// Creates the folder, proves it can be written to and saves the choice.
pub fn save(data_dir: &Path, dir: &Path) -> Result<(), String> {
    if !dir.is_absolute() {
        return Err("The models folder needs a full path".to_owned());
    }
    let text = |error: std::io::Error| error.to_string();
    // Saving the folder already in use again must not unlock it.
    let in_use = dir == resolve(data_dir);
    std::fs::create_dir_all(dir).map_err(text)?;
    let probe = dir.join(format!(".draggy-write-test-{}", std::process::id()));
    std::fs::File::create_new(&probe).map_err(text)?;
    std::fs::remove_file(&probe).map_err(text)?;
    let mut record = json!({ "path": dir.to_string_lossy() });
    let unlocked = if in_use {
        saved_record(data_dir).is_some_and(|(path, had_files)| had_files && path == dir)
    } else {
        holds_models(dir)
    };
    if unlocked {
        record["hadFiles"] = json!(true);
    }
    write_record(data_dir, &record)
}

/// The fastest internal drive with room. A second drive is preferred only when it has plenty of
/// room or more than the system drive.
pub fn recommend(candidates: &[Candidate]) -> Option<&Candidate> {
    let system_free = candidates
        .iter()
        .find(|candidate| candidate.system)
        .map_or(0, |candidate| candidate.free_bytes);
    let roomy = |candidate: &Candidate| {
        candidate.system
            || candidate.free_bytes >= PLENTY_FREE_BYTES
            || candidate.free_bytes > system_free
    };
    candidates
        .iter()
        .filter(|candidate| !candidate.external)
        .filter(|candidate| candidate.system || candidate.free_bytes >= MIN_FREE_BYTES)
        .max_by_key(|candidate| {
            (
                roomy(candidate),
                candidate.speed,
                !candidate.system,
                candidate.free_bytes,
            )
        })
}

/// The candidates as the renderer reads them.
pub fn to_json(candidates: &[Candidate]) -> Value {
    let recommended = recommend(candidates).map(|candidate| candidate.path.clone());
    candidates
        .iter()
        .map(|candidate| {
            json!({
                "path": candidate.path.to_string_lossy(),
                "speed": candidate.speed.name(),
                "system": candidate.system,
                "external": candidate.external,
                "freeBytes": candidate.free_bytes,
                "recommended": recommended.as_ref() == Some(&candidate.path),
            })
        })
        .collect()
}

/// The data folder's drive first, then every other drive that could hold models.
pub fn candidates(data_dir: &Path) -> Vec<Candidate> {
    platform::candidates(data_dir, default_dir(data_dir))
}

#[cfg(windows)]
mod platform {
    use std::ffi::c_void;
    use std::path::{Path, PathBuf};

    use windows_sys::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::Storage::FileSystem::{
        CreateFileW, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING,
    };
    use windows_sys::Win32::System::IO::DeviceIoControl;

    use super::{Candidate, Speed};
    use crate::models::drives;

    const IOCTL_STORAGE_QUERY_PROPERTY: u32 = 0x002D_1400;
    const DEVICE_PROPERTY: u32 = 0;
    const SEEK_PENALTY_PROPERTY: u32 = 7;
    const BUS_USB: u32 = 7;
    const BUS_NVME: u32 = 17;

    /// One storage property of a volume. Opening with no access rights needs no administrator.
    fn query(letter: char, property: u32, needed: u32) -> Option<[u8; 64]> {
        let path: Vec<u16> = format!("\\\\.\\{letter}:")
            .encode_utf16()
            .chain(Some(0))
            .collect();
        // SAFETY: `path` is NUL terminated and outlives the call; the null pointers are optional arguments.
        let handle = unsafe {
            CreateFileW(
                path.as_ptr(),
                0,
                FILE_SHARE_READ | FILE_SHARE_WRITE,
                std::ptr::null(),
                OPEN_EXISTING,
                0,
                std::ptr::null_mut(),
            )
        };
        if handle == INVALID_HANDLE_VALUE {
            return None;
        }
        // STORAGE_PROPERTY_QUERY: the property, a standard query (0) and one unused byte.
        let input: [u32; 3] = [property, 0, 0];
        let mut output = [0u8; 64];
        let mut returned = 0u32;
        // SAFETY: both buffers are live and passed with their own sizes; `handle` is open until CloseHandle below.
        let ok = unsafe {
            DeviceIoControl(
                handle,
                IOCTL_STORAGE_QUERY_PROPERTY,
                input.as_ptr().cast::<c_void>(),
                size_of_val(&input) as u32,
                output.as_mut_ptr().cast::<c_void>(),
                output.len() as u32,
                &mut returned,
                std::ptr::null_mut(),
            )
        };
        // SAFETY: `handle` came from CreateFileW and is closed once.
        unsafe { CloseHandle(handle) };
        (ok != 0 && returned >= needed).then_some(output)
    }

    /// The speed class and whether the drive sits on USB.
    fn probe(letter: char) -> (Speed, bool) {
        // STORAGE_DEVICE_DESCRIPTOR keeps the bus type at byte 28.
        let bus = query(letter, DEVICE_PROPERTY, 32)
            .map(|out| u32::from_le_bytes([out[28], out[29], out[30], out[31]]));
        // DEVICE_SEEK_PENALTY_DESCRIPTOR keeps its answer at byte 8.
        let seeks = query(letter, SEEK_PENALTY_PROPERTY, 9).map(|out| out[8] != 0);
        let speed = match (bus, seeks) {
            (Some(BUS_NVME), _) => Speed::Nvme,
            (_, Some(false)) => Speed::Ssd,
            (_, Some(true)) => Speed::Hdd,
            _ => Speed::Unknown,
        };
        (speed, bus == Some(BUS_USB))
    }

    fn letter_of(path: &Path) -> Option<char> {
        let text = path.to_string_lossy();
        let mut chars = text.chars();
        let letter = chars.next()?;
        (chars.next() == Some(':')).then(|| letter.to_ascii_uppercase())
    }

    pub fn candidates(data_dir: &Path, default: PathBuf) -> Vec<Candidate> {
        let home = letter_of(data_dir);
        let mut found = Vec::new();
        for drive in drives::drives() {
            let Some(letter) = letter_of(&drive.volume) else {
                continue;
            };
            let system = Some(letter) == home;
            if drive.removable && !system {
                continue;
            }
            let (speed, external) = probe(letter);
            let candidate = Candidate {
                path: if system {
                    default.clone()
                } else {
                    drive.volume.join("Draggy").join("models")
                },
                speed,
                system,
                external: external && !system,
                free_bytes: drive.free_bytes,
            };
            if system {
                found.insert(0, candidate);
            } else {
                found.push(candidate);
            }
        }
        found
    }
}

/// One line of `/proc/mounts` that a drive is behind.
#[cfg(any(test, target_os = "linux"))]
#[derive(Debug, PartialEq, Eq)]
struct Mount {
    device: String,
    point: PathBuf,
}

#[cfg(any(test, target_os = "linux"))]
fn parse_mounts(text: &str) -> Vec<Mount> {
    text.lines()
        .filter_map(|line| {
            let mut fields = line.split(' ');
            let device = fields.next()?;
            let point = fields.next()?;
            device.starts_with("/dev/").then(|| Mount {
                device: device.to_owned(),
                point: PathBuf::from(
                    point
                        .replace("\\040", " ")
                        .replace("\\011", "\t")
                        .replace("\\134", "\\"),
                ),
            })
        })
        .collect()
}

#[cfg(target_os = "linux")]
mod platform {
    use std::path::{Path, PathBuf};

    use super::{Candidate, Mount, Speed, parse_mounts};
    use crate::engines::sysinfo::volume_space;

    /// Where desktops and fstab entries put second drives.
    const PREFIXES: [&str; 3] = ["/mnt", "/media", "/run/media"];

    /// The disk behind a device node, from sysfs. A partition has no queue of its own, so its disk is the parent.
    fn probe(device: &str) -> (Speed, bool) {
        let node = std::fs::canonicalize(device).unwrap_or_else(|_| PathBuf::from(device));
        let Some(name) = node.file_name() else {
            return (Speed::Unknown, false);
        };
        let Ok(mut sys) = std::fs::canonicalize(Path::new("/sys/class/block").join(name)) else {
            return (Speed::Unknown, false);
        };
        if !sys.join("queue").is_dir() {
            sys.pop();
        }
        let flag = |file: &str| {
            std::fs::read_to_string(sys.join(file))
                .ok()
                .map(|text| text.trim() == "1")
        };
        let external = flag("removable") == Some(true) || sys.to_string_lossy().contains("/usb");
        let speed = match flag("queue/rotational") {
            Some(true) => Speed::Hdd,
            Some(false) if name.to_string_lossy().starts_with("nvme") => Speed::Nvme,
            Some(false) => Speed::Ssd,
            None => Speed::Unknown,
        };
        (speed, external)
    }

    fn mount_of<'a>(mounts: &'a [Mount], path: &Path) -> Option<&'a Mount> {
        mounts
            .iter()
            .filter(|mount| path.starts_with(&mount.point))
            .max_by_key(|mount| mount.point.as_os_str().len())
    }

    fn free(path: &Path) -> u64 {
        volume_space(&path.to_string_lossy()).map_or(0, |space| space.free_bytes)
    }

    pub fn candidates(data_dir: &Path, default: PathBuf) -> Vec<Candidate> {
        let mounts = parse_mounts(&std::fs::read_to_string("/proc/mounts").unwrap_or_default());
        let home = mount_of(&mounts, data_dir);
        let (speed, _) = home.map_or((Speed::Unknown, false), |mount| probe(&mount.device));
        let mut found = vec![Candidate {
            free_bytes: free(data_dir),
            path: default,
            speed,
            system: true,
            external: false,
        }];
        let mut seen: Vec<&str> = home
            .map(|mount| mount.device.as_str())
            .into_iter()
            .collect();
        for mount in &mounts {
            if !PREFIXES
                .iter()
                .any(|prefix| mount.point.starts_with(prefix))
                || seen.contains(&mount.device.as_str())
            {
                continue;
            }
            seen.push(&mount.device);
            let (speed, external) = probe(&mount.device);
            found.push(Candidate {
                path: mount.point.join("Draggy").join("models"),
                speed,
                system: false,
                external,
                free_bytes: free(&mount.point),
            });
        }
        found
    }
}

/// Speed and whether the disk is outside the Mac, from `diskutil info`.
#[cfg(any(test, target_os = "macos"))]
fn parse_diskutil(text: &str) -> (Speed, bool) {
    let field = |name: &str| {
        text.lines().find_map(|line| {
            let (key, value) = line.split_once(':')?;
            (key.trim() == name).then(|| value.trim().to_owned())
        })
    };
    let protocol = field("Protocol").unwrap_or_default();
    let speed = match field("Solid State").as_deref() {
        Some("Yes") if protocol.contains("PCI") || protocol.contains("Apple Fabric") => Speed::Nvme,
        Some("Yes") => Speed::Ssd,
        Some("No") => Speed::Hdd,
        _ => Speed::Unknown,
    };
    let external = field("Device Location").as_deref() == Some("External");
    (speed, external)
}

#[cfg(target_os = "macos")]
mod platform {
    use std::path::{Path, PathBuf};

    use draggy_tools::spawn::hidden_command;

    use super::{Candidate, Speed, parse_diskutil};
    use crate::engines::sysinfo::volume_space;

    fn probe(volume: &Path) -> (Speed, bool) {
        let args = [std::ffi::OsStr::new("info"), volume.as_os_str()];
        let output = hidden_command("/usr/sbin/diskutil", &args, |_| {})
            .as_std_mut()
            .output();
        output.map_or((Speed::Unknown, false), |out| {
            parse_diskutil(&String::from_utf8_lossy(&out.stdout))
        })
    }

    fn free(path: &Path) -> u64 {
        volume_space(&path.to_string_lossy()).map_or(0, |space| space.free_bytes)
    }

    pub fn candidates(data_dir: &Path, default: PathBuf) -> Vec<Candidate> {
        let (speed, _) = probe(Path::new("/"));
        let mut found = vec![Candidate {
            free_bytes: free(data_dir),
            path: default,
            speed,
            system: true,
            external: false,
        }];
        let Ok(volumes) = std::fs::read_dir("/Volumes") else {
            return found;
        };
        for entry in volumes.flatten() {
            // The system volume shows here as a link to `/`.
            if !entry.file_type().is_ok_and(|kind| kind.is_dir()) {
                continue;
            }
            let volume = entry.path();
            let (speed, external) = probe(&volume);
            found.push(Candidate {
                path: volume.join("Draggy").join("models"),
                speed,
                system: false,
                external,
                free_bytes: free(&volume),
            });
        }
        found
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn candidate(path: &str, speed: Speed, system: bool, free_gb: u64) -> Candidate {
        Candidate {
            path: PathBuf::from(path),
            speed,
            system,
            external: false,
            free_bytes: free_gb * 1_000_000_000,
        }
    }

    fn pick(candidates: &[Candidate]) -> &str {
        recommend(candidates)
            .and_then(|found| found.path.to_str())
            .unwrap_or_default()
    }

    #[test]
    fn a_second_drive_of_the_same_speed_beats_the_system_drive() {
        let drives = [
            candidate("system", Speed::Nvme, true, 900),
            candidate("second", Speed::Nvme, false, 100),
        ];
        assert_eq!(pick(&drives), "second");
    }

    #[test]
    fn a_tight_second_drive_does_not_beat_a_roomy_system_drive() {
        let tight = [
            candidate("system", Speed::Nvme, true, 900),
            candidate("second", Speed::Nvme, false, 25),
        ];
        assert_eq!(pick(&tight), "system");

        let faster_tight = [
            candidate("system", Speed::Ssd, true, 900),
            candidate("second", Speed::Nvme, false, 25),
        ];
        assert_eq!(pick(&faster_tight), "system");

        let roomier = [
            candidate("system", Speed::Nvme, true, 15),
            candidate("second", Speed::Nvme, false, 25),
        ];
        assert_eq!(pick(&roomier), "second");

        let mut external_system = candidate("system", Speed::Ssd, true, 900);
        external_system.external = true;
        assert_eq!(
            pick(&[external_system, candidate("second", Speed::Nvme, false, 25)]),
            "second"
        );
    }

    #[test]
    fn a_slower_second_drive_loses_to_the_system_drive() {
        let drives = [
            candidate("system", Speed::Nvme, true, 50),
            candidate("second", Speed::Hdd, false, 4000),
        ];
        assert_eq!(pick(&drives), "system");
    }

    #[test]
    fn full_and_external_drives_are_not_recommended() {
        let mut usb = candidate("usb", Speed::Nvme, false, 500);
        usb.external = true;
        let drives = [
            candidate("system", Speed::Ssd, true, 50),
            candidate("full", Speed::Nvme, false, 5),
            usb,
        ];
        assert_eq!(pick(&drives), "system");
    }

    #[test]
    fn a_saved_folder_is_used_until_it_disappears() {
        let data = tempfile::tempdir().expect("dir");
        let other = tempfile::tempdir().expect("dir");
        let picked = other.path().join("models");
        assert_eq!(resolve(data.path()), data.path().join("models"));
        assert!(save(data.path(), Path::new("relative")).is_err());
        save(data.path(), &picked).expect("saved");
        assert_eq!(resolve(data.path()), picked);
        std::fs::write(picked.join(".DS_Store"), b"").expect("written");
        assert!(!holds_models(&picked));
        std::fs::remove_file(picked.join(".DS_Store")).expect("removed");
        std::fs::remove_dir(&picked).expect("removed");
        assert_eq!(resolve(data.path()), data.path().join("models"));
        assert!(chosen(data.path()));
    }

    #[test]
    fn a_folder_with_existing_files_stays_changeable_until_a_download_starts() {
        let data = tempfile::tempdir().expect("dir");
        let existing = tempfile::tempdir().expect("dir");
        let empty = tempfile::tempdir().expect("dir");
        let comfy = existing.path().join("models");
        std::fs::create_dir_all(&comfy).expect("dir");
        std::fs::write(comfy.join("other.safetensors"), b"x").expect("written");

        // An existing folder before any choice stays locked.
        assert!(is_locked(data.path(), &comfy));

        // Picking a folder that already holds files stays changeable until a download starts.
        save(data.path(), &comfy).expect("saved");
        assert!(!is_locked(data.path(), &comfy));

        // Switching away to an empty folder clears the flag.
        let clean = empty.path().join("models");
        save(data.path(), &clean).expect("saved");
        assert!(!is_locked(data.path(), &clean));

        // Picking it again and starting a download locks it.
        save(data.path(), &comfy).expect("saved");
        assert!(!is_locked(data.path(), &comfy));
        mark_downloaded(data.path());
        assert!(is_locked(data.path(), &comfy));
    }

    #[test]
    fn saving_the_folder_in_use_again_keeps_it_locked() {
        let data = tempfile::tempdir().expect("dir");
        let existing = tempfile::tempdir().expect("dir");
        let picked = existing.path().join("models");
        save(data.path(), &picked).expect("saved");
        std::fs::write(picked.join("model.gguf"), b"x").expect("written");
        assert!(is_locked(data.path(), &picked));
        save(data.path(), &picked).expect("saved");
        assert!(is_locked(data.path(), &picked));
    }

    #[test]
    fn mounts_and_diskutil_are_read() {
        let mounts =
            parse_mounts("tmpfs /tmp tmpfs rw 0 0\n/dev/sdb1 /mnt/big\\040disk ext4 rw 0 0\n");
        assert_eq!(mounts.len(), 1);
        assert_eq!(mounts[0].point, PathBuf::from("/mnt/big disk"));
        let text =
            "   Protocol:  Apple Fabric\n   Solid State:  Yes\n   Device Location:  Internal\n";
        assert_eq!(parse_diskutil(text), (Speed::Nvme, false));
        let usb = "Protocol: USB\nSolid State: No\nDevice Location: External\n";
        assert_eq!(parse_diskutil(usb), (Speed::Hdd, true));
    }
}
