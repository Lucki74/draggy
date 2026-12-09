//! The Windows backend: a WSL container from the sandbox image, driven by WSL's `wslc` CLI, one `wslc exec` per run.
//! It has no network device; network on adds `relay.py`, which carries guest 127.0.0.1:3128 to `proxy::serve`.

use std::ffi::OsStr;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, LazyLock};
use std::time::Duration;

use tokio::io::{AsyncRead, AsyncReadExt, AsyncWriteExt};
use tokio::sync::mpsc;
use tokio::task::JoinHandle;

use super::git_guard::{self, GitShare};
use super::proxy::{self, Policy, SystemResolver};
use super::{
    ExecOutput, ExecRequest, GUEST_DOCS, GUEST_PROJECT, LiveStream, PROXY_ENV, Sandbox,
    SandboxError, VmConfig, decode_split, docs_share, guest_request, mux, wire,
};
use crate::spawn::{self, CancelToken, Capture, CaptureLimits, Child, Stream};

/// Called by full path: a process started before WSL was installed still has the PATH from before.
static WSLC: LazyLock<PathBuf> = LazyLock::new(|| wsl_dir().join("wslc.exe"));
/// Where a worktree's repository appears in the container.
const GUEST_GIT: &str = "/mnt/git";
/// Where the relay listens in the guest; commands use `http://127.0.0.1:3128` as their proxy.
pub const PROXY_PORT: u16 = 3128;
/// The pause before a relay that exited is started again, so a guest that keeps killing it cannot spin the host.
const RELAY_RESTART: Duration = Duration::from_secs(1);
const RELAY_READY: Duration = Duration::from_secs(30);
/// Marks every process of one run, so a cancel finds the run's children too.
const RUN_MARK: &str = "DRAGGY_RUN";
/// PID 1 reaps orphans, so a killed run leaves no zombies behind.
const INIT: &str =
    "import os,time\nwhile True:\n try: os.wait()\n except ChildProcessError: time.sleep(1)";
/// The command comes on stdin, which has no length limit unlike the Windows command line, and runs with no input.
/// It prints STARTED first, so anything before it on either stream is wslc's own text, not the run's.
const RUN: &str = r#"printf '\001' && c=$(cat) && exec /bin/sh -c "$c" </dev/null"#;
const STARTED: char = '\u{1}';
/// Kills every process that carries the run's mark, again until none is left, because a dying shell may fork.
/// A command that clears its environment loses the mark, so it outlives cancel and dies at stop.
const KILL: &str = r#"while :; do n=0; for p in /proc/[0-9]*; do grep -qxz "DRAGGY_RUN=$1" "$p/environ" 2>/dev/null && kill -9 "${p#/proc/}" 2>/dev/null && n=1; done; [ $n = 0 ] && break; done"#;

/// %ProgramFiles%\WSL, where WSL 3 installs `wsl.exe` and `wslc.exe`.
pub fn wsl_dir() -> PathBuf {
    wsl_dir_in(std::env::var_os("ProgramFiles"))
}

fn wsl_dir_in(program_files: Option<std::ffi::OsString>) -> PathBuf {
    program_files
        .map_or_else(|| PathBuf::from(r"C:\Program Files"), PathBuf::from)
        .join("WSL")
}

/// How long one wslc call may take. Its first call after WSL's VM stopped boots it, 10 to 40 s on a busy machine.
pub const ANSWER: Duration = Duration::from_secs(if cfg!(test) { 10 } else { 90 });
/// WSL's VM stops about 30 s after its last call, and a boot slowed by load then fails with one of these error codes.
const BOOT_FAILED: [&str; 2] = ["E_FAIL", "ERROR_TIMEOUT"];
/// What `wslc exec` says, in every language, with exit code 1 when its container no longer exists.
const CONTAINER_GONE: &str = "WSLC_E_CONTAINER_NOT_FOUND";
/// Calls in all for one whose boot failed. On a test machine with every core busy, up to six boots in a row failed.
pub(super) const TRIES: u32 = 5;
/// Measured: a boot within 5 s of the last VM's stop worked 10 of 59 times, one 5 to 30 s later 30 of 52.
const RETRY_PAUSE: Duration = Duration::from_secs(if cfg!(test) { 0 } else { 10 });

static NEXT_VM: AtomicU32 = AtomicU32::new(0);
/// WSL 3.0.5 fails some of several `wslc run` calls with bind mounts that start at once (E_UNEXPECTED).
static STARTING: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

#[derive(Clone, Debug)]
pub struct WslcConfig {
    pub vm: VmConfig,
    /// The imported sandbox image, for example `draggy-sandbox:trixie`.
    pub image: String,
    /// Draggy's documentation, mounted read-only when it is there.
    pub docs: Option<PathBuf>,
}

