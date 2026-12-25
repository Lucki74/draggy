//! The only place in core that starts a process. Every child is hidden, has its own process group and dies with its
//! handle, so a stopped tool leaves nothing running. Mirrors platform.spawnHidden, execFileHidden and killTree.

use std::collections::VecDeque;
use std::ffi::{OsStr, OsString};
use std::io;
use std::path::{Path, PathBuf};
use std::process::ExitStatus;
pub use std::process::Stdio;
use std::sync::{Arc, PoisonError};
use std::time::{Duration, Instant};

use tokio::io::{AsyncRead, AsyncReadExt, AsyncWriteExt};
use tokio::process::Command;
use tokio::sync::{mpsc, watch};

pub use tokio::process::{Child, ChildStdin};

const READ_CHUNK: usize = 8_192;

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

#[cfg(windows)]
const CREATE_SUSPENDED: u32 = 0x0000_0004;

static ADOPTER: std::sync::OnceLock<Adopter> = std::sync::OnceLock::new();

static WITHHELD_VARS: std::sync::RwLock<Vec<&'static str>> = std::sync::RwLock::new(Vec::new());

#[cfg(target_os = "linux")]
static SERVER_ARMER: std::sync::OnceLock<fn(&mut Command)> = std::sync::OnceLock::new();

/// What the app does with every child this module starts. Core cannot hold unsafe code, so the app brings the
/// platform part, for example a Windows job per child inside one that ends when the app process ends.
#[derive(Clone, Copy, Debug)]
pub struct Adopter {
    /// Takes a started child. A child started suspended must be resumed by it, once it is in its job.
    pub adopt: fn(pid: u32, suspended: bool),
    /// Ends a child and everything it started, even what it starts meanwhile. False when the child has no job.
    pub end: fn(pid: u32) -> bool,
}

/// Set once, by the app.
pub fn set_adopter(adopter: Adopter) {
    let _ = ADOPTER.set(adopter);
}

/// Names a variable the app set on itself for its own libraries, so no child it starts inherits it.
pub fn withhold_from_children(name: &'static str) {
    let mut names = WITHHELD_VARS
        .write()
        .unwrap_or_else(PoisonError::into_inner);
    if !names.contains(&name) {
        names.push(name);
    }
}

/// True for a variable `withhold_from_children` named, for spawners outside this module such as the terminal's PTY.
pub fn withheld_from_children(name: &str) -> bool {
    WITHHELD_VARS
        .read()
        .unwrap_or_else(PoisonError::into_inner)
        .contains(&name)
}

fn remove_withheld_vars(command: &mut std::process::Command) {
    for name in WITHHELD_VARS
        .read()
        .unwrap_or_else(PoisonError::into_inner)
        .iter()
    {
        command.env_remove(name);
    }
}

/// Hands a child that is already running to the adopter, when the app set one.
pub fn adopt(pid: Option<u32>) {
    if let (Some(adopter), Some(pid)) = (ADOPTER.get(), pid) {
        (adopter.adopt)(pid, false);
    }
}

/// Ends the job the adopter made for this child, with everything in it. False when there is none.
pub fn end_job(pid: u32) -> bool {
    ADOPTER.get().is_some_and(|adopter| (adopter.end)(pid))
}

/// Starts a command built by `hidden_command` and hands it to the adopter. On Windows the child starts suspended
/// and runs only once it is in its job, so nothing it starts can escape the job.
pub fn spawn_command(mut command: Command) -> io::Result<Child> {
    remove_withheld_vars(command.as_std_mut());
    let suspended = cfg!(windows) && ADOPTER.get().is_some();
    #[cfg(windows)]
    if suspended {
        command.creation_flags(CREATE_NO_WINDOW | CREATE_SUSPENDED);
    }
    let child = command.spawn()?;
    adopt_started(child.id(), suspended);
    Ok(child)
}

/// `spawn_command` for the blocking callers.
fn spawn_std(mut command: std::process::Command) -> io::Result<StdChild> {
    remove_withheld_vars(&mut command);
    let suspended = cfg!(windows) && ADOPTER.get().is_some();
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        let flags = if suspended {
            CREATE_NO_WINDOW | CREATE_SUSPENDED
        } else {
            CREATE_NO_WINDOW
        };
        command.creation_flags(flags);
    }
    let child = command.spawn()?;
    adopt_started(Some(child.id()), suspended);
    Ok(child)
}

fn adopt_started(pid: Option<u32>, suspended: bool) {
    if let (Some(adopter), Some(pid)) = (ADOPTER.get(), pid) {
        (adopter.adopt)(pid, suspended);
    }
}

/// Stops every tool that holds it. One token per turn lets Escape stop all of the turn's running tools at once.
#[derive(Clone, Debug)]
pub struct CancelToken {
    stop: Arc<watch::Sender<bool>>,
}

