//! The SSH backend: commands run on a host from the user's `~/.ssh/config`, in a copy of the project under
//! `~/.draggy/work`. Before each run the files changed here go there; after it the files the run changed come back
//! here, so the checkpoint store sees them as any other edit and Undo and Rewind work. A file edited here while a run
//! changed it there keeps the edit here, and the remote copy is saved aside and named in the run's output.
//! What changed is told by comparing the whole folder there with what was agreed, never by a file's time alone, and a
//! file is removed here only once everything else of a finished run is safely here.
//!
//! The network setting does not apply: the remote host has whatever network it has.

mod listing;
mod local;
mod sync;

use std::collections::{BTreeSet, HashMap};
use std::hash::BuildHasher;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;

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
use listing::{Kind, Listing, Name};
use local::{Local, digest, path_in, scan};
use sync::{Agreed, Brought, Copies, Fetched, Home, asides, named};

pub type SshPool = Pool<Guarded<SshSandbox>>;

/// One call that moves no project files.
const ANSWER: Duration = Duration::from_secs(30);
/// One copy of files either way.
const COPY: Duration = Duration::from_secs(30 * 60);
/// The folder on the remote host, relative to its home, that holds every project's copy.
const REMOTE_ROOT: &str = ".draggy/work";
/// One listing of every file there, which takes a while in a large tree.
const LIST: Duration = Duration::from_secs(5 * 60);
/// Longer than any file system rounds its times.
const SETTLE: Duration = Duration::from_secs(4);
/// What a script prints before its own output.
const BEGIN: &str = "//begin";
/// What follows an archive, with tar's status.
const END: &[u8] = b"\n//end ";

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

/// How the host says that the folder this session made is gone, before a run starts.
const LOST: &str = "Draggy's copy of the project is gone";
/// The status ssh ends with when the connection fails.
const NO_CONNECTION: i32 = 255;
/// Files and bytes of names and of content that one call brings back, so none outgrows a command line or the memory.
const BATCH: (usize, usize, u64) = (1000, 100_000, 64 * 1024 * 1024);
/// How the lines about files with a copy saved aside begin.
const EDITED: &str = "Kept the edit made here to";
const BLOCKED: &str = "A link, a folder or a file is here in the way of";
/// Above this, a host that counts time in seconds waits until what was sent is surely older than the listing.
const WORTH_A_WAIT: u64 = 1024 * 1024;

pub struct SshSandbox {
    config: SshConfig,
    /// This session's folder under `REMOTE_ROOT`: the project's key and a part no other session has.
    folder: String,
    /// The file in that folder that tells it is this session's.
    mark: String,
    home: Home,
    copies: Mutex<Copies>,
    running: AtomicU32,
    /// Whether the person's ssh config says how long this host may stay silent.
    own_keepalive: bool,
}

/// Counts a command as running until dropped.
struct Running<'a>(&'a AtomicU32);

impl Drop for Running<'_> {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::Relaxed);
    }
}

