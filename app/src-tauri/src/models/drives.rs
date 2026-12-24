//! The drives a model may be written to. Only fixed and removable drives are listed; the planner refuses removable ones.

use std::path::{Path, PathBuf};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Drive {
    pub volume: PathBuf,
    pub free_bytes: u64,
    pub removable: bool,
}

#[cfg(windows)]
const DRIVE_REMOVABLE: u32 = 2;
#[cfg(windows)]
const DRIVE_FIXED: u32 = 3;

/// Every mounted fixed or removable drive with its free space. Network, optical and RAM drives are left out.
#[cfg(windows)]
pub fn drives() -> Vec<Drive> {
    use windows_sys::Win32::Storage::FileSystem::{
        GetDiskFreeSpaceExW, GetDriveTypeW, GetLogicalDrives,
    };

    // SAFETY: GetLogicalDrives takes no pointers and only reads the drive bitmask.
    let mask = unsafe { GetLogicalDrives() };
    let mut found = Vec::new();
    for bit in 0..26u32 {
        if mask & (1 << bit) == 0 {
            continue;
        }
        let letter = char::from(b'A' + bit as u8);
        let root: Vec<u16> = format!("{letter}:\\")
            .encode_utf16()
            .chain(Some(0))
            .collect();
        // SAFETY: `root` is NUL terminated and outlives the call.
        let kind = unsafe { GetDriveTypeW(root.as_ptr()) };
        let removable = match kind {
            DRIVE_FIXED => false,
            DRIVE_REMOVABLE => true,
            _ => continue,
        };
        let mut free: u64 = 0;
        // SAFETY: `root` is NUL terminated; `free` is a live u64 and the other out pointers are allowed to be null.
        let ok = unsafe {
            GetDiskFreeSpaceExW(
                root.as_ptr(),
                &mut free,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
            )
        };
        if ok == 0 {
            continue;
        }
        found.push(Drive {
            volume: PathBuf::from(format!("{letter}:\\")),
            free_bytes: free,
            removable,
        });
    }
    found
}

/// The home folder's volume, so models land under `~/Draggy/models`.
#[cfg(not(windows))]
pub fn drives() -> Vec<Drive> {
    let Some(home) = std::env::var_os("HOME").map(PathBuf::from) else {
        return Vec::new();
    };
    let Some(space) = crate::engines::sysinfo::volume_space(&home.to_string_lossy()) else {
        return Vec::new();
    };
    vec![Drive {
        volume: home,
        free_bytes: space.free_bytes,
        removable: false,
    }]
}

/// The volume root for a chosen models folder. A standard `.../Draggy/models` path maps back to
/// its parent so `default_dir` lands inside it again.
#[cfg(any(test, not(windows)))]
pub fn volume_for(preferred: &Path) -> PathBuf {
    if preferred.file_name().is_some_and(|name| name == "models")
        && let Some(parent) = preferred.parent()
        && parent.file_name().is_some_and(|name| name == "Draggy")
        && let Some(root) = parent.parent()
    {
        return root.to_path_buf();
    }
    preferred.to_path_buf()
}

/// Adds `preferred`'s volume when `drives` does not already hold it (non-Windows `drives()` only
/// lists the home folder).
#[cfg(any(test, not(windows)))]
pub fn with_folder(mut drives: Vec<Drive>, preferred: &Path, free_bytes: u64) -> Vec<Drive> {
    if !drives
        .iter()
        .any(|drive| preferred.starts_with(&drive.volume))
    {
        drives.push(Drive {
            volume: volume_for(preferred),
            free_bytes,
            removable: false,
        });
    }
    drives
}

/// Every drive plus the chosen folder's volume when `drives()` leaves it out (Linux/macOS).
pub fn drives_for(preferred: &Path) -> Vec<Drive> {
    let found = drives();
    #[cfg(windows)]
    {
        let _ = preferred;
        found
    }
    #[cfg(not(windows))]
    {
        if found
            .iter()
            .any(|drive| preferred.starts_with(&drive.volume))
        {
            return found;
        }
        let Some(space) = crate::engines::sysinfo::volume_space(&preferred.to_string_lossy())
        else {
            return found;
        };
        with_folder(found, preferred, space.free_bytes)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::large_store::{
        PARTIAL_MARKER, RepoFile, Target, default_dir, plan_preferring,
    };

    fn repo_file(size: u64) -> RepoFile {
        RepoFile {
            path: "model.bin".to_owned(),
            size,
            sha256: None,
        }
    }

    #[test]
    fn a_chosen_folder_outside_home_is_added_and_planned() {
        let home = tempfile::tempdir().expect("home");
        let second = tempfile::tempdir().expect("second");
        let chosen = second.path().join("Draggy").join("models");
        let drives = with_folder(
            vec![Drive {
                volume: home.path().to_path_buf(),
                free_bytes: 500,
                removable: false,
            }],
            &chosen,
            2000,
        );
        assert_eq!(drives.len(), 2);
        assert_eq!(drives[1].volume, second.path());

        let files = [repo_file(1000)];
        assert_eq!(
            plan_preferring("acme/big", &files, &drives, &chosen),
            Target::Found {
                volume: second.path().to_path_buf(),
                need_bytes: 1100,
                resume: false,
            }
        );

        let dir = default_dir(second.path(), "acme/big");
        std::fs::create_dir_all(&dir).expect("dir");
        std::fs::write(dir.join(PARTIAL_MARKER), "{}").expect("marker");
        std::fs::write(dir.join("model.bin.partial"), vec![0u8; 400]).expect("partial");
        assert_eq!(
            plan_preferring("acme/big", &files, &drives, &chosen),
            Target::Found {
                volume: second.path().to_path_buf(),
                need_bytes: 660,
                resume: true,
            }
        );

        let custom = second.path().join("ComfyUI").join("models");
        assert_eq!(volume_for(&custom), custom);
        assert_eq!(
            default_dir(&volume_for(&custom), "acme/big"),
            custom.join("acme--big")
        );
    }

    #[test]
    fn a_folder_under_home_is_not_added_twice() {
        let home = PathBuf::from("/home/user");
        let chosen = home.join("Draggy").join("models");
        let drives = with_folder(
            vec![Drive {
                volume: home,
                free_bytes: 500,
                removable: false,
            }],
            &chosen,
            2000,
        );
        assert_eq!(drives.len(), 1);
    }
}
