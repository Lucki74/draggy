//! Whether a path reaches a "Never allow" path by another name: a link, a linked folder, a hard link or letters the
//! disk reads as the same, or a wildcard or folder of a command. The rules themselves compare text only.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::mpsc::channel;
use std::time::Duration;

use unicode_normalization::UnicodeNormalization;

use crate::command_paths::{CommandPaths, stands_for, wild};
use crate::permissions::{path_allowed, path_covers};

/// Files and folders looked at for one command. Past it the words of the command decide alone, and a folder it takes
/// away counts as one with blocked files in it.
const MOST_ENTRIES: usize = 300_000;
/// How long one command waits for the disk. A folder on a network that is gone can keep a read waiting for ever.
const LONGEST_LOOK: Duration = Duration::from_secs(10);
/// Links followed one after the other, as most systems do.
const MOST_LINKS: usize = 40;
/// Folders of installed packages and builds, whose own `.pem` and the like are not the user's.
const PACKAGES: [&str; 7] = [
    "node_modules",
    ".git",
    ".venv",
    "venv",
    "site-packages",
    "target",
    "__pycache__",
];

/// The path the disk has for `path`: the part that exists with its links followed, then the rest as written. A link to
/// something that is not there leads where a new file would be made.
fn on_disk(path: &Path) -> Option<PathBuf> {
    let mut path = path.to_path_buf();
    for _ in 0..MOST_LINKS {
        let (known, link) = path.ancestors().find_map(|existing| {
            let rest = path.strip_prefix(existing).ok()?;
            let below = |place: PathBuf| match rest.as_os_str().is_empty() {
                true => place,
                false => place.join(rest),
            };
            if let Ok(real) = existing.canonicalize() {
                return Some((below(real), false));
            }
            let to = existing.read_link().ok()?;
            Some((below(existing.parent()?.join(to)), true))
        })?;
        if !link {
            return Some(known);
        }
        path = known;
    }
    None
}

/// What the disk knows a file by, whatever it is called.
#[cfg(unix)]
#[derive(Clone, PartialEq)]
struct FileId(u64, u64);
#[cfg(not(unix))]
#[derive(Clone, PartialEq)]
struct FileId(String);

#[cfg(unix)]
fn file_id(path: &Path) -> Option<FileId> {
    use std::os::unix::fs::MetadataExt;
    path.metadata()
        .ok()
        .map(|file| FileId(file.dev(), file.ino()))
}

#[cfg(not(unix))]
fn file_id(path: &Path) -> Option<FileId> {
    Some(FileId(path.to_string_lossy().to_lowercase()))
}

/// A path with what the disk knows it and each folder above it by.
struct Place {
    path: PathBuf,
    ids: Vec<Option<FileId>>,
}

impl Place {
    /// Whether it is `outer` or lies in it.
    fn lies_in(&self, outer: &Self) -> bool {
        self.path.starts_with(&outer.path)
            || (outer.ids[0].is_some() && self.ids.contains(&outer.ids[0]))
    }
}

/// The files looked up so far, so one that many paths share is read once.
#[derive(Default)]
struct Disk {
    ids: HashMap<PathBuf, Option<FileId>>,
}

impl Disk {
    fn place(&mut self, path: PathBuf) -> Place {
        let ids = path.ancestors().map(|one| {
            if let Some(id) = self.ids.get(one) {
                return id.clone();
            }
            let id = file_id(one);
            self.ids.insert(one.to_path_buf(), id.clone());
            id
        });
        Place {
            ids: ids.collect(),
            path,
        }
    }
}

/// For each path, the blocked paths it reaches by any name, under the name their rule has for them, so the rule applies.
/// For one that lies in a folder the path names, the folder the rule has it in.
pub fn blocked_aliases(paths: &[String], blocked: &[String]) -> Vec<Vec<String>> {
    let home = std::env::home_dir();
    aliases_with(paths, blocked, home.as_deref(), &mut Disk::default())
}

