//! Whether a path reaches a "Never allow" path by another name: a link, a linked folder, a hard link or letters the
//! disk reads as the same, or a wildcard or folder of a command. The rules themselves compare text only.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::mpsc::channel;
use std::time::Duration;

use draggy_js::paths::elsewhere;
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

    fn places<'a>(&mut self, plain: &[(&'a str, PathBuf)]) -> Vec<(&'a str, Place)> {
        let places = plain.iter();
        places
            .map(|(written, path)| (*written, self.place(path.clone())))
            .collect()
    }
}

/// The path rules of one effect, with what each names on the disk.
struct Rules<'a> {
    written: &'a [String],
    /// The rules that name one path, with that path.
    plain: Vec<(&'a str, PathBuf)>,
    /// The rules with a wildcard. They have no file of their own, only the folder before their first one.
    patterns: Vec<(&'a str, &'a str, PathBuf)>,
    home: Option<&'a Path>,
    /// The shares the rules, the project and the home folder lie on. None where a path is looked up wherever it is.
    shares: Option<Vec<String>>,
}

impl<'a> Rules<'a> {
    /// On Windows a path elsewhere is only looked up on one of those shares, and any other stays as written. `//home/me`
    /// is a folder like any other on the other systems.
    fn read(
        written: &'a [String],
        root: Option<&str>,
        home: Option<&'a Path>,
        windows: bool,
    ) -> Self {
        let mut rules = Self {
            written,
            plain: plain_rules(written, home),
            patterns: pattern_rules(written, home),
            home,
            shares: None,
        };
        if windows {
            let real = rules.plain.iter().map(|(_, place)| place);
            let real = real.chain(rules.patterns.iter().map(|(.., place)| place));
            let real_root = root.and_then(|root| Path::new(root).canonicalize().ok());
            let places = real.chain(&real_root).map(|place| place.to_string_lossy());
            let shares = places
                .filter_map(|place| elsewhere(&place))
                .chain(written.iter().filter_map(|rule| share_of(rule)))
                .chain(root.and_then(elsewhere))
                .chain(home.and_then(|home| elsewhere(&home.to_string_lossy())));
            rules.shares = Some(shares.collect());
        }
        rules
    }

    /// The path to look up on the disk for one a call names, or None for one that stays as written.
    fn to_look_up(&self, written: &str) -> Option<PathBuf> {
        let Some(shares) = &self.shares else {
            return full_path(written, self.home);
        };
        let on_known = |name: String| {
            shares.iter().any(|share| {
                name.strip_prefix(share.as_str())
                    .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
            })
        };
        // A share a command names has only one of its slashes left.
        let share = format!("/{written}");
        if !written.starts_with("//") && elsewhere(&share).is_some_and(on_known) {
            return Some(PathBuf::from(share));
        }
        let full = full_path(written, self.home)?;
        elsewhere(&full.to_string_lossy())
            .is_none_or(on_known)
            .then_some(full)
    }
}

/// The share a rule is about, by the folder before its first wildcard.
fn share_of(rule: &str) -> Option<String> {
    let rule = rule.trim();
    match rule.find(['*', '?', '[']) {
        Some(wild) => elsewhere(&rule[..rule[..wild].rfind(['/', '\\'])?]),
        None => elsewhere(rule),
    }
}

/// For each path, the blocked paths it reaches by any name, under the name their rule has for them, so the rule applies.
/// For one that lies in a folder the path names, the folder the rule has it in. `root` is the project's folder.
pub fn blocked_aliases(
    paths: &[String],
    blocked: &[String],
    root: Option<&str>,
) -> Vec<Vec<String>> {
    let home = std::env::home_dir();
    let rules = Rules::read(blocked, root, home.as_deref(), cfg!(windows));
    aliases_with(paths, &rules, &mut Disk::default())
}

/// Where the paths really are that a link takes out of every "Always allow" path covering them, so those no longer do.
pub fn led_out(paths: &[String], allowed: &[String]) -> Vec<String> {
    let home = std::env::home_dir();
    let rules = Rules::read(allowed, None, home.as_deref(), cfg!(windows));
    led_out_with(paths, &rules)
}