/// What a pull told and whether all the run changed is here now.
struct Pulled {
    notes: Vec<String>,
    whole: bool,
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
        let key = project_key(&config.vm.project);
        let own = format!(
            "{:016x}",
            std::collections::hash_map::RandomState::new().hash_one(&key)
        );
        let sandbox = Self {
            own_keepalive: has_keepalive(&config).await,
            folder: format!("{key}-{own}"),
            mark: format!(".draggy-sandbox-{own}"),
            home: Home {
                project: config.vm.project.clone(),
                conflicts: config.conflicts.join(&key).join(&own),
                hook: config.on_sync.clone(),
            },
            config,
            copies: Mutex::new(Copies::default()),
            running: AtomicU32::new(0),
        };
        sandbox
            .script(&fresh_script(&key, &sandbox.folder, &sandbox.mark), COPY)
            .await
            .map_err(SandboxError::Boot)?;
        let mut copies = sandbox.copies.lock().await;
        let pushed = sandbox.push(&mut copies).await;
        drop(copies);
        if let Err(error) = pushed {
            let _ = sandbox.remove_copy(ANSWER).await;
            return Err(error);
        }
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
        let mut notes = {
            let mut copies = self.copies.lock().await;
            self.push(&mut copies).await?
        };
        let work = format!("{REMOTE_ROOT}/{}", self.folder);
        let mark = sh_quote(&format!("{work}/{}", self.mark));
        // The mark is touched so that a start of another session sees this folder is in use.
        let mut script = format!(
            "test -f {mark} || echo {}; test -f {mark} && touch {mark} && cd {} && ",
            sh_quote(LOST),
            sh_quote(&format!("{work}{cwd}"))
        );
        for (key, value) in &guest.env {
            if valid_name(key) {
                script.push_str(&format!("export {key}={} && ", sh_quote(value)));
            }
        }
        script.push_str(&format!(
            "{RUN_MARK}={} exec /bin/sh -c {}",
            sh_quote(&run),
            sh_quote(RUN)
        ));
        self.running.fetch_add(1, Ordering::Relaxed);
        let running = Running(&self.running);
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
                    let _ = run_within(&self.config.ssh, &self.ssh_args(&kill), ANSWER).await;
                    cancelled = true;
                    break;
                }
            }
        }
        let status = if cancelled {
            None
        } else {
            let status = child.wait().await.map_err(SandboxError::Agent)?;
            Some(status.code())
        };
        drop(running);
        let exit = status.map(exit_from);
        if !sink.started && !cancelled {
            if sink.before_start().contains(LOST) {
                return Err(SandboxError::Gone(LOST.to_owned()));
            }
            // Nothing ran, and another wait for a host that does not answer helps nobody.
            if status == Some(Some(NO_CONNECTION)) {
                return Ok(sink.finish(exit));
            }
        }
        // What the run changed comes back even when it was stopped, as it would stay in a local folder.
        let finished = sink.started && matches!(status, Some(Some(code)) if code != NO_CONNECTION);
        let pulled = {
            let mut copies = self.copies.lock().await;
            self.pull(&mut copies, finished).await
        };
        match pulled {
            Ok(pulled) => notes.extend(pulled.notes),
            Err(error) => notes.push(format!(
                "[Draggy could not bring the changed files back: {error}. The next command tries again.]"
            )),
        }
        for note in notes {
            sink.forward(Stream::Stderr, &format!("{note}\n"));
        }
        Ok(sink.finish(exit))
    }

    /// Brings back what was written since the last command, then removes the copy there. A copy that still holds
    /// something of its own stays, and a later start sweeps it.
    async fn stop(self) {
        let mut copies = self.copies.lock().await;
        match self.pull(&mut copies, false).await {
            Ok(pulled) if pulled.whole => {
                let _ = self.remove_copy(COPY).await;
            }
            Ok(_) => {
                tracing::warn!(target: "tools.vm", "ssh copy kept, not every file came back");
            }
            Err(error) => {
                tracing::warn!(target: "tools.vm", %error, "ssh copy kept, the host did not answer");
            }
        }
    }
}

impl SshSandbox {
    fn ssh_args(&self, script: &str) -> Vec<String> {
        ssh_args(&self.config.host, script)
    }

    /// Runs `body` on the host in `/bin/sh`, whatever the login shell, and returns its stdout. It goes over stdin,
    /// where its length and the bytes of its names do not matter.
    async fn script(&self, body: &[u8], limit: Duration) -> Result<Vec<u8>, String> {
        // Read to the closing brace before anything runs, so a script cut short does nothing.
        let mut input = format!("{{\necho {BEGIN}\n").into_bytes();
        input.extend_from_slice(body);
        input.extend_from_slice(b"\n} </dev/null\n");
        let output = self.send("/bin/sh", input, limit).await?;
        // A login file may print a greeting first.
        let begin = format!("{BEGIN}\n");
        let at = output
            .windows(begin.len())
            .position(|window| window == begin.as_bytes())
            .ok_or("the host's shell did not start")?;
        Ok(output[at + begin.len()..].to_vec())
    }

    /// Runs `script` in the host's login shell with `input` and returns its stdout, or why it failed.
    async fn send(&self, script: &str, input: Vec<u8>, limit: Duration) -> Result<Vec<u8>, String> {
        // The listing of a large tree and the files are mostly text, so they go compressed.
        let mut args = self.ssh_args(script);
        args.insert(0, "-C".into());
        // Three missed answers end the call. An option here would overrule the person's own setting for a slow host.
        if !self.own_keepalive {
            args.splice(0..0, ["-o".into(), "ServerAliveInterval=10".into()]);
        }
        let mut child = spawn::spawn_hidden_with_input(&self.config.ssh, &args, |_| {})
            .map_err(|error| error.to_string())?;
        if let Some(mut stdin) = child.stdin.take() {
            tokio::spawn(async move {
                let _ = stdin.write_all(&input).await;
                let _ = stdin.shutdown().await;
            });
        }
        let output = tokio::time::timeout(limit, child.wait_with_output())
            .await
            .map_err(|_| format!("the host did not answer in {} s", limit.as_secs()))?
            .map_err(|error| error.to_string())?;
        if output.status.success() {
            Ok(output.stdout)
        } else {
            Err(failure(&output.stderr))
        }
    }

