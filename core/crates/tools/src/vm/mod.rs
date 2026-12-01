//! Commands in a virtual machine that sees only the project folder. One trait, one backend per OS: libkrun on
//! Linux so far. Not wired into the app yet; issue #278 has the design and the measurements.

#[cfg(target_os = "linux")]
pub mod krun;
pub mod wire;

use std::future::Future;
use std::io;
use std::path::{Component, PathBuf};

use crate::spawn::{CancelToken, CaptureLimits, Captured};

/// Where the project folder appears inside the guest.
pub const GUEST_PROJECT: &str = "/mnt/project";

/// What a VM boots with. Network is fixed for the VM's life, because libkrun sets its devices before boot.
#[derive(Clone, Debug)]
pub struct VmConfig {
    pub project: PathBuf,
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

#[cfg(test)]
mod tests {
    use super::*;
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
            let request = guest_request(request)?;
            let (host, mut guest) = tokio::io::duplex(1 << 16);
            let script = self.script;
            tokio::spawn(async move {
                if let Ok(Some((wire::REQUEST, body))) = wire::read_frame(&mut guest).await {
                    let request = serde_json::from_slice(&body).expect("the host sends a request");
                    let _ = script(request, guest).await;
                }
            });
            wire::run(host, &request, cancel, limits).await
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

    fn request(command: &str, cwd: &str) -> ExecRequest {
        ExecRequest {
            command: command.into(),
            cwd: cwd.into(),
            env: Vec::new(),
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
}
