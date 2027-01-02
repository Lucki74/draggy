//! The project's files on this computer: what is there, and writing and removing without following a link.

use std::collections::BTreeMap;
use std::ffi::OsStr;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::SystemTime;

use sha2::{Digest, Sha256};

use super::SyncHook;
use super::listing::{Name, folders_above};

/// Never copied: git stays on this computer, where the git guard watches it.
const SKIPPED: &str = ".git";

static NEXT_BESIDE: AtomicU32 = AtomicU32::new(0);

/// A file as it was when the two copies last agreed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Stamp {
    pub(super) len: u64,
    modified: Option<SystemTime>,
    mode: u32,
}

impl Stamp {
    /// Whether the content is as it was; a new mode alone is no edit.
    pub(super) fn same_content(&self, other: &Self) -> bool {
        (self.len, self.modified) == (other.len, other.modified)
    }
}

#[derive(Debug, Default)]
pub(super) struct Local {
    pub(super) files: BTreeMap<Name, Stamp>,
    /// Each folder, and whether it holds nothing at all.
    pub(super) folders: BTreeMap<Name, bool>,
    /// Folders that could not be read, so what is missing below them is not known to be gone.
    unread: Vec<Name>,
}

impl Local {
    pub(super) fn unknown(&self, name: &[u8]) -> bool {
        folders_above(name).any(|folder| self.unread.iter().any(|unread| unread == folder))
    }
}

/// Every file and folder of `root` but its git. Links are skipped.
pub(super) fn scan(root: &Path) -> io::Result<Local> {
    let mut local = Local::default();
    let mut pending = vec![(PathBuf::new(), Name::new())];
    while let Some((folder, folder_name)) = pending.pop() {
        let entries = match fs::read_dir(root.join(&folder)) {
            Ok(entries) => entries,
            Err(error) if folder_name.is_empty() => return Err(error),
            Err(_) => {
                local.unread.push(folder_name);
                continue;
            }
        };
        let mut empty = true;
        for entry in entries.flatten() {
            empty = false;
            let part = entry.file_name();
            if folder_name.is_empty() && part.eq_ignore_ascii_case(SKIPPED) {
                continue;
            }
            let (Ok(kind), Some(bytes)) = (entry.file_type(), bytes_of(&part)) else {
                continue;
            };
            let mut name = folder_name.clone();
            if !name.is_empty() {
                name.push(b'/');
            }
            name.extend_from_slice(bytes);
            if kind.is_dir() {
                pending.push((folder.join(&part), name));
            } else if kind.is_file()
                && let Some(stamp) = stamp(&entry.path())
            {
                local.files.insert(name, stamp);
            }
        }
        if !folder_name.is_empty() {
            local.folders.insert(folder_name, empty);
        }
    }
    Ok(local)
}

pub(super) fn stamp(path: &Path) -> Option<Stamp> {
    let meta = fs::symlink_metadata(path).ok()?;
    meta.is_file().then(|| Stamp {
        len: meta.len(),
        modified: meta.modified().ok(),
        mode: mode_of(&meta),
    })
}

#[cfg(unix)]
fn mode_of(meta: &fs::Metadata) -> u32 {
    use std::os::unix::fs::PermissionsExt;
    meta.permissions().mode() & 0o777
}

/// Windows has no such mode, so none ever changes.
#[cfg(not(unix))]
fn mode_of(_meta: &fs::Metadata) -> u32 {
    0
}

#[cfg(unix)]
fn bytes_of(part: &OsStr) -> Option<&[u8]> {
    use std::os::unix::ffi::OsStrExt;
    Some(part.as_bytes())
}

#[cfg(not(unix))]
fn bytes_of(part: &OsStr) -> Option<&[u8]> {
    part.to_str().map(str::as_bytes)
}

#[cfg(unix)]
fn part_of(bytes: &[u8]) -> Option<&OsStr> {
    use std::os::unix::ffi::OsStrExt;
    Some(OsStr::from_bytes(bytes))
}