/// Where the paths really are that a link takes out of every "Always allow" path covering them, so those no longer do.
pub fn led_out(paths: &[String], allowed: &[String]) -> Vec<String> {
    let home = std::env::home_dir();
    let home = home.as_deref();
    let (plain, patterns) = (plain_rules(allowed, home), pattern_rules(allowed, home));
    let tops = || {
        let plain = plain.iter().map(|(rule, top)| (*rule, *rule, top));
        plain.chain(patterns.iter().map(|(rule, top, on)| (*rule, *top, on)))
    };
    let out = paths.iter().filter_map(|path| {
        let real = on_disk(&full_path(path, home)?)?;
        let mut covering = tops()
            .filter(|(rule, ..)| path_allowed(rule, path))
            .peekable();
        covering.peek()?;
        let stays = covering.any(|(rule, written, top)| {
            real.strip_prefix(top).is_ok_and(|inner| {
                let named = match inner.as_os_str().is_empty() {
                    true => written.to_owned(),
                    false => format!("{written}/{}", inner.to_string_lossy()),
                };
                path_allowed(rule, &named)
            })
        });
        (!stays).then(|| real.to_string_lossy().into_owned())
    });
    out.collect()
}

/// A path on the disk, with "~" as the home folder.
fn full_path(written: &str, home: Option<&Path>) -> Option<PathBuf> {
    let full = match (written.strip_prefix('~'), home) {
        (Some(rest), Some(home)) => home.join(rest.trim_start_matches(['/', '\\'])),
        _ => PathBuf::from(written),
    };
    full.is_absolute().then_some(full)
}

/// The rules that name one path, with that path on the disk.
fn plain_rules<'a>(blocked: &'a [String], home: Option<&Path>) -> Vec<(&'a str, PathBuf)> {
    let rules = blocked.iter().filter_map(|rule| {
        let written = rule
            .trim()
            .trim_end_matches('*')
            .trim_end_matches(['/', '\\']);
        Some((written, on_disk(&full_path(written, home)?)?))
    });
    rules.collect()
}

/// The rules with a wildcard. They have no file of their own, only the folder before their first one.
fn pattern_rules<'a>(
    blocked: &'a [String],
    home: Option<&Path>,
) -> Vec<(&'a str, &'a str, PathBuf)> {
    let rules = blocked.iter().filter_map(|rule| {
        let rule = rule.trim();
        let wild = rule.trim_end_matches('*').find(['*', '?', '['])?;
        let folder = &rule[..rule[..wild].rfind(['/', '\\'])?];
        Some((rule, folder, on_disk(&full_path(folder, home)?)?))
    });
    rules.collect()
}

/// What a command names and takes away, as the disk has it: a wildcard as the files it stands for, and a folder taken
/// away as the blocked paths in it. What is not there yet stays as written. `root` is the project's folder.
pub fn on_disk_in_command(
    paths: &CommandPaths,
    blocked: &[String],
    root: Option<&str>,
) -> CommandPaths {
    let (words, rules, root) = (paths.clone(), blocked.to_vec(), root.map(str::to_owned));
    let look = move || {
        let home = std::env::home_dir();
        in_command_with(
            &words,
            &rules,
            root.as_deref(),
            home.as_deref(),
            MOST_ENTRIES,
        )
    };
    // Without an answer nothing says the command stays clear of the blocked paths, so it names them all.
    within(LONGEST_LOOK, look).unwrap_or_else(|| {
        tracing::warn!(target: "agent.permissions", "the disk gave no answer, so the command is refused");
        CommandPaths {
            named: blocked.to_vec(),
            removed: Vec::new(),
            unanswered: true,
        }
    })
}

/// What `work` gives, or None when it takes too long. It then ends on its own.
fn within<T: Send + 'static>(
    longest: Duration,
    work: impl FnOnce() -> T + Send + 'static,
) -> Option<T> {
    let (done, answer) = channel();
    std::thread::spawn(move || done.send(work()));
    answer.recv_timeout(longest).ok()
}