impl CancelToken {
    pub fn new() -> Self {
        Self {
            stop: Arc::new(watch::channel(false).0),
        }
    }

    pub fn cancel(&self) {
        self.stop.send_replace(true);
    }

    pub fn is_cancelled(&self) -> bool {
        *self.stop.borrow()
    }

    /// Resolves once `cancel` has run, at once when it already has.
    pub async fn cancelled(&self) {
        let mut stopped = self.stop.subscribe();
        // The token owns the sender, so the wait cannot fail with every sender gone.
        let _ = stopped.wait_for(|value| *value).await;
    }
}

impl Default for CancelToken {
    fn default() -> Self {
        Self::new()
    }
}

/// The id of the running process, kept here so the process APIs stay in this file.
pub fn current_pid() -> u32 {
    std::process::id()
}

/// Whether a process with this id is running now. A zombie, ended but not yet waited for, is not.
#[cfg(target_os = "linux")]
pub fn pid_alive(pid: u32) -> bool {
    if pid == 0 {
        return false;
    }
    // The state letter follows the last ')', since the command name in brackets may hold one.
    std::fs::read_to_string(format!("/proc/{pid}/stat"))
        .ok()
        .and_then(|stat| {
            let (_, rest) = stat.rsplit_once(')')?;
            rest.trim_start().chars().next()
        })
        .is_some_and(|state| state != 'Z')
}

/// Whether a process with this id is running now. Signal 0 checks without sending; EPERM means it runs as someone else.
#[cfg(all(unix, not(target_os = "linux")))]
pub fn pid_alive(pid: u32) -> bool {
    use nix::errno::Errno;
    use nix::sys::signal::kill;
    use nix::unistd::Pid;

    let Some(raw) = i32::try_from(pid).ok().filter(|raw| *raw > 0) else {
        return false;
    };
    matches!(kill(Pid::from_raw(raw), None), Ok(()) | Err(Errno::EPERM))
}

/// Whether a process with this id is running now. Get-Process answers under the restricted tokens where `tasklist` fails.
#[cfg(windows)]
pub fn pid_alive(pid: u32) -> bool {
    if pid == 0 {
        return false;
    }
    let system = std::env::var_os("SystemRoot").unwrap_or_else(|| "C:\\Windows".into());
    let powershell = PathBuf::from(system)
        .join("System32")
        .join("WindowsPowerShell")
        .join("v1.0")
        .join("powershell.exe");
    let args = [
        "-NoProfile".to_owned(),
        "-NonInteractive".to_owned(),
        "-Command".to_owned(),
        format!("(Get-Process -Id {pid} -ErrorAction SilentlyContinue) -ne $null"),
    ];
    output_blocking(&powershell.to_string_lossy(), &args)
        .is_ok_and(|output| String::from_utf8_lossy(&output.stdout).trim() == "True")
}

#[cfg(not(any(unix, windows)))]
pub fn pid_alive(_pid: u32) -> bool {
    false
}

/// Tests: a junction at `link` to the folder `target`. Unlike a symlink it needs no privilege on Windows.
#[cfg(all(test, windows))]
pub(crate) fn make_junction(link: &Path, target: &Path) {
    let status = std::process::Command::new("cmd")
        .args(["/c", "mklink", "/J"])
        .arg(link)
        .arg(target)
        .stdout(std::process::Stdio::null())
        .status()
        .expect("cmd runs");
    assert!(status.success(), "{link:?}");
}

/// Tests: writes an executable script through a child `sh`. A file the test process wrote itself stays "Text file
/// busy" while a fork from another test thread still holds its write handle.
#[cfg(all(test, unix))]
pub(crate) fn write_program(path: &Path, text: &str) {
    let status = std::process::Command::new("/bin/sh")
        .args([
            "-c",
            "printf '%s' \"$2\" > \"$1\" && chmod 755 \"$1\"",
            "sh",
        ])
        .arg(path)
        .arg(text)
        .status()
        .expect("sh runs");
    assert!(status.success(), "{path:?}");
}

/// Builds a command that starts hidden. `setup` sets the caller's options first, then the helper pins stdio, kill on
/// drop, the process group, the console flag and the withheld variable, so `setup` cannot switch them off.
pub fn hidden_command<S: AsRef<OsStr>>(
    program: impl AsRef<OsStr>,
    args: &[S],
    setup: impl FnOnce(&mut Command),
) -> Command {
    let mut command = Command::new(program);
    command.args(args);
    setup(&mut command);
    remove_withheld_vars(command.as_std_mut());
    command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    #[cfg(unix)]
    command.process_group(0);
    #[cfg(windows)]
    command.creation_flags(CREATE_NO_WINDOW);
    command
}