impl AsRef<VmConfig> for WslcConfig {
    fn as_ref(&self) -> &VmConfig {
        &self.vm
    }
}

pub struct WslcSandbox {
    name: String,
    runs: AtomicU32,
    stopped: bool,
    /// Keeps the relay running while the network is on.
    relay: Option<JoinHandle<()>>,
    relay_pid: Arc<AtomicU32>,
    /// Holds a worktree's pointer copy while the container has it mounted.
    _pointer: Option<HostDir>,
}

impl Sandbox for WslcSandbox {
    type Config = WslcConfig;

    async fn start(config: WslcConfig) -> Result<Self, SandboxError> {
        let boot = |error: io::Error| SandboxError::Boot(error.to_string());
        let name = format!(
            "draggy-{}-{}",
            spawn::current_pid(),
            NEXT_VM.fetch_add(1, Ordering::Relaxed)
        );
        let git = git_guard::inspect(&config.vm.project).map_err(SandboxError::Boot)?;
        let pointer = match git.as_ref().and_then(|git| git.worktree.as_deref()) {
            Some(inner) => {
                let text = format!("gitdir: {}\n", guest_path(GUEST_GIT, inner));
                Some(HostDir::with_pointer(&name, &text).map_err(boot)?)
            }
            None => None,
        };
        let mut volumes = match &git {
            Some(git) => {
                let project = config.vm.project.canonicalize().map_err(boot)?;
                let pointer = pointer.as_ref().map(HostDir::pointer);
                git_volumes(git, &project, pointer.as_deref())?
            }
            None => Vec::new(),
        };
        volumes.extend(docs_volume(config.docs.as_deref())?);
        let args = start_args(&name, &config, &volumes)?;
        let _one_at_a_time = STARTING.lock().await;
        let output = call(WSLC.as_path(), &args, ANSWER)
            .await
            .map_err(SandboxError::Boot)?;
        if !output.status.success() {
            // A failed `wslc run` can still leave the container running.
            let _ = run_within(WSLC.as_path(), &remove_args(&name), ANSWER).await;
            return Err(SandboxError::Boot(failure(&output.stderr)));
        }
        let mut sandbox = Self {
            name,
            runs: AtomicU32::new(0),
            stopped: false,
            relay: None,
            relay_pid: Arc::new(AtomicU32::new(0)),
            _pointer: pointer,
        };
        if config.vm.network {
            let relay = start_relay(&sandbox.name)
                .await
                .map_err(|error| SandboxError::Boot(format!("the network relay: {error}")))?;
            let (name, pid) = (sandbox.name.clone(), sandbox.relay_pid.clone());
            sandbox.relay = Some(tokio::spawn(keep_relay(relay, name, pid)));
        }
        Ok(sandbox)
    }

    async fn exec(
        &self,
        request: &ExecRequest,
        cancel: &CancelToken,
        limits: CaptureLimits,
    ) -> Result<ExecOutput, SandboxError> {
        // A run stopped before it reached the container must never start there.
        if cancel.is_cancelled() {
            return Ok(Sink::new(limits, None).finish(None));
        }
        let guest = with_proxy(guest_request(request)?, self.relay.is_some());
        let run = self.runs.fetch_add(1, Ordering::Relaxed).to_string();
        let args = exec_args(&self.name, &guest, &run);
        let mut child = spawn::spawn_hidden_with_input(WSLC.as_path(), &args, |_| {})
            .map_err(SandboxError::Agent)?;
        // Killing wslc leaves the run going in the container, so a dropped exec kills it there.
        let mut guard = RunGuard {
            args: Some(kill_args(&self.name, &run)),
        };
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
                "wslc has no output pipes",
            )));
        };
        let mut sink = Sink::new(limits, request.output.as_ref());
        let (mut stdout_open, mut stderr_open) = (true, true);
        let mut stdout_buffer = vec![0u8; 8192];
        let mut stderr_buffer = vec![0u8; 8192];
        let (mut stdout_cut, mut stderr_cut) = (Vec::new(), Vec::new());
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
                    // A client nobody reads blocks the session, so the kill below would wait behind it forever.
                    let _ = child.kill().await;
                    if let Some(args) = guard.args.take() {
                        let _ = run_within(WSLC.as_path(), &args, ANSWER).await;
                    }
                    return Ok(sink.finish(None));
                }
            }
        }
        let status = child.wait().await.map_err(SandboxError::Agent)?;
        guard.args = None;
        // WSL forgets its containers when its service restarts; then wslc fails before the run started.
        let said = sink.before_start();
        if !sink.started && status.code() == Some(1) && said.contains(CONTAINER_GONE) {
            return Err(SandboxError::Gone(said.trim().to_owned()));
        }
        Ok(sink.finish(Some(exit_from(status.code()))))
    }

    async fn stop(mut self) {
        self.stopped = true;
        if let Some(relay) = self.relay.take() {
            relay.abort();
            let _ = relay.await;
        }
        let _ = run_within(WSLC.as_path(), &remove_args(&self.name), ANSWER).await;
    }
}

