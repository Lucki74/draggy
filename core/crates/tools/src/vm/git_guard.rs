//! Keeps a repository the guest made away from git on the host. At VM start the project's repository is pinned and
//! its `.git` entries listed; Draggy's git uses only the pin, and a scan after every run reports entries that appeared.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::ffi::OsString;
use std::fs::{self, Metadata};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, Mutex, MutexGuard, PoisonError};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use tokio::sync::watch;

use super::{ExecOutput, ExecRequest, Sandbox, SandboxError, VmConfig};
use crate::git_folder;
use crate::same_disk::{is_refused, resolve};
use crate::spawn::{CancelToken, CaptureLimits};

/// Bumped only for a change older readers would misread; added fields keep it.
const STATE_VERSION: u32 = 1;

/// The state's file in Draggy's data folder, which the app and the CLI load at startup before any git call.
pub const STATE_FILE: &str = "sandbox-git.json";

/// The project's own `.git`, which a backend shares read-only: git on the host runs hooks and commands named in it.
#[derive(Debug, PartialEq)]
pub struct GitShare {
    /// The folder holding the whole repository.
    pub folder: PathBuf,
    /// For a worktree's `.git` file, the worktree's git dir inside `folder`.
    pub worktree: Option<PathBuf>,
}

/// Refuses a project whose git the sandbox cannot protect: a linked `.git`, a pointer that leads nowhere or to another
/// computer, or a bare repository as the project. Otherwise returns what to share read-only, if anything.
pub fn inspect(project: &Path) -> Result<Option<GitShare>, SandboxError> {
    let refuse = |what: &Path, why: &str| {
        SandboxError::Boot(format!(
            "{} {why}, so the sandbox cannot share it read-only",
            what.display()
        ))
    };
    let unread = |what: PathBuf, error: io::Error| match error.kind() {
        io::ErrorKind::CrossesDevices => SandboxError::GitAway(what),
        io::ErrorKind::FileTooLarge => refuse(&what, "is too long for a file of git"),
        _ => refuse(&what, &error.to_string()),
    };
    if GitGuard::global().data_folder_is_in(project) {
        return Err(SandboxError::Boot(format!(
            "{} holds Draggy's own data folder, with its key and every chat, so the sandbox cannot share it. Open a folder inside it instead",
            project.display()
        )));
    }
    // One that cannot be told is not shared either.
    match is_git_dir(project) {
        Ok(false) => {}
        Ok(true) => return Err(refuse(project, "is a bare git repository")),
        Err(error) => return Err(unread(project.to_path_buf(), error)),
    }
    let dot_git = project.join(".git");
    let kind = match fs::symlink_metadata(&dot_git) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(refuse(&dot_git, &error.to_string())),
        Ok(meta) => meta.file_type(),
    };
    if kind.is_dir() {
        return Ok(Some(GitShare {
            folder: dot_git,
            worktree: None,
        }));
    }
    if !kind.is_file() {
        return Err(refuse(&dot_git, "is a link or a special file"));
    }
    let real = |found: io::Result<PathBuf>| {
        found
            .map(plain)
            .map_err(|error| unread(dot_git.clone(), error))
    };
    let gitdir = real(git_folder::named(project, &dot_git))?;
    let folder = real(git_folder::common(&gitdir))?;
    let inner = gitdir
        .strip_prefix(&folder)
        .map_err(|_| refuse(&dot_git, "points outside its repository"))?
        .to_path_buf();
    Ok(Some(GitShare {
        folder,
        worktree: Some(inner),
    }))
}

/// The repository Draggy's git uses for a project, fixed when its VM started.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Pin {
    pub git_dir: PathBuf,
    /// None for a bare repository above the project.
    pub work_tree: Option<PathBuf>,
}

impl Pin {
    /// The flags that make git use this repository whatever lies in the folders it runs in.
    pub fn flags(&self) -> Vec<OsString> {
        let flag = |name: &str, path: &Path| {
            let mut flag = OsString::from(name);
            flag.push(path);
            flag
        };
        let mut flags = vec![flag("--git-dir=", &self.git_dir)];
        flags.extend(
            self.work_tree
                .as_deref()
                .map(|tree| flag("--work-tree=", tree)),
        );
        flags
    }
}

/// What git's own discovery would find from a folder: the `.git` entry or bare folder, and the repository it names.
#[derive(Debug, PartialEq)]
pub struct Found {
    pub entry: PathBuf,
    /// The kind of the refusal for one that Draggy does not look into: `CrossesDevices` where it leads to another
    /// computer, `FileTooLarge` where its `.git` file is too long.
    pub pin: Result<Pin, io::ErrorKind>,
}

/// Walks up from `start` as git does: a `.git` folder or pointer naming a repository, or a folder that is one.
pub fn discover(start: &Path) -> Option<Found> {
    for dir in start.ancestors() {
        let git = git_folder::of(dir).map(plain);
        let named = git.and_then(|git| Ok(is_git_dir(&git)?.then_some(git)));
        if let Some(pin) = repository(named, Some(dir)) {
            let entry = dir.join(".git");
            return Some(Found { entry, pin });
        }
        let bare = is_git_dir(dir).map(|yes| yes.then(|| dir.to_path_buf()));
        if let Some(pin) = repository(bare, None) {
            let entry = dir.to_path_buf();
            return Some(Found { entry, pin });
        }
    }
    None
}

/// None for no repository. One that was refused counts as found, so that git is not run with one further up.
fn repository(
    found: io::Result<Option<PathBuf>>,
    work_tree: Option<&Path>,
) -> Option<Result<Pin, io::ErrorKind>> {
    match found {
        Ok(Some(git_dir)) => Some(Ok(Pin {
            git_dir,
            work_tree: work_tree.map(Path::to_path_buf),
        })),
        Err(error) if is_refused(&error) => Some(Err(error.kind())),
        Ok(None) | Err(_) => None,
    }
}

/// git's test for a repository: a HEAD, and objects and refs here or in the folder `commondir` names.
fn is_git_dir(dir: &Path) -> io::Result<bool> {
    if !leads_to(dir, "HEAD", Metadata::is_file)? {
        return Ok(false);
    }
    let common = match git_folder::common(dir) {
        Ok(common) => common,
        Err(error) if is_refused(&error) => return Err(error),
        // It names a folder that is not there.
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(_) => dir.to_path_buf(),
    };
    Ok(leads_to(&common, "objects", Metadata::is_dir)?
        && leads_to(&common, "refs", Metadata::is_dir)?)
}

