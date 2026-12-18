//! The SSH backend: commands run on a host from the user's `~/.ssh/config`, in a copy of the project under
//! `~/.draggy/work`. Before each run the files changed here go there; after it the files the run changed come back
//! here, so the checkpoint store sees them as any other edit and Undo and Rewind work. A file edited here while a run
//! changed it there keeps the edit here, and the remote copy is saved aside and named in the run's output.
//!
//! The network setting does not apply: the remote host has whatever network it has.

use std::collections::{BTreeSet, HashMap};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, SystemTime};

use sha2::{Digest, Sha256};
use tokio::io::AsyncWriteExt;
use tokio::sync::Mutex;

use super::container::{KILL, RUN, RUN_MARK, Sink, exit_from, read_some, run_within};
use super::git_guard::Guarded;
use super::pool::Pool;
use super::{
    ExecOutput, ExecRequest, GUEST_PROJECT, Sandbox, SandboxError, VmConfig, guest_request,
};
use crate::spawn::{self, CancelToken, CaptureLimits, Stream};

pub type SshPool = Pool<Guarded<SshSandbox>>;

/// One call that moves no project files.
const ANSWER: Duration = Duration::from_secs(30);
/// One copy of files either way.
const COPY: Duration = Duration::from_secs(30 * 60);
/// The folder on the remote host, relative to its home, that holds every project's copy.
const REMOTE_ROOT: &str = ".draggy/work";
/// Never copied: git stays on this computer, where the git guard watches it.
const SKIPPED: &str = ".git";

static NEXT_RUN: AtomicU32 = AtomicU32::new(0);

/// Called for each file a run changed that came back here: the project, the file, its bytes before (None when it
/// was not there) and after (None when the run deleted it). The app records it as a checkpoint.
pub type OnSync = dyn Fn(&Path, &Path, Option<&[u8]>, Option<&[u8]>) + Send + Sync;

#[derive(Clone)]
pub struct SyncHook(pub std::sync::Arc<OnSync>);

impl std::fmt::Debug for SyncHook {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("SyncHook")
    }
}

#[derive(Clone, Debug)]
pub struct SshConfig {
    pub vm: VmConfig,
    /// A host name or alias from `~/.ssh/config`.
    pub host: String,
    pub ssh: PathBuf,
    pub tar: PathBuf,
    /// Where remote copies that lost to an edit here are saved.
    pub conflicts: PathBuf,
    pub on_sync: Option<SyncHook>,
}

impl AsRef<VmConfig> for SshConfig {
    fn as_ref(&self) -> &VmConfig {
        &self.vm
    }
}

/// A file as it was when the two copies last agreed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Stamp {
    len: u64,
    modified: Option<SystemTime>,
}

pub struct SshSandbox {
    config: SshConfig,
    /// The project's folder on the remote host, relative to its home.
    work: String,
    /// The files both copies hold, by path relative to the project with `/` between parts.
    synced: Mutex<HashMap<String, Stamp>>,
}

impl Sandbox for SshSandbox {
    type Config = SshConfig;

    async fn start(config: SshConfig) -> Result<Self, SandboxError> {
        if !valid_host(&config.host) {
            return Err(SandboxError::Boot(format!(
                "{} is not a host name Draggy accepts.",
                config.host
            )));
        }
        let work = format!("{REMOTE_ROOT}/{}", project_key(&config.vm.project));
        let sandbox = Self {
            config,
            work,
            synced: Mutex::new(HashMap::new()),
        };
        // A fresh copy each start, so files a crashed session left there never come back.
        let fresh = format!("rm -rf {0} && mkdir -p {0}", sh_quote(&sandbox.work));
        sandbox
            .remote(&fresh, ANSWER)
            .await
            .map_err(SandboxError::Boot)?;
        let mut synced = sandbox.synced.lock().await;
        sandbox
            .push(&mut synced)
            .await
            .map_err(SandboxError::Boot)?;
        drop(synced);
        Ok(sandbox)
    }