impl WslcSandbox {
    /// The container's name, for tests that check nothing outlives a stop.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// The host process of the current relay, for tests that check stop ends it.
    pub fn relay_pid(&self) -> Option<u32> {
        Some(self.relay_pid.load(Ordering::Relaxed)).filter(|&pid| pid != 0)
    }
}

impl Drop for WslcSandbox {
    fn drop(&mut self) {
        if let Some(relay) = &self.relay {
            relay.abort();
        }
        // A dropped sandbox stands in for a cancelled task; the container is not our child, so remove it by name.
        if !self.stopped {
            detach(remove_args(&self.name));
        }
    }
}

/// A folder of ours in the user's temp folder, removed when dropped.
struct HostDir(PathBuf);

impl HostDir {
    fn with_pointer(name: &str, pointer: &str) -> io::Result<Self> {
        let dir = Self(std::env::temp_dir().join(name));
        std::fs::create_dir_all(&dir.0)?;
        std::fs::write(dir.pointer(), pointer)?;
        Ok(dir)
    }

    fn pointer(&self) -> PathBuf {
        self.0.join("git")
    }
}

impl Drop for HostDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Kills the run in the container unless disarmed, for an exec future dropped before it ended, as by a timeout.
struct RunGuard {
    args: Option<Vec<String>>,
}

impl Drop for RunGuard {
    fn drop(&mut self) {
        if let Some(args) = self.args.take() {
            detach(args);
        }
    }
}

/// Starts the relay's `wslc exec` and waits for its READY frame. It carries no run mark, so cancel leaves it alone.
async fn start_relay(name: &str) -> io::Result<Child> {
    let mut child = spawn::spawn_hidden_with_input(WSLC.as_path(), &relay_args(name), |_| {})?;
    let ready = match child.stdout.as_mut() {
        Some(from) => tokio::time::timeout(RELAY_READY, mux::ready(from))
            .await
            .unwrap_or_else(|_| Err(io::Error::other("it did not start in time"))),
        None => Err(io::Error::other("wslc has no output pipe")),
    };
    if let Err(error) = ready {
        let _ = child.kill().await;
        let output = child.wait_with_output().await?;
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(io::Error::other(
            format!("{error} {}", stderr.trim()).trim_end().to_string(),
        ));
    }
    Ok(child)
}

/// Serves connections until the sandbox stops, starting the relay again whenever it exits.
async fn keep_relay(mut child: Child, name: String, pid: Arc<AtomicU32>) {
    // One policy for the sandbox's life, since each holds a connection budget.
    let policy = Policy::default();
    loop {
        pid.store(child.id().unwrap_or(0), Ordering::Relaxed);
        if let (Some(from), Some(to)) = (child.stdout.take(), child.stdin.take()) {
            let _ = mux::carry(from, to, |stream| {
                let policy = policy.clone();
                async move { proxy::serve(stream, &SystemResolver, &policy).await }
            })
            .await;
        }
        let _ = child.kill().await;
        child = loop {
            tokio::time::sleep(RELAY_RESTART).await;
            if let Ok(child) = start_relay(&name).await {
                break child;
            }
        };
    }
}

/// Runs `program` to the end, or gives up after `limit`.
pub async fn run_within<S: AsRef<OsStr>>(
    program: &Path,
    args: &[S],
    limit: Duration,
) -> Result<spawn::Finished, String> {
    match tokio::time::timeout(limit, spawn::exec_hidden(program, args, |_| {})).await {
        Ok(Ok(output)) => Ok(output),
        Ok(Err(error)) => Err(format!("{}: {error}", program.display())),
        Err(_) => {
            let error = format!(
                "{} did not answer in {} s",
                program.display(),
                limit.as_secs()
            );
            tracing::warn!(target: "tools.vm", %error, "no answer");
            Err(error)
        }
    }
}

