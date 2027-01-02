//! Which files are exactly as git last wrote or recorded them. Read from the repository's index, without starting git:
//! a folder the sandbox had gets no git on this computer, and that is where a clone in a chat lands.

use std::collections::HashMap;
use std::fs::{self, Metadata};
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::UNIX_EPOCH;

use crate::{git_folder, plain_file};

/// Far above any real repository. A sandbox may have written these files, so no size in them is trusted.
const MAX_BYTES: usize = 64 * 1024 * 1024;

/// A file's write time in seconds and its size, cut to 32 bits as git keeps them.
type Seen = (u32, u32);
type Index = HashMap<Vec<u8>, Seen>;

/// The repositories of the files asked about, each read once.
pub struct Repositories {
    known: HashMap<PathBuf, Option<Rc<(PathBuf, Index)>>>,
    /// How much may still be read, and how long the names in it may still be, for all of them together.
    bytes: usize,
    names: usize,
}

impl Default for Repositories {
    fn default() -> Self {
        Self {
            known: HashMap::new(),
            bytes: MAX_BYTES,
            names: MAX_BYTES,
        }
    }
}

impl Repositories {
    /// False for a file git does not track, for one changed since, and where the index cannot be read.
    pub fn as_git_has_it(&mut self, file: &Path, meta: &Metadata) -> bool {
        let Some(repository) = file.parent().and_then(|dir| self.around(dir)) else {
            return false;
        };
        let (root, index) = &*repository;
        let Some(name) = file.strip_prefix(root).ok().and_then(Path::to_str) else {
            return false;
        };
        let name = if cfg!(windows) {
            name.replace('\\', "/")
        } else {
            name.to_owned()
        };
        let written = meta.modified().ok();
        let seconds = written.and_then(|at| at.duration_since(UNIX_EPOCH).ok());
        seconds.is_some_and(|at| {
            index.get(name.as_bytes()) == Some(&(at.as_secs() as u32, meta.len() as u32))
        })
    }

    fn around(&mut self, dir: &Path) -> Option<Rc<(PathBuf, Index)>> {
        if let Some(known) = self.known.get(dir) {
            return known.clone();
        }
        let git = dir.join(".git");
        let found = match fs::symlink_metadata(&git) {
            Ok(meta) if meta.is_dir() => self.read(dir, &git),
            // A linked worktree or a submodule names its folder here.
            Ok(meta) if meta.is_file() => git_folder::named(dir, &git)
                .ok()
                .and_then(|git| self.read(dir, &git)),
            Err(error) if error.kind() == ErrorKind::NotFound => {
                dir.parent().and_then(|above| self.around(above))
            }
            Ok(_) | Err(_) => None,
        };
        self.known.insert(dir.to_path_buf(), found.clone());
        found
    }

    fn read(&mut self, root: &Path, git: &Path) -> Option<Rc<(PathBuf, Index)>> {
        let bytes = plain_file::read(&git.join("index"), self.bytes as u64).ok()?;
        self.bytes -= bytes.len();
        let index = parse(&bytes, &mut self.names)?;
        Some(Rc::new((root.to_path_buf(), index)))
    }
}