fn in_command_with(
    paths: &CommandPaths,
    blocked: &[String],
    root: Option<&str>,
    home: Option<&Path>,
    mut left: usize,
) -> CommandPaths {
    let ruled: Vec<String> = blocked
        .iter()
        .filter_map(|rule| Some(full_path(rule.trim(), home)?.to_string_lossy().into_owned()))
        .collect();
    // Below a folder nobody knows, a word can only reach a rule of the project in the project.
    // On Windows a rule like "/etc" has no drive, so it is not among the ruled ones and may be anywhere.
    let placed = |rule: &String| {
        let path = Path::new(rule.trim());
        path.is_absolute() || !path.has_root()
    };
    let root = root
        .map(|root| root.trim_end_matches(['/', '\\']))
        .filter(|root| ruled.iter().all(|rule| Path::new(rule).starts_with(root)))
        .filter(|_| blocked.iter().all(placed));
    let mut spread = |list: &[String], removed: bool| -> Vec<String> {
        let words = list.iter().flat_map(|word| {
            let below = word.strip_prefix("**/").filter(|rest| wild(rest));
            let place = match (root, below) {
                (Some(root), Some(_)) => &format!("{root}/{word}"),
                _ => word,
            };
            matching(place, &ruled, removed, home, &mut left).unwrap_or_else(|| vec![word.clone()])
        });
        words.collect()
    };
    let mut named = spread(&paths.named, false);
    let folders = spread(&paths.removed, true);
    let mut disk = Disk::default();
    named.extend(aliases_with(&named, blocked, home, &mut disk).concat());
    let patterns = pattern_rules(blocked, home);
    let plain: Vec<(&str, Place)> = plain_rules(blocked, home)
        .into_iter()
        .map(|(written, ruled)| (written, disk.place(ruled)))
        .collect();
    let mut removed = Vec::new();
    for folder in folders {
        match blocked_in(&folder, &plain, &patterns, home, &mut disk, &mut left) {
            Some(found) => removed.extend(found),
            None if left == 0 => {
                removed.extend(patterns.iter().map(|(rule, ..)| (*rule).to_owned()));
            }
            None => removed.push(folder),
        }
    }
    CommandPaths {
        named,
        removed,
        unanswered: false,
    }
}

/// The names in a folder, none for one that cannot be read, or None and nothing left once too many were looked at.
fn names_in(folder: &Path, left: &mut usize) -> Option<Vec<std::fs::DirEntry>> {
    let mut names = Vec::new();
    for entry in folder.read_dir().into_iter().flatten().flatten() {
        *left = left.saturating_sub(1);
        if *left == 0 {
            return None;
        }
        names.push(entry);
    }
    Some(names)
}

fn packaged(path: &Path) -> bool {
    path.iter()
        .any(|name| PACKAGES.iter().any(|one| name == *one))
}

/// The folder and every folder in it, but for links and packages.
fn folders_in(top: PathBuf, left: &mut usize) -> Option<Vec<PathBuf>> {
    let mut folders = vec![top];
    let mut at = 0;
    while at < folders.len() {
        for entry in names_in(&folders[at], left)? {
            if entry.file_type().is_ok_and(|kind| kind.is_dir())
                && !packaged(Path::new(&entry.file_name()))
            {
                folders.push(entry.path());
            }
        }
        at += 1;
    }
    Some(folders)
}

/// The files a word with a wildcard stands for, or None when the word has none or its folder is not known. Of what a
/// `**` finds, only links, what a rule covers and the folders of a word that takes them away.
fn matching(
    word: &str,
    ruled: &[String],
    removed: bool,
    home: Option<&Path>,
    left: &mut usize,
) -> Option<Vec<String>> {
    let word = word.replace('\\', "/");
    let first = word.find(['*', '?', '['])?;
    let (top, rest) = word.split_at(word[..first].rfind('/')? + 1);
    let deep = rest.split('/').any(|part| part == "**");
    let top = full_path(top, home)?;
    if !top.is_dir() {
        return None;
    }
    let plain = |name: &str| name.nfc().collect::<String>().to_lowercase();
    let mut found = vec![top];
    for part in rest.split('/').filter(|part| !part.is_empty()) {
        let mut next = Vec::new();
        for folder in found {
            if part == "**" {
                next.extend(folders_in(folder, left)?);
            } else if !wild(part) {
                let path = folder.join(part);
                next.extend(path.symlink_metadata().is_ok().then_some(path));
            } else if folder.is_dir() {
                for entry in names_in(&folder, left)? {
                    let name = plain(&entry.file_name().to_string_lossy());
                    // "[id]" is also the folder of that name.
                    if stands_for(&plain(part), &name, cfg!(windows)) || plain(part) == name {
                        next.push(entry.path());
                    }
                }
            }
        }
        found = next;
    }
    let reached = |path: &PathBuf| {
        let name = path.to_string_lossy();
        path.is_symlink()
            || (removed && path.is_dir())
            || ruled.iter().any(|rule| path_covers(rule, &name))
    };
    let found = found.iter().filter(|path| !deep || reached(path));
    Some(
        found
            .map(|path| path.to_string_lossy().into_owned())
            .collect(),
    )
}

