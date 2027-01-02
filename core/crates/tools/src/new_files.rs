//! The files that appeared in a folder while a command ran, of the kinds a person looks at. Found by one walk after the
//! command, by time, so it also names what another program or a second command wrote there meanwhile.

use std::collections::HashMap;
use std::fs::Metadata;
use std::path::{Path, PathBuf};
use std::sync::mpsc::channel;
use std::sync::{Arc, LazyLock, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant, SystemTime};

use crate::files::SKIPPED_DIRS;
use crate::git_index::Repositories;
use crate::ignored::walk;

/// Pictures, documents, sound, video and web pages. Never a program.
const KINDS: [&str; 30] = [
    "png", "jpg", "jpeg", "webp", "gif", "bmp", "svg", "pdf", "docx", "doc", "odt", "rtf", "xlsx",
    "xls", "ods", "csv", "pptx", "ppt", "odp", "epub", "mp3", "wav", "ogg", "m4a", "flac", "mp4",
    "webm", "mov", "html", "htm",
];
/// What a build writes into. In a chat's own folder these are ordinary names.
const BUILD_DIRS: [&str; 4] = ["dist", "build", "out", "target"];
const MAX_NAMED: usize = 50;
const MAX_ENTRIES: usize = 100_000;
const MAX_TIME: Duration = Duration::from_secs(20);
/// For the paths of all entries together, so that very long ones do not fill the memory.
const MAX_PATHS: usize = 64 * 1024 * 1024;
/// How long a command waits for its look. A project of 50,000 files takes half of it once the system has read it.
const MAX_WAIT: Duration = Duration::from_millis(250);
/// How long no command looks in a folder that was slow twice in a row. A busy computer makes any folder slow.
const REST: Duration = Duration::from_secs(600);
/// File systems stamp files with a clock that may lag the one a program reads by a few milliseconds.
const CLOCK_LAG: Duration = Duration::from_millis(20);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Which {
    /// In a project, where a command that rewrites sources should name none of them.
    Created,
    /// In a chat's own folder.
    CreatedOrChanged,
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct NewFiles {
    /// Newest first.
    pub files: Vec<PathBuf>,
    /// There were more than `files` holds.
    pub more: bool,
}

/// None when the folder is too large to look through in time: part of a list would read as all of it.
pub fn new_files(root: &Path, started: SystemTime, which: Which) -> Option<NewFiles> {
    static FOLDERS: LazyLock<Arc<Folders>> = LazyLock::new(|| Folders::resting(REST));
    let folder = root.to_path_buf();
    FOLDERS.look(root, MAX_WAIT, move || {
        look(&folder, started, which, MAX_ENTRIES, MAX_TIME)
    })
}

/// A folder where a look took longer than a command waits.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Slow {
    /// That look goes on without the command. The next ones are quick when only the disk was slow.
    StillLooking,
    Once,
    /// Slow twice in a row, at this time.
    Rests(Instant),
    /// Too large, until the app starts anew.
    GivenUp,
}

struct Folders {
    slow: Mutex<HashMap<PathBuf, Slow>>,
    rest: Duration,
}

impl Folders {
    fn resting(rest: Duration) -> Arc<Self> {
        let slow = Mutex::default();
        Arc::new(Self { slow, rest })
    }

    fn slow(&self) -> MutexGuard<'_, HashMap<PathBuf, Slow>> {
        self.slow.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn look(
        self: &Arc<Self>,
        root: &Path,
        wait: Duration,
        walk: impl FnOnce() -> Option<NewFiles> + Send + 'static,
    ) -> Option<NewFiles> {
        let known = self.slow().get(root).copied();
        match known {
            Some(Slow::StillLooking | Slow::GivenUp) => return None,
            Some(Slow::Rests(since)) if since.elapsed() < self.rest => return None,
            _ => {}
        }
        let (answer, answered) = channel();
        let (folders, folder) = (Arc::clone(self), root.to_path_buf());
        std::thread::spawn(move || {
            let found = walk();
            let mut slow = folders.slow();
            if found.is_none() {
                slow.insert(folder, Slow::GivenUp);
            } else if slow.get(&folder) == Some(&Slow::StillLooking) {
                slow.insert(folder, Slow::Once);
            }
            // Sent while the map is held, so that the command below sees either the answer or none.
            let _ = answer.send(found);
        });
        let found = answered.recv_timeout(wait);
        let mut slow = self.slow();
        if let Ok(found) = found.or_else(|_| answered.try_recv()) {
            if found.is_some() {
                slow.remove(root);
            }
            return found;
        }
        let now = match slow.get(root) {
            Some(Slow::GivenUp) => Slow::GivenUp,
            Some(Slow::Once | Slow::Rests(_)) => Slow::Rests(Instant::now()),
            Some(Slow::StillLooking) | None => Slow::StillLooking,
        };
        slow.insert(root.to_path_buf(), now);
        None
    }
}