/// The files of an index of version 2 to 4, as gitformat-index(5) lays it out. None for anything else, and
/// when they are longer than `names` bytes together: version 4 writes one byte for a name as long as the last.
fn parse(bytes: &[u8], names: &mut usize) -> Option<Index> {
    /// The times, ids, mode and size, the object's name, and the flags.
    const FIXED: usize = 40 + 20 + 2;
    const EXTENDED: u8 = 0x40;
    let number = |at: usize| Some(u32::from_be_bytes(bytes.get(at..at + 4)?.try_into().ok()?));

    let version = number(4)?;
    if !bytes.starts_with(b"DIRC") || !(2..=4).contains(&version) {
        return None;
    }
    let mut index = Index::new();
    let mut name: Vec<u8> = Vec::new();
    let mut at = 12;
    for _ in 0..number(8)? {
        let seen = (number(at + 8)?, number(at + 36)?);
        let mut from = at + FIXED;
        if bytes.get(at + 60)? & EXTENDED != 0 {
            from += 2;
        }
        if version == 4 {
            // Each name says how much of the end of the one before it to drop.
            let mut drop = 0usize;
            loop {
                let byte = *bytes.get(from)?;
                from += 1;
                drop = drop * 128 + usize::from(byte & 127);
                if drop > name.len() {
                    return None;
                }
                if byte & 128 == 0 {
                    break;
                }
                drop += 1;
            }
            name.truncate(name.len() - drop);
        } else {
            name.clear();
        }
        let length = bytes.get(from..)?.iter().position(|byte| *byte == 0)?;
        name.extend_from_slice(&bytes[from..from + length]);
        *names = names.checked_sub(name.len())?;
        let end = from + length;
        at = if version == 4 {
            end + 1
        } else {
            // Padded with one to eight zeros, to a multiple of eight from the start of the entry.
            at + (end - at + 8) / 8 * 8
        };
        index.insert(name.clone(), seen);
    }
    Some(index)
}