    async fn remove_copy(&self, limit: Duration) -> Result<(), String> {
        let folder = &self.folder;
        let script = format!(
            "cd '{REMOTE_ROOT}' && [ -f '{folder}/{}' ] && rm -rf '{folder}' '{folder}.clock'",
            self.mark
        );
        self.script(script.as_bytes(), limit).await.map(|_| ())
    }

    async fn list(&self) -> Result<Listing, String> {
        let script = listing::script(REMOTE_ROOT, &self.folder, &self.mark);
        let output = self.script(script.as_bytes(), LIST).await?;
        listing::parse(&output, &self.mark).ok_or_else(|| {
            "the host did not list the project's files, which takes its find, xargs and stat"
                .to_owned()
        })
    }

    /// Sends the files that changed here since the copies last agreed and removes there the ones removed here. Returns
    /// a line for each file that needs one.
    async fn push(&self, copies: &mut Copies) -> Result<Vec<String>, SandboxError> {
        let project = self.home.project.clone();
        let local = blocking(move || scan(&project))
            .await
            .and_then(|local| local.map_err(|error| error.to_string()))
            .map_err(SandboxError::Boot)?;
        let mut plan = Plan::new(copies, &local);
        if plan.is_empty() {
            return Ok(Vec::new());
        }
        let before = self.list_ours().await?;
        let mut notes = plan.settle(copies, &before);
        let clash = plan.changed_there(copies, &before);
        let mut kept = Vec::new();
        for batch in batches(&clash, |name| {
            before.file(name).map_or(0, |there| there.len)
        }) {
            let staged = self.fetch(batch).await.map_err(SandboxError::Boot)?;
            for name in batch {
                let aside = self
                    .home
                    .keep_theirs(copies, &staged.fetched(&before), name);
                let aside = aside.map_err(|why| {
                    SandboxError::Boot(format!(
                        "{} was changed here and on the host, and the host's copy could not be saved: {why}",
                        named(std::slice::from_ref(name))
                    ))
                })?;
                kept.extend(aside.map(|aside| (name.clone(), aside)));
            }
        }
        notes.extend(asides(EDITED, &kept));
        self.carry_out(&plan).await.map_err(SandboxError::Boot)?;
        let bytes: u64 = plan.send.iter().map(|name| local.files[name].len).sum();
        if before.coarse() && bytes > WORTH_A_WAIT {
            tokio::time::sleep(SETTLE).await;
        }
        let after = self.list_ours().await?;
        let shared = self.running.load(Ordering::Relaxed) > 0;
        let unsure: Vec<Name> = plan
            .send
            .iter()
            .filter(|name| {
                shared
                    || after
                        .file(name)
                        .is_some_and(|there| after.too_fresh(&there))
            })
            .cloned()
            .collect();
        let project = self.home.project.clone();
        let contents = blocking(move || {
            let content = |name: Name| Some((digest(&path_in(&project, &name)?)?, name));
            unsure
                .into_iter()
                .filter_map(content)
                .map(|(content, name)| (name, content))
                .collect()
        })
        .await
        .map_err(SandboxError::Boot)?;
        plan.agree(copies, &local, &after, &contents);
        Ok(notes)
    }

    /// The listing of this session's folder, or that it is gone.
    async fn list_ours(&self) -> Result<Listing, SandboxError> {
        let listing = self.list().await.map_err(SandboxError::Boot)?;
        if listing.ours {
            Ok(listing)
        } else {
            Err(SandboxError::Gone(LOST.to_owned()))
        }
    }

