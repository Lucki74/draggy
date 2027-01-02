//! Reads files of a project, where a link, a pipe or any size can wait at a name that promises a small file.

use std::fs::{self, Metadata, OpenOptions};
use std::io::{self, ErrorKind, Read};
use std::path::{Component, Path};

/// The file's bytes. Fails for a link and for anything but a file, and with `FileTooLarge` above `most` bytes.
pub fn read(path: &Path, most: u64) -> io::Result<Vec<u8>> {
    let mut options = OpenOptions::new();
    options.read(true);
    // Opens the link itself and not what it names, and never waits for a pipe's other end.
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(nix::libc::O_NOFOLLOW | nix::libc::O_NONBLOCK);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
        options.custom_flags(FILE_FLAG_OPEN_REPARSE_POINT);
    }
    let file = options.open(path)?;
    if !file.metadata()?.is_file() {
        return Err(io::Error::other("is not a file"));
    }
    // One byte more than allowed tells a longer file, whatever size it had when it was opened.
    let mut bytes = Vec::new();
    file.take(most + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > most {
        return Err(ErrorKind::FileTooLarge.into());
    }
    Ok(bytes)
}

/// What lies at `name` below `root`. None where nothing does, and where the name or a folder on the way is a link.
pub fn below(root: &Path, name: &Path) -> Option<Metadata> {
    let mut path = root.to_path_buf();
    let mut last = None;
    for part in name.components() {
        let Component::Normal(part) = part else {
            return None;
        };
        path.push(part);
        let meta = fs::symlink_metadata(&path).ok()?;
        if meta.is_symlink() {
            return None;
        }
        last = Some(meta);
    }
    last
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

    #[test]
    fn nothing_is_found_below_a_link() {
        let dir = tempfile::tempdir().expect("a folder");
        let root = dir.path().join("project");
        fs::create_dir_all(root.join("a")).expect("a folder");
        fs::write(root.join("a/file"), "four").expect("a file");
        crate::same_disk::link_folder(&root.join("link"), &root.join("a"));
        let len = |name: &str| below(&root, Path::new(name)).map(|meta| meta.len());
        assert_eq!(len("a/file"), Some(4));
        for name in ["link", "link/file", "a/none", "../project/a/file", ""] {
            assert_eq!(len(name), None, "{name}");
        }
    }
}