/// Starts a hidden process whose output the caller reads through the returned handle.
pub fn spawn_hidden<S: AsRef<OsStr>>(
    program: impl AsRef<OsStr>,
    args: &[S],
    setup: impl FnOnce(&mut Command),
) -> io::Result<Child> {
    spawn_command(hidden_command(program, args, setup))
}

/// Starts a hidden process whose input the caller writes to, for servers that read requests from stdin.
pub fn spawn_hidden_with_input<S: AsRef<OsStr>>(
    program: impl AsRef<OsStr>,
    args: &[S],
    setup: impl FnOnce(&mut Command),
) -> io::Result<Child> {
    let mut command = hidden_command(program, args, setup);
    command.stdin(Stdio::piped());
    spawn_command(command)
}

/// `spawn_hidden` for a server that must not outlive Draggy. On Linux the kernel sends it SIGTERM when Draggy dies,
/// however it dies; on Windows the job object ends it.
pub fn spawn_hidden_server<S: AsRef<OsStr>>(
    program: impl AsRef<OsStr>,
    args: &[S],
    setup: impl FnOnce(&mut Command),
) -> io::Result<Child> {
    let command = hidden_command(program, args, setup);
    #[cfg(target_os = "linux")]
    if let Some(arm) = SERVER_ARMER.get() {
        return tied::spawn(command, *arm);
    }
    spawn_command(command)
}

/// Set once by the app on Linux: makes a server's command call `die_with_parent` between fork and exec. Core holds no
/// unsafe code, and that hook needs it.
#[cfg(target_os = "linux")]
pub fn set_server_armer(arm: fn(&mut Command)) {
    let _ = SERVER_ARMER.set(arm);
}

/// What `exec_hidden` returns, so callers can name it without naming the process APIs.
pub type Finished = std::process::Output;

/// Runs a hidden process to the end and returns its whole output, for calls that need no timeout or cancel.
pub async fn exec_hidden<S: AsRef<OsStr>>(
    program: impl AsRef<OsStr>,
    args: &[S],
    setup: impl FnOnce(&mut Command),
) -> io::Result<Finished> {
    hidden_command(program, args, setup).output().await
}

/// Replaces this process with `program`, on this terminal and with exactly `env`, for the Linux AppImage started as
/// `draggy`. Returns only when the program could not start.
#[cfg(unix)]
pub fn exec_replacing<S: AsRef<OsStr>>(
    program: &Path,
    args: &[S],
    env: &[(OsString, OsString)],
) -> io::Error {
    use std::os::unix::process::CommandExt;
    std::process::Command::new(program)
        .args(args)
        .env_clear()
        .envs(env.iter().map(|(key, value)| (key, value)))
        .exec()
}

/// Output limits in characters. Up to `limit`, a stream is kept whole; beyond it, only the first `head` and the last
/// `tail` characters are kept.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CaptureLimits {
    pub limit: usize,
    pub head: usize,
    pub tail: usize,
}

impl CaptureLimits {
    /// Keeps everything, for output that is read whole.
    pub const fn unbounded() -> Self {
        Self {
            limit: usize::MAX,
            head: 0,
            tail: 0,
        }
    }
}

/// What a stream kept: its start, its end, and how many characters lay between them.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Captured {
    pub head: String,
    pub tail: String,
    pub cut: usize,
}

impl Captured {
    pub fn is_cut(&self) -> bool {
        self.cut > 0
    }
}

/// Collects a stream as it arrives. Past the limit, the tail is a ring that keeps only the newest characters.
#[derive(Debug)]
pub struct Capture {
    limits: CaptureLimits,
    whole: String,
    split: bool,
    head: String,
    tail: VecDeque<char>,
    total: usize,
}

impl Capture {
    pub fn new(limits: CaptureLimits) -> Self {
        Self {
            limits,
            whole: String::new(),
            split: false,
            head: String::new(),
            tail: VecDeque::new(),
            total: 0,
        }
    }

    pub fn push(&mut self, text: &str) {
        self.total += text.chars().count();
        if self.split {
            self.push_tail(text);
            return;
        }
        self.whole.push_str(text);
        if self.total > self.limits.limit {
            self.split_whole();
        }
    }

    pub fn finish(self) -> Captured {
        if !self.split {
            return Captured {
                head: self.whole,
                tail: String::new(),
                cut: 0,
            };
        }
        // TS quirk: commands.cjs counts the cut on a buffer already trimmed at 90000 characters, so its figure depends on read sizes.
        let kept = self.head.chars().count() + self.tail.len();
        Captured {
            head: self.head,
            tail: self.tail.iter().collect(),
            cut: self.total.saturating_sub(kept),
        }
    }

    fn split_whole(&mut self) {
        let chars: Vec<char> = std::mem::take(&mut self.whole).chars().collect();
        let head_len = self.limits.head.min(chars.len());
        let tail_start = chars.len().saturating_sub(self.limits.tail).max(head_len);
        self.head = chars[..head_len].iter().collect();
        self.tail = chars[tail_start..].iter().copied().collect();
        self.split = true;
    }