    /// Removes, makes and sends what `plan` names.
    async fn carry_out(&self, plan: &Plan) -> Result<(), String> {
        let work = format!("{REMOTE_ROOT}/{}", self.folder);
        let ours = format!("cd '{work}' && test -f '{}'", self.mark);
        let mut script = format!("{ours} || exit 1\n").into_bytes();
        let empty = script.len();
        for (command, names) in [
            ("rm -f --", &plan.remove),
            ("rmdir --", &plan.remove_folders),
            ("mkdir -p --", &plan.make_folders),
        ] {
            for some in batches(names, |_| 0) {
                script.extend_from_slice(command.as_bytes());
                script.extend_from_slice(&quoted(some));
                // What stays, as a folder that still holds something does, shows in the next listing.
                script.extend_from_slice(b" 2>/dev/null || :\n");
            }
        }
        if script.len() > empty {
            self.script(&script, COPY).await?;
        }
        if !plan.send.is_empty() {
            let bytes = self.pack(&plan.send).await?;
            self.send(&format!("{ours} && tar -xmf -"), bytes, COPY)
                .await?;
        }
        Ok(())
    }

    /// A tar archive of `names`, made by the local tar.
    async fn pack(&self, names: &[Name]) -> Result<Vec<u8>, String> {
        let scratch = Scratch::new("pack").map_err(|error| error.to_string())?;
        let list = scratch.0.join("list");
        let archive = scratch.0.join("files.tar");
        let mut text = Vec::new();
        for name in names {
            // Never read as an option of tar's.
            text.extend_from_slice(b"./");
            text.extend_from_slice(name);
            text.push(0);
        }
        std::fs::write(&list, text).map_err(|error| error.to_string())?;
        let args = tar_create_args(&archive, &self.home.project, &list);
        let output = run_within(&self.config.tar, &args, COPY).await?;
        if !output.status.success() {
            return Err(failure(&output.stderr));
        }
        std::fs::read(&archive).map_err(|error| error.to_string())
    }

    /// Brings `names` from the host into a scratch folder. The names go to tar as arguments, since BusyBox's reads no
    /// list, and the line after the archive proves that it came whole.
    async fn fetch(&self, names: &[Name]) -> Result<Staged, String> {
        let mut script =
            format!("cd '{REMOTE_ROOT}/{}' || exit 1\ntar -cf -", self.folder).into_bytes();
        script.extend_from_slice(&quoted(names));
        script.extend_from_slice(b"\nprintf '\\n//end %s\\n' \"$?\"");
        let output = self.script(&script, COPY).await?;
        let end = output
            .windows(END.len())
            .rposition(|window| window == END)
            .ok_or("the connection ended before every file had come")?;
        // 1 and 2 also mean that a file changed or could not be read, and each file is looked at below.
        if !matches!(&output[end + END.len()..], b"0\n" | b"1\n" | b"2\n") {
            return Err("tar on the host failed".into());
        }
        let scratch = Scratch::new("pull").map_err(|error| error.to_string())?;
        let archive = scratch.0.join("files.tar");
        let staging = scratch.0.join("files");
        std::fs::create_dir_all(&staging).map_err(|error| error.to_string())?;
        std::fs::write(&archive, &output[..end]).map_err(|error| error.to_string())?;
        let unpacked = run_within(
            &self.config.tar,
            &tar_extract_args(&archive, &staging),
            COPY,
        )
        .await?;
        Ok(Staged {
            _scratch: scratch,
            staging,
            clean: unpacked.status.success(),
        })
    }

