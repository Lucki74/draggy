//! Finds the folder of a repository from its files, as git does.

use std::fs;
use std::io::{self, ErrorKind};
use std::path::{Path, PathBuf};

use crate::plain_file;
use crate::same_disk::resolve;

/// For a file that holds one path. No system takes one this long.
const MAX_POINTER: u64 = 64 * 1024;

/// The repository of the folder `dir`: its `.git`, or the folder that a worktree's or a submodule's `.git` file names.
pub fn of(dir: &Path) -> io::Result<PathBuf> {
    let git = resolve(dir, Path::new(".git"))?;
    if fs::symlink_metadata(&git)?.is_file() {
        named(dir, &git)
    } else {
        Ok(dir.join(".git"))
    }
}

/// The folder that the `.git` file `pointer` of `dir` names.
pub fn named(dir: &Path, pointer: &Path) -> io::Result<PathBuf> {
    let text = text(pointer)?;
    let named = text
        .strip_prefix("gitdir:")
        .ok_or_else(|| io::Error::new(ErrorKind::InvalidData, "has no gitdir line"))?;
    // On Windows the system also writes the names in full.
    resolve(dir, Path::new(named.trim()))?.canonicalize()
}

/// The folder a worktree's repository shares with the others: the one its `commondir` names, or `git` itself.
pub fn common(git: &Path) -> io::Result<PathBuf> {
    let file = match resolve(git, Path::new("commondir")) {
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(git.to_path_buf()),
        file => file?,
    };
    resolve(git, Path::new(text(&file)?.trim()))?.canonicalize()
}

fn text(file: &Path) -> io::Result<String> {
    let bytes = plain_file::read(file, MAX_POINTER)?;
    String::from_utf8(bytes).map_err(|error| io::Error::new(ErrorKind::InvalidData, error))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pointer_is_read_up_to_its_limit() {
        let dir = tempfile::tempdir().expect("a folder");
        let (dir, file) = (dir.path(), dir.path().join(".git"));
        fs::create_dir(dir.join("main")).expect("a folder");
        let main = dir.join("main").canonicalize().expect("the folder");
        fs::write(&file, "gitdir: main\n").expect("a file");
        assert_eq!(of(dir).expect("a repository"), main);
        let long = format!("gitdir: main{}", " ".repeat(MAX_POINTER as usize));
        fs::write(&file, long).expect("a file");
        let error = of(dir).expect_err("too long");
        assert!(crate::same_disk::is_refused(&error), "{error}");
    }
}
