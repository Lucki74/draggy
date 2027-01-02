//! Reads files of a project, where a link, a pipe or any size can wait at a name that promises a small file.

use std::fs::{self, File, Metadata};
use std::io::{self, ErrorKind, Read};
use std::path::{Component, Path};

/// The file's bytes. Fails for a link and for anything but a file, and with `FileTooLarge` above `most` bytes.
pub fn read(path: &Path, most: u64) -> io::Result<Vec<u8>> {
    let (Some(folder), Some(name)) = (path.parent(), path.file_name()) else {
        return Err(not_a_file());
    };
    read_below(folder, Path::new(name), most)
}

/// As `read`, for the file `name` below `root`. Fails too where a folder on the way is a link, also one that a program
/// puts there while the file is being opened.
pub fn read_below(root: &Path, name: &Path, most: u64) -> io::Result<Vec<u8>> {
    let file = open_below(root, name)?;
    if !file.metadata()?.is_file() {
        return Err(not_a_file());
    }
    // One byte more than allowed tells a longer file, whatever size it had when it was opened.
    let mut bytes = Vec::new();
    file.take(most + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > most {
        return Err(ErrorKind::FileTooLarge.into());
    }
    Ok(bytes)
}

/// Opens each folder from the one before it, so a name is never looked up a second time.
#[cfg(unix)]
fn open_below(root: &Path, name: &Path) -> io::Result<File> {
    use nix::fcntl::{OFlag, open, openat};
    use nix::sys::stat::Mode;

    let folder = OFlag::O_RDONLY | OFlag::O_CLOEXEC | OFlag::O_DIRECTORY;
    let mut at = open(root, folder, Mode::empty())?;
    let mut parts = name.components().peekable();
    while let Some(part) = parts.next() {
        let Component::Normal(part) = part else {
            break;
        };
        if parts.peek().is_some() {
            at = openat(&at, part, folder | OFlag::O_NOFOLLOW, Mode::empty())?;
            continue;
        }
        // Never waits for a pipe's other end.
        let file = OFlag::O_RDONLY | OFlag::O_CLOEXEC | OFlag::O_NOFOLLOW | OFlag::O_NONBLOCK;
        return Ok(openat(&at, part, file, Mode::empty())?.into());
    }
    Err(not_a_file())
}

/// Opens the file as any program does, because Windows gives the content of a deduplicated one only then. Afterwards
/// asks the open file where it lies, because a folder may have become a link after it was looked at.
#[cfg(windows)]
fn open_below(root: &Path, name: &Path) -> io::Result<File> {
    use filepath::FilePath;
    use std::os::windows::fs::OpenOptionsExt;

    // Without it Windows opens no folder.
    const FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x0200_0000;
    if !checked(root, name)?.is_file() {
        return Err(not_a_file());
    }
    let folder = fs::OpenOptions::new()
        .read(true)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
        .open(root)?;
    let file = File::open(root.join(name))?;
    // Git writes `/` between folders, and Windows answers with `\`.
    let name: std::path::PathBuf = name.components().collect();
    let (there, expected) = (file.path()?, folder.path()?.join(name));
    // Windows finds a file whatever case its name is written in.
    if there.to_string_lossy().to_lowercase() != expected.to_string_lossy().to_lowercase() {
        return Err(is_a_link());
    }
    Ok(file)
}

fn not_a_file() -> io::Error {
    io::Error::other("is not a file")
}

fn is_a_link() -> io::Error {
    io::Error::other("is a link or lies below one")
}

/// What lies at `name` below `root`. None where nothing does, and where the name or a folder on the way is a link.
/// To read the file, use `read_below`: what is true here may have changed by then.
pub fn below(root: &Path, name: &Path) -> Option<Metadata> {
    checked(root, name).ok()
}

fn checked(root: &Path, name: &Path) -> io::Result<Metadata> {
    let mut path = root.to_path_buf();
    let mut last = None;
    for part in name.components() {
        let Component::Normal(part) = part else {
            return Err(not_a_file());
        };
        path.push(part);
        let meta = fs::symlink_metadata(&path)?;
        if meta.is_symlink() {
            return Err(is_a_link());
        }
        last = Some(meta);
    }
    last.ok_or_else(not_a_file)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_is_read_up_to_its_limit() {
        let dir = tempfile::tempdir().expect("a folder");
        let file = dir.path().join("a");
        fs::write(&file, "four").expect("a file");
        assert_eq!(read(&file, 4).expect("the file"), b"four");
        let kind = |path: &Path, most| read(path, most).expect_err("not read").kind();
        assert_eq!(kind(&file, 3), ErrorKind::FileTooLarge);
        assert_eq!(kind(&dir.path().join("none"), 4), ErrorKind::NotFound);
        assert!(read(dir.path(), 4).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn a_link_and_a_pipe_are_not_read() {
        let dir = tempfile::tempdir().expect("a folder");
        let (file, link, pipe) = (
            dir.path().join("a"),
            dir.path().join("link"),
            dir.path().join("pipe"),
        );
        fs::write(&file, "four").expect("a file");
        std::os::unix::fs::symlink(&file, &link).expect("a link");
        let made = crate::spawn::output_blocking("mkfifo", &[pipe.to_string_lossy().into_owned()]);
        assert!(made.expect("mkfifo starts").status.success());
        assert!(read(&link, 4).is_err());
        assert!(read(&pipe, 4).is_err());
    }

    #[cfg(windows)]
    #[test]
    fn a_link_is_not_read() {
        let dir = tempfile::tempdir().expect("a folder");
        let (file, link) = (dir.path().join("a"), dir.path().join("link"));
        fs::write(&file, "four").expect("a file");
        // Windows lets only some accounts make one.
        if std::os::windows::fs::symlink_file(&file, &link).is_ok() {
            assert!(read(&link, 4).is_err());
        }
    }

    /// Compares without the check that comes first, which would refuse the link by itself.
    #[cfg(windows)]
    #[test]
    fn an_open_file_tells_where_it_lies() {
        use filepath::FilePath;
        let dir = tempfile::tempdir().expect("a folder");
        fs::create_dir(dir.path().join("a")).expect("a folder");
        fs::write(dir.path().join("a/file"), "four").expect("a file");
        crate::same_disk::link_folder(&dir.path().join("link"), &dir.path().join("a"));
        let place = |name: &str| File::open(dir.path().join(name)).expect("opens").path();
        let place = |name: &str| place(name).expect("a place");
        assert!(place("link/file").ends_with("a/file"));
        assert_eq!(place("link/file"), place("a/file"));
    }

    #[test]
    fn nothing_is_found_below_a_link() {
        let dir = tempfile::tempdir().expect("a folder");
        let root = dir.path().join("project");
        fs::create_dir_all(root.join("a")).expect("a folder");
        fs::write(root.join("a/file"), "four").expect("a file");
        crate::same_disk::link_folder(&root.join("link"), &root.join("a"));
        let len = |name: &str| below(&root, Path::new(name)).map(|meta| meta.len());
        assert_eq!(len("a/file"), Some(4));
        let read = |name: &str| read_below(&root, Path::new(name), 4).ok();
        assert_eq!(read("a/file").as_deref(), Some(b"four".as_slice()));
        for name in ["link", "link/file", "a/none", "../project/a/file", ""] {
            assert_eq!(len(name), None, "{name}");
            assert_eq!(read(name), None, "{name}");
        }
    }
}