/// Windows reads some characters as a drive, a stream or a folder, drops a dot or a space at the end, and takes some
/// names for a device.
#[cfg(not(unix))]
fn part_of(bytes: &[u8]) -> Option<&OsStr> {
    let text = std::str::from_utf8(bytes).ok()?;
    let plain = !is_device(text)
        && !text.ends_with(['.', ' '])
        && !text
            .chars()
            .any(|letter| letter.is_control() || r#"<>:"\|?*"#.contains(letter));
    plain.then(|| OsStr::new(text))
}

/// Whether Windows takes `part` for a device such as the console, whatever its ending and case.
#[cfg(any(not(unix), test))]
fn is_device(part: &str) -> bool {
    let stem = part.split('.').next().unwrap_or_default();
    let stem = stem.trim_end_matches(' ').to_ascii_uppercase();
    let numbered = stem
        .strip_prefix("COM")
        .or_else(|| stem.strip_prefix("LPT"))
        .is_some_and(|number| {
            let mut letters = number.chars();
            matches!(letters.next(), Some('1'..='9' | '¹' | '²' | '³')) && letters.next().is_none()
        });
    numbered || ["CON", "PRN", "AUX", "NUL", "CONIN$", "CONOUT$"].contains(&stem.as_str())
}

/// Whether the host's `name` is the project's git, which is left out of the listing by its usual spelling only.
pub(super) fn is_git(name: &[u8]) -> bool {
    let first = name.split(|&byte| byte == b'/').next().unwrap_or_default();
    first.eq_ignore_ascii_case(SKIPPED.as_bytes())
        || (cfg!(windows) && first.eq_ignore_ascii_case(b"git~1"))
}

/// `name` below `root`. None for one this computer cannot hold or that would lead out of the folder.
pub(super) fn path_in(root: &Path, name: &[u8]) -> Option<PathBuf> {
    let mut path = root.to_path_buf();
    for part in name.split(|&byte| byte == b'/') {
        if part.is_empty() || part == b"." || part == b".." {
            return None;
        }
        path.push(part_of(part)?);
    }
    Some(path)
}

/// What stands where `name` should go.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Spot {
    Free,
    File(Stamp),
    /// A link or a folder, or a link or a file where a folder of the path should be.
    Taken,
}

pub(super) fn spot(root: &Path, name: &[u8]) -> Spot {
    for folder in folders_above(name) {
        let Some(path) = path_in(root, folder) else {
            return Spot::Taken;
        };
        if fs::symlink_metadata(path).is_ok_and(|meta| !meta.is_dir()) {
            return Spot::Taken;
        }
    }
    let Some(path) = path_in(root, name) else {
        return Spot::Taken;
    };
    match (stamp(&path), fs::symlink_metadata(&path)) {
        (Some(stamp), _) => Spot::File(stamp),
        (None, Err(error)) if error.kind() == io::ErrorKind::NotFound => Spot::Free,
        _ => Spot::Taken,
    }
}

/// Whether `name` is a folder here, reached through no link.
pub(super) fn is_folder(root: &Path, name: &[u8]) -> bool {
    spot(root, name) == Spot::Taken
        && [name].into_iter().chain(folders_above(name)).all(|part| {
            path_in(root, part)
                .and_then(|path| fs::symlink_metadata(path).ok())
                .is_some_and(|meta| meta.is_dir())
        })
}

pub(super) fn digest(path: &Path) -> Option<[u8; 32]> {
    fs::read(path)
        .ok()
        .map(|bytes| Sha256::digest(bytes).into())
}

pub(super) fn same_bytes(one: &Path, other: &Path) -> bool {
    matches!((fs::read(one), fs::read(other)), (Ok(one), Ok(other)) if one == other)
}

/// Copies `staged` over `target` through a file beside it, so a full disk never leaves half a file. `mode` is what the
/// host set; without one an existing file keeps its own.
pub(super) fn place(staged: &Path, target: &Path, mode: Option<u32>) -> io::Result<()> {
    if let Some(parent) = target.parent() {
        fs::create_dir_all(parent)?;
    }
    let mut beside = std::ffi::OsString::from(".");
    beside.push(target.file_name().unwrap_or_default());
    beside.push(format!(
        ".draggy-{}-{}.tmp",
        crate::spawn::current_pid(),
        NEXT_BESIDE.fetch_add(1, Ordering::Relaxed)
    ));
    let beside = target.with_file_name(beside);
    let placed = fs::copy(staged, &beside).and_then(|_| {
        if let Ok(meta) = fs::metadata(target) {
            fs::set_permissions(&beside, meta.permissions())?;
        }
        if let Some(mode) = mode {
            set_mode(&beside, mode)?;
        }
        replace(&beside, target)
    });
    if placed.is_err() {
        let _ = fs::remove_file(&beside);
    }
    placed
}

#[cfg(not(windows))]
fn replace(beside: &Path, target: &Path) -> io::Result<()> {
    fs::rename(beside, target)
}

/// Windows renames nothing over a read-only file, so that mark is taken off for the moment.
#[cfg(windows)]
#[allow(clippy::permissions_set_readonly_false)]
fn replace(beside: &Path, target: &Path) -> io::Result<()> {
    let marked = fs::metadata(target).map(|meta| meta.permissions());
    let Some(marked) = marked.ok().filter(|marked| marked.readonly()) else {
        return fs::rename(beside, target);
    };
    let mut open = marked.clone();
    open.set_readonly(false);
    fs::set_permissions(beside, open.clone())?;
    fs::set_permissions(target, open)?;
    let placed = fs::rename(beside, target);
    let restored = fs::set_permissions(target, marked);
    placed.and(restored)
}