    fn push_tail(&mut self, text: &str) {
        let keep = self.limits.tail;
        for ch in text.chars() {
            if keep == 0 {
                break;
            }
            if self.tail.len() == keep {
                self.tail.pop_front();
            }
            self.tail.push_back(ch);
        }
    }
}

/// Decodes one read on its own. TS quirk: commands.cjs calls toString per read, so a character split across reads
/// becomes U+FFFD at each side of the split, which lossy decoding of each read reproduces.
fn decode_read(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

/// Which pipe a chunk of output came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stream {
    Stdout,
    Stderr,
}

/// Gathers both pipes into their captures. With `merge`, stderr joins stdout in the order it arrives.
struct Collector {
    merge: bool,
    stdout: Capture,
    stderr: Capture,
}

impl Collector {
    fn new(merge: bool, limits: CaptureLimits) -> Self {
        Self {
            merge,
            stdout: Capture::new(limits),
            stderr: Capture::new(limits),
        }
    }

    fn push(&mut self, stream: Stream, bytes: &[u8]) {
        let sink = match stream {
            Stream::Stdout => &mut self.stdout,
            Stream::Stderr if self.merge => &mut self.stdout,
            Stream::Stderr => &mut self.stderr,
        };
        sink.push(&decode_read(bytes));
    }

    fn finish(self) -> (Captured, Captured) {
        (self.stdout.finish(), self.stderr.finish())
    }
}

/// How a child runs: where, with which environment, for how long, and which token stops it.
#[derive(Debug)]
pub struct SpawnOptions {
    pub cwd: Option<PathBuf>,
    /// The complete environment when set; the caller's own environment when None.
    pub env: Option<Vec<(OsString, OsString)>>,
    pub timeout: Duration,
    pub cancel: CancelToken,
    /// Stderr joins stdout in arrival order, as a terminal shows it. Stderr is then empty.
    pub merge_output: bool,
    pub capture: CaptureLimits,
}

/// How a run ended and what it printed.
#[derive(Debug)]
pub struct Output {
    pub exit_code: Option<i32>,
    /// The name of the signal that ended the process, such as "SIGKILL". Unix only.
    pub signal: Option<String>,
    pub timed_out: bool,
    pub cancelled: bool,
    pub stdout: Captured,
    pub stderr: Captured,
    pub duration: Duration,
}

impl Output {
    /// Exited on its own with status 0: neither timed out nor cancelled.
    pub fn success(&self) -> bool {
        !self.timed_out && !self.cancelled && self.exit_code == Some(0)
    }
}