fn look(
    root: &Path,
    started: SystemTime,
    which: Which,
    max_entries: usize,
    max_time: Duration,
) -> Option<NewFiles> {
    // A home folder changes all the time by other programs.
    if std::env::home_dir().is_some_and(|home| home == root) {
        return None;
    }
    let since = started - CLOCK_LAG;
    let began = Instant::now();
    let walk = walk(root, move |entry| {
        let name = entry.file_name().to_str().unwrap_or_default();
        let skipped = SKIPPED_DIRS.contains(&name)
            && (which == Which::Created || !BUILD_DIRS.contains(&name));
        !(skipped && entry.file_type().is_some_and(|kind| kind.is_dir()))
    });

    let mut found: Vec<(SystemTime, PathBuf, Metadata)> = Vec::new();
    let mut room = MAX_PATHS;
    for (seen, entry) in walk.enumerate() {
        if seen >= max_entries || began.elapsed() > max_time {
            return None;
        }
        let Ok(entry) = entry else { continue };
        room = room.checked_sub(entry.path().as_os_str().len())?;
        if !entry.file_type().is_some_and(|kind| kind.is_file()) || !is_looked_at(entry.path()) {
            continue;
        }
        let Ok(meta) = entry.metadata() else { continue };
        let at = match which {
            Which::Created => meta.created().ok(),
            Which::CreatedOrChanged => changed(&meta),
        };
        if let Some(at) = at.filter(|at| *at >= since && meta.len() > 0) {
            found.push((at, entry.into_path(), meta));
        }
    }
    found.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
    // A pull, a switch or a clone brings files too, but nobody made them just now.
    let mut git = Repositories::default();
    let mut files: Vec<PathBuf> = found
        .into_iter()
        .filter(|(_, path, meta)| !git.as_git_has_it(path, meta))
        .take(MAX_NAMED + 1)
        .map(|(_, path, _)| path)
        .collect();
    let more = files.len() > MAX_NAMED;
    files.truncate(MAX_NAMED);
    Some(NewFiles { files, more })
}

fn is_looked_at(path: &Path) -> bool {
    path.extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| KINDS.contains(&extension.to_ascii_lowercase().as_str()))
}

/// When the file last changed here. An unpacked file keeps an old write time, so that alone would miss it.
#[cfg(unix)]
fn changed(meta: &Metadata) -> Option<SystemTime> {
    use std::os::unix::fs::MetadataExt;
    let seconds = Duration::from_secs(u64::try_from(meta.ctime()).ok()?);
    let nanos = Duration::from_nanos(u64::try_from(meta.ctime_nsec()).ok()?);
    Some(SystemTime::UNIX_EPOCH + seconds + nanos)
}