/// Runs `wslc` like `run_within`, again while WSL's VM failed to boot. Only for calls that are safe to repeat, since a
/// timeout is not tried again but a late failure could still have done part of its work.
pub async fn call<S: AsRef<OsStr>>(
    wslc: &Path,
    args: &[S],
    limit: Duration,
) -> Result<spawn::Finished, String> {
    let mut tries = 1;
    loop {
        let output = run_within(wslc, args, limit).await?;
        let failed_boot = [&output.stdout, &output.stderr]
            .iter()
            .any(|stream| boot_failed(&String::from_utf8_lossy(stream)));
        if output.status.success() || !failed_boot {
            return Ok(output);
        }
        if tries == TRIES {
            tracing::warn!(target: "tools.vm", tries, "WSL's VM did not boot");
            return Ok(output);
        }
        tracing::info!(target: "tools.vm", tries, "WSL's VM did not boot, trying again");
        tokio::time::sleep(RETRY_PAUSE).await;
        tries += 1;
    }
}

/// Whether wslc said its VM failed to boot. WSL names the error by its code after localized words, so the code decides.
pub fn boot_failed(said: &str) -> bool {
    said.split_whitespace()
        .any(|word| BOOT_FAILED.contains(&word))
}

/// Starts wslc and lets it finish on its own, for cleanup from `Drop`, which cannot wait.
fn detach(args: Vec<String>) {
    if let Ok(runtime) = tokio::runtime::Handle::try_current() {
        let _guard = runtime.enter();
        if let Ok(mut child) = spawn::spawn_hidden(WSLC.as_path(), &args, |_| {}) {
            runtime.spawn(async move {
                let _ = child.wait().await;
            });
        }
    }
}

/// Captures both streams and forwards each chunk to the caller as it arrives.
struct Sink<'a> {
    stdout: Capture,
    stderr: Capture,
    live: [LiveStream; 2],
    output: Option<&'a mpsc::Sender<(Stream, String)>>,
    /// Whether RUN printed STARTED. What came before is held, so a run that never started can be dropped.
    started: bool,
    held: Vec<(Stream, String)>,
}

impl<'a> Sink<'a> {
    fn new(limits: CaptureLimits, output: Option<&'a mpsc::Sender<(Stream, String)>>) -> Self {
        Self {
            stdout: Capture::new(limits),
            stderr: Capture::new(limits),
            live: [
                LiveStream::new(Stream::Stdout),
                LiveStream::new(Stream::Stderr),
            ],
            output,
            started: false,
            held: Vec::new(),
        }
    }

    fn push(&mut self, stream: Stream, text: &str) {
        if self.started {
            return self.forward(stream, text);
        }
        match (stream, text.strip_prefix(STARTED)) {
            (Stream::Stdout, Some(rest)) => {
                self.started = true;
                for (stream, text) in std::mem::take(&mut self.held) {
                    self.forward(stream, &text);
                }
                self.forward(stream, rest);
            }
            _ => self.held.push((stream, text.to_owned())),
        }
    }

    /// What wslc printed before the run started.
    fn before_start(&self) -> String {
        self.held.iter().map(|(_, text)| text.as_str()).collect()
    }

    fn forward(&mut self, stream: Stream, text: &str) {
        if text.is_empty() {
            return;
        }
        let (capture, live) = match stream {
            Stream::Stdout => (&mut self.stdout, &mut self.live[0]),
            Stream::Stderr => (&mut self.stderr, &mut self.live[1]),
        };
        capture.push(text);
        if let Some(output) = self.output {
            live.send(output, text.to_string());
        }
    }

    fn finish(mut self, exit: Option<wire::Exit>) -> ExecOutput {
        for (stream, text) in std::mem::take(&mut self.held) {
            self.forward(stream, &text);
        }
        if let Some(output) = self.output {
            for live in &mut self.live {
                live.finish(output);
            }
        }
        ExecOutput {
            cancelled: exit.is_none(),
            exit,
            stdout: self.stdout.finish(),
            stderr: self.stderr.finish(),
        }
    }
}

/// Reads one chunk as text. `cut` holds a character the last read split, so only truly invalid bytes become U+FFFD.
async fn read_some<R: AsyncRead + Unpin>(
    pipe: &mut R,
    buffer: &mut [u8],
    cut: &mut Vec<u8>,
) -> Option<String> {
    match pipe.read(buffer).await {
        Ok(0) | Err(_) if cut.is_empty() => None,
        Ok(0) | Err(_) => Some(String::from_utf8_lossy(&std::mem::take(cut)).into_owned()),
        Ok(count) => Some(decode_split(cut, &buffer[..count])),
    }
}

/// Read-only volumes over the project's git folder, since git on the host runs hooks and commands named in it.
/// A worktree's `.git` file is covered by `pointer`, a copy aimed at the repository's place in the container, and a
/// repository inside the project also where it sits, or the project's volume would still write it.
fn git_volumes(
    git: &GitShare,
    project: &Path,
    pointer: Option<&Path>,
) -> Result<Vec<String>, SandboxError> {
    let folder = host_path(&git.folder)?;
    let Some(pointer) = pointer else {
        return Ok(vec![format!("{folder}:{GUEST_PROJECT}/.git:ro")]);
    };
    let mut volumes = vec![
        format!("{folder}:{GUEST_GIT}:ro"),
        format!("{}:{GUEST_PROJECT}/.git:ro", host_path(pointer)?),
    ];
    if let Ok(inside) = Path::new(folder).strip_prefix(host_path(project)?) {
        volumes.push(format!("{folder}:{}:ro", guest_path(GUEST_PROJECT, inside)));
    }
    Ok(volumes)
}