    /// Brings back every file that is new there or differs, then removes here what a finished run removed there.
    async fn pull(&self, copies: &mut Copies, finished: bool) -> Result<Pulled, String> {
        if !self.home.project.is_dir() {
            return Err("the project's folder is not here any more".into());
        }
        let listing = Arc::new(self.list().await?);
        let own_before = copies.own_files();
        let wanted = copies.wanted(&self.home.project, &listing);
        let mut brought = Brought::default();
        let mut broken = None;
        for batch in batches(&wanted, |name| {
            listing.file(name).map_or(0, |there| there.len)
        }) {
            let staged = match self.fetch(batch).await {
                Ok(staged) => staged,
                Err(error) => {
                    broken = Some(error);
                    break;
                }
            };
            let (home, listing, names) = (self.home.clone(), Arc::clone(&listing), batch.to_vec());
            let mut state = std::mem::take(copies);
            (*copies, brought) = blocking(move || {
                home.bring(&mut state, &staged.fetched(&listing), &names, &mut brought);
                (state, brought)
            })
            .await?;
        }
        if broken.is_none() && !brought.failed.is_empty() {
            // One that is gone again by now, as a server's scratch file, was not lost.
            let now = self.list().await?;
            brought.failed.retain(|(name, _)| now.file(name).is_some());
        }
        let whole = broken.is_none() && brought.failed.is_empty() && listing.ours;
        let doubt = if !listing.ours {
            Some("The project's folder on the host was emptied or replaced")
        } else if !whole {
            Some("Not every changed file could be brought back")
        } else if !finished {
            Some("The command did not end on its own")
        } else if !listing.whole {
            Some("Not every folder on the host could be read")
        } else {
            None
        };
        let mut notes = asides(EDITED, &brought.edited);
        if let Some((_, why)) = brought.failed.first() {
            let names: Vec<Name> = brought
                .failed
                .iter()
                .map(|(name, _)| name.clone())
                .collect();
            notes.push(format!(
                "[Changed on the host but could not be written here ({why}): {}]",
                named(&names)
            ));
        }
        if let Some(error) = broken {
            notes.push(format!(
                "[Draggy could not bring every changed file back: {error}. The next command tries again.]"
            ));
        }
        let home = self.home.clone();
        let mut state = std::mem::take(copies);
        (*copies, notes) = blocking(move || {
            home.remove(&mut state, &listing, doubt, own_before, &mut notes);
            let blocked = home.place_blocked(&mut state, brought.blocked);
            notes.extend(asides(BLOCKED, &blocked));
            home.make_folders(&mut state, &listing);
            (state, notes)
        })
        .await?;
        Ok(Pulled { notes, whole })
    }
}

async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> T + Send + 'static,
) -> Result<T, String> {
    tokio::task::spawn_blocking(work)
        .await
        .map_err(|error| error.to_string())
}

/// Makes `folder` with its mark, and removes copies of this project that nothing has touched for a week, as a crash
/// or an earlier version leaves them. An older one could still belong to a session on another computer.
fn fresh_script(key: &str, folder: &str, mark: &str) -> Vec<u8> {
    format!(
        "mkdir -p '{REMOTE_ROOT}' && cd '{REMOTE_ROOT}' && mkdir '{folder}' && : > '{folder}/{mark}' || exit 1\n\
         for old in {key} {key}-*; do\n\
         [ -d \"$old\" ] && [ -n \"$(find \"$old\" -prune -mtime +7 2>/dev/null)\" ] || continue\n\
         [ -n \"$(find \"$old\" -mtime -8 2>/dev/null | head -n 1)\" ] || rm -rf \"$old\" \"$old.clock\"\n\
         done\n\
         :"
    )
    .into_bytes()
}

/// What one push does on the host.
struct Plan {
    send: Vec<Name>,
    remove: Vec<Name>,
    make_folders: Vec<Name>,
    remove_folders: Vec<Name>,
}

impl Plan {
    fn new(copies: &Copies, local: &Local) -> Self {
        let send = local
            .files
            .iter()
            .filter(|(name, stamp)| {
                copies.files.get(*name).and_then(|agreed| agreed.here) != Some(**stamp)
            })
            .map(|(name, _)| name.clone())
            .collect();
        let remove = copies
            .files
            .keys()
            .filter(|name| !local.files.contains_key(*name) && !local.unknown(name))
            .cloned()
            .collect();
        let make_folders = local
            .folders
            .iter()
            .filter(|(name, empty)| **empty && !copies.folders.contains(*name))
            .map(|(name, _)| name.clone())
            .collect();
        // The innermost first.
        let remove_folders = copies
            .folders
            .iter()
            .rev()
            .filter(|name| !local.folders.contains_key(*name) && !local.unknown(name))
            .cloned()
            .collect();
        Self {
            send,
            remove,
            make_folders,
            remove_folders,
        }
    }

    fn is_empty(&self) -> bool {
        self.send.is_empty()
            && self.remove.is_empty()
            && self.make_folders.is_empty()
            && self.remove_folders.is_empty()
    }