    async fn exec(
        &self,
        request: &ExecRequest,
        cancel: &CancelToken,
        limits: CaptureLimits,
    ) -> Result<ExecOutput, SandboxError> {
        if cancel.is_cancelled() {
            return Ok(Sink::new(limits, None).finish(None));
        }
        let guest = guest_request(request)?;
        let cwd = guest.cwd.strip_prefix(GUEST_PROJECT).unwrap_or_default();
        let run = format!(
            "{}-{}",
            spawn::current_pid(),
            NEXT_RUN.fetch_add(1, Ordering::Relaxed)
        );
        let mark = format!("{}.mark-{run}", self.work);
        {
            let mut synced = self.synced.lock().await;
            self.push(&mut synced).await.map_err(SandboxError::Boot)?;
            self.remote(&format!("touch {}", sh_quote(&mark)), ANSWER)
                .await
                .map_err(SandboxError::Boot)?;
        }
        let mut script = format!("cd {} && ", sh_quote(&format!("{}{cwd}", self.work)));
        for (key, value) in &guest.env {
            if valid_name(key) {
                script.push_str(&format!("export {key}={}; ", sh_quote(value)));
            }
        }
        script.push_str(&format!(
            "{RUN_MARK}={} exec /bin/sh -c {}",
            sh_quote(&run),
            sh_quote(RUN)
        ));
        let args = self.ssh_args(&script);
        let mut child = spawn::spawn_hidden_with_input(&self.config.ssh, &args, |_| {})
            .map_err(SandboxError::Agent)?;
        if let Some(mut stdin) = child.stdin.take() {
            let command = request.command.clone();
            tokio::spawn(async move {
                let _ = stdin.write_all(command.as_bytes()).await;
                let _ = stdin.shutdown().await;
            });
        }
        let (Some(mut stdout_pipe), Some(mut stderr_pipe)) =
            (child.stdout.take(), child.stderr.take())
        else {
            return Err(SandboxError::Agent(io::Error::other(
                "ssh has no output pipes",
            )));
        };
        let mut sink = Sink::new(limits, request.output.as_ref());
        let (mut stdout_open, mut stderr_open) = (true, true);
        let mut stdout_buffer = vec![0u8; 8192];
        let mut stderr_buffer = vec![0u8; 8192];
        let (mut stdout_cut, mut stderr_cut) = (Vec::new(), Vec::new());
        let mut cancelled = false;
        while stdout_open || stderr_open {
            tokio::select! {
                read = read_some(&mut stdout_pipe, &mut stdout_buffer, &mut stdout_cut), if stdout_open => match read {
                    Some(text) => sink.push(Stream::Stdout, &text),
                    None => stdout_open = false,
                },
                read = read_some(&mut stderr_pipe, &mut stderr_buffer, &mut stderr_cut), if stderr_open => match read {
                    Some(text) => sink.push(Stream::Stderr, &text),
                    None => stderr_open = false,
                },
                () = cancel.cancelled() => {
                    let _ = child.kill().await;
                    let kill = format!("/bin/sh -c {} kill {}", sh_quote(KILL), sh_quote(&run));
                    let _ = self.remote(&kill, ANSWER).await;
                    cancelled = true;
                    break;
                }
            }
        }
        let exit = if cancelled {
            None
        } else {
            let status = child.wait().await.map_err(SandboxError::Agent)?;
            Some(exit_from(status.code()))
        };
        // What the run changed comes back even when it was stopped, as it would stay in a local folder.
        let notes = {
            let mut synced = self.synced.lock().await;
            self.pull(&mut synced, &mark).await
        };
        let _ = self
            .remote(&format!("rm -f {}", sh_quote(&mark)), ANSWER)
            .await;
        match notes {
            Ok(notes) => {
                for note in notes {
                    sink.forward(Stream::Stderr, &format!("{note}\n"));
                }
            }
            Err(error) => sink.forward(
                Stream::Stderr,
                &format!("[Draggy could not bring the changed files back: {error}]\n"),
            ),
        }
        Ok(sink.finish(exit))
    }

    /// The remote copy stays, so the next start of the same project is a fresh copy anyway.
    async fn stop(self) {}
}

impl SshSandbox {
    fn ssh_args(&self, script: &str) -> Vec<String> {
        ssh_args(&self.config.host, script)
    }

    /// Runs `script` on the host and returns its stdout, or why it failed.
    async fn remote(&self, script: &str, limit: Duration) -> Result<Vec<u8>, String> {
        let output = run_within(&self.config.ssh, &self.ssh_args(script), limit).await?;
        if output.status.success() {
            Ok(output.stdout)
        } else {
            Err(failure(&output.stderr))
        }
    }

