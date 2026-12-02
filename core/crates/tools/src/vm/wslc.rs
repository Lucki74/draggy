//! The Windows backend: a WSL container from the sandbox image, driven through the `wslc` CLI that WSL ships.
//! One container per sandbox and one `wslc exec` per run, so no guest agent is needed.

use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};

use tokio::io::{AsyncRead, AsyncReadExt, AsyncWriteExt};
use tokio::sync::mpsc;

use super::git_guard::{self, GitShare};
use super::{
    ExecOutput, ExecRequest, GUEST_PROJECT, LiveStream, Sandbox, SandboxError, VmConfig,
    decode_split, guest_request, wire,
};
use crate::spawn::{self, CancelToken, Capture, CaptureLimits, Stream};

const WSLC: &str = "wslc";
/// Where a worktree's repository appears in the container.
const GUEST_GIT: &str = "/mnt/git";
/// The network for runs with the network on. Its subnet holds 169.254.73.254, WSL's relay to the host's loopback,
/// so routed packets cannot reach it; dropping NET_RAW stops a raw frame to the gateway reaching it anyway.
const NETWORK: &str = "draggy-net";
const NETWORK_SUBNET: &str = "169.254.73.0/24";
const NETWORK_GATEWAY: &str = "169.254.73.1";
/// Marks every process of one run, so a cancel finds the run's children too.
const RUN_MARK: &str = "DRAGGY_RUN";
/// PID 1 reaps orphans, so a killed run leaves no zombies behind.
const INIT: &str =
    "import os,time\nwhile True:\n try: os.wait()\n except ChildProcessError: time.sleep(1)";
/// The command comes on stdin, which has no length limit unlike the Windows command line, and runs with no input.
const RUN: &str = r#"c=$(cat) && exec /bin/sh -c "$c" </dev/null"#;
/// Kills every process that carries the run's mark, again until none is left, because a dying shell may fork.
/// A command that clears its environment loses the mark, so it outlives cancel and dies at stop.
const KILL: &str = r#"while :; do n=0; for p in /proc/[0-9]*; do grep -qxz "DRAGGY_RUN=$1" "$p/environ" 2>/dev/null && kill -9 "${p#/proc/}" 2>/dev/null && n=1; done; [ $n = 0 ] && break; done"#;

static NEXT_VM: AtomicU32 = AtomicU32::new(0);
/// WSL 3.0.5 fails some of several `wslc run` calls with bind mounts that start at once (E_UNEXPECTED).
static STARTING: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

#[derive(Clone, Debug)]
pub struct WslcConfig {
    pub vm: VmConfig,
    /// The imported sandbox image, for example `draggy-sandbox:trixie`.
    pub image: String,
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
    /// Holds a worktree's pointer copy while the container has it mounted.
    _pointer: Option<HostDir>,
}

impl Sandbox for WslcSandbox {
    type Config = WslcConfig;

    async fn start(config: WslcConfig) -> Result<Self, SandboxError> {
        let boot = |error: io::Error| SandboxError::Boot(error.to_string());
        if config.vm.network {
            ensure_network().await?;
        }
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
        let volumes = match &git {
            Some(git) => {
                let project = config.vm.project.canonicalize().map_err(boot)?;
                let pointer = pointer.as_ref().map(HostDir::pointer);
                git_volumes(git, &project, pointer.as_deref())?
            }
            None => Vec::new(),
        };
        let args = start_args(&name, &config, &volumes)?;
        let _one_at_a_time = STARTING.lock().await;
        let output = spawn::exec_hidden(WSLC, &args, |_| {})
            .await
            .map_err(boot)?;
        if !output.status.success() {
            // A failed `wslc run` can still leave the container running.
            let _ = spawn::exec_hidden(WSLC, &remove_args(&name), |_| {}).await;
            return Err(SandboxError::Boot(failure(&output.stderr)));
        }
        Ok(Self {
            name,
            runs: AtomicU32::new(0),
            stopped: false,
            _pointer: pointer,
        })
    }

    async fn exec(
        &self,
        request: &ExecRequest,
        cancel: &CancelToken,
        limits: CaptureLimits,
    ) -> Result<ExecOutput, SandboxError> {
        let guest = guest_request(request)?;
        let run = self.runs.fetch_add(1, Ordering::Relaxed).to_string();
        let args = exec_args(&self.name, &guest, &run);
        let mut child =
            spawn::spawn_hidden_with_input(WSLC, &args, |_| {}).map_err(SandboxError::Agent)?;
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
                        let _ = spawn::exec_hidden(WSLC, &args, |_| {}).await;
                    }
                    return Ok(sink.finish(None));
                }
            }
        }
        let status = child.wait().await.map_err(SandboxError::Agent)?;
        guard.args = None;
        Ok(sink.finish(Some(exit_from(status.code()))))
    }

    async fn stop(mut self) {
        self.stopped = true;
        let _ = spawn::exec_hidden(WSLC, &remove_args(&self.name), |_| {}).await;
    }
}