/// Whether `name` in `dir`, or what it links to, is of that kind. An error only for one that is not to be followed.
fn leads_to(dir: &Path, name: &str, kind: fn(&Metadata) -> bool) -> io::Result<bool> {
    match resolve(dir, Path::new(name)) {
        Ok(path) => Ok(fs::symlink_metadata(path).is_ok_and(|meta| kind(&meta))),
        Err(error) if is_refused(&error) => Err(error),
        Err(_) => Ok(false),
    }
}

/// Every `.git` entry under `project` and every folder holding `HEAD` with `objects` and `refs` or with `commondir`,
/// relative to it. Links are never followed and `.git` folders never entered, ignored folders included.
pub fn scan(project: &Path) -> BTreeSet<String> {
    let mut found = BTreeSet::new();
    let mut pending = vec![PathBuf::new()];
    while let Some(relative) = pending.pop() {
        let Ok(entries) = fs::read_dir(project.join(&relative)) else {
            continue;
        };
        let mut layout = 0u8;
        for entry in entries.flatten() {
            let name = entry.file_name();
            let path = relative.join(&name);
            if name.eq_ignore_ascii_case(".git") {
                found.insert(key(&path));
                continue;
            }
            for (bit, part) in [(1, "HEAD"), (2, "objects"), (4, "refs"), (8, "commondir")] {
                if name.eq_ignore_ascii_case(part) {
                    layout |= bit;
                }
            }
            if entry.file_type().is_ok_and(|kind| kind.is_dir()) {
                pending.push(path);
            }
        }
        if layout & 7 == 7 || layout & 9 == 9 {
            found.insert(key(&relative));
        }
    }
    found
}

fn key(relative: &Path) -> String {
    relative.to_string_lossy().replace('\\', "/")
}

fn absolute(project: &Path, key: &str) -> PathBuf {
    if key.is_empty() {
        project.to_path_buf()
    } else {
        project.join(key)
    }
}

/// The real path, without Windows' `\\?\` prefix on a drive path, which git does not take.
pub(crate) fn plain(path: PathBuf) -> PathBuf {
    #[cfg(windows)]
    if let Some(rest) = path
        .to_str()
        .and_then(|text| text.strip_prefix(r"\\?\"))
        .filter(|rest| rest.as_bytes().get(1) == Some(&b':'))
    {
        return PathBuf::from(rest);
    }
    path
}

fn real(path: &Path) -> PathBuf {
    path.canonicalize()
        .map_or_else(|_| path.to_path_buf(), plain)
}

/// The size and modification time of each file in a repository that can make git run code.
type Fingerprint = BTreeMap<String, [u64; 2]>;

/// Stands for a file that is not looked at, so that putting one in a file's place counts as a change.
const REFUSED: [u64; 2] = [u64::MAX; 2];

fn fingerprint(git_dir: &Path) -> Fingerprint {
    let mut files = Fingerprint::new();
    let mut pending: Vec<PathBuf> = ["config", "hooks", "info/attributes"]
        .into_iter()
        .map(PathBuf::from)
        .collect();
    while let Some(relative) = pending.pop() {
        let folder = relative.parent().unwrap_or(Path::new(""));
        let folder = match resolve(git_dir, folder) {
            Err(error) if is_refused(&error) => {
                files.insert(key(&relative), REFUSED);
                continue;
            }
            Err(_) => continue,
            Ok(folder) => folder,
        };
        let path = folder.join(relative.file_name().unwrap_or_default());
        let Ok(meta) = fs::symlink_metadata(&path) else {
            continue;
        };
        if meta.is_dir() {
            let entries = fs::read_dir(&path).into_iter().flatten().flatten();
            pending.extend(entries.map(|entry| relative.join(entry.file_name())));
            continue;
        }
        let modified = meta
            .modified()
            .ok()
            .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
            .map_or(0, |since| since.as_nanos() as u64);
        files.insert(key(&relative), [meta.len(), modified]);
    }
    files
}

/// The fingerprints of the repositories among `entries`, leaving out `shared`, which the guest only reads.
fn fingerprints(
    project: &Path,
    entries: &BTreeSet<String>,
    shared: Option<&Path>,
) -> BTreeMap<String, Fingerprint> {
    entries
        .iter()
        .map(|entry| (entry, absolute(project, entry)))
        .filter(|(_, path)| Some(path.as_path()) != shared)
        .filter_map(|(entry, _)| {
            let print = match resolve(project, Path::new(entry)) {
                Ok(path) if path.is_dir() => fingerprint(&path),
                Err(error) if is_refused(&error) => [(String::new(), REFUSED)].into(),
                _ => return None,
            };
            Some((entry.clone(), print))
        })
        .collect()
}

fn is_flagged(project: &Path, flagged: &BTreeSet<String>, entry: &Path) -> bool {
    entry
        .strip_prefix(project)
        .is_ok_and(|relative| flagged.contains(&key(relative)))
}

/// Why Draggy's git does not run for a folder. The text is what a git call reports instead of output.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum GitOff {
    #[error(
        "Draggy's git stays off for this project: {} is a git repository a sandbox may have made, and none was pinned when the sandbox started. Remove it to turn git back on.",
        .0.display()
    )]
    Unpinned(PathBuf),
    #[error(
        "Draggy's git stays off for this project: {} leads to a git repository on another computer or a device, which Draggy does not open.",
        .0.display()
    )]
    Away(PathBuf),
    #[error(
        "Draggy's git stays off: {} could not be read ({error}), so Draggy cannot tell which git folders a sandbox made. Remove that file to turn git back on.",
        file.display()
    )]
    Unreadable { file: PathBuf, error: String },
    #[error("This folder is not a git repository.")]
    NoRepo,
}

/// How Draggy runs git in a folder.
#[derive(Debug, PartialEq)]
pub enum GitPlan {
    /// No sandbox ever had this folder: git discovers the repository as usual.
    Free,
    Pinned(Pin),
    Off(GitOff),
}

/// What the app and CLI show for a project: the `.git` entries that appeared while a sandbox had it, the repositories
/// there at its start whose config, hooks or attributes changed since, and why git is off, if it is.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Notice {
    pub planted: Vec<PathBuf>,
    pub changed: Vec<PathBuf>,
    pub git_off: Option<GitOff>,
}

#[derive(Serialize, Deserialize)]
struct StateFile {
    version: u32,
    #[serde(default)]
    projects: BTreeMap<PathBuf, Record>,
}

/// One project as of its last VM start. A record with no pin turns git off for the project.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
struct Record {
    pin: Option<Pin>,
    /// The `.git` entries there when the last VM started.
    baseline: BTreeSet<String>,
    /// Entries that appeared while a VM ran, never pinned while they exist.
    flagged: BTreeSet<String>,
    /// Whether the last session ended with its final scan.
    closed: bool,
    /// The repositories there when the last VM started, which the guest may write, by entry.
    fingerprints: BTreeMap<String, Fingerprint>,
    /// Those whose fingerprint changed since. Only reported: they were there before the guest.
    changed: BTreeSet<String>,
}