#[derive(Debug, thiserror::Error)]
pub enum SpawnError {
    #[error("could not start {program}: {source}")]
    Start {
        program: String,
        #[source]
        source: io::Error,
    },
    #[error("could not wait for the process: {0}")]
    Wait(#[source] io::Error),
}

/// Runs a program until it exits, times out or is cancelled. A timeout or cancel stops its whole process group.
pub async fn run<S: AsRef<OsStr>>(
    program: impl AsRef<OsStr>,
    args: &[S],
    options: SpawnOptions,
) -> Result<Output, SpawnError> {
    run_fed(program.as_ref(), args, options, None).await
}

/// `run` for a program that reads `input` on stdin.
pub async fn run_with_input<S: AsRef<OsStr>>(
    program: impl AsRef<OsStr>,
    args: &[S],
    options: SpawnOptions,
    input: &str,
) -> Result<Output, SpawnError> {
    run_fed(program.as_ref(), args, options, Some(input.to_owned())).await
}

async fn run_fed<S: AsRef<OsStr>>(
    program: &OsStr,
    args: &[S],
    options: SpawnOptions,
    input: Option<String>,
) -> Result<Output, SpawnError> {
    let started = Instant::now();
    let name = program_name(program);
    let SpawnOptions {
        cwd,
        env,
        timeout,
        cancel,
        merge_output,
        capture,
    } = options;
    if cancel.is_cancelled() {
        // A stop that came first means the tool never starts.
        return Ok(Output {
            exit_code: None,
            signal: None,
            timed_out: false,
            cancelled: true,
            stdout: Captured::default(),
            stderr: Captured::default(),
            duration: started.elapsed(),
        });
    }

    let setup = |command: &mut Command| {
        if let Some(dir) = &cwd {
            command.current_dir(dir);
        }
        if let Some(vars) = &env {
            command
                .env_clear()
                .envs(vars.iter().map(|(key, value)| (key, value)));
        }
    };
    let spawned = if input.is_some() {
        spawn_hidden_with_input(program, args, setup)
    } else {
        spawn_hidden(program, args, setup)
    };
    let mut child = spawned.map_err(|source| {
        tracing::warn!(target: "tools.spawn", program = %name, error_kind = ?source.kind(), "process spawn failed");
        SpawnError::Start {
            program: name.clone(),
            source,
        }
    })?;
    let pid = child.id();
    tracing::debug!(target: "tools.spawn", program = %name, "process started");

    if let (Some(mut stdin), Some(input)) = (child.stdin.take(), input) {
        tokio::spawn(async move {
            // A program that never reads stdin closes the pipe early; that is not a failure.
            let _ = stdin.write_all(input.as_bytes()).await;
        });
    }

    let (tx, mut rx) = mpsc::unbounded_channel::<(Stream, Vec<u8>)>();
    if let Some(pipe) = child.stdout.take() {
        tokio::spawn(pump(pipe, Stream::Stdout, tx.clone()));
    }
    if let Some(pipe) = child.stderr.take() {
        tokio::spawn(pump(pipe, Stream::Stderr, tx.clone()));
    }
    drop(tx);

    let mut group = GroupGuard::new(pid);
    let mut collector = Collector::new(merge_output, capture);
    let mut status: Option<ExitStatus> = None;
    let mut streams_open = true;
    let mut timed_out = false;
    let mut cancelled = false;
    let mut stopping = false;
    let deadline = tokio::time::sleep(timeout);
    tokio::pin!(deadline);

    while status.is_none() || streams_open {
        tokio::select! {
            chunk = rx.recv(), if streams_open => match chunk {
                Some((stream, bytes)) => collector.push(stream, &bytes),
                None => streams_open = false,
            },
            exit = child.wait(), if status.is_none() => {
                status = Some(exit.map_err(SpawnError::Wait)?);
            },
            () = &mut deadline, if !stopping => {
                timed_out = true;
                stopping = true;
                stop_group(pid, status.is_some());
            },
            () = cancel.cancelled(), if !stopping => {
                cancelled = true;
                stopping = true;
                stop_group(pid, status.is_some());
            },
        }
    }
    group.disarm();

    let (exit_code, signal) = match &status {
        Some(exit) => (exit.code(), signal_name(exit)),
        None => (None, None),
    };
    let (stdout, stderr) = collector.finish();
    Ok(Output {
        exit_code,
        signal,
        timed_out,
        cancelled,
        stdout,
        stderr,
        duration: started.elapsed(),
    })
}

/// Stops a process and everything it started, as platform.cjs killTree does: SIGKILL to the group at once.
/// Once the child's exit was seen its pid may belong to another process, so nothing is sent then.
pub async fn kill_tree(pid: u32, exited: bool) {
    if exited {
        return;
    }
    #[cfg(unix)]
    {
        let _ = signal_group(pid, nix::sys::signal::Signal::SIGKILL);
    }
    #[cfg(windows)]
    {
        // Taskkill only sees the processes that exist when it runs, so it is the fallback for a child with no job.
        if end_job(pid) {
            return;
        }
        let pid = pid.to_string();
        let args = ["/pid", pid.as_str(), "/T", "/F"];
        if let Err(error) = exec_hidden("taskkill", &args, |_| {}).await {
            tracing::debug!(target: "tools.spawn", error = %error, "taskkill failed");
        }
    }
}

async fn pump<R: AsyncRead + Unpin>(
    mut pipe: R,
    stream: Stream,
    tx: mpsc::UnboundedSender<(Stream, Vec<u8>)>,
) {
    let mut buffer = vec![0u8; READ_CHUNK];
    loop {
        match pipe.read(&mut buffer).await {
            Ok(0) => break,
            Ok(count) => {
                if tx.send((stream, buffer[..count].to_vec())).is_err() {
                    break;
                }
            }
            Err(error) => {
                tracing::debug!(target: "tools.spawn", error = %error, "pipe read failed");
                break;
            }
        }
    }
}

/// Starts the group stop in the background, so output keeps being read while the group is signalled.
fn stop_group(pid: Option<u32>, exited: bool) {
    // TS quirk: killTree returns once the child exited, so a grandchild holding the pipe outlives the timeout.
    if let Some(pid) = pid {
        drop(tokio::spawn(kill_tree(pid, exited)));
    }
}

fn program_name(program: &OsStr) -> String {
    Path::new(program)
        .file_name()
        .unwrap_or(program)
        .to_string_lossy()
        .into_owned()
}

#[cfg(unix)]
fn signal_group(pid: u32, signal: nix::sys::signal::Signal) -> nix::Result<()> {
    use nix::errno::Errno;
    use nix::sys::signal::killpg;
    use nix::unistd::Pid;

    // Pid 0 would mean Draggy's own group, so only a positive pid is ever signalled.
    let raw = i32::try_from(pid)
        .ok()
        .filter(|value| *value > 0)
        .ok_or(Errno::ESRCH)?;
    killpg(Pid::from_raw(raw), signal)
}

/// Kills the group if the run is dropped before it finishes, so no child outlives the tool that started it.
struct GroupGuard {
    pid: Option<u32>,
}

impl GroupGuard {
    fn new(pid: Option<u32>) -> Self {
        Self { pid }
    }

