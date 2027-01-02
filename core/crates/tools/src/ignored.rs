//! Walks a project without what its ignore files name, as the `ignore` crate would. The files are read here, because
//! the crate reads them at any size, waits for a pipe, and follows links and git's pointers to other computers.

use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};

use ignore::gitignore::{Gitignore, GitignoreBuilder};
use ignore::{DirEntry, Walk, WalkBuilder};

use crate::same_disk::resolve;
use crate::{git_folder, plain_file};

/// For the ignore files that count in one folder. Their patterns take up to 500 times as much memory.
const MAX_HELD: u64 = 256 * 1024;
/// For all ignore files of one walk, which cost about two seconds for each megabyte.
const MAX_READ: u64 = 4 * 1024 * 1024;

/// Everything below `root` that no ignore file names, that is not hidden and that `keep` keeps. Links are not followed.
pub fn walk(root: &Path, keep: impl Fn(&DirEntry) -> bool + Send + Sync + 'static) -> Walk {
    let ignored = Mutex::new(Ignored::below(root, MAX_HELD, MAX_READ));
    WalkBuilder::new(root)
        .standard_filters(false)
        .follow_links(false)
        .filter_entry(move |entry| {
            let is_dir = entry.file_type().is_some_and(|kind| kind.is_dir());
            let mut ignored = ignored.lock().unwrap_or_else(PoisonError::into_inner);
            keep(entry) && !ignored.holds(entry.path(), is_dir, is_hidden(entry))
        })
        .build()
}

fn is_hidden(entry: &DirEntry) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_HIDDEN: u32 = 2;
        if (entry.metadata()).is_ok_and(|meta| meta.file_attributes() & FILE_ATTRIBUTE_HIDDEN != 0)
        {
            return true;
        }
    }
    entry.file_name().as_encoded_bytes().starts_with(b".")
}

/// One folder's rules: its `.ignore`, its `.gitignore`, and its repository's `info/exclude`.
struct Rules {
    dir: PathBuf,
    kinds: [Gitignore; 3],
    bytes: u64,
}

struct Ignored {
    root: PathBuf,
    real: PathBuf,
    /// The user's own, for every project.
    global: Gitignore,
    /// The folders with rules around the entry that was asked about last, the outermost first.
    folders: Vec<Rules>,
    held: u64,
    left: u64,
}

impl Ignored {
    /// The rules for what lies directly in `root`, from it and every folder above it.
    fn below(root: &Path, held: u64, left: u64) -> Self {
        let real = root.canonicalize().unwrap_or_else(|_| root.to_path_buf());
        let mut ignored = Self {
            root: root.to_path_buf(),
            real: real.clone(),
            global: GitignoreBuilder::new(&real).build_global().0,
            folders: Vec::new(),
            held,
            left,
        };
        let mut above: Vec<&Path> = real.ancestors().collect();
        above.reverse();
        for dir in above {
            ignored.enter(dir);
        }
        ignored
    }

    /// Whether the walk leaves this entry out. To be asked in the walk's order, a folder before what is in it.
    fn holds(&mut self, entry: &Path, is_dir: bool, is_hidden: bool) -> bool {
        let below = entry.strip_prefix(&self.root).unwrap_or(entry);
        let entry = self.real.join(below);
        while let Some(left) = self.folders.pop_if(|rules| !entry.starts_with(&rules.dir)) {
            self.held += left.bytes;
        }
        // A rule of the first kind counts before all of the next, wherever it stands.
        let rule = (0..3)
            .flat_map(|kind| {
                self.folders
                    .iter()
                    .rev()
                    .map(move |rules| &rules.kinds[kind])
            })
            .chain([&self.global])
            .map(|rules| rules.matched(&entry, is_dir))
            .find(|rule| !rule.is_none());
        let holds = rule.map_or(is_hidden, |rule| rule.is_ignore());
        if is_dir && !holds {
            self.enter(&entry);
        }
        holds
    }

