//! Commands in a virtual machine that sees only the project folder. One trait, one backend per OS: libkrun on
//! Linux, WSL containers on Windows. Not wired into the app yet; issue #278 has the design and the measurements.

#[cfg(target_os = "linux")]
pub mod krun;
#[cfg(any(windows, test))]
mod mux;
pub mod proxy;
pub mod wire;
// Plain process calls, so its unit tests also run on Linux.
#[cfg(any(windows, test))]
pub mod wslc;

use std::future::Future;
use std::io;
use std::path::{Component, Path, PathBuf};

use tokio::sync::mpsc;

use crate::spawn::{CancelToken, CaptureLimits, Captured, Stream};

/// Where the project folder appears inside the guest.
pub const GUEST_PROJECT: &str = "/mnt/project";

/// Where a worktree's repository appears in the guest.
pub const GUEST_GIT: &str = "/mnt/git";

/// The project's git folder, which the guest gets read-only: git on the host runs hooks and commands named in it.
#[derive(Debug, PartialEq)]
pub struct GitShare {
    /// The host folder that holds the whole repository.
    pub folder: PathBuf,
    /// For a worktree's `.git` file, the same pointer aimed at the share's place in the guest.
    pub pointer: Option<String>,
}

impl GitShare {
    /// Follows a `.git` file to the folder holding the whole repository, so read-only git commands work.
    pub fn find(project: &Path) -> Result<Option<Self>, String> {
        let dot_git = project.join(".git");
        let refuse = |why: &str| {
            format!(
                "{} {why}, so the sandbox cannot share it read-only",
                dot_git.display()
            )
        };
        let kind = match std::fs::symlink_metadata(&dot_git) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(refuse(&error.to_string())),
            Ok(meta) => meta.file_type(),
        };
        if kind.is_dir() {
            return Ok(Some(Self {
                folder: dot_git,
                pointer: None,
            }));
        }
        if !kind.is_file() {
            return Err(refuse("is a link or a special file"));
        }
        let text = std::fs::read_to_string(&dot_git).map_err(|error| refuse(&error.to_string()))?;
        let target = text
            .strip_prefix("gitdir:")
            .map(|rest| project.join(rest.trim()))
            .ok_or_else(|| refuse("has no gitdir line"))?;
        let gitdir = target
            .canonicalize()
            .map_err(|error| refuse(&error.to_string()))?;
        let folder = match std::fs::read_to_string(gitdir.join("commondir")) {
            Ok(common) => gitdir.join(common.trim()).canonicalize(),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(gitdir.clone()),
            Err(error) => Err(error),
        }
        .map_err(|error| refuse(&error.to_string()))?;
        let inner = gitdir
            .strip_prefix(&folder)
            .map_err(|_| refuse("points outside its repository"))?;
        // Joined by hand, since the guest wants `/` even when the host is Windows.
        let inner: Vec<_> = inner.iter().map(|part| part.to_string_lossy()).collect();
        let pointer = format!("gitdir: {GUEST_GIT}/{}\n", inner.join("/"));
        Ok(Some(Self {
            folder,
            pointer: Some(pointer),
        }))
    }
}

/// What a VM boots with. Network is fixed for the VM's life, because libkrun sets its devices before boot.
#[derive(Clone, Debug)]
pub struct VmConfig {
    pub project: PathBuf,
    /// On, the guest reaches whatever the host can except its loopback addresses: the internet, the LAN, and services
    /// on the host's other addresses such as Docker, libvirt or VPN interfaces. Off, it has no network.
    pub network: bool,
    pub vcpus: u8,
    pub ram_mib: u32,
}

/// One command: run with `/bin/sh -c` in `cwd`, a folder relative to the project.
#[derive(Clone, Debug, Default)]
pub struct ExecRequest {
    pub command: String,
    pub cwd: PathBuf,
    pub env: Vec<(String, String)>,
    /// Gets every chunk as it arrives, whole; the returned output is still captured within the limits.
    pub output: Option<mpsc::UnboundedSender<(Stream, String)>>,
}

/// How a run ended. `exit` is None when it was cancelled.
#[derive(Debug)]
pub struct ExecOutput {
    pub exit: Option<wire::Exit>,
    pub cancelled: bool,
    pub stdout: Captured,
    pub stderr: Captured,
}

#[derive(Debug, thiserror::Error)]
pub enum SandboxError {
    #[error("the working folder must be inside the project: {0}")]
    Cwd(PathBuf),
    #[error("the VM did not start: {0}")]
    Boot(String),
    #[error("the guest agent is unreachable: {0}")]
    Agent(#[source] io::Error),
    #[error("the guest agent broke the protocol: {0}")]
    Protocol(String),
}

/// A running VM. Runs may overlap; cancelling one leaves the VM and the other runs alone.
pub trait Sandbox: Sized {
    type Config;