impl WslcSandbox {
    /// The container's name, for tests that check nothing outlives a stop.
    pub fn name(&self) -> &str {
        &self.name
    }
}

impl Drop for WslcSandbox {
    fn drop(&mut self) {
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

/// Starts wslc and lets it finish on its own, for cleanup from `Drop`, which cannot wait.
fn detach(args: Vec<String>) {
    if let Ok(runtime) = tokio::runtime::Handle::try_current() {
        let _guard = runtime.enter();
        if let Ok(mut child) = spawn::spawn_hidden(WSLC, &args, |_| {}) {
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
        }
    }

    fn push(&mut self, stream: Stream, text: &str) {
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

    fn finish(self, exit: Option<wire::Exit>) -> ExecOutput {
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

/// Creates the network-on network once per WSL session, and refuses one of that name that would reach the host.
async fn ensure_network() -> Result<(), SandboxError> {
    let boot = |error: io::Error| SandboxError::Boot(error.to_string());
    let inspect = ["network", "inspect", NETWORK];
    let mut found = spawn::exec_hidden(WSLC, &inspect, |_| {})
        .await
        .map_err(boot)?;
    if !found.status.success() {
        let create = [
            "network",
            "create",
            "--subnet",
            NETWORK_SUBNET,
            "--gateway",
            NETWORK_GATEWAY,
            NETWORK,
        ];
        let created = spawn::exec_hidden(WSLC, &create, |_| {})
            .await
            .map_err(boot)?;
        // Another sandbox may have created it in the meantime; the inspect below decides.
        found = spawn::exec_hidden(WSLC, &inspect, |_| {})
            .await
            .map_err(boot)?;
        if !found.status.success() {
            return Err(SandboxError::Boot(failure(&created.stderr)));
        }
    }
    if network_is_ours(&String::from_utf8_lossy(&found.stdout)) {
        Ok(())
    } else {
        Err(SandboxError::Boot(format!(
            "the WSL network {NETWORK} exists without the subnet {NETWORK_SUBNET}; remove it with `wslc network remove {NETWORK}`"
        )))
    }
}

/// Whether `wslc network inspect` shows our subnet, the one that keeps the host's loopback relay unreachable.
fn network_is_ours(inspect: &str) -> bool {
    let Ok(serde_json::Value::Array(networks)) = serde_json::from_str(inspect) else {
        return false;
    };
    networks.iter().any(|network| {
        network["IPAM"]["Config"].as_array().is_some_and(|configs| {
            configs
                .iter()
                .any(|config| config["Subnet"] == NETWORK_SUBNET)
        })
    })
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
    let network = if config.vm.network { NETWORK } else { "none" };
    let mut args: Vec<String> = [
        "run",
        "--detach",
        "--rm",
        "--name",
        name,
        "--network",
        network,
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
        }
    }

    fn after<'a>(args: &'a [String], flag: &str) -> Vec<&'a str> {
        args.windows(2)
            .filter(|pair| pair[0] == flag)
            .map(|pair| pair[1].as_str())
            .collect()
    }

    #[test]
    fn network_off_starts_without_any_network() {
        let args = start_args("box", &config(false), &[]).expect("args");
        assert_eq!(after(&args, "--network"), ["none"]);
    }

    #[test]
    fn network_on_uses_the_network_that_hides_the_host() {
        let args = start_args("box", &config(true), &[]).expect("args");
        assert_eq!(after(&args, "--network"), [NETWORK]);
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
    fn only_a_network_with_our_subnet_is_trusted() {
        let ours = r#"[{"Name":"draggy-net","IPAM":{"Config":[{"Gateway":"169.254.73.1","Subnet":"169.254.73.0/24"}]}}]"#;
        let other = r#"[{"Name":"draggy-net","IPAM":{"Config":[{"Gateway":"172.18.0.1","Subnet":"172.18.0.0/16"}]}}]"#;
        assert!(network_is_ours(ours));
        assert!(!network_is_ours(other));
        assert!(!network_is_ours("Network 'draggy-net' not found."));
    }
}