    /// Sends the files that changed here since the copies last agreed and removes there the ones removed here.
    async fn push(&self, synced: &mut HashMap<String, Stamp>) -> Result<(), String> {
        let project = self.config.vm.project.clone();
        let local = tokio::task::spawn_blocking(move || scan(&project))
            .await
            .map_err(|error| error.to_string())?;
        let changed: Vec<&String> = local
            .iter()
            .filter(|(path, stamp)| synced.get(*path) != Some(stamp))
            .map(|(path, _)| path)
            .collect();
        let removed: Vec<&String> = synced
            .keys()
            .filter(|path| !local.contains_key(*path))
            .collect();
        if !removed.is_empty() {
            let list: Vec<String> = removed.iter().map(|path| sh_quote(path)).collect();
            let script = format!("cd {} && rm -f -- {}", sh_quote(&self.work), list.join(" "));
            self.remote(&script, ANSWER).await?;
        }
        if !changed.is_empty() {
            let bytes = self.pack(&changed).await?;
            let script = format!("cd {} && tar -xmf -", sh_quote(&self.work));
            let mut child =
                spawn::spawn_hidden_with_input(&self.config.ssh, &self.ssh_args(&script), |_| {})
                    .map_err(|error| error.to_string())?;
            if let Some(mut stdin) = child.stdin.take() {
                tokio::spawn(async move {
                    let _ = stdin.write_all(&bytes).await;
                    let _ = stdin.shutdown().await;
                });
            }
            let output = tokio::time::timeout(COPY, child.wait_with_output())
                .await
                .map_err(|_| "the copy to the host did not end in time".to_owned())?
                .map_err(|error| error.to_string())?;
            if !output.status.success() {
                return Err(failure(&output.stderr));
            }
        }
        *synced = local;
        Ok(())
    }

    /// A tar archive of `paths`, made by the local tar.
    async fn pack(&self, paths: &[&String]) -> Result<Vec<u8>, String> {
        let scratch = Scratch::new("pack").map_err(|error| error.to_string())?;
        let list = scratch.0.join("list");
        let archive = scratch.0.join("files.tar");
        let mut names = Vec::new();
        for path in paths {
            names.extend_from_slice(path.as_bytes());
            names.push(0);
        }
        std::fs::write(&list, names).map_err(|error| error.to_string())?;
        let args = tar_create_args(&archive, &self.config.vm.project, &list);
        let output = run_within(&self.config.tar, &args, COPY).await?;
        if !output.status.success() {
            return Err(failure(&output.stderr));
        }
        std::fs::read(&archive).map_err(|error| error.to_string())
    }

    /// Brings back what changed there since `mark` and removes here what the run removed there. Returns a line for
    /// each file that kept the edit made here.
    async fn pull(
        &self,
        synced: &mut HashMap<String, Stamp>,
        mark: &str,
    ) -> Result<Vec<String>, String> {
        let changed = format!(
            "cd {} && find . -path ./{SKIPPED} -prune -o -type f -newer {} -print0 | tar -cf - --null -T -",
            sh_quote(&self.work),
            sh_quote(&format!("../{}", mark.rsplit('/').next().unwrap_or(mark))),
        );
        let archive = self.remote(&changed, COPY).await?;
        let listing = format!(
            "cd {} && find . -path ./{SKIPPED} -prune -o -type f -print0",
            sh_quote(&self.work)
        );
        let there: BTreeSet<String> = self
            .remote(&listing, ANSWER)
            .await?
            .split(|&byte| byte == 0)
            .filter(|name| !name.is_empty())
            .map(|name| relative(&String::from_utf8_lossy(name)))
            .collect();
        let scratch = Scratch::new("pull").map_err(|error| error.to_string())?;
        let file = scratch.0.join("files.tar");
        let staging = scratch.0.join("files");
        std::fs::create_dir_all(&staging).map_err(|error| error.to_string())?;
        std::fs::write(&file, &archive).map_err(|error| error.to_string())?;
        let output = run_within(&self.config.tar, &tar_extract_args(&file, &staging), COPY).await?;
        if !output.status.success() {
            return Err(failure(&output.stderr));
        }
        let project = self.config.vm.project.clone();
        let conflicts = self.config.conflicts.clone();
        let hook = self.config.on_sync.clone();
        let mut state = std::mem::take(synced);
        let result = tokio::task::spawn_blocking(move || {
            let notes = apply(
                &project,
                &staging,
                &there,
                &conflicts,
                &mut state,
                hook.as_ref(),
            );
            (notes, state)
        })
        .await
        .map_err(|error| error.to_string())?;
        *synced = result.1;
        drop(scratch);
        Ok(result.0)
    }
}