#[cfg(unix)]
pub(super) fn set_mode(path: &Path, mode: u32) -> io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(path, fs::Permissions::from_mode(mode))
}

#[cfg(not(unix))]
pub(super) fn set_mode(_path: &Path, _mode: u32) -> io::Result<()> {
    Ok(())
}

/// Tells the hook about each change here, with the bytes before it, so Undo can take it back.
pub(super) struct Recorder<'a> {
    pub(super) project: &'a Path,
    pub(super) hook: Option<&'a SyncHook>,
}

impl Recorder<'_> {
    /// The bytes a change is about to replace. An error keeps the caller from changing what could not be undone.
    pub(super) fn before(&self, path: &Path) -> io::Result<Option<Vec<u8>>> {
        if self.hook.is_none() {
            return Ok(None);
        }
        match fs::read(path) {
            Ok(bytes) => Ok(Some(bytes)),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(error),
        }
    }

    pub(super) fn changed(&self, path: &Path, before: Option<&[u8]>, after: Option<&[u8]>) {
        if let Some(hook) = self.hook
            && before != after
        {
            (hook.0)(self.project, path, before, after);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_scan_skips_git_and_names_files_with_slashes() {
        let dir = tempfile::tempdir().expect("temp dir");
        fs::create_dir_all(dir.path().join(".git")).expect("git");
        fs::write(dir.path().join(".git").join("HEAD"), "x").expect("head");
        fs::create_dir_all(dir.path().join("src").join("deep")).expect("src");
        fs::create_dir_all(dir.path().join("empty")).expect("empty");
        fs::write(dir.path().join("src").join("deep").join("a.rs"), "a").expect("a");
        let local = scan(dir.path()).expect("reads");
        assert_eq!(local.files.keys().collect::<Vec<_>>(), [b"src/deep/a.rs"]);
        let folders: Vec<(&[u8], bool)> = local
            .folders
            .iter()
            .map(|(name, empty)| (name.as_slice(), *empty))
            .collect();
        assert_eq!(
            folders,
            [(&b"empty"[..], true), (b"src", false), (b"src/deep", false)]
        );
        assert!(scan(&dir.path().join("missing")).is_err());
    }

    #[test]
    fn a_name_that_leads_out_of_the_project_has_no_path() {
        let root = Path::new("/p");
        for bad in ["../a", "a/../../b", "/etc/passwd", "a//b", "./a", ""] {
            assert_eq!(path_in(root, bad.as_bytes()), None, "{bad}");
        }
        assert_eq!(path_in(root, b"a/b"), Some(root.join("a").join("b")));
        assert!(is_git(b".git/config") && is_git(b".GIT") && !is_git(b"a/.git"));
    }

    #[test]
    fn a_name_windows_takes_for_a_device_is_known() {
        for device in [
            "con",
            "NUL",
            "aux.rs",
            "Com1",
            "lpt9.tar.gz",
            "prn .txt",
            "COM¹",
        ] {
            assert!(is_device(device), "{device}");
        }
        for file in [
            "console", "com", "com0", "com10", "null", "a.con", "lpt.txt", "",
        ] {
            assert!(!is_device(file), "{file}");
        }
    }

    #[test]
    fn a_read_only_file_is_replaced_and_stays_read_only() {
        let dir = tempfile::tempdir().expect("temp dir");
        let (staged, target) = (dir.path().join("new"), dir.path().join("a.txt"));
        fs::write(&staged, "new").expect("write");
        fs::write(&target, "old").expect("write");
        let mut locked = fs::metadata(&target).expect("meta").permissions();
        locked.set_readonly(true);
        fs::set_permissions(&target, locked).expect("lock");
        place(&staged, &target, None).expect("replaces");
        assert_eq!(fs::read_to_string(&target).expect("read"), "new");
        let meta = fs::metadata(&target).expect("meta");
        assert!(meta.permissions().readonly());
        assert_eq!(fs::read_dir(dir.path()).expect("folder").count(), 2);
    }

    #[test]
    fn a_file_that_cannot_be_placed_leaves_the_old_one_whole() {
        let dir = tempfile::tempdir().expect("temp dir");
        let target = dir.path().join("a.txt");
        fs::write(&target, "old").expect("write");
        assert!(place(&dir.path().join("missing"), &target, None).is_err());
        assert_eq!(fs::read_to_string(&target).expect("read"), "old");
        assert_eq!(fs::read_dir(dir.path()).expect("folder").count(), 1);
    }
}