    fn disarm(&mut self) {
        self.pid = None;
    }
}

impl Drop for GroupGuard {
    fn drop(&mut self) {
        let Some(pid) = self.pid else { return };
        #[cfg(unix)]
        let _ = signal_group(pid, nix::sys::signal::Signal::SIGKILL);
        #[cfg(windows)]
        end_job(pid);
    }
}

#[cfg(unix)]
fn signal_name(exit: &ExitStatus) -> Option<String> {
    use std::os::unix::process::ExitStatusExt;

    let number = exit.signal()?;
    Some(
        nix::sys::signal::Signal::try_from(number)
            .map_or_else(|_| number.to_string(), |signal| signal.as_str().to_string()),
    )
}

#[cfg(not(unix))]
fn signal_name(_exit: &ExitStatus) -> Option<String> {
    None
}

pub use std::process::{Child as StdChild, ChildStdin as StdChildStdin};

/// Starts a hidden child with piped output and no input, for callers that read it on their own threads.
pub fn spawn_piped_blocking(
    binary: &Path,
    args: &[String],
    cwd: Option<&Path>,
) -> io::Result<StdChild> {
    let mut command = std::process::Command::new(binary);
    command
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if let Some(cwd) = cwd {
        command.current_dir(cwd);
    }
    spawn_std(command)
}

/// Starts a hidden child in its own process group with all three streams piped and exactly `env`, for background
/// tasks that keep running and take input.
pub fn spawn_task_blocking(
    file: &Path,
    args: &[String],
    cwd: &Path,
    env: impl IntoIterator<Item = (OsString, OsString)>,
) -> io::Result<StdChild> {
    let mut command = std::process::Command::new(file);
    command
        .args(args)
        .current_dir(cwd)
        .env_clear()
        .envs(env)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        command.process_group(0);
    }
    spawn_std(command)
}

/// Runs a short command to the end on the calling thread and returns its output. Stderr is discarded, so a
/// background process the command leaves holding it cannot keep the call waiting.
pub fn output_blocking(program: &str, args: &[String]) -> io::Result<std::process::Output> {
    let mut command = std::process::Command::new(program);
    command.args(args).stderr(Stdio::null());
    remove_withheld_vars(&mut command);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x0800_0000);
    }
    command.output()
}

/// The parent-death signal belongs to the thread that forked, not the process, so armed servers are forked from one
/// thread that lives as long as Draggy does.
#[cfg(target_os = "linux")]
mod tied {
    use std::io;
    use std::sync::OnceLock;
    use std::sync::mpsc::{Sender, channel};

    use tokio::process::{Child, Command};
    use tokio::runtime::Handle;

    type Job = (Command, Handle, Sender<io::Result<Child>>);

    static FORKER: OnceLock<Option<Sender<Job>>> = OnceLock::new();

    fn forker() -> Option<&'static Sender<Job>> {
        FORKER
            .get_or_init(|| {
                let (jobs, queue) = channel::<Job>();
                let thread = std::thread::Builder::new()
                    .name("draggy-server-spawner".to_owned())
                    .spawn(move || {
                        for (command, runtime, reply) in queue {
                            let _entered = runtime.enter();
                            let _ = reply.send(super::spawn_command(command));
                        }
                    });
                thread.ok().map(|_| jobs)
            })
            .as_ref()
    }

    pub fn spawn(mut command: Command, arm: fn(&mut Command)) -> io::Result<Child> {
        // Armed only when forked on the spawner thread; forked from a short-lived thread, it would die with that thread.
        let (Some(forker), Ok(runtime)) = (forker(), Handle::try_current()) else {
            return super::spawn_command(command);
        };
        arm(&mut command);
        let (reply, answer) = channel();
        let stopped = || io::Error::other("the server spawner stopped");
        forker
            .send((command, runtime, reply))
            .map_err(|_| stopped())?;
        answer.recv().map_err(|_| stopped())?
    }
}