/// A read-only volume for Draggy's documentation, or None when the folder is missing, so the container starts without.
fn docs_volume(docs: Option<&Path>) -> Result<Option<String>, SandboxError> {
    let Some(docs) = docs_share(docs) else {
        return Ok(None);
    };
    Ok(Some(format!("{}:{GUEST_DOCS}:ro", host_path(&docs)?)))
}

/// A host path below `base` in the container, joined with `/` even when the host is Windows.
fn guest_path(base: &str, relative: &Path) -> String {
    relative.iter().fold(base.to_string(), |path, part| {
        format!("{path}/{}", part.to_string_lossy())
    })
}

/// A path as wslc takes it, which refuses the `\\?\` prefix of a canonical Windows path.
fn host_path(path: &Path) -> Result<&str, SandboxError> {
    let text = path
        .to_str()
        .ok_or_else(|| SandboxError::Boot(format!("{} is not valid Unicode", path.display())))?;
    Ok(text.strip_prefix(r"\\?\").unwrap_or(text))
}

fn start_args(
    name: &str,
    config: &WslcConfig,
    git_volumes: &[String],
) -> Result<Vec<String>, SandboxError> {
    let project = host_path(&config.vm.project)?;
    let mut args: Vec<String> = [
        "run",
        "--detach",
        "--rm",
        "--name",
        name,
        "--network",
        "none",
        "--cap-drop",
        "NET_RAW",
        "--cap-drop",
        "MKNOD",
        "--memory",
        &format!("{}m", config.vm.ram_mib),
        "--cpus",
        &config.vm.vcpus.to_string(),
        "--volume",
        &format!("{project}:{GUEST_PROJECT}"),
    ]
    .map(String::from)
    .to_vec();
    for volume in git_volumes {
        args.extend(["--volume".into(), volume.clone()]);
    }
    args.extend(
        [
            "--entrypoint",
            "/usr/bin/python3",
            &config.image,
            "-c",
            INIT,
        ]
        .map(String::from),
    );
    Ok(args)
}

/// With the network on, every run gets the relay as its proxy, as libkrun's runs do.
fn with_proxy(mut request: wire::Request, network: bool) -> wire::Request {
    if network {
        // First, so a variable the run sets itself wins.
        let proxy = PROXY_ENV.map(|(name, value)| (name.to_string(), value.to_string()));
        request.env.splice(0..0, proxy);
    }
    request
}

fn exec_args(name: &str, request: &wire::Request, run: &str) -> Vec<String> {
    let mut args: Vec<String> = ["exec", "--interactive", "--workdir", &request.cwd]
        .map(String::from)
        .to_vec();
    for (key, value) in &request.env {
        args.push("--env".into());
        args.push(format!("{key}={value}"));
    }
    args.extend(["--env".into(), format!("{RUN_MARK}={run}")]);
    args.extend([name, "/bin/sh", "-c", RUN].map(String::from));
    args
}

fn relay_args(name: &str) -> Vec<String> {
    let mut args: Vec<String> = ["exec", "--interactive", name, "python3", "-c", mux::RELAY]
        .map(String::from)
        .to_vec();
    args.extend(mux::relay_args(PROXY_PORT));
    args
}

fn kill_args(name: &str, run: &str) -> Vec<String> {
    ["exec", name, "/bin/sh", "-c", KILL, "kill", run]
        .map(String::from)
        .to_vec()
}

fn remove_args(name: &str) -> Vec<String> {
    ["remove", "--force", name].map(String::from).to_vec()
}

/// Like a shell, wslc folds a fatal signal into exit code 128 + N.
fn exit_from(code: Option<i32>) -> wire::Exit {
    match code {
        Some(code @ 129..=192) => wire::Exit {
            code: None,
            signal: Some(code - 128),
        },
        code => wire::Exit { code, signal: None },
    }
}

/// wslc's own error text, for a start that failed before any container ran.
fn failure(stderr: &[u8]) -> String {
    let text = String::from_utf8_lossy(stderr).trim().to_string();
    if text.is_empty() {
        "wslc failed without a message".into()
    } else {
        text
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn config(network: bool) -> WslcConfig {
        WslcConfig {
            vm: VmConfig {
                project: PathBuf::from(r"C:\Users\me\my project"),
                network,
                vcpus: 2,
                ram_mib: 1024,
            },
            image: "draggy-sandbox:trixie".into(),
            docs: None,
        }
    }

    fn after<'a>(args: &'a [String], flag: &str) -> Vec<&'a str> {
        args.windows(2)
            .filter(|pair| pair[0] == flag)
            .map(|pair| pair[1].as_str())
            .collect()
    }

    /// A wslc that runs `body` and counts its calls in `calls`, as a shell script.
    #[cfg(unix)]
    fn fake_wslc(dir: &Path, body: &str) -> PathBuf {
        let path = dir.join("wslc.exe");
        let count = dir.join("calls");
        let script = format!(
            "#!/bin/sh\necho x >> '{}'\nn=$(wc -l < '{}')\n{body}\n",
            count.display(),
            count.display()
        );
        crate::spawn::write_program(&path, &script);
        path
    }

    #[cfg(unix)]
    fn calls(dir: &Path) -> usize {
        std::fs::read_to_string(dir.join("calls"))
            .unwrap_or_default()
            .lines()
            .count()
    }

    /// What WSL 3.0.5 printed when its VM's boot failed under load, from a test machine, in French.
    #[cfg(unix)]
    const FAILED_BOOT: &str =
        "echo 'Erreur non spécifiée' >&2; echo 'Code d’erreur : E_FAIL' >&2; exit 1";

    #[cfg(unix)]
    #[tokio::test]
    async fn a_call_whose_vm_failed_to_boot_is_tried_again_and_works() {
        let dir = tempfile::tempdir().expect("temp dir");
        let body = format!(r#"[ "$n" -eq 1 ] && {{ {FAILED_BOOT}; }}; echo listed"#);
        let wslc = fake_wslc(dir.path(), &body);
        let output = call(&wslc, &["image", "list"], ANSWER)
            .await
            .expect("answers");
        assert!(output.status.success());
        assert_eq!(String::from_utf8_lossy(&output.stdout), "listed\n");
        assert_eq!(calls(dir.path()), 2);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_boot_that_timed_out_is_tried_again_too() {
        let dir = tempfile::tempdir().expect("temp dir");
        let body =
            r#"[ "$n" -eq 1 ] && { echo 'Error code: ERROR_TIMEOUT' >&2; exit 1; }; echo listed"#;
        let wslc = fake_wslc(dir.path(), body);
        let output = call(&wslc, &["image", "list"], ANSWER)
            .await
            .expect("answers");
        assert!(output.status.success());
        assert_eq!(calls(dir.path()), 2);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_vm_that_never_boots_ends_in_its_error_after_the_last_try() {
        let dir = tempfile::tempdir().expect("temp dir");
        let wslc = fake_wslc(dir.path(), FAILED_BOOT);
        let output = call(&wslc, &["image", "list"], ANSWER)
            .await
            .expect("answers");
        assert!(!output.status.success());
        assert!(String::from_utf8_lossy(&output.stderr).contains("E_FAIL"));
        assert_eq!(calls(dir.path()), TRIES as usize);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn any_other_failure_is_not_tried_again() {
        let dir = tempfile::tempdir().expect("temp dir");
        let wslc = fake_wslc(dir.path(), "echo 'Image introuvable. E_FAILED' >&2; exit 1");
        let output = call(&wslc, &["image", "inspect", "x"], ANSWER)
            .await
            .expect("answers");
        assert!(!output.status.success());
        assert_eq!(calls(dir.path()), 1);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_wedged_wslc_ends_in_a_timeout_and_is_not_tried_again() {
        let dir = tempfile::tempdir().expect("temp dir");
        let wslc = fake_wslc(dir.path(), "exec sleep 30");
        let started = std::time::Instant::now();
        let error = call(&wslc, &["image", "list"], Duration::from_secs(1))
            .await
            .expect_err("times out");
        assert_eq!(error, format!("{} did not answer in 1 s", wslc.display()));
        assert!(started.elapsed() < Duration::from_secs(10));
        assert_eq!(calls(dir.path()), 1);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn each_retry_the_last_failed_boot_and_a_timeout_leave_a_line_in_the_log() {
        use draggy_diagnostics::{Config, Diagnostics, Level, LogFile, SystemClock, TracingBridge};
        let logs = tempfile::tempdir().expect("temp dir");
        let config = Config {
            app_level: Level::Info,
            debug_level: Level::Debug,
            scopes: Vec::new(),
            session_id: "test".into(),
            pid: 1,
            max_bytes: draggy_diagnostics::DEFAULT_MAX_BYTES,
        };
        let clock = Arc::new(SystemClock::default());
        let diagnostics = Arc::new(Diagnostics::open(logs.path(), config, clock));
        // With one subscriber, tracing marks a call site unused when another test's thread reaches it first; two stop that.
        let _second =
            tracing::subscriber::set_default(tracing::subscriber::NoSubscriber::default());
        let _log = tracing::subscriber::set_default(TracingBridge::new(Arc::clone(&diagnostics)));

        let booting = tempfile::tempdir().expect("temp dir");
        let wslc = fake_wslc(booting.path(), FAILED_BOOT);
        call(&wslc, &["image", "list"], ANSWER)
            .await
            .expect("answers");
        let wedged = tempfile::tempdir().expect("temp dir");
        let wslc = fake_wslc(wedged.path(), "exec sleep 30");
        let _ = call(&wslc, &["image", "list"], Duration::from_secs(1)).await;
        let log = diagnostics.read_tail(LogFile::App, None);
        let lines = |said: &str| log.lines().filter(|line| line.contains(said)).count();
        assert_eq!(
            lines("did not boot, trying again"),
            TRIES as usize - 1,
            "{log}"
        );
        assert_eq!(lines("WSL's VM did not boot {"), 1, "{log}");
        assert_eq!(lines("no answer"), 1, "{log}");
    }

    #[test]
    fn wslc_is_called_by_its_full_path_in_program_files() {
        let dir = wsl_dir_in(Some(r"D:\Apps".into()));
        assert_eq!(dir, Path::new(r"D:\Apps").join("WSL"));
        assert_eq!(WSLC.parent(), Some(wsl_dir().as_path()));
        assert_eq!(WSLC.file_name(), Some("wslc.exe".as_ref()));
    }

    #[test]
    fn no_container_gets_a_network_device() {
        for network in [false, true] {
            let args = start_args("box", &config(network), &[]).expect("args");
            assert_eq!(after(&args, "--network"), ["none"]);
        }
    }

    #[test]
    fn the_relay_runs_without_a_run_mark() {
        let args = relay_args("box");
        assert!(!args.iter().any(|arg| arg.contains(RUN_MARK)));
        assert_eq!(after(&args, "-c"), [mux::RELAY]);
        assert_eq!(args[6], PROXY_PORT.to_string());
    }

    #[test]
    fn only_the_project_is_mounted_and_the_container_is_removed_when_it_stops() {
        let args = start_args("box", &config(false), &[]).expect("args");
        assert_eq!(
            after(&args, "--volume"),
            [r"C:\Users\me\my project:/mnt/project"]
        );
        assert!(!args.iter().any(|arg| arg == "--mount" || arg == "-v"));
        assert!(args.iter().any(|arg| arg == "--rm"));
        assert_eq!(after(&args, "--memory"), ["1024m"]);
    }

    #[test]
    fn every_run_carries_its_mark_and_reads_the_command_from_stdin() {
        let request = wire::Request {
            argv: vec![],
            cwd: "/mnt/project/src".into(),
            env: vec![("A".into(), "1 2".into())],
        };
        let args = exec_args("box", &request, "7");
        assert_eq!(after(&args, "--workdir"), ["/mnt/project/src"]);
        assert_eq!(after(&args, "--env"), ["A=1 2", "DRAGGY_RUN=7"]);
        assert!(args.iter().any(|arg| arg == "--interactive"));
        assert_eq!(args.last().map(String::as_str), Some(RUN));
        assert_eq!(kill_args("box", "7")[5..], ["kill", "7"]);
        assert!(KILL.contains(&format!("{RUN_MARK}=$1")));
    }

    #[test]
    fn with_the_network_on_every_run_gets_the_relay_as_its_proxy() {
        let request = || wire::Request {
            argv: vec![],
            cwd: GUEST_PROJECT.into(),
            env: vec![("HTTP_PROXY".into(), "mine".into())],
        };
        assert_eq!(with_proxy(request(), false).env, request().env);
        let env = with_proxy(request(), true).env;
        assert_eq!(env.len(), PROXY_ENV.len() + 1);
        assert!(env.contains(&(
            "HTTPS_PROXY".into(),
            format!("http://127.0.0.1:{PROXY_PORT}")
        )));
        assert_eq!(env.last(), Some(&("HTTP_PROXY".into(), "mine".into())));
    }

    /// wslc's own text comes before RUN's start mark and is held; after the mark everything goes out as it comes.
    #[test]
    fn text_before_the_start_mark_is_held_and_the_mark_dropped() {
        let (sender, mut live) = mpsc::channel(16);
        let mut sink = Sink::new(CaptureLimits::unbounded(), Some(&sender));
        sink.push(Stream::Stderr, "wslc: ");
        assert!(live.try_recv().is_err(), "held until the run starts");
        assert_eq!(sink.before_start(), "wslc: ");
        sink.push(Stream::Stdout, "\u{1}out\n");
        sink.push(Stream::Stderr, "err\n");
        let output = sink.finish(None);
        assert_eq!(output.stdout.head, "out\n");
        assert_eq!(output.stderr.head, "wslc: err\n");
        let mut sent = Vec::new();
        while let Ok((_, text)) = live.try_recv() {
            sent.push(text);
        }
        assert_eq!(sent, ["wslc: ", "out\n", "err\n"]);

        let mut never = Sink::new(CaptureLimits::unbounded(), None);
        never.push(Stream::Stderr, "Container 'x' not found.\n");
        assert_eq!(never.finish(None).stderr.head, "Container 'x' not found.\n");
    }

    #[test]
    fn a_signal_is_unfolded_from_the_exit_code() {
        assert_eq!(
            exit_from(Some(137)),
            wire::Exit {
                code: None,
                signal: Some(9)
            }
        );
        assert_eq!(
            exit_from(Some(7)),
            wire::Exit {
                code: Some(7),
                signal: None
            }
        );
        assert_eq!(
            exit_from(Some(128)),
            wire::Exit {
                code: Some(128),
                signal: None
            }
        );
        assert_eq!(
            exit_from(None),
            wire::Exit {
                code: None,
                signal: None
            }
        );
    }

    #[test]
    fn both_networks_drop_raw_sockets_and_device_nodes() {
        for network in [false, true] {
            let args = start_args("box", &config(network), &[]).expect("args");
            assert_eq!(after(&args, "--cap-drop"), ["NET_RAW", "MKNOD"]);
        }
    }

    #[test]
    fn the_git_folder_is_covered_read_only_after_the_project() {
        let git = GitShare {
            folder: PathBuf::from(r"\\?\C:\Users\me\my project\.git"),
            worktree: None,
        };
        let volumes =
            git_volumes(&git, Path::new(r"C:\Users\me\my project"), None).expect("volumes");
        assert_eq!(
            volumes,
            [r"C:\Users\me\my project\.git:/mnt/project/.git:ro"]
        );
        let args = start_args("box", &config(false), &volumes).expect("args");
        assert_eq!(
            after(&args, "--volume"),
            [r"C:\Users\me\my project:/mnt/project", &volumes[0]]
        );
    }

    #[test]
    fn a_worktree_gets_its_repository_and_a_pointer_copy_read_only() {
        let git = GitShare {
            folder: PathBuf::from(r"C:\repo\.git"),
            worktree: Some(PathBuf::from("worktrees/wt")),
        };
        let pointer = Path::new(r"C:\Temp\draggy-1-0\git");
        assert_eq!(
            git_volumes(&git, Path::new(r"C:\wt"), Some(pointer)).expect("volumes"),
            [
                r"C:\repo\.git:/mnt/git:ro",
                r"C:\Temp\draggy-1-0\git:/mnt/project/.git:ro"
            ]
        );
        assert_eq!(
            guest_path(GUEST_GIT, Path::new("worktrees/wt")),
            "/mnt/git/worktrees/wt"
        );
    }

    #[test]
    fn a_repository_inside_the_project_is_covered_where_it_sits_too() {
        let git = GitShare {
            folder: PathBuf::from("/project/store"),
            worktree: Some(PathBuf::new()),
        };
        let pointer = Path::new("/tmp/draggy-1-0/git");
        assert_eq!(
            git_volumes(&git, Path::new("/project"), Some(pointer)).expect("volumes"),
            [
                "/project/store:/mnt/git:ro",
                "/tmp/draggy-1-0/git:/mnt/project/.git:ro",
                "/project/store:/mnt/project/store:ro"
            ]
        );
    }

    #[test]
    fn the_docs_are_mounted_read_only_when_they_are_there() {
        let dir = tempfile::tempdir().expect("temp dir");
        let real = dir.path().canonicalize().expect("exists");
        let volume = docs_volume(Some(dir.path())).expect("volume");
        let expected = format!("{}:/mnt/draggy-docs:ro", host_path(&real).expect("path"));
        assert_eq!(volume.as_deref(), Some(expected.as_str()));
        let args =
            start_args("box", &config(false), std::slice::from_ref(&expected)).expect("args");
        assert_eq!(
            after(&args, "--volume"),
            [r"C:\Users\me\my project:/mnt/project", &expected]
        );
    }

    #[test]
    fn a_container_without_docs_starts_without_the_volume() {
        let dir = tempfile::tempdir().expect("temp dir");
        assert_eq!(docs_volume(None).expect("no volume"), None);
        let missing = dir.path().join("missing");
        assert_eq!(docs_volume(Some(&missing)).expect("no volume"), None);
    }
}