/// The blocked paths in a folder, or None when it is not there or too large to look through.
fn blocked_in(
    folder: &str,
    plain: &[(&str, Place)],
    patterns: &[(&str, &str, PathBuf)],
    home: Option<&Path>,
    disk: &mut Disk,
    left: &mut usize,
) -> Option<Vec<String>> {
    let place = disk.place(full_path(folder, home)?.canonicalize().ok()?);
    let top = &place.path;
    let mut found: Vec<String> = plain
        .iter()
        .filter(|(_, ruled)| ruled.path.symlink_metadata().is_ok() && ruled.lies_in(&place))
        .map(|(written, _)| (*written).to_owned())
        .collect();
    for (rule, written, base) in patterns {
        let start = if base.starts_with(top) { base } else { top };
        let Ok(inner) = start.strip_prefix(base) else {
            continue;
        };
        let mut folders = vec![start.clone()];
        if packaged(inner) {
            folders.clear();
        }
        while let Some(folder) = folders.pop() {
            for entry in names_in(&folder, left)? {
                let path = entry.path();
                let inner = path.strip_prefix(base).ok()?;
                let named = format!("{written}/{}", inner.to_string_lossy());
                if path_covers(rule, &named) {
                    found.push(named);
                    folders.clear();
                    break;
                }
                // A link in the folder goes away without what it leads to.
                if entry.file_type().is_ok_and(|kind| kind.is_dir())
                    && !packaged(Path::new(&entry.file_name()))
                {
                    folders.push(path);
                }
            }
        }
    }
    Some(found)
}