/// Moves each file of `staging` into `project` unless it changed here since the copies agreed, then removes here the
/// files the host no longer has and that did not change here.
fn apply(
    project: &Path,
    staging: &Path,
    there: &BTreeSet<String>,
    conflicts: &Path,
    synced: &mut HashMap<String, Stamp>,
    hook: Option<&SyncHook>,
) -> Vec<String> {
    // Only read when someone records it.
    let read = |path: &Path| hook.and_then(|_| std::fs::read(path).ok());
    let record = |file: &Path, before: Option<Vec<u8>>, after: Option<Vec<u8>>| {
        if let Some(hook) = hook
            && before != after
        {
            (hook.0)(project, file, before.as_deref(), after.as_deref());
        }
    };
    let mut notes = Vec::new();
    for (path, _) in scan(staging) {
        let target = project.join(&path);
        let now = stamp(&target);
        let agreed = synced.get(&path).copied();
        if now.is_some() && now != agreed {
            let aside = conflicts.join(&path);
            let saved = aside
                .parent()
                .map_or(Ok(()), std::fs::create_dir_all)
                .and_then(|()| std::fs::copy(staging.join(&path), &aside));
            if saved.is_ok() {
                notes.push(format!(
                    "[Kept the edit made here to {path}; the run's copy is at {}]",
                    aside.display()
                ));
            }
            continue;
        }
        let before = read(&target);
        let moved = target
            .parent()
            .map_or(Ok(()), std::fs::create_dir_all)
            .and_then(|()| std::fs::copy(staging.join(&path), &target));
        if moved.is_ok()
            && let Some(stamp) = stamp(&target)
        {
            synced.insert(path, stamp);
            record(&target, before, read(&target));
        }
    }
    let gone: Vec<String> = synced
        .keys()
        .filter(|path| !there.contains(*path))
        .cloned()
        .collect();
    for path in gone {
        let target = project.join(&path);
        if stamp(&target) != synced.get(&path).copied() {
            continue;
        }
        let before = read(&target);
        if std::fs::remove_file(&target).is_ok() {
            synced.remove(&path);
            record(&target, before, None);
        }
    }
    notes
}

/// Every file of `root` but those under `.git`, by path with `/` between parts. Links are skipped.
fn scan(root: &Path) -> HashMap<String, Stamp> {
    let mut files = HashMap::new();
    let mut folders = vec![PathBuf::new()];
    while let Some(folder) = folders.pop() {
        let Ok(entries) = std::fs::read_dir(root.join(&folder)) else {
            continue;
        };
        for entry in entries.flatten() {
            let Ok(kind) = entry.file_type() else {
                continue;
            };
            let name = entry.file_name();
            let relative = folder.join(&name);
            if kind.is_dir() {
                if folder.as_os_str().is_empty() && name == SKIPPED {
                    continue;
                }
                folders.push(relative);
            } else if kind.is_file()
                && let (Some(text), Some(stamp)) = (relative.to_str(), stamp(&entry.path()))
            {
                files.insert(text.replace('\\', "/"), stamp);
            }
        }
    }
    files
}

fn stamp(path: &Path) -> Option<Stamp> {
    let meta = std::fs::symlink_metadata(path).ok()?;
    meta.is_file().then(|| Stamp {
        len: meta.len(),
        modified: meta.modified().ok(),
    })
}

/// `./a/b` as `a/b`.
fn relative(name: &str) -> String {
    name.strip_prefix("./").unwrap_or(name).to_owned()
}

/// A scratch folder in the temp folder, removed when dropped.
struct Scratch(PathBuf);