#[cfg(not(unix))]
fn changed(meta: &Metadata) -> Option<SystemTime> {
    meta.modified().ok().max(meta.created().ok())
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::thread::sleep;

    use super::*;
    use crate::git_index::git;

    /// Looks however long it takes, so that a busy computer fails no test.
    fn all(root: &Path, started: SystemTime, which: Which) -> Option<NewFiles> {
        look(root, started, which, MAX_ENTRIES, Duration::MAX)
    }

    fn names(root: &Path, found: Option<NewFiles>) -> Vec<String> {
        let mut names: Vec<String> = found
            .expect("the folder is small")
            .files
            .iter()
            .map(|path| {
                let below = path.strip_prefix(root).expect("below the root");
                below.to_string_lossy().replace('\\', "/")
            })
            .collect();
        names.sort();
        names
    }

    fn put(root: &Path, name: &str) {
        let path = root.join(name);
        fs::create_dir_all(path.parent().expect("a parent")).expect("a folder");
        fs::write(path, "x").expect("a file");
    }

    fn start() -> SystemTime {
        sleep(CLOCK_LAG * 3);
        let now = SystemTime::now();
        sleep(CLOCK_LAG);
        now
    }

    #[test]
    fn names_what_a_person_looks_at_and_nothing_else() {
        let dir = tempfile::tempdir().expect("a folder");
        let root = dir.path();
        put(root, "old.png");
        let started = start();
        for name in [
            "chart.PNG",
            "a/report.pdf",
            "run.sh",
            "setup.exe",
            "notes.rs",
            ".cache.png",
        ] {
            put(root, name);
        }
        fs::write(root.join("empty.png"), "").expect("a file");
        let found = all(root, started, Which::CreatedOrChanged);
        assert_eq!(names(root, found), ["a/report.pdf", "chart.PNG"]);
    }

    #[test]
    fn a_project_names_only_created_files_outside_its_build_and_ignored_folders() {
        let dir = tempfile::tempdir().expect("a folder");
        let root = dir.path();
        put(root, "index.html");
        fs::write(root.join(".gitignore"), "shots/\n").expect("a file");
        let started = start();
        for name in [
            "index.html",
            "chart.png",
            "dist/logo.png",
            "node_modules/a/b.png",
            "shots/1.png",
        ] {
            put(root, name);
        }
        assert_eq!(
            names(root, all(root, started, Which::Created)),
            ["chart.png"]
        );
        let in_a_chat = names(root, all(root, started, Which::CreatedOrChanged));
        assert_eq!(in_a_chat, ["chart.png", "dist/logo.png", "index.html"]);
    }

    #[test]
    fn what_git_brought_is_not_named_but_what_the_command_made_beside_it_is() {
        let dir = tempfile::tempdir().expect("a folder");
        let theirs = dir.path().join("theirs");
        put(&theirs, "docs/logo.png");
        git(&theirs, &["init", "-q", "-b", "main"]);
        git(&theirs, &["add", "."]);
        git(&theirs, &["commit", "-q", "-m", "first"]);
        let chat = dir.path().join("chat");
        fs::create_dir(&chat).expect("a folder");

        for which in [Which::Created, Which::CreatedOrChanged] {
            let _ = fs::remove_dir_all(chat.join("mine"));
            let started = start();
            git(&chat, &["clone", "-q", "../theirs", "mine"]);
            assert!(names(&chat, all(&chat, started, which)).is_empty());
            let mine = chat.join("mine");
            put(&mine, "chart.png");
            let found = all(&chat, started, which);
            assert_eq!(names(&chat, found), ["mine/chart.png"]);
            fs::remove_file(mine.join("chart.png")).expect("the file");

            // A pull, and a switch back to a branch that has the picture.
            put(&theirs, "docs/new.png");
            git(&theirs, &["add", "."]);
            git(&theirs, &["commit", "-q", "-m", "next"]);
            let started = start();
            git(&mine, &["pull", "-q"]);
            assert!(mine.join("docs/new.png").exists());
            git(&mine, &["switch", "-q", "-c", "old", "HEAD~1"]);
            assert!(!mine.join("docs/new.png").exists());
            git(&mine, &["switch", "-q", "main"]);
            assert!(names(&mine, all(&mine, started, which)).is_empty());

            // Drawn again by the command, it is the command's.
            fs::remove_file(mine.join("docs/new.png")).expect("the file");
            fs::write(mine.join("docs/new.png"), "drawn again").expect("a file");
            let found = all(&mine, started, which);
            assert_eq!(names(&mine, found), ["docs/new.png"]);
            git(&theirs, &["rm", "-q", "docs/new.png"]);
            git(&theirs, &["commit", "-q", "-m", "gone"]);
        }
    }

    #[test]
    fn many_files_are_cut_and_say_so_and_a_huge_folder_names_none() {
        let dir = tempfile::tempdir().expect("a folder");
        let started = start();
        for n in 0..=MAX_NAMED {
            put(dir.path(), &format!("{n}.png"));
        }
        let found = all(dir.path(), started, Which::Created).expect("the folder is small");
        assert_eq!((found.files.len(), found.more), (MAX_NAMED, true));
        assert_eq!(
            look(dir.path(), started, Which::Created, 10, MAX_TIME),
            None
        );
        assert_eq!(
            look(
                dir.path(),
                started,
                Which::Created,
                MAX_ENTRIES,
                Duration::ZERO
            ),
            None
        );
    }

    const SOON: Duration = Duration::from_millis(10);
    const LONG: Duration = Duration::from_secs(20);

    /// A look that takes until the returned sender is used or dropped, longer than its command waits.
    fn slow_look(folders: &Arc<Folders>) -> std::sync::mpsc::Sender<()> {
        let (release, released) = channel();
        let found = folders.look(Path::new("/p"), SOON, move || {
            let _ = released.recv();
            Some(NewFiles::default())
        });
        assert_eq!(found, None);
        release
    }

    fn becomes(folders: &Folders, wanted: fn(&Slow) -> bool) {
        let seen = (0..2000).any(|_| {
            sleep(Duration::from_millis(5));
            folders.slow().get(Path::new("/p")).is_some_and(wanted)
        });
        assert!(seen, "it is {:?}", folders.slow().get(Path::new("/p")));
    }

    fn never() -> Option<NewFiles> {
        panic!("this folder is not looked through now")
    }

    fn quick() -> Option<NewFiles> {
        Some(NewFiles::default())
    }

    #[test]
    fn a_slow_disk_costs_one_command_its_wait_and_the_next_look_counts() {
        let folders = Folders::resting(LONG);
        for _ in 0..3 {
            let release = slow_look(&folders);
            assert_eq!(folders.look(Path::new("/p"), LONG, never), None);
            drop(release);
            becomes(&folders, |slow| *slow == Slow::Once);
            assert!(folders.look(Path::new("/p"), LONG, quick).is_some());
        }
    }

    #[test]
    fn a_folder_slow_twice_in_a_row_rests_for_a_while() {
        for rest in [LONG, Duration::ZERO] {
            let folders = Folders::resting(rest);
            drop(slow_look(&folders));
            becomes(&folders, |slow| *slow == Slow::Once);
            drop(slow_look(&folders));
            becomes(&folders, |slow| matches!(slow, Slow::Rests(_)));
            if rest == LONG {
                assert_eq!(folders.look(Path::new("/p"), LONG, never), None);
                continue;
            }
            // Its rest is over. Slow again, it rests again at once; quick, it is like any other.
            drop(slow_look(&folders));
            becomes(&folders, |slow| matches!(slow, Slow::Rests(_)));
            assert!(folders.look(Path::new("/p"), LONG, quick).is_some());
            assert!(folders.slow().is_empty());
        }
    }

    #[test]
    fn a_folder_too_large_is_never_looked_through_again() {
        let folders = Folders::resting(Duration::ZERO);
        assert_eq!(folders.look(Path::new("/p"), LONG, || None), None);
        assert_eq!(folders.look(Path::new("/p"), LONG, never), None);
        let other = folders.look(Path::new("/q"), LONG, quick);
        assert!(other.is_some(), "another folder is not affected");
    }

    #[cfg(unix)]
    #[test]
    fn what_an_ignore_file_or_a_repository_links_to_is_not_opened() {
        let dir = tempfile::tempdir().expect("a folder");
        let root = dir.path().join("project");
        // Whoever opens a pipe that nobody writes to waits forever.
        let pipe = dir.path().join("pipe").to_string_lossy().into_owned();
        let made = crate::spawn::output_blocking("mkfifo", std::slice::from_ref(&pipe));
        assert!(made.expect("mkfifo starts").status.success());
        let started = start();
        for (n, name) in [".gitignore", ".ignore", ".git", ".git/index"]
            .iter()
            .enumerate()
        {
            put(&root, &format!("{n}/chart.png"));
            let link = root.join(n.to_string()).join(name);
            fs::create_dir_all(link.parent().expect("a parent")).expect("a folder");
            std::os::unix::fs::symlink(&pipe, link).expect("a link");
        }
        put(&root, "5/chart.png");
        fs::write(root.join("5/.git"), format!("gitdir: {pipe}\n")).expect("a file");
        let (answer, answered) = channel();
        let folder = root.clone();
        std::thread::spawn(move || answer.send(all(&folder, started, Which::Created)));
        let found = answered.recv_timeout(LONG).expect("nothing waits");
        assert_eq!(names(&root, found).len(), 5);
    }

    #[cfg(unix)]
    #[test]
    fn an_unpacked_file_counts_and_a_link_does_not() {
        let dir = tempfile::tempdir().expect("a folder");
        let outside = tempfile::tempdir().expect("a folder");
        let started = start();
        put(outside.path(), "secret.png");
        std::os::unix::fs::symlink(
            outside.path().join("secret.png"),
            dir.path().join("link.png"),
        )
        .expect("a link");
        std::os::unix::fs::symlink(outside.path(), dir.path().join("folder")).expect("a link");
        put(dir.path(), "photo.jpg");
        let old = SystemTime::UNIX_EPOCH + Duration::from_secs(1_000_000_000);
        let file = fs::File::options()
            .write(true)
            .open(dir.path().join("photo.jpg"))
            .expect("the file");
        file.set_modified(old).expect("a write time");
        let found = all(dir.path(), started, Which::CreatedOrChanged);
        assert_eq!(names(dir.path(), found), ["photo.jpg"]);
    }
}