fn aliases_with(
    paths: &[String],
    blocked: &[String],
    home: Option<&Path>,
    disk: &mut Disk,
) -> Vec<Vec<String>> {
    let real = |written: &str| on_disk(&full_path(written, home)?);
    let patterns = pattern_rules(blocked, home);
    let rules: Vec<(&str, Place)> = plain_rules(blocked, home)
        .into_iter()
        .map(|(written, ruled)| (written, disk.place(ruled)))
        .collect();
    let mut reached = |path: &String| {
        let Some(asked) = real(path) else {
            return Vec::new();
        };
        let fitting = patterns.iter().filter_map(|(rule, folder, top)| {
            let inner = asked.strip_prefix(top).ok()?;
            let named = format!("{folder}/{}", inner.to_string_lossy());
            path_covers(rule, &named).then_some(named)
        });
        let place = disk.place(asked.clone());
        rules
            .iter()
            .filter_map(|(written, ruled)| {
                if place.lies_in(ruled) {
                    return Some((*written).to_owned());
                }
                let folder = Path::new(written).parent().unwrap_or(Path::new("/"));
                ruled
                    .lies_in(&place)
                    .then(|| folder.to_string_lossy().into_owned())
            })
            .chain(fitting)
            .collect()
    };
    paths.iter().map(&mut reached).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_blocked_path_is_found_by_every_name_it_has() {
        let dir = tempfile::tempdir().expect("temp dir");
        let project = dir.path().join("project");
        std::fs::create_dir_all(project.join("private")).expect("folder");
        std::fs::write(project.join("secret.txt"), "x").expect("file");
        std::fs::write(project.join("private/a.txt"), "x").expect("file");
        let name = |tail: &str| project.join(tail).to_string_lossy().into_owned();
        let blocked = [name("secret.txt"), name("private/**")];
        let find =
            |path: String| aliases_with(&[path], &blocked, None, &mut Disk::default()).concat();

        assert_eq!(find(name("secret.txt")), [name("secret.txt")]);
        assert_eq!(find(name("private/new.txt")), [name("private")]);
        assert_eq!(find(name("open.txt")), Vec::<String>::new());
        assert_eq!(
            find(project.to_string_lossy().into_owned()),
            [project.to_string_lossy(), project.to_string_lossy()]
        );
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(project.join("secret.txt"), project.join("link.txt"))
                .expect("link");
            std::os::unix::fs::symlink(project.join("private"), project.join("linked"))
                .expect("link");
            std::fs::hard_link(project.join("secret.txt"), project.join("hard.txt"))
                .expect("hard link");
            assert_eq!(find(name("link.txt")), [name("secret.txt")]);
            assert_eq!(find(name("hard.txt")), [name("secret.txt")]);
            assert_eq!(find(name("linked/a.txt")), [name("private")]);
            assert_eq!(find(name("linked/new/b.txt")), [name("private")]);
        }
        #[cfg(unix)]
        {
            let pattern = [name("**/*.txt")];
            let find =
                |path: String| aliases_with(&[path], &pattern, None, &mut Disk::default()).concat();
            std::os::unix::fs::symlink(project.join("secret.txt"), project.join("notes"))
                .expect("link");
            assert_eq!(find(name("notes")), [name("secret.txt")]);
            assert_eq!(find(name("private")), Vec::<String>::new());
        }
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(project.join("private"), project.join("pub")).expect("link");
            let inside = |rule: &str, named: &str, removed: &str| {
                let list =
                    |word: &str| (!word.is_empty()).then(|| name(word)).into_iter().collect();
                let paths = CommandPaths {
                    named: list(named),
                    removed: list(removed),
                    unanswered: false,
                };
                in_command_with(&paths, &[name(rule)], None, None, MOST_ENTRIES)
            };
            let none = Vec::<String>::new();
            // A wildcard is the files it stands for, by every name they have.
            let shown = inside("private/*.txt", "pub/*", "").named;
            assert_eq!(shown, [name("pub/a.txt"), name("private/a.txt")]);
            assert_eq!(
                inside("**/*.pem", "private/*", "").named,
                [name("private/a.txt")]
            );
            assert_eq!(inside("**/*.pem", "new/*", "").named, [name("new/*")]);
            // A folder is what is blocked in it, and packages are not looked through.
            assert_eq!(
                inside("**/*.txt", "", "private").removed,
                [name("private/a.txt")]
            );
            assert_eq!(
                inside("private/a.txt", "", "priv*").removed,
                [name("private/a.txt")]
            );
            assert_eq!(
                inside("**/*.pem", "", "private").removed,
                Vec::<String>::new()
            );
            assert_eq!(
                inside("private/no.txt", "", "private").removed,
                Vec::<String>::new()
            );
            assert_eq!(inside("**/*.txt", "", "new").removed, [name("new")]);
            // So is what "find" looks for.
            let found = inside("private/", "**/*.txt", "").named;
            assert!(found.contains(&name("private/a.txt")), "{found:?}");
            assert_eq!(inside("**/.env*", "**/.*.txt", "").named, none);
            let packages = project.join("node_modules/one");
            std::fs::create_dir_all(&packages).expect("folder");
            std::fs::write(packages.join("b.txt"), "x").expect("file");
            assert_eq!(
                inside("**/*.txt", "", "node_modules").removed,
                Vec::<String>::new()
            );
        }
        #[cfg(target_os = "macos")]
        assert_eq!(find(name("\u{17F}ecret.txt")), [name("secret.txt")]);

        let home = aliases_with(
            &[name("secret.txt")],
            &["~/secret.txt".to_owned()],
            Some(&project),
            &mut Disk::default(),
        );
        assert_eq!(home, [["~/secret.txt"]]);
        let typed = aliases_with(
            &["~/secret.txt".to_owned()],
            &blocked,
            Some(&project),
            &mut Disk::default(),
        );
        assert_eq!(typed, [[name("secret.txt")]]);
    }

    #[test]
    fn a_look_that_takes_too_long_gives_no_answer() {
        let slow = || std::thread::sleep(Duration::from_millis(500));
        assert!(within(Duration::from_millis(10), slow).is_none());
        assert_eq!(within(LONGEST_LOOK, || 7), Some(7));
    }

    #[test]
    fn a_folder_a_search_takes_away_is_looked_through() {
        let dir = tempfile::tempdir().expect("temp dir");
        let slashed = |path: &str| path.replace('\\', "/");
        let name = |tail: &str| slashed(&dir.path().join(tail).to_string_lossy());
        for folder in ["app/certs-old", "app/dist", "packages/one"] {
            std::fs::create_dir_all(dir.path().join(folder)).expect("folder");
            std::fs::write(dir.path().join(folder).join("a.txt"), "x").expect("file");
        }
        std::fs::write(name("app/certs-old/key.pem"), "x").expect("file");
        let ask = |rule: &str, named: &str, removed: &str, left: usize| {
            let list = |word: &str| (!word.is_empty()).then(|| word.to_owned()).into_iter();
            let paths = CommandPaths {
                named: list(named).collect(),
                removed: list(removed).collect(),
                unanswered: false,
            };
            let mut found =
                in_command_with(&paths, &[rule.to_owned()], Some(&name("")), None, left);
            for path in found.named.iter_mut().chain(&mut found.removed) {
                *path = slashed(path);
            }
            found
        };
        let none = Vec::<String>::new();
        let pem = name("**/*.pem");
        assert_eq!(
            ask(&pem, "", &name("**/certs*"), MOST_ENTRIES).removed,
            [name("app/certs-old/key.pem")]
        );
        assert_eq!(ask(&pem, "", &name("**/dist"), MOST_ENTRIES).removed, none);
        // A folder too large to look through may hold one.
        assert_eq!(ask(&pem, "", &name("app"), 2).removed, [pem.as_str()]);
        // Below a folder nobody knows, a wildcard is looked up in the project, unless a rule is about another place.
        assert_eq!(ask(&pem, "**/packages/*", "", MOST_ENTRIES).named, none);
        let certs = "**/certs*/*";
        assert_eq!(
            ask(&pem, certs, "", MOST_ENTRIES).named[0],
            name("app/certs-old/key.pem")
        );
        assert_eq!(ask("/etc/**", certs, "", MOST_ENTRIES).named, [certs]);
    }

    #[cfg(unix)]
    #[test]
    fn a_link_out_of_an_allowed_folder_is_no_longer_allowed() {
        use std::os::unix::fs::symlink;
        let dir = tempfile::tempdir().expect("temp dir");
        let name = |tail: &str| dir.path().join(tail).to_string_lossy().into_owned();
        std::fs::create_dir_all(dir.path().join("p/src/deep")).expect("folder");
        std::fs::create_dir_all(dir.path().join("other")).expect("folder");
        std::fs::write(name("other/a.ts"), "x").expect("file");
        std::fs::write(name("p/src/b.ts"), "x").expect("file");
        for (to, from) in [
            ("other", "p/src/out"),
            ("other/new.ts", "p/src/new.ts"),
            ("p/src/deep", "p/src/in"),
            ("p", "linked"),
        ] {
            symlink(name(to), name(from)).expect("link");
        }
        let real = |tail: &str| {
            let top = dir.path().canonicalize().expect("folder");
            top.join(tail).to_string_lossy().into_owned()
        };
        let none = Vec::<String>::new();
        let out = |path: &str, rule: &str| led_out(&[name(path)], &[name(rule)]);
        for rule in ["p/src/**", "p/src", "p/**/*.ts"] {
            assert_eq!(out("p/src/b.ts", rule), none, "{rule}");
            assert_eq!(out("p/src/fresh.ts", rule), none, "{rule}");
            assert_eq!(out("p/src/in/c.ts", rule), none, "{rule}");
            assert_eq!(out("p/src/out/a.ts", rule), [real("other/a.ts")], "{rule}");
            // A link to nothing makes the file where it leads.
            assert_eq!(out("p/src/new.ts", rule), [real("other/new.ts")], "{rule}");
        }
        assert_eq!(out("linked/src/b.ts", "linked/src/**"), none);
        assert_eq!(out("p/src/out/a.ts", "p/other/**"), none);
        let both = [name("p/src/**"), name("p/src/out/**")];
        assert_eq!(led_out(&[name("p/src/out/a.ts")], &both), none);
    }
}