impl Scratch {
    fn new(kind: &str) -> io::Result<Self> {
        let dir = std::env::temp_dir().join(format!(
            "draggy-ssh-{kind}-{}-{}",
            spawn::current_pid(),
            NEXT_RUN.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&dir)?;
        Ok(Self(dir))
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// The remote folder's name for a project: a hash of its path, so two projects never share one.
fn project_key(project: &Path) -> String {
    let digest = Sha256::digest(project.to_string_lossy().as_bytes());
    hex::encode(&digest[..8])
}

fn ssh_args(host: &str, script: &str) -> Vec<String> {
    [
        "-T",
        "-o",
        "BatchMode=yes",
        "-o",
        "ConnectTimeout=10",
        host,
        script,
    ]
    .map(String::from)
    .to_vec()
}

fn tar_create_args(archive: &Path, project: &Path, list: &Path) -> Vec<String> {
    vec![
        "-cf".into(),
        archive.to_string_lossy().into_owned(),
        "-C".into(),
        project.to_string_lossy().into_owned(),
        "--null".into(),
        "-T".into(),
        list.to_string_lossy().into_owned(),
    ]
}

fn tar_extract_args(archive: &Path, into: &Path) -> Vec<String> {
    vec![
        "-xf".into(),
        archive.to_string_lossy().into_owned(),
        "-C".into(),
        into.to_string_lossy().into_owned(),
    ]
}

/// The ssh client: Windows ships OpenSSH in System32, which a GUI app's PATH may lack.
pub fn find_ssh() -> PathBuf {
    system_tool(r"OpenSSH\ssh.exe").unwrap_or_else(|| PathBuf::from("ssh"))
}

/// tar: Windows ships bsdtar in System32.
pub fn find_tar() -> PathBuf {
    system_tool("tar.exe").unwrap_or_else(|| PathBuf::from("tar"))
}

fn system_tool(relative: &str) -> Option<PathBuf> {
    if !cfg!(windows) {
        return None;
    }
    let root = std::env::var_os("SystemRoot")?;
    let path = PathBuf::from(root).join("System32").join(relative);
    path.is_file().then_some(path)
}

/// The hosts `~/.ssh/config` names, without patterns, for the settings page.
pub fn config_hosts(home: &Path) -> Vec<String> {
    let text = std::fs::read_to_string(home.join(".ssh").join("config")).unwrap_or_default();
    hosts_in(&text)
}

fn hosts_in(text: &str) -> Vec<String> {
    let mut hosts = BTreeSet::new();
    for line in text.lines() {
        let line = line.trim();
        let mut words = line.split_whitespace();
        let Some(key) = words.next() else {
            continue;
        };
        if !key.eq_ignore_ascii_case("host") {
            continue;
        }
        for name in words {
            if name.starts_with('#') {
                break;
            }
            if valid_host(name) {
                hosts.insert(name.to_owned());
            }
        }
    }
    hosts.into_iter().collect()
}

/// A host or `user@host` with no option or pattern character, since it goes on ssh's command line.
pub fn valid_host(host: &str) -> bool {
    !host.is_empty()
        && !host.starts_with('-')
        && host.len() <= 255
        && host
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "._-@:".contains(c))
}

fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && !name.starts_with(|c: char| c.is_ascii_digit())
        && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
}

fn sh_quote(text: &str) -> String {
    format!("'{}'", text.replace('\'', "'\\''"))
}

fn failure(stderr: &[u8]) -> String {
    let text = String::from_utf8_lossy(stderr).trim().to_string();
    if text.is_empty() {
        "ssh failed without a message".into()
    } else {
        text
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hosts_come_from_the_config_without_patterns() {
        let text = "Host dev box\n  HostName 10.0.0.2\nHost *.internal\nhost gpu # the big one\nMatch all\n";
        assert_eq!(hosts_in(text), ["box", "dev", "gpu"]);
    }

    #[test]
    fn a_host_that_reads_as_an_option_is_refused() {
        for bad in ["", "-oProxyCommand=x", "a b", "h;rm", "*"] {
            assert!(!valid_host(bad), "{bad}");
        }
        assert!(valid_host("me@build-1.example.com"));
    }

    #[test]
    fn each_project_gets_its_own_remote_folder() {
        let one = project_key(Path::new("/a/one"));
        assert_eq!(one.len(), 16);
        assert_ne!(one, project_key(Path::new("/a/two")));
    }

    #[test]
    fn the_scan_skips_git_and_names_files_with_slashes() {
        let dir = tempfile::tempdir().expect("temp dir");
        std::fs::create_dir_all(dir.path().join(".git")).expect("git");
        std::fs::write(dir.path().join(".git").join("HEAD"), "x").expect("head");
        std::fs::create_dir_all(dir.path().join("src").join("deep")).expect("src");
        std::fs::write(dir.path().join("src").join("deep").join("a.rs"), "a").expect("a");
        let files = scan(dir.path());
        assert_eq!(files.keys().collect::<Vec<_>>(), ["src/deep/a.rs"]);
    }

    fn agreed(project: &Path, names: &[&str]) -> HashMap<String, Stamp> {
        names
            .iter()
            .map(|name| {
                (
                    (*name).to_owned(),
                    stamp(&project.join(name)).expect("file"),
                )
            })
            .collect()
    }

    #[test]
    fn a_change_there_comes_back_and_an_edit_here_wins_a_conflict() {
        let dir = tempfile::tempdir().expect("temp dir");
        let (project, staging, aside) = (
            dir.path().join("p"),
            dir.path().join("s"),
            dir.path().join("c"),
        );
        for folder in [&project, &staging] {
            std::fs::create_dir_all(folder).expect("folder");
        }
        std::fs::write(project.join("run.txt"), "old").expect("write");
        std::fs::write(project.join("mine.txt"), "old").expect("write");
        std::fs::write(project.join("gone.txt"), "old").expect("write");
        let mut synced = agreed(&project, &["run.txt", "mine.txt", "gone.txt"]);
        std::fs::write(project.join("mine.txt"), "edited here").expect("edit");
        std::fs::write(staging.join("run.txt"), "from the run").expect("write");
        std::fs::write(staging.join("mine.txt"), "from the run").expect("write");
        std::fs::write(staging.join("new.txt"), "made there").expect("write");
        let there: BTreeSet<String> = ["run.txt", "mine.txt", "new.txt"]
            .map(String::from)
            .into_iter()
            .collect();
        type Seen = Vec<(String, Option<Vec<u8>>, Option<Vec<u8>>)>;
        let seen: std::sync::Arc<std::sync::Mutex<Seen>> = std::sync::Arc::default();
        let log = std::sync::Arc::clone(&seen);
        let hook = SyncHook(std::sync::Arc::new(
            move |_: &Path, file: &Path, before: Option<&[u8]>, after: Option<&[u8]>| {
                let name = file
                    .file_name()
                    .map(|name| name.to_string_lossy().into_owned())
                    .unwrap_or_default();
                log.lock().expect("log").push((
                    name,
                    before.map(<[u8]>::to_vec),
                    after.map(<[u8]>::to_vec),
                ));
            },
        ));
        let notes = apply(&project, &staging, &there, &aside, &mut synced, Some(&hook));
        let mut seen = seen.lock().expect("seen").clone();
        seen.sort();
        assert_eq!(
            seen,
            vec![
                ("gone.txt".to_owned(), Some(b"old".to_vec()), None),
                ("new.txt".to_owned(), None, Some(b"made there".to_vec())),
                (
                    "run.txt".to_owned(),
                    Some(b"old".to_vec()),
                    Some(b"from the run".to_vec())
                ),
            ],
            "each change that came back is recorded, the kept edit is not"
        );
        let read = |name: &str| std::fs::read_to_string(project.join(name)).expect("read");
        assert_eq!(read("run.txt"), "from the run");
        assert_eq!(read("new.txt"), "made there");
        assert_eq!(read("mine.txt"), "edited here");
        assert_eq!(
            std::fs::read_to_string(aside.join("mine.txt")).expect("aside"),
            "from the run"
        );
        assert_eq!(notes.len(), 1);
        assert!(notes[0].contains("mine.txt"));
        assert!(
            !project.join("gone.txt").exists(),
            "removed there, unchanged here"
        );
    }

    #[test]
    fn a_file_removed_there_but_edited_here_stays() {
        let dir = tempfile::tempdir().expect("temp dir");
        let project = dir.path().join("p");
        let staging = dir.path().join("s");
        std::fs::create_dir_all(&project).expect("p");
        std::fs::create_dir_all(&staging).expect("s");
        std::fs::write(project.join("keep.txt"), "old").expect("write");
        let mut synced = agreed(&project, &["keep.txt"]);
        std::fs::write(project.join("keep.txt"), "edited here, longer").expect("edit");
        apply(
            &project,
            &staging,
            &BTreeSet::new(),
            dir.path(),
            &mut synced,
            None,
        );
        assert!(project.join("keep.txt").exists());
    }

    #[test]
    fn the_run_script_quotes_every_part() {
        assert_eq!(sh_quote("it's"), r"'it'\''s'");
        assert!(valid_name("NODE_ENV"));
        assert!(!valid_name("A;B"));
        let args = ssh_args("dev", "true");
        assert_eq!(&args[args.len() - 2..], ["dev", "true"]);
        assert!(args.contains(&"BatchMode=yes".to_owned()));
    }
}