/// Runs git to set a test up, with somebody to commit as.
#[cfg(test)]
pub(crate) fn git(root: &Path, args: &[&str]) {
    let root = root.to_str().expect("a plain path");
    let first = ["-C", root, "-c", "user.email=t@t", "-c", "user.name=t"];
    let all: Vec<String> = first.iter().chain(args).map(ToString::to_string).collect();
    let output = crate::spawn::output_blocking("git", &all).expect("git starts");
    assert!(output.status.success(), "git {args:?}: {}", output.status);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn known(file: &Path) -> bool {
        let meta = fs::metadata(file).expect("the file");
        Repositories::default().as_git_has_it(file, &meta)
    }

    #[test]
    fn a_file_is_gits_until_it_changes_in_every_version_of_the_index() {
        for version in ["2", "3", "4"] {
            let dir = tempfile::tempdir().expect("a folder");
            let root = dir.path();
            git(root, &["init", "-q"]);
            // Names of many lengths, so that the padding and the shared beginnings all occur.
            let names: Vec<String> = (0..40)
                .map(|n| format!("a{}/{}é.png", n % 3, "x".repeat(n)))
                .collect();
            for name in &names {
                let file = root.join(name);
                fs::create_dir_all(file.parent().expect("a parent")).expect("a folder");
                fs::write(file, "first").expect("a file");
            }
            git(root, &["add", "."]);
            if version == "3" {
                // Only an entry with extended flags makes git write this version.
                fs::write(root.join("later.png"), "x").expect("a file");
                git(root, &["add", "-N", "later.png"]);
            }
            git(root, &["update-index", "--index-version", version]);
            let index = fs::read(root.join(".git/index")).expect("the index");
            assert_eq!(index[7].to_string(), version);

            for name in &names {
                assert!(known(&root.join(name)), "{version} {name}");
            }
            fs::write(root.join(&names[7]), "drawn again").expect("a file");
            assert!(!known(&root.join(&names[7])));
            fs::write(root.join("new.png"), "x").expect("a file");
            assert!(!known(&root.join("new.png")));
        }
    }

    #[test]
    fn a_linked_worktree_has_its_own_index() {
        let dir = tempfile::tempdir().expect("a folder");
        let root = dir.path().join("main");
        fs::create_dir(&root).expect("a folder");
        git(&root, &["init", "-q"]);
        fs::write(root.join("logo.png"), "x").expect("a file");
        git(&root, &["add", "."]);
        git(&root, &["commit", "-q", "-m", "first"]);
        git(&root, &["worktree", "add", "-q", "../other"]);
        assert!(known(&dir.path().join("other").join("logo.png")));
    }

    #[test]
    fn a_worktree_may_name_its_folder_from_where_it_lies() {
        let dir = tempfile::tempdir().expect("a folder");
        let (root, other) = (dir.path().join("main"), dir.path().join("other"));
        repository(&root);
        git(&root, &["commit", "-q", "-m", "first"]);
        git(&root, &["worktree", "add", "-q", "../other"]);
        fs::write(other.join(".git"), "gitdir: ../main/.git/worktrees/other\n").expect("a file");
        assert!(known(&other.join("logo.png")));
    }

    /// A project of one file that git tracks.
    fn repository(root: &Path) {
        fs::create_dir(root).expect("a folder");
        git(root, &["init", "-q"]);
        fs::write(root.join("logo.png"), "x").expect("a file");
        git(root, &["add", "."]);
    }

    #[test]
    fn a_repository_that_is_a_link_is_not_read() {
        let dir = tempfile::tempdir().expect("a folder");
        let root = dir.path().join("project");
        repository(&root);
        let real = dir.path().join("real");
        fs::rename(root.join(".git"), &real).expect("moved");
        fs::write(root.join(".git"), "gitdir: ../real\n").expect("a file");
        assert!(known(&root.join("logo.png")));
        fs::remove_file(root.join(".git")).expect("the file");
        crate::same_disk::link_folder(&root.join(".git"), &real);
        assert!(!known(&root.join("logo.png")));
    }

    #[cfg(unix)]
    #[test]
    fn an_index_that_is_a_link_is_not_read() {
        let dir = tempfile::tempdir().expect("a folder");
        let root = dir.path().join("project");
        repository(&root);
        fs::rename(root.join(".git/index"), dir.path().join("index")).expect("moved");
        std::os::unix::fs::symlink("../../index", root.join(".git/index")).expect("a link");
        assert!(!known(&root.join("logo.png")));
    }

    #[test]
    fn names_longer_than_the_limit_together_are_not_kept() {
        // Version 4: every name is the one before it and one letter more.
        let entries = 100;
        let mut index = b"DIRC\0\0\0\x04".to_vec();
        index.extend(u32::to_be_bytes(entries));
        for _ in 0..entries {
            index.extend([0; 62]);
            index.extend(b"\0a\0");
        }
        let long: usize = (1..=entries as usize).sum();
        let read = |mut names: usize| parse(&index, &mut names).map(|found| (found.len(), names));
        assert_eq!(read(long + 7), Some((100, 7)));
        assert_eq!(read(long - 1), None);
    }

    #[test]
    fn the_limits_are_for_all_repositories_together() {
        let dir = tempfile::tempdir().expect("a folder");
        let roots = ["one", "two"].map(|name| dir.path().join(name));
        let mut size = 0;
        for root in &roots {
            repository(root);
            size = fs::metadata(root.join(".git/index")).expect("it").len() as usize;
        }
        for (bytes, names) in [(size * 2 - 1, 100), (size * 2, "logo.png".len() * 2 - 1)] {
            let mut git = Repositories {
                bytes,
                names,
                ..Repositories::default()
            };
            let found = [&roots[0], &roots[1]].map(|root| {
                let file = root.join("logo.png");
                git.as_git_has_it(&file, &fs::metadata(&file).expect("the file"))
            });
            assert_eq!(found, [true, false]);
        }
    }

    #[test]
    fn a_broken_index_knows_nothing() {
        for bytes in [
            &b""[..],
            b"DIRC",
            b"DIRC\0\0\0\x02\xff\xff\xff\xff",
            b"DIRC\0\0\0\x09\0\0\0\0",
        ] {
            assert!(parse(bytes, &mut { MAX_BYTES }).is_none(), "{bytes:?}");
        }
        let mut endless = b"DIRC\0\0\0\x04\0\0\0\x01".to_vec();
        endless.extend([0; 62]);
        endless.extend([0xff; 40]);
        assert!(parse(&endless, &mut { MAX_BYTES }).is_none());
    }
}