    fn enter(&mut self, dir: &Path) {
        let before = self.held;
        let exclude = || git_folder::common(&git_folder::of(dir).ok()?).ok();
        let kinds = [
            self.rules(dir, dir, ".ignore"),
            self.rules(dir, dir, ".gitignore"),
            exclude().map_or_else(Gitignore::empty, |git| {
                self.rules(dir, &git, "info/exclude")
            }),
        ];
        if kinds.iter().any(|rules| !rules.is_empty()) {
            self.folders.push(Rules {
                dir: dir.to_path_buf(),
                kinds,
                bytes: before - self.held,
            });
        } else {
            self.held = before;
        }
    }

    /// The rules for `dir` in the file `name` of the folder `place`. None from a file above the limits.
    fn rules(&mut self, dir: &Path, place: &Path, name: &str) -> Gitignore {
        let most = self.held.min(self.left);
        let read = resolve(place, Path::new(name)).and_then(|file| plain_file::read(&file, most));
        let Ok(bytes) = read else {
            return Gitignore::empty();
        };
        self.held -= bytes.len() as u64;
        self.left -= bytes.len() as u64;
        let mut rules = GitignoreBuilder::new(dir);
        for (n, line) in bytes.split(|byte| *byte == b'\n').enumerate() {
            let Ok(line) = std::str::from_utf8(line) else {
                continue;
            };
            let line = line.strip_suffix('\r').unwrap_or(line);
            let line = if n == 0 {
                line.trim_start_matches('\u{feff}')
            } else {
                line
            };
            // A line that is no pattern counts as little as it does for git.
            let _ = rules.add_line(None, line);
        }
        rules.build().unwrap_or_else(|_| Gitignore::empty())
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;
    use std::fs;

    use super::*;

    fn put(root: &Path, name: &str, text: &str) {
        let path = root.join(name);
        fs::create_dir_all(path.parent().expect("a parent")).expect("a folder");
        fs::write(path, text).expect("a file");
    }

    fn names(root: &Path, walk: Walk) -> BTreeSet<String> {
        walk.map(|entry| {
            let entry = entry.expect("an entry");
            let below = entry.path().strip_prefix(root).expect("below the root");
            below.to_string_lossy().replace('\\', "/")
        })
        .collect()
    }

    /// The same walk, with the crate reading the ignore files itself.
    fn by_the_crate(root: &Path) -> Walk {
        WalkBuilder::new(root).require_git(false).build()
    }

    /// A project with rules in every place that counts, below a folder that has some too.
    fn project(dir: &Path) -> PathBuf {
        let root = dir.join("project");
        put(dir, ".gitignore", "*.above\n!wanted.global\n");
        put(
            &root,
            ".gitignore",
            "\u{feff}*.log\r\nshots/\n/only-here\n!.github\n# note\n[bad\n\n",
        );
        put(&root, ".git/HEAD", "ref: refs/heads/main\n");
        put(&root, ".git/info/exclude", "*.private\n!kept.log\n");
        put(&root, "a/.gitignore", "!keep.log\n*.tmp\n");
        put(&root, "a/.ignore", "*.md\n!x.tmp\n");
        put(&root, "a/b/.gitignore", "!read.md\n!y.tmp\n");
        put(&root, "nested/.git/info/exclude", "*.txt\n");
        for folder in [
            "", "a/", "a/b/", "c/", "nested/", "shots/", ".github/", ".hidden/",
        ] {
            for name in [
                "1.log",
                "keep.log",
                "kept.log",
                "read.md",
                "x.tmp",
                "y.tmp",
                "p.private",
                "t.txt",
                "z.above",
                "only-here",
                ".env",
                "wanted.global",
            ] {
                put(&root, &format!("{folder}{name}"), "x");
            }
        }
        root
    }

    #[test]
    fn a_walk_finds_what_the_crate_finds() {
        let dir = tempfile::tempdir().expect("a folder");
        let root = project(dir.path());
        let found = names(&root, walk(&root, |_| true));
        assert_eq!(found, names(&root, by_the_crate(&root)));
        for (name, is_there) in [
            ("a/keep.log", true),
            ("a/b/y.tmp", true),
            ("a/b/read.md", false),
            (".github/t.txt", true),
            (".hidden", false),
            ("c/p.private", false),
            ("nested/t.txt", false),
            ("a/only-here", true),
            ("only-here", false),
            ("c/z.above", false),
        ] {
            assert_eq!(found.contains(name), is_there, "{name}");
        }
    }

    #[test]
    fn a_worktree_has_the_rules_of_its_repository() {
        let dir = tempfile::tempdir().expect("a folder");
        let root = project(dir.path());
        let own = root.join(".git/worktrees/other");
        put(&own, "commondir", "../..\n");
        let other = dir.path().join("other");
        put(&other, ".git", &format!("gitdir: {}\n", own.display()));
        put(&other, "1.private", "x");
        put(&other, "2.txt", "x");
        let found = names(&other, walk(&other, |_| true));
        assert_eq!(found, names(&other, by_the_crate(&other)));
        assert_eq!(Vec::from_iter(found), ["", "2.txt"]);
    }

    #[test]
    fn a_folder_that_is_not_kept_is_not_entered() {
        let dir = tempfile::tempdir().expect("a folder");
        let root = project(dir.path());
        let found = names(&root, walk(&root, |entry| entry.file_name() != "a"));
        assert!(found.contains("c/t.txt"));
        assert!(!found.iter().any(|name| name.starts_with("a")));
    }

    #[test]
    fn the_limits_are_for_what_counts_at_once_and_for_a_whole_walk() {
        let dir = tempfile::tempdir().expect("a folder");
        let root = dir.path();
        for name in ["a", "b", "b/c"] {
            put(root, &format!("{name}/.gitignore"), "*.log\n");
        }
        // Six bytes each. The folders above the project may have rules as well, so these limits count from there.
        let holds = |held: u64, left: u64| {
            let mut ignored = Ignored::below(root, held, left);
            ["a", "b", "b/c"].map(|name| {
                assert!(!ignored.holds(&root.join(name), true, false));
                ignored.holds(&root.join(name).join("1.log"), false, false)
            })
        };
        assert_eq!(holds(MAX_HELD, MAX_READ), [true; 3]);
        assert_eq!(holds(5, MAX_READ), [false; 3]);
        // The rules of `b` still count in `b/c`, whose own have no room left.
        assert_eq!(holds(6, 12), [true; 3]);
        assert_eq!(holds(6, 11), [true, false, false]);
    }

    #[cfg(unix)]
    #[test]
    fn a_walk_waits_for_no_pipe() {
        let dir = tempfile::tempdir().expect("a folder");
        let root = dir.path().join("project");
        // Whoever opens a pipe that nobody writes to waits forever.
        let pipe = dir.path().join("pipe").to_string_lossy().into_owned();
        let made = crate::spawn::output_blocking("mkfifo", std::slice::from_ref(&pipe));
        assert!(made.expect("mkfifo starts").status.success());
        for (n, name) in [".gitignore", ".ignore", ".git", ".git/info/exclude"]
            .iter()
            .enumerate()
        {
            put(&root, &format!("{n}/file"), "x");
            let link = root.join(n.to_string()).join(name);
            fs::create_dir_all(link.parent().expect("a parent")).expect("a folder");
            std::os::unix::fs::symlink(&pipe, link).expect("a link");
        }
        put(&root, "4/file", "x");
        put(&root, "4/.git", &format!("gitdir: {pipe}\n"));
        let (answer, answered) = std::sync::mpsc::channel();
        let folder = root.clone();
        std::thread::spawn(move || answer.send(names(&folder, walk(&folder, |_| true))));
        let found = answered.recv_timeout(std::time::Duration::from_secs(20));
        let files = found.expect("nothing waits").into_iter();
        assert_eq!(files.filter(|name| name.ends_with("file")).count(), 5);
    }
}