    fn start(config: Self::Config) -> impl Future<Output = Result<Self, SandboxError>> + Send;

    /// Cancel kills the run's process group in the guest. A process that left the group with setsid lives on
    /// until the VM stops.
    fn exec(
        &self,
        request: &ExecRequest,
        cancel: &CancelToken,
        limits: CaptureLimits,
    ) -> impl Future<Output = Result<ExecOutput, SandboxError>> + Send;

    /// Ends the VM and everything in it.
    fn stop(self) -> impl Future<Output = ()> + Send;
}

/// Turns a request into what the agent runs, refusing a cwd that could leave the project.
pub fn guest_request(request: &ExecRequest) -> Result<wire::Request, SandboxError> {
    let mut cwd = String::from(GUEST_PROJECT);
    for part in request.cwd.components() {
        match part {
            Component::Normal(name) => {
                let name = name
                    .to_str()
                    .ok_or_else(|| SandboxError::Cwd(request.cwd.clone()))?;
                cwd.push('/');
                cwd.push_str(name);
            }
            Component::CurDir => {}
            _ => return Err(SandboxError::Cwd(request.cwd.clone())),
        }
    }
    Ok(wire::Request {
        argv: vec!["/bin/sh".into(), "-c".into(), request.command.clone()],
        cwd,
        env: request.env.clone(),
    })
}

/// Decodes `cut` followed by `bytes`, keeping in `cut` a character the end of `bytes` splits, so only invalid bytes
/// become U+FFFD. One `cut` per stream.
pub fn decode_split(cut: &mut Vec<u8>, bytes: &[u8]) -> String {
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;
    use tokio::io::DuplexStream;

    /// Plays the agent's side of each run from a script, so the host side runs without a VM.
    struct FakeSandbox {
        script: fn(wire::Request, DuplexStream) -> tokio::task::JoinHandle<()>,
    }

    impl Sandbox for FakeSandbox {
        type Config = fn(wire::Request, DuplexStream) -> tokio::task::JoinHandle<()>;

        async fn start(script: Self::Config) -> Result<Self, SandboxError> {
            Ok(Self { script })
        }

        async fn exec(
            &self,
            request: &ExecRequest,
            cancel: &CancelToken,
            limits: CaptureLimits,
        ) -> Result<ExecOutput, SandboxError> {
            let request_output = request.output.as_ref();
            let request = guest_request(request)?;
            let (host, mut guest) = tokio::io::duplex(1 << 16);
            let script = self.script;
            tokio::spawn(async move {
                if let Ok(Some((wire::REQUEST, body))) = wire::read_frame(&mut guest).await {
                    let request = serde_json::from_slice(&body).expect("the host sends a request");
                    let _ = script(request, guest).await;
                }
            });
            wire::run(host, &request, request_output, cancel, limits).await
        }

        async fn stop(self) {}
    }

    fn echo_then_exit(
        request: wire::Request,
        mut guest: DuplexStream,
    ) -> tokio::task::JoinHandle<()> {
        tokio::spawn(async move {
            let line = format!("{} in {}", request.argv[2], request.cwd);
            wire::write_frame(&mut guest, wire::STDOUT, line.as_bytes())
                .await
                .expect("writes");
            wire::write_frame(&mut guest, wire::STDERR, b"warn")
                .await
                .expect("writes");
            let exit = serde_json::to_vec(&wire::Exit {
                code: Some(7),
                signal: None,
            })
            .expect("serializes");
            wire::write_frame(&mut guest, wire::EXIT, &exit)
                .await
                .expect("writes");
        })
    }

    /// Waits for the host to hang up, then reports that the run saw the cancel.
    fn hang_until_cancelled(
        _: wire::Request,
        mut guest: DuplexStream,
    ) -> tokio::task::JoinHandle<()> {
        tokio::spawn(async move {
            let closed = wire::read_frame(&mut guest).await;
            assert!(
                matches!(closed, Ok(None)),
                "the host closes the connection on cancel"
            );
        })
    }

    /// Prints one line, then runs until the host hangs up.
    fn first_line_then_hang(
        _: wire::Request,
        mut guest: DuplexStream,
    ) -> tokio::task::JoinHandle<()> {
        tokio::spawn(async move {
            wire::write_frame(&mut guest, wire::STDOUT, b"line 1\n")
                .await
                .expect("writes");
            let _ = wire::read_frame(&mut guest).await;
        })
    }

    fn request(command: &str, cwd: &str) -> ExecRequest {
        ExecRequest {
            command: command.into(),
            cwd: cwd.into(),
            ..ExecRequest::default()
        }
    }

    #[tokio::test]
    async fn exec_returns_both_streams_and_the_exit_code() {
        let vm = FakeSandbox::start(echo_then_exit).await.expect("starts");
        let output = vm
            .exec(
                &request("make", "src/app"),
                &CancelToken::new(),
                CaptureLimits::unbounded(),
            )
            .await
            .expect("runs");
        assert_eq!(output.stdout.head, "make in /mnt/project/src/app");
        assert_eq!(output.stderr.head, "warn");
        assert_eq!(
            output.exit,
            Some(wire::Exit {
                code: Some(7),
                signal: None
            })
        );
        vm.stop().await;
    }

    #[tokio::test]
    async fn cancel_ends_the_run_and_hangs_up() {
        let vm = FakeSandbox::start(hang_until_cancelled)
            .await
            .expect("starts");
        let cancel = CancelToken::new();
        let later = cancel.clone();
        tokio::spawn(async move {
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
            later.cancel();
        });
        let output = vm
            .exec(
                &request("sleep 30", ""),
                &cancel,
                CaptureLimits::unbounded(),
            )
            .await
            .expect("ends");
        assert!(output.cancelled);
        assert_eq!(output.exit, None);
    }

    #[tokio::test]
    async fn output_reaches_the_caller_before_the_run_ends() {
        let vm = FakeSandbox::start(first_line_then_hang)
            .await
            .expect("starts");
        let (sender, mut chunks) = mpsc::unbounded_channel();
        let request = ExecRequest {
            output: Some(sender),
            ..request("tail -f log", "")
        };
        let cancel = CancelToken::new();
        let (output, first) = tokio::join!(
            vm.exec(&request, &cancel, CaptureLimits::unbounded()),
            async {
                let first = tokio::time::timeout(Duration::from_secs(5), chunks.recv()).await;
                cancel.cancel();
                first
            }
        );
        assert_eq!(
            first.expect("a chunk arrives while the run goes on"),
            Some((Stream::Stdout, "line 1\n".to_string()))
        );
        let output = output.expect("ends");
        assert!(output.cancelled);
        assert_eq!(output.stdout.head, "line 1\n");
    }

    #[test]
    fn a_cwd_outside_the_project_is_refused() {
        for cwd in ["..", "src/../..", "/etc"] {
            assert!(
                matches!(
                    guest_request(&request("true", cwd)),
                    Err(SandboxError::Cwd(_))
                ),
                "{cwd}"
            );
        }
        assert_eq!(
            guest_request(&request("true", "./a/b"))
                .expect("inside")
                .cwd,
            "/mnt/project/a/b"
        );
        assert_eq!(
            guest_request(&request("true", "")).expect("root").cwd,
            GUEST_PROJECT
        );
    }

    #[test]
    fn a_character_split_across_chunks_stays_whole() {
        for whole in ["aéb", "a€b", "a😀b"] {
            let bytes = whole.as_bytes();
            for at in 0..=bytes.len() {
                let mut cut = Vec::new();
                let mut text = decode_split(&mut cut, &bytes[..at]);
                text += &decode_split(&mut cut, &bytes[at..]);
                assert_eq!(text, whole, "split at {at}");
                assert!(cut.is_empty());
            }
        }
        let mut cut = Vec::new();
        assert_eq!(decode_split(&mut cut, b"a\xffb\xe2"), "a\u{FFFD}b");
        assert_eq!(cut, b"\xe2");
    }

    #[test]
    fn a_project_without_git_shares_nothing_more() {
        let project = tempfile::tempdir().expect("temp dir");
        assert_eq!(GitShare::find(project.path()), Ok(None));
    }

    #[test]
    fn a_git_link_or_a_pointer_that_leads_nowhere_is_refused() {
        #[cfg(unix)]
        {
            let project = tempfile::tempdir().expect("temp dir");
            std::os::unix::fs::symlink(project.path(), project.path().join(".git")).expect("link");
            assert!(GitShare::find(project.path()).is_err());
        }
        let project = tempfile::tempdir().expect("temp dir");
        std::fs::write(project.path().join(".git"), "gitdir: missing\n").expect("pointer");
        assert!(GitShare::find(project.path()).is_err());
        std::fs::write(project.path().join(".git"), "something else\n").expect("pointer");
        assert!(GitShare::find(project.path()).is_err());
    }
}