fn led_out_with(paths: &[String], rules: &Rules) -> Vec<String> {
    let tops = || {
        let plain = rules.plain.iter().map(|(rule, top)| (*rule, *rule, top));
        let patterns = rules.patterns.iter();
        plain.chain(patterns.map(|(rule, top, on)| (*rule, *top, on)))
    };
    let out = paths.iter().filter_map(|path| {
        let real = on_disk(&rules.to_look_up(path)?)?;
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
    let (words, written, root) = (paths.clone(), blocked.to_vec(), root.map(str::to_owned));
    let look = move || {
        let home = std::env::home_dir();
        let rules = Rules::read(&written, root.as_deref(), home.as_deref(), cfg!(windows));
        in_command_with(&words, &rules, root.as_deref(), MOST_ENTRIES)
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
    rules: &Rules,
    root: Option<&str>,
    mut left: usize,
) -> CommandPaths {
    let (blocked, home) = (rules.written, rules.home);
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
            matching(place, &ruled, removed, rules, &mut left).unwrap_or_else(|| vec![word.clone()])
        });
        words.collect()
    };
    let mut named = spread(&paths.named, false);
    let folders = spread(&paths.removed, true);
    let mut disk = Disk::default();
    named.extend(aliases_with(&named, rules, &mut disk).concat());
    let plain = disk.places(&rules.plain);
    let mut removed = Vec::new();
    for folder in folders {
        match blocked_in(&folder, &plain, rules, &mut disk, &mut left) {
            Some(found) => removed.extend(found),
            None if left == 0 => {
                removed.extend(rules.patterns.iter().map(|(rule, ..)| (*rule).to_owned()));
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
    rules: &Rules,
    left: &mut usize,
) -> Option<Vec<String>> {
    let word = word.replace('\\', "/");
    let first = word.find(['*', '?', '['])?;
    let (top, rest) = word.split_at(word[..first].rfind('/')? + 1);
    let deep = rest.split('/').any(|part| part == "**");
    let top = rules.to_look_up(top)?;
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
    rules: &Rules,
    disk: &mut Disk,
    left: &mut usize,
) -> Option<Vec<String>> {
    let place = disk.place(rules.to_look_up(folder)?.canonicalize().ok()?);
    let top = &place.path;
    let mut found: Vec<String> = plain
        .iter()
        .filter(|(_, ruled)| ruled.path.symlink_metadata().is_ok() && ruled.lies_in(&place))
        .map(|(written, _)| (*written).to_owned())
        .collect();
    for (rule, written, base) in &rules.patterns {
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

fn aliases_with(paths: &[String], rules: &Rules, disk: &mut Disk) -> Vec<Vec<String>> {
    let real = |written: &str| on_disk(&rules.to_look_up(written)?);
    let plain = disk.places(&rules.plain);
    let mut reached = |path: &String| {
        let Some(asked) = real(path) else {
            return Vec::new();
        };
        let fitting = rules.patterns.iter().filter_map(|(rule, folder, top)| {
            let inner = asked.strip_prefix(top).ok()?;
            let named = format!("{folder}/{}", inner.to_string_lossy());
            path_covers(rule, &named).then_some(named)
        });
        let place = disk.place(asked.clone());
        plain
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
        let aliases = |path: &str, blocked: &[String], home: Option<&Path>| {
            let rules = Rules::read(blocked, None, home, false);
            aliases_with(&[path.to_owned()], &rules, &mut Disk::default()).concat()
        };
        let find = |path: String| aliases(&path, &blocked, None);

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
            let find = |path: String| aliases(&path, &pattern, None);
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
                let rule = [name(rule)];
                in_command_with(
                    &paths,
                    &Rules::read(&rule, None, None, false),
                    None,
                    MOST_ENTRIES,
                )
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

        let in_home = ["~/secret.txt".to_owned()];
        let home = aliases(&name("secret.txt"), &in_home, Some(&project));
        assert_eq!(home, in_home);
        let typed = aliases("~/secret.txt", &blocked, Some(&project));
        assert_eq!(typed, [name("secret.txt")]);
    }

    /// On Unix `//tmp` is `/tmp`, so a folder there stands in for a share: only a path that was looked up is found.
    #[cfg(unix)]
    #[test]
    fn a_path_on_a_share_is_looked_up_on_windows_only_where_the_rules_or_the_project_lie() {
        let dir = tempfile::tempdir().expect("temp dir");
        let top = dir.path().canonicalize().expect("folder");
        std::fs::create_dir_all(top.join("work/docs")).expect("folder");
        std::fs::write(top.join("work/secret.txt"), "x").expect("file");
        std::os::unix::fs::symlink(top.join("work/secret.txt"), top.join("work/docs/link.txt"))
            .expect("link");
        let local = |tail: &str| top.join(tail).to_string_lossy().into_owned();
        let shared = |tail: &str| format!("/{}", local(tail));
        let blocked = |rule: String, path: &str, root: Option<&str>, windows: bool| {
            let written = [rule];
            let rules = Rules::read(&written, root, None, windows);
            let paths = [path.to_owned()];
            let single = aliases_with(&paths, &rules, &mut Disk::default()).concat();
            let command = CommandPaths {
                named: vec![format!("{}/*", path.rsplit_once('/').expect("folder").0)],
                removed: vec![shared("work")],
                unanswered: false,
            };
            let command = in_command_with(&command, &rules, root, MOST_ENTRIES);
            (single, command)
        };
        let (secret, link) = (local("work/secret.txt"), shared("work/docs/link.txt"));

        // Elsewhere than on Windows two slashes hide nothing from a rule.
        let (single, command) = blocked(secret.clone(), &link, None, false);
        assert_eq!(single, [secret.as_str()]);
        assert_eq!(command.named, [link.clone(), secret.clone()]);
        assert_eq!(command.removed, [secret.as_str()]);

        let (single, command) = blocked(secret.clone(), &link, None, true);
        assert_eq!(single, Vec::<String>::new());
        assert_eq!(command.named, [shared("work/docs/*")]);
        assert_eq!(command.removed, [shared("work")]);

        let ruled = shared("work/secret.txt");
        assert_eq!(blocked(ruled.clone(), &link, None, true).0, [ruled]);
        let project = shared("work");
        assert_eq!(
            blocked(secret.clone(), &link, Some(&project), true).0,
            [secret]
        );

        let allowed = [shared("work/docs/**")];
        let rules = Rules::read(&allowed, None, None, true);
        assert_eq!(led_out_with(&[link], &rules), [local("work/secret.txt")]);
    }

    #[test]
    fn a_share_a_command_names_with_one_slash_is_looked_up_as_the_share() {
        let written = ["//nas/work/secret.txt".to_owned()];
        let looked_up = |path: &str, windows: bool| {
            let rules = Rules::read(&written, None, None, windows);
            let found = rules.to_look_up(path)?;
            Some(found.to_string_lossy().into_owned())
        };
        let share = Some("//nas/work/link.txt".to_owned());
        assert_eq!(looked_up("/nas/work/link.txt", true), share);
        assert_eq!(looked_up("//nas/work/link.txt", true), share);
        assert_eq!(looked_up("//other/work/link.txt", true), None);
        #[cfg(unix)]
        assert_eq!(
            looked_up("/nas/work/link.txt", false),
            Some("/nas/work/link.txt".to_owned())
        );
    }

    #[test]
    fn a_rule_is_about_the_share_before_its_wildcard() {
        for (rule, share) in [
            (r"\\nas\work\*.pem", Some("nas/work")),
            (r"\\nas\wo*\private", Some("nas")),
            (r"\\nas\**", Some("nas")),
            (r"C:\work\**", None),
            ("**/*.pem", None),
        ] {
            assert_eq!(share_of(rule).as_deref(), share, "{rule}");
        }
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
            let (rule, root) = ([rule.to_owned()], name(""));
            let rules = Rules::read(&rule, Some(&root), None, false);
            let mut found = in_command_with(&paths, &rules, Some(&root), left);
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
