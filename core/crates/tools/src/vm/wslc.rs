//! The Windows backend: a WSL container from the sandbox image, driven through the `wslc` CLI that WSL ships.
//! One container per sandbox and one `wslc exec` per run, so no guest agent is needed.

use std::io;
use std::sync::atomic::{AtomicU32, Ordering};

use tokio::io::{AsyncRead, AsyncReadExt, AsyncWriteExt};
use tokio::sync::mpsc;

use super::{
    ExecOutput, ExecRequest, GUEST_PROJECT, Sandbox, SandboxError, VmConfig, guest_request, wire,
};
use crate::spawn::{self, CancelToken, Capture, CaptureLimits, Stream};

const WSLC: &str = "wslc";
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

pub struct WslcSandbox {
    name: String,
    runs: AtomicU32,
    stopped: bool,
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
        let args = start_args(&name, &config)?;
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
                    Some(text) => sink.push(Stream::Stdout, &text).await,
                    None => stdout_open = false,
                },
                read = read_some(&mut stderr_pipe, &mut stderr_buffer, &mut stderr_cut), if stderr_open => match read {
                    Some(text) => sink.push(Stream::Stderr, &text).await,
                    None => stderr_open = false,
                },
                () = cancel.cancelled() => {
                    if let Some(args) = guard.args.take() {
                        let _ = spawn::exec_hidden(WSLC, &args, |_| {}).await;
                    }
                    let _ = child.kill().await;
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
    output: Option<&'a mpsc::Sender<(Stream, String)>>,
}

impl<'a> Sink<'a> {
    fn new(limits: CaptureLimits, output: Option<&'a mpsc::Sender<(Stream, String)>>) -> Self {
        Self {
            stdout: Capture::new(limits),
            stderr: Capture::new(limits),
            output,
        }
    }

    /// Waits while the caller is behind, as `wire` does.
    async fn push(&mut self, stream: Stream, text: &str) {
        if text.is_empty() {
            return;
        }
        match stream {
            Stream::Stdout => self.stdout.push(text),
            Stream::Stderr => self.stderr.push(text),
        }
        if let Some(output) = self.output {
            // A caller that stopped listening still gets the captured output.
            let _ = output.send((stream, text.to_string())).await;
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
        Ok(count) => Some(decode(cut, &buffer[..count])),
    }
}

/// Decodes `cut` followed by `bytes`, leaving in `cut` a character the end of `bytes` splits.
fn decode(cut: &mut Vec<u8>, bytes: &[u8]) -> String {
    cut.extend_from_slice(bytes);
    let whole = (cut.len().saturating_sub(3)..cut.len())
        .find(|&start| {
            std::str::from_utf8(&cut[start..])
                .is_err_and(|error| error.valid_up_to() == 0 && error.error_len().is_none())
        })
        .unwrap_or(cut.len());
    let text = String::from_utf8_lossy(&cut[..whole]).into_owned();
    cut.drain(..whole);
    text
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

fn start_args(name: &str, config: &WslcConfig) -> Result<Vec<String>, SandboxError> {
    let project = config
        .vm
        .project
        .to_str()
        .ok_or_else(|| SandboxError::Boot("the project path is not valid Unicode".into()))?;
    let network = if config.vm.network { NETWORK } else { "none" };
    Ok([
        "run",
        "--detach",
        "--rm",
        "--name",
        name,
        "--network",
        network,
        "--cap-drop",
        "NET_RAW",
        "--memory",
        &format!("{}m", config.vm.ram_mib),
        "--cpus",
        &config.vm.vcpus.to_string(),
        "--volume",
        &format!("{project}:{GUEST_PROJECT}"),
        "--entrypoint",
        "/usr/bin/python3",
        &config.image,
        "-c",
        INIT,
    ]
    .map(String::from)
    .to_vec())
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
        let args = start_args("box", &config(false)).expect("args");
        assert_eq!(after(&args, "--network"), ["none"]);
    }

    #[test]
    fn network_on_uses_the_network_that_hides_the_host() {
        let args = start_args("box", &config(true)).expect("args");
        assert_eq!(after(&args, "--network"), [NETWORK]);
    }

    #[test]
    fn only_the_project_is_mounted_and_the_container_is_removed_when_it_stops() {
        let args = start_args("box", &config(false)).expect("args");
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
    fn both_networks_drop_raw_sockets() {
        for network in [false, true] {
            let args = start_args("box", &config(network)).expect("args");
            assert_eq!(after(&args, "--cap-drop"), ["NET_RAW"]);
        }
    }

    #[test]
    fn a_character_split_across_reads_stays_whole() {
        let bytes = "a€b".as_bytes();
        for at in 0..=bytes.len() {
            let mut cut = Vec::new();
            let mut text = decode(&mut cut, &bytes[..at]);
            text += &decode(&mut cut, &bytes[at..]);
            assert_eq!(text, "a€b", "split at {at}");
            assert!(cut.is_empty());
        }
        let mut cut = Vec::new();
        assert_eq!(decode(&mut cut, b"a\xffb\xe2"), "a\u{FFFD}b");
        assert_eq!(cut, b"\xe2");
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