#[derive(Default)]
struct Inner {
    file: Option<PathBuf>,
    /// The file as this process last read or wrote it; a different one means the app or the CLI saved since.
    stamp: Option<(SystemTime, u64)>,
    unreadable: Option<GitOff>,
    projects: BTreeMap<PathBuf, Record>,
    live: HashMap<PathBuf, Live>,
}

struct Live {
    sessions: usize,
    /// Scans in flight, which git for the project waits out.
    scans: Arc<watch::Sender<usize>>,
}

/// Counts one scan in flight until dropped, so a panicking scan cannot hold git back for good.
struct Pending(Arc<watch::Sender<usize>>);

impl Drop for Pending {
    fn drop(&mut self) {
        self.0.send_modify(|count| *count -= 1);
    }
}

/// The pins and scans of every project a sandbox has had, kept in one file. The process uses one, `GitGuard::global`.
#[derive(Default)]
pub struct GitGuard(Mutex<Inner>);

static GLOBAL: LazyLock<GitGuard> = LazyLock::new(GitGuard::default);

impl GitGuard {
    pub fn global() -> &'static Self {
        &GLOBAL
    }

    fn lock(&self) -> MutexGuard<'_, Inner> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Reads the state, kept in `file` from now on; call once at startup. A missing file is a first run. An
    /// unreadable one turns git off for every project and is left alone, and the error says why.
    pub fn load(&self, file: &Path) -> Result<(), GitOff> {
        let stamp = stamp(file);
        let read = read_state(file).map_err(|error| GitOff::Unreadable {
            file: file.to_path_buf(),
            error,
        });
        let mut inner = self.lock();
        inner.file = Some(file.to_path_buf());
        inner.stamp = stamp;
        inner.unreadable = read.as_ref().err().cloned();
        inner.projects = read.as_ref().cloned().unwrap_or_default();
        read.map(|_| ())
    }

    /// Whether the folder the state is kept in, Draggy's data folder, lies inside `project`.
    fn data_folder_is_in(&self, project: &Path) -> bool {
        let file = self.lock().file.clone();
        file.as_deref()
            .and_then(Path::parent)
            .is_some_and(|data| real(data).starts_with(real(project)))
    }

    /// Starts a session for a VM about to boot: refuses what cannot be protected, pins the repository and lists the
    /// `.git` entries. Returns the project's real path, the key every later call takes.
    pub fn open(&self, project: &Path) -> Result<PathBuf, SandboxError> {
        if self.lock().file.is_none() {
            return Err(SandboxError::Boot(format!(
                "The sandbox cannot start: Draggy has not loaded {STATE_FILE}, so it could not tell later which git folders the sandbox made"
            )));
        }
        let shared = inspect(project)?.map(|share| real(&share.folder));
        let project = real(project);
        // Before the lock: a large tree takes a while.
        let current = scan(&project);
        let watched = fingerprints(&project, &current, shared.as_deref());
        let mut inner = self.lock();
        refresh(&mut inner, None);
        if let Some(live) = inner.live.get_mut(&project) {
            live.sessions += 1;
            return Ok(project);
        }
        let previous = inner.projects.get(&project);
        let mut flagged: BTreeSet<String> = previous
            .map(|record| record.flagged.intersection(&current).cloned().collect())
            .unwrap_or_default();
        let mut changed = BTreeSet::new();
        // A session that never closed may have left entries its last scan missed.
        if let Some(previous) = previous.filter(|record| !record.closed) {
            flagged.extend(current.difference(&previous.baseline).cloned());
            changed.extend(
                watched
                    .iter()
                    .filter(|(entry, now)| {
                        previous
                            .fingerprints
                            .get(*entry)
                            .is_some_and(|then| then != *now)
                    })
                    .map(|(entry, _)| entry.clone()),
            );
        }
        let pin = discover(&project)
            .filter(|found| !is_flagged(&project, &flagged, &found.entry))
            .and_then(|found| found.pin.ok());
        let record = Record {
            pin,
            baseline: current,
            flagged,
            closed: false,
            fingerprints: watched,
            changed,
        };
        inner.projects.insert(project.clone(), record);
        let scans = Arc::new(watch::channel(0).0);
        inner
            .live
            .insert(project.clone(), Live { sessions: 1, scans });
        save(&mut inner, &project);
        Ok(project)
    }

    /// Lists the project's `.git` entries again and flags those that were not there when its VM started, and
    /// notes the repositories there at the start whose fingerprint changed.
    pub fn rescan(&self, project: &Path) {
        let current = scan(project);
        let Some(watched) = self.lock().projects.get(project).map(|record| {
            let still = record
                .fingerprints
                .keys()
                .filter(|entry| current.contains(*entry));
            still.cloned().collect::<BTreeSet<_>>()
        }) else {
            return;
        };
        let now = fingerprints(project, &watched, None);
        let mut inner = self.lock();
        let Some(record) = inner.projects.get_mut(project) else {
            return;
        };
        let before = (record.flagged.len(), record.changed.len());
        let new: Vec<String> = current.difference(&record.baseline).cloned().collect();
        record.flagged.extend(new);
        let differ = now
            .into_iter()
            .filter(|(entry, print)| record.fingerprints.get(entry) != Some(print));
        let differ: Vec<String> = differ.map(|(entry, _)| entry).collect();
        record.changed.extend(differ);
        if (record.flagged.len(), record.changed.len()) != before {
            save(&mut inner, project);
        }
    }

    /// Ends a session with a last scan, since a background process can write after the last run.
    pub fn close(&self, project: &Path) {
        self.rescan(project);
        let mut inner = self.lock();
        if leave(&mut inner, project) {
            if let Some(record) = inner.projects.get_mut(project) {
                record.closed = true;
            }
            save(&mut inner, project);
        }
    }

    /// Ends a session without its last scan, as a dropped VM does; the next start scans as after a crash.
    pub fn abandon(&self, project: &Path) {
        leave(&mut self.lock(), project);
    }

    fn scan_started(&self, project: &Path) -> Option<Pending> {
        let inner = self.lock();
        let scans = inner.live.get(project)?.scans.clone();
        scans.send_modify(|count| *count += 1);
        Some(Pending(scans))
    }

    /// Waits for the project's scans in flight.
    pub async fn settled(&self, project: &Path) {
        let scans = self
            .lock()
            .live
            .get(project)
            .map(|live| live.scans.subscribe());
        if let Some(mut scans) = scans {
            let _ = scans.wait_for(|count| *count == 0).await;
        }
    }

    /// The one decision on how Draggy runs git in `cwd`. Waits for the owning project's scans in flight first.
    pub async fn plan(&self, cwd: &Path) -> GitPlan {
        let cwd = real(cwd);
        let project = {
            let mut inner = self.lock();
            refresh(&mut inner, None);
            if let Some(off) = &inner.unreadable {
                return GitPlan::Off(off.clone());
            }
            let Some(project) = owner(&inner, &cwd) else {
                return GitPlan::Free;
            };
            project
        };
        self.settled(&project).await;
        let record = self.lock().projects.get(&project).cloned();
        decide(&project, record.as_ref(), &cwd)
    }

    /// `notice` once the project's scans in flight end, whether or not a VM runs for it now.
    pub async fn notice_settled(&self, project: &Path) -> Notice {
        self.settled(&real(project)).await;
        self.notice(project)
    }

    pub fn notice(&self, project: &Path) -> Notice {
        let project = real(project);
        let mut inner = self.lock();
        refresh(&mut inner, None);
        let record = inner.projects.get(&project);
        let planted = record
            .map(|record| {
                record
                    .flagged
                    .iter()
                    .map(|key| absolute(&project, key))
                    .collect()
            })
            .unwrap_or_default();
        let changed = record
            .map(|record| {
                record
                    .changed
                    .iter()
                    .map(|key| absolute(&project, key))
                    .collect()
            })
            .unwrap_or_default();
        let record = record.cloned();
        let unreadable = inner.unreadable.clone();
        drop(inner);
        let git_off = unreadable.or_else(|| match decide(&project, record.as_ref(), &project) {
            GitPlan::Off(off @ (GitOff::Unpinned(_) | GitOff::Away(_))) => Some(off),
            _ => None,
        });
        Notice {
            planted,
            changed,
            git_off,
        }
    }
}