    /// Leaves out what is gone there already and what something there leaves no room for. Returns a line for the latter.
    fn settle(&mut self, copies: &mut Copies, before: &Listing) -> Vec<String> {
        let mut unsent = Vec::new();
        self.send.retain(|name| {
            let blocked = before.in_the_way(name, Kind::File);
            if blocked && copies.unsent.insert(name.clone()) {
                unsent.push(name.clone());
            }
            !blocked
        });
        self.make_folders
            .retain(|name| !before.in_the_way(name, Kind::Folder));
        self.remove_folders.retain(|name| {
            before.entries.contains_key(name) && !before.in_the_way(name, Kind::Folder)
        });
        // Removed here but changed there: it comes back with the next pull, as a new file.
        self.remove.retain(|name| {
            let agreed = copies.files.get(name).map(|agreed| agreed.there);
            let same = agreed.is_some() && before.file(name) == agreed;
            if !same {
                copies.files.remove(name);
            }
            same
        });
        if unsent.is_empty() {
            Vec::new()
        } else {
            vec![format!(
                "[Not sent, as a link, a folder or a file is in the way on the host: {}]",
                named(&unsent)
            )]
        }
    }

    /// The files to send that something there changed too, or may have.
    fn changed_there(&self, copies: &Copies, before: &Listing) -> Vec<Name> {
        let changed = |name: &&Name| {
            before.file(name).is_some_and(|there| {
                copies
                    .files
                    .get(*name)
                    .is_none_or(|agreed| agreed.unsure.is_some() || agreed.there != there)
            })
        };
        self.send.iter().filter(changed).cloned().collect()
    }

    /// Notes what both copies hold now. `contents` has the files that a later write there may leave looking the same.
    fn agree(
        &self,
        copies: &mut Copies,
        local: &Local,
        after: &Listing,
        contents: &HashMap<Name, [u8; 32]>,
    ) {
        for name in &self.remove {
            copies.files.remove(name);
        }
        for name in &self.send {
            match (local.files.get(name), after.file(name)) {
                (Some(here), Some(there)) => {
                    let agreed = Agreed {
                        here: Some(*here),
                        there,
                        unsure: contents.get(name).copied(),
                    };
                    copies.files.insert(name.clone(), agreed);
                }
                _ => {
                    copies.files.remove(name);
                }
            }
        }
        copies.folders = after.folders();
        copies
            .folders
            .retain(|name| local.folders.contains_key(name));
    }
}

/// `names` in groups that one call can carry, where `size` gives the bytes of content one brings.
fn batches(names: &[Name], size: impl Fn(&Name) -> u64) -> Vec<&[Name]> {
    let mut groups = Vec::new();
    let (mut start, mut text, mut bytes) = (0, 0, 0);
    for (at, name) in names.iter().enumerate() {
        let len = size(name);
        let full = at - start == BATCH.0 || text + name.len() > BATCH.1 || bytes + len > BATCH.2;
        if full && at > start {
            groups.push(&names[start..at]);
            (start, text, bytes) = (at, 0, 0);
        }
        text += name.len();
        bytes += len;
    }
    if start < names.len() {
        groups.push(&names[start..]);
    }
    groups
}

/// Files from the host, unpacked beside the project until each is taken over.
struct Staged {
    _scratch: Scratch,
    staging: PathBuf,
    clean: bool,
}

impl Staged {
    fn fetched<'a>(&'a self, listing: &'a Listing) -> Fetched<'a> {
        Fetched {
            staging: &self.staging,
            clean: self.clean,
            listing,
            twins: listing.twins(),
        }
    }
}

/// ` './name'` for each of `names`, whatever their bytes.
fn quoted(names: &[Name]) -> Vec<u8> {
    let mut text = Vec::new();
    for name in names {
        text.extend_from_slice(b" './");
        for &byte in name {
            if byte == b'\'' {
                text.extend_from_slice(b"'\\''");
            } else {
                text.push(byte);
            }
        }
        text.push(b'\'');
    }
    text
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

/// Whether `ssh -G`, which connects to nothing, tells a `ServerAliveInterval` for the host.
async fn has_keepalive(config: &SshConfig) -> bool {
    let args = ["-G".to_owned(), config.host.clone()];
    let told = run_within(&config.ssh, &args, ANSWER).await;
    told.is_ok_and(|output| {
        String::from_utf8_lossy(&output.stdout)
            .lines()
            .filter_map(|line| line.strip_prefix("serveraliveinterval "))
            .any(|seconds| seconds != "0")
    })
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
    fn the_run_script_quotes_every_part() {
        assert_eq!(sh_quote("it's"), r"'it'\''s'");
        assert!(valid_name("NODE_ENV"));
        assert!(!valid_name("A;B"));
        let args = ssh_args("dev", "true");
        assert_eq!(&args[args.len() - 2..], ["dev", "true"]);
        assert!(args.contains(&"BatchMode=yes".to_owned()));
    }
}