/// Runs in a server child between fork and exec: the kernel sends it SIGTERM when Draggy dies. It fails when Draggy
/// died before the signal was armed, since then no signal would ever come.
#[cfg(target_os = "linux")]
pub fn die_with_parent(parent: u32) -> io::Result<()> {
    nix::sys::prctl::set_pdeathsig(nix::sys::signal::Signal::SIGTERM)?;
    if nix::unistd::getppid().as_raw().unsigned_abs() != parent {
        return Err(io::Error::from(nix::errno::Errno::ESRCH));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn an_armed_server_starts_from_the_spawner_thread_with_the_app_hook_applied() {
        set_server_armer(|command| {
            command.env("DRAGGY_ARMED", "1");
        });
        let server =
            spawn_hidden_server("sh", &["-c", "echo \"$DRAGGY_ARMED\""], |_| {}).expect("starts");
        let out = server.wait_with_output().await.expect("runs");
        assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "1");
    }

    #[test]
    fn pid_alive_sees_this_process_and_not_an_ended_one() {
        assert!(pid_alive(current_pid()));
        assert!(!pid_alive(0));
        assert!(!pid_alive(u32::MAX));
        let (program, args) = if cfg!(windows) {
            ("cmd", vec!["/c".to_owned(), "exit 0".to_owned()])
        } else {
            ("/bin/sh", vec!["-c".to_owned(), "exit 0".to_owned()])
        };
        let mut child = spawn_piped_blocking(Path::new(program), &args, None).expect("starts");
        let pid = child.id();
        child.wait().expect("ends");
        assert!(!pid_alive(pid));
    }

    /// An ended child nobody has waited for yet is a zombie: it has a pid but runs nothing.
    #[cfg(target_os = "linux")]
    #[test]
    fn pid_alive_reads_a_zombie_as_ended() {
        let args = ["-c".to_owned(), "exit 0".to_owned()];
        let mut child = spawn_piped_blocking(Path::new("/bin/sh"), &args, None).expect("starts");
        let started = Instant::now();
        while pid_alive(child.id()) && started.elapsed() < Duration::from_secs(10) {
            std::thread::sleep(Duration::from_millis(20));
        }
        let stat = std::fs::read_to_string(format!("/proc/{}/stat", child.id()));
        assert!(!pid_alive(child.id()), "{stat:?}");
        assert!(
            stat.is_ok(),
            "the zombie keeps its /proc entry until it is waited for"
        );
        child.wait().expect("ends");
    }

    fn limits(limit: usize, head: usize, tail: usize) -> CaptureLimits {
        CaptureLimits { limit, head, tail }
    }

    #[test]
    fn keeps_a_short_stream_whole() {
        let mut capture = Capture::new(limits(10, 3, 3));
        capture.push("abc");
        capture.push("def");
        assert_eq!(
            capture.finish(),
            Captured {
                head: "abcdef".into(),
                tail: String::new(),
                cut: 0
            }
        );
    }

    #[test]
    fn keeps_the_start_and_a_rolling_end_past_the_limit() {
        let mut capture = Capture::new(limits(10, 3, 4));
        capture.push("0123456789");
        capture.push("ABCDEFGH");
        let captured = capture.finish();
        assert_eq!(captured.head, "012");
        assert_eq!(captured.tail, "EFGH");
        assert_eq!(captured.cut, 11);
        assert!(captured.is_cut());
    }

    #[test]
    fn counts_characters_not_bytes() {
        let mut capture = Capture::new(limits(4, 2, 2));
        capture.push("éééééé");
        let captured = capture.finish();
        assert_eq!(captured.head, "éé");
        assert_eq!(captured.tail, "éé");
        assert_eq!(captured.cut, 2);
    }

    #[test]
    fn unbounded_keeps_everything() {
        let mut capture = Capture::new(CaptureLimits::unbounded());
        capture.push(&"x".repeat(100_000));
        let captured = capture.finish();
        assert_eq!(captured.head.len(), 100_000);
        assert!(!captured.is_cut());
    }

    #[test]
    fn a_character_split_across_reads_is_replaced_on_each_side() {
        // TS quirk: each read is decoded alone, so the two halves of "é" are two replacement characters.
        let bytes = "é!".as_bytes();
        let text = format!("{}{}", decode_read(&bytes[..1]), decode_read(&bytes[1..]));
        assert_eq!(text, "\u{FFFD}\u{FFFD}!");
    }

    #[test]
    fn an_invalid_byte_becomes_a_replacement_character() {
        assert_eq!(decode_read(&[b'a', 0xff, b'b']), "a\u{FFFD}b");
    }

    #[test]
    fn output_blocking_takes_an_empty_argument_list() {
        // Callers pass a bare `&[]`; a generic argument type cannot infer from it (E0283).
        let missing = output_blocking("draggy-no-such-program", &[]).expect_err("not on PATH");
        assert_eq!(missing.kind(), io::ErrorKind::NotFound);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn children_do_not_inherit_the_variable_the_app_set_for_itself() {
        withhold_from_children("DRAGGY_TEST_APP_ONLY");
        withhold_from_children("DRAGGY_TEST_APP_TOO");
        let script =
            r#"printf '%s|%s' "$DRAGGY_TEST_APP_ONLY$DRAGGY_TEST_APP_TOO" "$DRAGGY_TEST_USER""#;
        let env = [
            ("DRAGGY_TEST_APP_ONLY", "1"),
            ("DRAGGY_TEST_APP_TOO", "1"),
            ("DRAGGY_TEST_USER", "1"),
        ];
        let hidden = hidden_command("/bin/sh", &["-c", script], |command| {
            command.envs(env);
        })
        .output()
        .await
        .expect("sh runs");
        assert_eq!(String::from_utf8_lossy(&hidden.stdout), "|1");
        let mut replaced = hidden_command("/bin/sh", &["-c", script], |_| {});
        replaced.env_clear().envs(env);
        let replaced = spawn_command(replaced)
            .expect("sh runs")
            .wait_with_output()
            .await
            .expect("sh ends");
        assert_eq!(String::from_utf8_lossy(&replaced.stdout), "|1");
        let task = spawn_task_blocking(
            Path::new("/bin/sh"),
            &["-c".into(), script.into()],
            Path::new("/"),
            env.map(|(name, value)| (name.into(), value.into())),
        )
        .expect("sh runs")
        .wait_with_output()
        .expect("sh ends");
        assert_eq!(String::from_utf8_lossy(&task.stdout), "|1");
        let shell = crate::shell::command_env(env.map(|(name, value)| (name.into(), value.into())));
        assert!(shell.iter().all(|(name, _)| name != "DRAGGY_TEST_APP_ONLY"));
        assert!(shell.iter().any(|(name, _)| name == "DRAGGY_TEST_USER"));
    }

    #[tokio::test]
    async fn cancel_wakes_every_waiter() {
        let token = CancelToken::new();
        let waiter = token.clone();
        let task = tokio::spawn(async move { waiter.cancelled().await });
        assert!(!token.is_cancelled());
        token.cancel();
        task.await.expect("waiter finishes");
        assert!(token.is_cancelled());
        token.cancelled().await;
    }

    #[tokio::test]
    async fn run_returns_stdout_and_the_exit_code() {
        let output = run(
            "sh",
            &["-c", "printf hi; exit 4"],
            SpawnOptions {
                cwd: None,
                env: None,
                timeout: Duration::from_secs(20),
                cancel: CancelToken::new(),
                merge_output: false,
                capture: CaptureLimits::unbounded(),
            },
        )
        .await
        .expect("sh starts");
        assert_eq!(output.stdout.head, "hi");
        assert_eq!(output.exit_code, Some(4));
        assert!(!output.success());
    }

    #[tokio::test]
    async fn kill_tree_ends_a_process_group() {
        let child = spawn_hidden("sh", &["-c", "sleep 30"], |_| {}).expect("sh starts");
        let pid = child.id().expect("pid is known before the wait");
        kill_tree(pid, false).await;
        let status = child.wait_with_output().await.expect("the child is reaped");
        assert!(!status.status.success());
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn kill_tree_sigkills_a_group_that_ignores_sigterm_at_once() {
        use std::os::unix::process::ExitStatusExt;

        let mut child = spawn_hidden(
            "sh",
            &["-c", "trap '' TERM; echo ready; exec sleep 30"],
            |_| {},
        )
        .expect("sh starts");
        let pid = child.id().expect("pid is known before the wait");
        let mut stdout = child.stdout.take().expect("stdout is piped");
        let mut ready = [0u8; 6];
        stdout
            .read_exact(&mut ready)
            .await
            .expect("the trap is set before the kill");
        kill_tree(pid, false).await;
        let status = tokio::time::timeout(Duration::from_secs(1), child.wait())
            .await
            .expect("the group dies without a grace period")
            .expect("the child is reaped");
        assert_eq!(
            status.signal(),
            Some(nix::sys::signal::Signal::SIGKILL as i32)
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn kill_tree_after_the_exit_sends_nothing() {
        use tokio::io::{AsyncBufReadExt, BufReader};

        // The shell exits, but its background sleep keeps the group and the pipe alive.
        let mut child =
            spawn_hidden("sh", &["-c", "sleep 30 & echo $!"], |_| {}).expect("sh starts");
        let pid = child.id().expect("pid is known before the wait");
        let mut stdout = BufReader::new(child.stdout.take().expect("stdout is piped"));
        let mut line = String::new();
        stdout
            .read_line(&mut line)
            .await
            .expect("the shell prints the sleep's pid");
        child.wait().await.expect("the shell exits");
        kill_tree(pid, true).await;
        let mut rest = Vec::new();
        let drained =
            tokio::time::timeout(Duration::from_millis(500), stdout.read_to_end(&mut rest)).await;
        if let Ok(sleep) = line.trim().parse::<i32>() {
            let _ = nix::sys::signal::kill(
                nix::unistd::Pid::from_raw(sleep),
                nix::sys::signal::Signal::SIGKILL,
            );
        }
        assert!(
            drained.is_err(),
            "a kill after the exit must leave the group running"
        );
    }
}