fn read_state(file: &Path) -> Result<BTreeMap<PathBuf, Record>, String> {
    let bytes = match fs::read(file) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(BTreeMap::new()),
        read => read.map_err(|error| error.to_string())?,
    };
    let state: StateFile = serde_json::from_slice(&bytes).map_err(|error| error.to_string())?;
    if state.version != STATE_VERSION {
        return Err(format!("version {} is not one Draggy reads", state.version));
    }
    Ok(state.projects)
}

fn stamp(file: &Path) -> Option<(SystemTime, u64)> {
    let meta = fs::metadata(file).ok()?;
    Some((meta.modified().ok()?, meta.len()))
}

/// Takes in what the app or the CLI saved since this process last read or wrote the file. Projects with a VM here,
/// and `keep`, stay as this process has them: only the process running a project's VM changes its record.
fn refresh(inner: &mut Inner, keep: Option<&Path>) {
    let Some(file) = inner.file.clone() else {
        return;
    };
    let now = stamp(&file);
    if now == inner.stamp {
        return;
    }
    inner.stamp = now;
    match read_state(&file) {
        Ok(projects) => {
            inner.unreadable = None;
            for (project, record) in projects {
                if !inner.live.contains_key(&project) && keep != Some(project.as_path()) {
                    inner.projects.insert(project, record);
                }
            }
        }
        Err(error) => inner.unreadable = Some(GitOff::Unreadable { file, error }),
    }
}

/// Writes through a temporary file, so a crash mid-write leaves the old state. Never over an unreadable file. Under
/// a lock file, first reads what another process saved, so writing `project` keeps the records it made.
fn save(inner: &mut Inner, project: &Path) {
    let Some(file) = inner.file.clone() else {
        return;
    };
    let lock = file
        .parent()
        .map_or(Ok(()), fs::create_dir_all)
        .and_then(|()| fs::File::create(file.with_extension("lock")))
        .and_then(|lock| lock.lock().map(|()| lock));
    if let Err(error) = lock {
        tracing::warn!(target: "sandbox.git", %error, "state not saved");
        return;
    }
    // Another write can keep the length and the coarse modification time, so the stamp alone could miss it.
    inner.stamp = None;
    refresh(inner, Some(project));
    if inner.unreadable.is_some() {
        return;
    }
    let state = serde_json::json!({ "version": STATE_VERSION, "projects": inner.projects });
    let partial = file.with_extension(format!("{}.partial", crate::spawn::current_pid()));
    let written = fs::write(&partial, state.to_string()).and_then(|()| fs::rename(&partial, &file));
    if let Err(error) = written {
        tracing::warn!(target: "sandbox.git", %error, "state not saved");
    }
    inner.stamp = stamp(&file);
}

/// How git runs in `cwd` inside `project`. Once a session closed with its last scan, a repository that is not flagged
/// was made on the host, so it is trusted though no VM pinned it.
fn decide(project: &Path, record: Option<&Record>, cwd: &Path) -> GitPlan {
    let Some(record) = record else {
        return GitPlan::Free;
    };
    if let Some(pin) = &record.pin {
        return GitPlan::Pinned(pin.clone());
    }
    let Some(Found { entry, pin }) = discover(cwd) else {
        return GitPlan::Off(GitOff::NoRepo);
    };
    let flagged = is_flagged(project, &record.flagged, &entry);
    match pin {
        Ok(pin) if record.closed && !flagged => GitPlan::Pinned(pin),
        Err(io::ErrorKind::CrossesDevices) if !flagged => GitPlan::Off(GitOff::Away(entry)),
        _ => GitPlan::Off(GitOff::Unpinned(entry)),
    }
}

/// Whether the last session of the project left.
fn leave(inner: &mut Inner, project: &Path) -> bool {
    let Some(live) = inner.live.get_mut(project) else {
        return false;
    };
    live.sessions -= 1;
    if live.sessions > 0 {
        return false;
    }
    inner.live.remove(project);
    true
}

/// The recorded project holding `cwd`, the innermost when several do.
fn owner(inner: &Inner, cwd: &Path) -> Option<PathBuf> {
    inner
        .projects
        .keys()
        .filter(|project| cwd.starts_with(project))
        .max_by_key(|project| project.components().count())
        .cloned()
}

/// A session's place in the global guard. Dropped without `stop`, it leaves the project open, as a crash would.
struct Session {
    project: PathBuf,
    closed: bool,
}

impl Drop for Session {
    fn drop(&mut self) {
        if !self.closed {
            GLOBAL.abandon(&self.project);
        }
    }
}

/// Any backend with the `.git` checks around it: refusal and pin at start, a scan after every run and at stop.
pub struct Guarded<S> {
    inner: S,
    session: Session,
}

impl<S> Guarded<S> {
    /// The `.git` entries the guest made so far and whether Draggy's git is off, once the scans in flight end.
    pub async fn notice(&self) -> Notice {
        GLOBAL.notice_settled(&self.session.project).await
    }

    pub fn inner(&self) -> &S {
        &self.inner
    }
}

impl<S> Sandbox for Guarded<S>
where
    S: Sandbox + Send + Sync,
    S::Config: AsRef<VmConfig> + Send,
{
    type Config = S::Config;

    async fn start(config: S::Config) -> Result<Self, SandboxError> {
        let project = config.as_ref().project.clone();
        let project = tokio::task::spawn_blocking(move || GLOBAL.open(&project))
            .await
            .map_err(|error| SandboxError::Boot(error.to_string()))??;
        let session = Session {
            project,
            closed: false,
        };
        let inner = S::start(config).await?;
        Ok(Self { inner, session })
    }

    /// The scan runs after the result is back; git for the project waits for it.
    async fn exec(
        &self,
        request: &ExecRequest,
        cancel: &CancelToken,
        limits: CaptureLimits,
    ) -> Result<ExecOutput, SandboxError> {
        let output = self.inner.exec(request, cancel, limits).await;
        if let Some(pending) = GLOBAL.scan_started(&self.session.project) {
            let project = self.session.project.clone();
            tokio::task::spawn_blocking(move || {
                GLOBAL.rescan(&project);
                drop(pending);
            });
        }
        output
    }

    async fn stop(self) {
        let Self { inner, mut session } = self;
        inner.stop().await;
        GLOBAL.settled(&session.project).await;
        let project = session.project.clone();
        let _ = tokio::task::spawn_blocking(move || GLOBAL.close(&project)).await;
        session.closed = true;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::git::{Git, RepoState};
    use crate::spawn::{self, Captured};

    /// A folder git takes for a repository, made without git.
    fn repository_at(dir: &Path) {
        fs::create_dir_all(dir.join("objects")).expect("objects");
        fs::create_dir_all(dir.join("refs")).expect("refs");
        fs::write(dir.join("HEAD"), "ref: refs/heads/main\n").expect("HEAD");
    }

    fn project() -> (tempfile::TempDir, PathBuf) {
        let dir = tempfile::tempdir().expect("temp dir");
        let root = real(dir.path());
        (dir, root)
    }

    /// A guard that has read its state, as the app's and the CLI's have before any VM starts.
    fn loaded() -> (tempfile::TempDir, GitGuard) {
        let (state, dir) = project();
        let guard = GitGuard::default();
        guard.load(&dir.join(STATE_FILE)).expect("readable");
        (state, guard)
    }

    /// Loads the process's guard from `state` for one test at a time, since loading forgets the sessions open so far.
    async fn global(state: &Path) -> tokio::sync::MutexGuard<'static, ()> {
        static TURN: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
        let turn = TURN.lock().await;
        let file = state.join(STATE_FILE);
        GitGuard::global().load(&file).expect("readable");
        turn
    }

    fn pinned(git_dir: PathBuf, work_tree: &Path) -> GitPlan {
        GitPlan::Pinned(Pin {
            git_dir,
            work_tree: Some(work_tree.to_path_buf()),
        })
    }

    #[tokio::test]
    async fn the_pin_is_what_discovery_finds_at_start() {
        let (_state, guard) = loaded();
        let (_own, own) = project();
        repository_at(&own.join(".git"));
        guard.open(&own).expect("opens");
        assert_eq!(guard.plan(&own).await, pinned(own.join(".git"), &own));

        let (_main, main) = project();
        let gitdir = main.join(".git/worktrees/wt");
        repository_at(&main.join(".git"));
        fs::create_dir_all(&gitdir).expect("gitdir");
        fs::write(gitdir.join("HEAD"), "ref: refs/heads/wt\n").expect("HEAD");
        fs::write(gitdir.join("commondir"), "../..\n").expect("commondir");
        let (_worktree, worktree) = project();
        fs::write(
            worktree.join(".git"),
            format!("gitdir: {}\n", gitdir.display()),
        )
        .expect("pointer");
        guard.open(&worktree).expect("opens");
        assert_eq!(guard.plan(&worktree).await, pinned(gitdir, &worktree));

        let (_parent, parent) = project();
        repository_at(&parent.join(".git"));
        let sub = parent.join("sub");
        fs::create_dir(&sub).expect("sub");
        guard.open(&sub).expect("opens");
        assert_eq!(guard.plan(&sub).await, pinned(parent.join(".git"), &parent));

        let (_none, none) = project();
        guard.open(&none).expect("opens");
        assert_eq!(guard.plan(&none).await, GitPlan::Off(GitOff::NoRepo));
        let (_other, other) = project();
        assert_eq!(guard.plan(&other).await, GitPlan::Free);
    }

    #[tokio::test]
    async fn a_repository_made_during_a_session_is_flagged_and_never_used() {
        let (_state, guard) = loaded();
        let (_dir, root) = project();
        guard.open(&root).expect("opens");
        repository_at(&root.join(".git"));
        fs::create_dir_all(root.join("node_modules/x/.git")).expect("ignored folder");
        guard.rescan(&root);
        let planted = root.join(".git");
        assert_eq!(
            guard.plan(&root.join("node_modules")).await,
            GitPlan::Off(GitOff::Unpinned(planted.clone()))
        );
        let notice = guard.notice(&root);
        assert_eq!(
            notice.planted,
            [planted.clone(), root.join("node_modules/x/.git")]
        );
        assert_eq!(notice.git_off, Some(GitOff::Unpinned(planted)));
    }

    #[tokio::test]
    async fn git_waits_for_a_scan_in_flight() {
        let (_state, guard) = loaded();
        let (_dir, root) = project();
        guard.open(&root).expect("opens");
        let pending = guard.scan_started(&root).expect("live");
        let plan = guard.plan(&root);
        tokio::pin!(plan);
        let early = tokio::time::timeout(std::time::Duration::from_millis(100), &mut plan).await;
        assert!(early.is_err(), "git ran while a scan was in flight");
        drop(pending);
        assert_eq!(plan.await, GitPlan::Off(GitOff::NoRepo));
    }

    #[test]
    fn a_folder_laid_out_as_a_repository_is_flagged() {
        let (_state, guard) = loaded();
        let (_dir, root) = project();
        fs::create_dir(root.join("objects")).expect("a folder named like part of one");
        fs::create_dir(root.join("linked")).expect("linked");
        fs::write(root.join("linked/commondir"), "../.git\n").expect("half of a linked layout");
        guard.open(&root).expect("opens");
        repository_at(&root.join("deep/bare"));
        fs::write(root.join("HEAD"), "").expect("completes the root's layout");
        fs::create_dir(root.join("refs")).expect("completes the root's layout");
        // git takes HEAD with a commondir naming a repository for one, as worktrees are.
        fs::write(root.join("linked/HEAD"), "ref: refs/heads/main\n").expect("completes it");
        guard.rescan(&root);
        assert_eq!(
            guard.notice(&root).planted,
            [root.clone(), root.join("deep/bare"), root.join("linked")]
        );
    }

    #[test]
    fn a_vm_does_not_start_before_the_state_is_loaded() {
        let (_dir, root) = project();
        let error = GitGuard::default().open(&root).expect_err("refused");
        assert!(error.to_string().contains(STATE_FILE), "{error}");
        let (_state, guard) = loaded();
        guard.open(&root).expect("opens once loaded");
    }

    #[test]
    fn a_changed_config_hook_or_attributes_in_a_nested_repository_is_reported() {
        let (_state, guard) = loaded();
        let (_dir, root) = project();
        repository_at(&root.join(".git"));
        let (hooked, attributed) = (root.join("vendor/x/.git"), root.join("vendor/y"));
        repository_at(&hooked);
        repository_at(&attributed);
        fs::create_dir(attributed.join("info")).expect("info");
        guard.open(&root).expect("opens");
        guard.rescan(&root);
        assert_eq!(guard.notice(&root), Notice::default());
        // The project's own `.git` is shared read-only, so only the host changes it.
        fs::write(root.join(".git/config"), "[core]\n").expect("own config");
        fs::create_dir(hooked.join("hooks")).expect("hooks");
        fs::write(hooked.join("hooks/post-checkout"), "#!/bin/sh\n").expect("hook");
        fs::write(attributed.join("info/attributes"), "* filter=x\n").expect("attributes");
        guard.rescan(&root);
        let notice = guard.notice(&root);
        assert_eq!(notice.changed, [hooked.clone(), attributed]);
        assert!(notice.planted.is_empty(), "{notice:?}");
        assert!(
            hooked.join("hooks/post-checkout").exists(),
            "reported, never touched"
        );
    }

    /// Names of places that no test computer has, so that a test that asks for one would only wait.
    const AWAY: &str = "//host.invalid/share/git";

    /// What `inspect` names as leading to another computer.
    fn away(project: &Path) -> Option<PathBuf> {
        match inspect(project) {
            Err(SandboxError::GitAway(path)) => Some(path),
            _ => None,
        }
    }

    #[test]
    fn a_project_whose_repository_is_away_is_not_shared() {
        let (_dir, root) = project();
        let text = |name: &str, text: String| fs::write(root.join(name), text).expect("a file");
        text(".git", format!("gitdir: {AWAY}\n"));
        assert_eq!(away(&root), Some(root.join(".git")));

        repository_at(&root.join("wt"));
        text("wt/commondir", format!("{AWAY}\n"));
        text(".git", "gitdir: wt\n".to_owned());
        assert_eq!(away(&root), Some(root.join(".git")));

        text("wt/commondir", "nowhere\n".to_owned());
        inspect(&root).expect_err("leads nowhere");
        assert_eq!(discover(&root.join("wt")).map(|found| found.entry), None);

        fs::remove_file(root.join(".git")).expect("the file");
        text("HEAD", "ref: refs/heads/main\n".to_owned());
        text("commondir", format!("{AWAY}\n"));
        assert_eq!(away(&root), Some(root.clone()), "not called a bare one");
    }

    /// Git must stay off there: going on to the repository above would hide the one that was not looked at.
    #[tokio::test]
    async fn git_stays_off_where_a_repository_is_away() {
        for name in [".git", "commondir"] {
            let (_state, guard) = loaded();
            let (_dir, root) = project();
            let sub = root.join("sub");
            fs::create_dir(&sub).expect("sub");
            repository_at(&root);
            let entry = if name == ".git" {
                fs::write(sub.join(name), format!("gitdir: {AWAY}\n")).expect("pointer");
                sub.join(name)
            } else {
                fs::write(sub.join(name), format!("{AWAY}\n")).expect("commondir");
                fs::write(sub.join("HEAD"), "ref: refs/heads/main\n").expect("HEAD");
                sub.clone()
            };
            let found = discover(&sub).expect("found");
            assert_eq!(found.entry, entry);
            assert_eq!(found.pin, Err(io::ErrorKind::CrossesDevices));

            let record = Record {
                closed: true,
                ..Record::default()
            };
            guard.lock().projects.insert(root.clone(), record);
            let off = GitPlan::Off(GitOff::Away(entry.clone()));
            assert_eq!(guard.plan(&sub).await, off, "{name}");
            // One that a sandbox made is to be removed, wherever it leads.
            let flagged = key(entry.strip_prefix(&root).expect("inside"));
            let record = Record {
                closed: true,
                flagged: [flagged].into(),
                ..Record::default()
            };
            guard.lock().projects.insert(root.clone(), record);
            let off = GitPlan::Off(GitOff::Unpinned(entry));
            assert_eq!(guard.plan(&sub).await, off, "{name}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_repository_that_became_a_link_away_is_reported() {
        let (_state, guard) = loaded();
        let (_dir, root) = project();
        let (gone, informed) = (root.join("a/.git"), root.join("b/.git"));
        repository_at(&gone);
        repository_at(&informed);
        guard.open(&root).expect("opens");
        fs::rename(&gone, root.join("a/old")).expect("moved");
        crate::same_disk::link_folder(&gone, Path::new(AWAY));
        crate::same_disk::link_folder(&informed.join("info"), Path::new(AWAY));
        guard.rescan(&root);
        assert_eq!(guard.notice(&root).changed, [gone, informed]);
    }

    #[test]
    fn a_repository_reached_through_a_link_on_this_disk_is_found() {
        let (_main, main) = project();
        repository_at(&main.join("real/.git/worktrees/wt"));
        repository_at(&main.join("real/.git"));
        fs::write(main.join("real/.git/worktrees/wt/commondir"), "../..\n").expect("commondir");
        crate::same_disk::link_folder(&main.join("link"), &main.join("real"));
        let root = main.join("wt");
        fs::create_dir(&root).expect("a folder");
        for start in [
            "../link".to_owned(),
            main.join("link").display().to_string(),
        ] {
            let pointer = format!("gitdir: {start}/.git/worktrees/wt\n");
            fs::write(root.join(".git"), pointer).expect("pointer");
            let share = inspect(&root).expect("allowed").expect("a repository");
            assert_eq!(share.folder, main.join("real/.git"));
            assert_eq!(share.worktree, Some(PathBuf::from("worktrees").join("wt")));
            let pin = discover(&root).expect("found").pin.expect("looked into");
            assert_eq!(pin.git_dir, main.join("real/.git/worktrees/wt"));
        }
    }

    #[test]
    fn a_bare_repository_as_the_project_is_refused() {
        let (_dir, root) = project();
        repository_at(&root);
        let (_state, guard) = loaded();
        let error = guard.open(&root).expect_err("refused");
        assert!(error.to_string().contains("bare"), "{error}");
    }

    /// A fresh guard on the same state file, as after Draggy restarts.
    fn restart(file: &Path) -> GitGuard {
        let guard = GitGuard::default();
        guard.load(file).expect("readable");
        guard
    }

    /// The app and the CLI each hold a guard on the one file; what one records, the other sees before its git runs.
    #[tokio::test]
    async fn what_another_process_records_is_seen_before_git_runs() {
        let (_state, state) = project();
        let file = state.join(STATE_FILE);
        let (_dir, root) = project();
        let cli = restart(&file);
        let app = restart(&file);
        assert_eq!(cli.plan(&root).await, GitPlan::Free);
        app.open(&root).expect("opens");
        repository_at(&root.join(".git"));
        app.close(&root);
        let off = GitPlan::Off(GitOff::Unpinned(root.join(".git")));
        assert_eq!(cli.plan(&root).await, off);
        assert_eq!(cli.notice(&root).planted, [root.join(".git")]);
    }

    #[tokio::test]
    async fn a_save_keeps_what_another_process_recorded_meanwhile() {
        let (_state, state) = project();
        let file = state.join(STATE_FILE);
        let (_app_dir, in_app) = project();
        let (_cli_dir, in_cli) = project();
        let cli = restart(&file);
        let app = restart(&file);
        cli.open(&in_cli).expect("opens");
        app.open(&in_app).expect("opens");
        repository_at(&in_app.join(".git"));
        app.close(&in_app);
        cli.close(&in_cli);
        let off = GitPlan::Off(GitOff::Unpinned(in_app.join(".git")));
        assert_eq!(restart(&file).plan(&in_app).await, off);
    }

    /// Set in the processes `processes_saving_at_once_lose_no_project` starts: the state file and one project.
    const CHILD: &str = "DRAGGY_GIT_STATE_CHILD";

    /// In those processes: five sessions, each planting a repository, as `draggy acp` sessions in one project would.
    #[test]
    fn one_process_of_many() {
        let Some(paths) = std::env::var_os(CHILD) else {
            return;
        };
        let paths = std::env::split_paths(&paths).collect::<Vec<_>>();
        let guard = restart(&paths[0]);
        for round in 0..5 {
            let project = guard.open(&paths[1]).expect("opens");
            fs::create_dir_all(project.join(format!("planted{round}/.git"))).expect("plant");
            guard.rescan(&project);
            guard.close(&project);
        }
    }

    #[tokio::test]
    async fn processes_saving_at_once_lose_no_project() {
        let (_state, state) = project();
        let file = state.join(STATE_FILE);
        let me = std::env::current_exe().expect("test binary");
        let mut dirs = Vec::new();
        for _ in 0..20 {
            let projects: Vec<_> = (0..4).map(|_| project()).collect();
            let children: Vec<_> = projects
                .iter()
                .map(|(_, root)| {
                    let paths = std::env::join_paths([&file, root]).expect("paths");
                    let args = ["vm::git_guard::tests::one_process_of_many", "--exact"];
                    spawn::spawn_hidden(&me, &args, |command| {
                        command.env(CHILD, paths);
                    })
                    .expect("starts")
                })
                .collect();
            for child in children {
                let output = child.wait_with_output().await.expect("runs");
                assert!(output.status.success(), "{output:?}");
            }
            dirs.extend(projects);
            let guard = restart(&file);
            for (_, root) in &dirs {
                assert_eq!(guard.notice(root).planted.len(), 5, "{root:?} lost");
            }
        }
    }

    #[tokio::test]
    async fn a_repository_the_user_makes_after_a_closed_session_is_trusted() {
        let (_state, state) = project();
        let file = state.join(STATE_FILE);
        let (_dir, root) = project();
        let guard = restart(&file);
        guard.open(&root).expect("opens");
        guard.close(&root);
        repository_at(&root.join(".git"));
        assert_eq!(guard.plan(&root).await, pinned(root.join(".git"), &root));
        let guard = restart(&file);
        assert_eq!(guard.plan(&root).await, pinned(root.join(".git"), &root));
        assert_eq!(guard.notice(&root), Notice::default());
    }

    #[tokio::test]
    async fn an_unpinned_repository_is_not_trusted_while_open_or_once_flagged() {
        let (_state, guard) = loaded();
        let (_open, open) = project();
        guard.open(&open).expect("opens");
        repository_at(&open.join(".git"));
        let off = GitPlan::Off(GitOff::Unpinned(open.join(".git")));
        assert_eq!(guard.plan(&open).await, off, "the session is still open");

        let (_flagged, flagged) = project();
        guard.open(&flagged).expect("opens");
        repository_at(&flagged.join(".git"));
        guard.close(&flagged);
        let off = GitPlan::Off(GitOff::Unpinned(flagged.join(".git")));
        assert_eq!(guard.plan(&flagged).await, off, "the last scan flagged it");
    }

    #[tokio::test]
    async fn after_a_crash_what_appeared_since_the_start_is_flagged() {
        let (_state, state) = project();
        let file = state.join(STATE_FILE);
        let (_dir, root) = project();
        let guard = restart(&file);
        guard.open(&root).expect("opens");
        repository_at(&root.join(".git"));
        // Draggy dies before any scan: no rescan, no close.
        drop(guard);
        let guard = restart(&file);
        guard.open(&root).expect("opens");
        assert_eq!(
            guard.plan(&root).await,
            GitPlan::Off(GitOff::Unpinned(root.join(".git")))
        );
        assert_eq!(guard.notice(&root).planted, [root.join(".git")]);
    }

    #[tokio::test]
    async fn a_flagged_path_stays_flagged_until_it_is_removed() {
        let (_state, state) = project();
        let file = state.join(STATE_FILE);
        let (_dir, root) = project();
        let guard = restart(&file);
        guard.open(&root).expect("opens");
        repository_at(&root.join(".git"));
        guard.close(&root);

        let guard = restart(&file);
        guard.open(&root).expect("opens");
        assert_eq!(guard.notice(&root).planted, [root.join(".git")]);
        assert_eq!(
            guard.plan(&root).await,
            GitPlan::Off(GitOff::Unpinned(root.join(".git")))
        );
        guard.close(&root);

        fs::remove_dir_all(root.join(".git")).expect("removed");
        let guard = restart(&file);
        guard.open(&root).expect("opens");
        assert_eq!(guard.notice(&root), Notice::default());
    }

    #[tokio::test]
    async fn an_unreadable_state_turns_git_off_and_is_left_alone() {
        let (_state, state) = project();
        let (_dir, root) = project();
        repository_at(&root.join(".git"));
        for text in ["{not json", r#"{"version": 2, "projects": {}}"#] {
            let file = state.join(STATE_FILE);
            fs::write(&file, text).expect("state");
            let guard = GitGuard::default();
            let error = guard.load(&file).expect_err("unreadable");
            assert!(matches!(error, GitOff::Unreadable { .. }), "{error:?}");
            assert_eq!(guard.plan(&root).await, GitPlan::Off(error.clone()));
            guard.open(&root).expect("opens");
            guard.close(&root);
            assert_eq!(guard.plan(&root).await, GitPlan::Off(error));
            assert_eq!(fs::read_to_string(&file).expect("kept"), text);
        }
    }

    #[test]
    fn a_missing_state_is_a_first_run() {
        let (_state, state) = project();
        assert_eq!(GitGuard::default().load(&state.join("none.json")), Ok(()));
    }

    #[tokio::test]
    async fn a_project_that_holds_the_data_folder_is_not_shared() {
        let (_dir, root) = project();
        let data = root.join("Draggy");
        fs::create_dir(&data).expect("folder");
        let _turn = global(&data).await;
        assert!(inspect(&root).is_err_and(|error| error.to_string().contains("data folder")));
        assert_eq!(inspect(&data.join("chat")).expect("allowed"), None);
    }

    #[test]
    fn a_project_without_git_shares_nothing_more() {
        let (_dir, root) = project();
        assert_eq!(inspect(&root).expect("allowed"), None);
    }

    #[test]
    fn a_git_folder_is_shared_where_it_is() {
        let (_dir, root) = project();
        fs::create_dir(root.join(".git")).expect("folder");
        let share = inspect(&root).expect("found").expect("shared");
        assert_eq!(share.folder, root.join(".git"));
        assert_eq!(share.worktree, None);
    }

    #[test]
    fn a_worktree_shares_its_whole_repository() {
        let (_main, main) = project();
        let gitdir = main.join(".git/worktrees/wt");
        fs::create_dir_all(&gitdir).expect("gitdir");
        fs::write(gitdir.join("commondir"), "../..\n").expect("commondir");
        let (_dir, root) = project();
        fs::write(root.join(".git"), format!("gitdir: {}\n", gitdir.display())).expect("pointer");
        let share = inspect(&root).expect("found").expect("shared");
        assert_eq!(share.folder, main.join(".git"));
        assert_eq!(share.worktree, Some(PathBuf::from("worktrees/wt")));
    }

    #[cfg(unix)]
    #[test]
    fn a_git_link_or_a_pointer_that_leads_nowhere_is_refused() {
        let (_dir, root) = project();
        std::os::unix::fs::symlink(&root, root.join(".git")).expect("link");
        assert!(inspect(&root).is_err());
        let (_dir, root) = project();
        fs::write(root.join(".git"), "gitdir: missing\n").expect("pointer");
        assert!(inspect(&root).is_err());
        fs::write(root.join(".git"), "something else\n").expect("pointer");
        assert!(inspect(&root).is_err());
    }

    async fn host_git(dir: &Path, rest: &[&str]) -> bool {
        let mut argv = vec!["-c", "user.email=t@t", "-c", "user.name=t"];
        argv.extend_from_slice(rest);
        crate::spawn::exec_hidden("git", &argv, |command| {
            command.current_dir(dir);
        })
        .await
        .is_ok_and(|output| output.status.success())
    }

    fn branch(state: RepoState) -> Option<String> {
        match state {
            RepoState::Repo { status, .. } => status.branch,
            other => panic!("expected a repository, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn draggys_git_reads_the_pinned_repository_not_a_planted_one() {
        let (_dir, parent) = project();
        if !host_git(&parent, &["init", "-q", "-b", "main"]).await {
            draggy_testkit::skip_without("git", "git is not installed");
            return;
        }
        assert!(host_git(&parent, &["commit", "-q", "--allow-empty", "-m", "one"]).await);
        let root = parent.join("app");
        fs::create_dir(&root).expect("subfolder");
        let (_state, state) = project();
        let _turn = global(&state).await;
        let guard = GitGuard::global();
        guard.open(&root).expect("opens");
        assert!(host_git(&root, &["init", "-q", "-b", "planted"]).await);
        assert!(host_git(&root, &["commit", "-q", "--allow-empty", "-m", "two"]).await);
        let git = Git::default();
        let state = git.status(&root).await.expect("status");
        assert_eq!(branch(state), Some("main".into()));
        guard.close(&root);

        let (_dir, none) = project();
        guard.open(&none).expect("opens");
        assert!(host_git(&none, &["init", "-q", "-b", "planted"]).await);
        assert_eq!(git.status(&none).await, Ok(RepoState::NotRepo));
        guard.close(&none);
    }

    /// Runs nothing; each command names a folder to create in the project, as a guest would.
    struct Mkdir(PathBuf);

    impl Sandbox for Mkdir {
        type Config = VmConfig;

        async fn start(config: VmConfig) -> Result<Self, SandboxError> {
            Ok(Self(config.project))
        }

        async fn exec(
            &self,
            request: &ExecRequest,
            _: &CancelToken,
            _: CaptureLimits,
        ) -> Result<ExecOutput, SandboxError> {
            fs::create_dir_all(self.0.join(&request.command)).map_err(SandboxError::Agent)?;
            Ok(ExecOutput {
                exit: None,
                cancelled: false,
                stdout: Captured::default(),
                stderr: Captured::default(),
            })
        }

        async fn stop(self) {}
    }

    #[tokio::test]
    async fn the_wrapper_scans_after_each_run_and_closes_on_stop() {
        let (_dir, root) = project();
        let config = VmConfig {
            project: root.clone(),
            network: false,
            vcpus: 1,
            ram_mib: 512,
        };
        let (_state, state) = project();
        let _turn = global(&state).await;
        let vm = Guarded::<Mkdir>::start(config).await.expect("starts");
        let run = |command: &str| ExecRequest {
            command: command.into(),
            ..ExecRequest::default()
        };
        let limits = CaptureLimits::unbounded();
        vm.exec(&run("src"), &CancelToken::new(), limits)
            .await
            .expect("runs");
        assert_eq!(vm.notice().await, Notice::default());
        vm.exec(&run("src/.git"), &CancelToken::new(), limits)
            .await
            .expect("runs");
        assert_eq!(vm.notice().await.planted, [root.join("src/.git")]);
        // A background process writes after the last run; the scan at stop still sees it.
        fs::create_dir_all(root.join("late/.git")).expect("late");
        vm.stop().await;
        let record = GitGuard::global().lock().projects[&root].clone();
        assert!(record.flagged.contains("late/.git"), "{record:?}");
        assert!(record.closed);
        assert!(!GitGuard::global().lock().live.contains_key(&root));
    }
}
