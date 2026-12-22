//! The Docker backend, on any OS with a Docker daemon: one container per project from an image pinned by digest, one
//! `docker exec` per run. The project is mounted read-write, its git folder read-only, as with `wslc`. Network off
//! gives the container no network at all; on, Docker's default bridge.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;

use tokio::io::AsyncWriteExt;

use super::container::{
    GUEST_GIT, HostDir, KILL, RUN, RUN_MARK, Sink, docs_volume, exit_from, git_volumes, guest_path,
    host_path, read_some, run_within,
};
use super::git_guard::{self, Guarded};
use super::pool::Pool;
use super::{
    ExecOutput, ExecRequest, GUEST_PROJECT, Sandbox, SandboxError, VmConfig, guest_request, wire,
};
use crate::spawn::{self, CancelToken, CaptureLimits, Stream};

/// Debian 12 slim for amd64 and arm64, pinned by its index digest so a pull always gets these exact bytes.
pub const IMAGE: &str =
    "debian:bookworm-slim@sha256:e67eeead736ff7bbe258ef088bff683635c561b1fcfefad0806c1df4ab49ce0e";
/// How long the daemon check waits: a stopped Docker Desktop answers at once, a hung one should not hold a command.
pub const DAEMON_ANSWER: Duration = Duration::from_secs(3);
/// One call that is not a pull: start, exec setup, kill or remove.
const ANSWER: Duration = Duration::from_secs(60);
/// A pull of the pinned image, about 30 MB.
pub const PULL: Duration = Duration::from_secs(30 * 60);
/// Keeps the container up between runs; `--init` reaps what a killed run leaves.
const IDLE: &str = "trap 'exit 0' TERM; while :; do sleep 3600 & wait $!; done";
/// What `docker exec` says when its container no longer exists.
const CONTAINER_GONE: &str = "No such container";

pub type DockerPool = Pool<Guarded<DockerSandbox>>;

static NEXT_CONTAINER: AtomicU32 = AtomicU32::new(0);

#[derive(Clone, Debug)]
pub struct DockerConfig {
    pub vm: VmConfig,
    /// The docker CLI.
    pub program: PathBuf,
    /// An image reference, normally `IMAGE`.
    pub image: String,
    /// Draggy's documentation, mounted read-only when it is there.
    pub docs: Option<PathBuf>,
}

impl AsRef<VmConfig> for DockerConfig {
    fn as_ref(&self) -> &VmConfig {
        &self.vm
    }
}

pub struct DockerSandbox {
    program: PathBuf,
    name: String,
    runs: AtomicU32,
    stopped: bool,
    _pointer: Option<HostDir>,
}

impl Sandbox for DockerSandbox {
    type Config = DockerConfig;

    async fn start(config: DockerConfig) -> Result<Self, SandboxError> {
        let boot = |error: std::io::Error| SandboxError::Boot(error.to_string());
        let name = format!(
            "draggy-docker-{}-{}",
            spawn::current_pid(),
            NEXT_CONTAINER.fetch_add(1, Ordering::Relaxed)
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
        let args = start_args(&name, &config, &volumes, user())?;
        let output = run_within(&config.program, &args, ANSWER)
            .await
            .map_err(SandboxError::Boot)?;
        if !output.status.success() {
            let _ = run_within(&config.program, &remove_args(&name), ANSWER).await;
            return Err(SandboxError::Boot(failure(&output.stderr)));
        }
        Ok(Self {
            program: config.program,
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
        if cancel.is_cancelled() {
            return Ok(Sink::new(limits, None).finish(None));
        }
        let guest = guest_request(request)?;
        let run = self.runs.fetch_add(1, Ordering::Relaxed).to_string();
        let args = exec_args(&self.name, &guest, &run);
        let mut child = spawn::spawn_hidden_with_input(&self.program, &args, |_| {})
            .map_err(SandboxError::Agent)?;
        // Killing the CLI leaves the run going in the container, so a dropped exec kills it there.
        let mut guard = RunGuard {
            program: self.program.clone(),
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
            return Err(SandboxError::Agent(std::io::Error::other(
                "docker has no output pipes",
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
                    let _ = child.kill().await;
                    if let Some(args) = guard.args.take() {
                        let _ = run_within(&self.program, &args, ANSWER).await;
                    }
                    return Ok(sink.finish(None));
                }
            }
        }
        let status = child.wait().await.map_err(SandboxError::Agent)?;
        guard.args = None;
        let said = sink.before_start();
        if !sink.started && said.contains(CONTAINER_GONE) {
            return Err(SandboxError::Gone(said.trim().to_owned()));
        }
        Ok(sink.finish(Some(exit_from(status.code()))))
    }

    async fn stop(mut self) {
        self.stopped = true;
        let _ = run_within(&self.program, &remove_args(&self.name), ANSWER).await;
    }
}

impl DockerSandbox {
    /// The container's name, for tests that check nothing outlives a stop.
    pub fn name(&self) -> &str {
        &self.name
    }
}

impl Drop for DockerSandbox {
    fn drop(&mut self) {
        if !self.stopped {
            super::container::detach(&self.program, remove_args(&self.name));
        }
    }
}

struct RunGuard {
    program: PathBuf,
    args: Option<Vec<String>>,
}

impl Drop for RunGuard {
    fn drop(&mut self) {
        if let Some(args) = self.args.take() {
            super::container::detach(&self.program, args);
        }
    }
}

/// The docker CLI on PATH, or where Docker Desktop installs it, which a GUI app's PATH may miss.
pub fn find_program() -> Option<PathBuf> {
    let name = if cfg!(windows) {
        "docker.exe"
    } else {
        "docker"
    };
    let on_path = std::env::var_os("PATH")
        .map(|path| {
            std::env::split_paths(&path)
                .map(|dir| dir.join(name))
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    let known: Vec<PathBuf> = if cfg!(windows) {
        let program_files = std::env::var_os("ProgramFiles")
            .map_or_else(|| PathBuf::from(r"C:\Program Files"), PathBuf::from);
        vec![program_files.join(r"Docker\Docker\resources\bin\docker.exe")]
    } else {
        [
            "/usr/local/bin/docker",
            "/opt/homebrew/bin/docker",
            "/usr/bin/docker",
            "/Applications/Docker.app/Contents/Resources/bin/docker",
        ]
        .map(PathBuf::from)
        .to_vec()
    };
    on_path.into_iter().chain(known).find(|path| path.is_file())
}

/// The daemon's version, or why Docker cannot run commands now, worded for the model and the settings page. The
/// image is Linux, so a daemon set to Windows containers cannot run it.
pub async fn daemon(program: &Path) -> Result<String, String> {
    let args = ["version", "--format", "{{.Server.Version}} {{.Server.Os}}"];
    let output = run_within(program, &args, DAEMON_ANSWER)
        .await
        .map_err(|_| "Docker did not answer.".to_owned())?;
    let answer = String::from_utf8_lossy(&output.stdout).trim().to_owned();
    match answer.split_once(' ') {
        Some((version, os)) if output.status.success() && !version.is_empty() => {
            if os.eq_ignore_ascii_case("linux") {
                Ok(version.to_owned())
            } else {
                Err("Docker runs Windows containers. Switch it to Linux containers to use it as the sandbox.".to_owned())
            }
        }
        _ => Err("Docker is installed but its daemon is not running.".to_owned()),
    }
}

/// Whether `image` is already on this computer, so a run never pulls on its own.
pub async fn has_image(program: &Path, image: &str) -> bool {
    let args = ["image", "inspect", "--format", "{{.Id}}", image];
    run_within(program, &args, ANSWER)
        .await
        .is_ok_and(|output| output.status.success())
}

/// Pulls `image`. Only after the user agreed, from the settings page.
pub async fn pull(program: &Path, image: &str) -> Result<(), String> {
    let output = run_within(program, &["pull", image], PULL).await?;
    if output.status.success() {
        Ok(())
    } else {
        Err(failure(&output.stderr))
    }
}

/// An image reference Draggy accepts: a name with a tag or digest and no option or shell character.
pub fn valid_image(image: &str) -> bool {
    !image.is_empty()
        && !image.starts_with('-')
        && image.len() <= 255
        && image
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "._-/:@".contains(c))
}

/// On Linux and macOS the container runs as the user, so files it makes in the project are the user's own.
#[cfg(unix)]
fn user() -> Option<String> {
    Some(format!(
        "{}:{}",
        nix::unistd::getuid(),
        nix::unistd::getgid()
    ))
}

/// Docker Desktop on Windows maps file ownership itself.
#[cfg(not(unix))]
fn user() -> Option<String> {
    None
}

fn start_args(
    name: &str,
    config: &DockerConfig,
    git_volumes: &[String],
    user: Option<String>,
) -> Result<Vec<String>, SandboxError> {
    let project = host_path(&config.vm.project)?;
    let network = if config.vm.network { "bridge" } else { "none" };
    let mut args: Vec<String> = [
        "run",
        "--detach",
        "--rm",
        "--init",
        "--name",
        name,
        "--label",
        "draggy.sandbox=1",
        "--network",
        network,
        "--cap-drop",
        "NET_RAW",
        "--cap-drop",
        "MKNOD",
        "--security-opt",
        "no-new-privileges",
        "--memory",
        &format!("{}m", config.vm.ram_mib),
        "--cpus",
        &config.vm.vcpus.to_string(),
        "--env",
        "HOME=/tmp",
        "--volume",
        &format!("{project}:{GUEST_PROJECT}"),
    ]
    .map(String::from)
    .to_vec();
    if let Some(user) = user {
        args.extend(["--user".into(), user]);
    }
    for volume in git_volumes {
        args.extend(["--volume".into(), volume.clone()]);
    }
    args.extend(["--entrypoint", "/bin/sh", &config.image, "-c", IDLE].map(String::from));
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
    ["rm", "--force", name].map(String::from).to_vec()
}

fn failure(stderr: &[u8]) -> String {
    let text = String::from_utf8_lossy(stderr).trim().to_string();
    if text.is_empty() {
        "docker failed without a message".into()
    } else {
        text
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn config(network: bool) -> DockerConfig {
        DockerConfig {
            vm: VmConfig {
                project: PathBuf::from("/home/me/my project"),
                network,
                vcpus: 2,
                ram_mib: 1024,
            },
            program: PathBuf::from("docker"),
            image: IMAGE.into(),
            docs: None,
        }
    }

    fn after<'a>(args: &'a [String], flag: &str) -> Vec<&'a str> {
        args.windows(2)
            .filter(|pair| pair[0] == flag)
            .map(|pair| pair[1].as_str())
            .collect()
    }

    #[test]
    fn the_network_setting_picks_none_or_the_bridge() {
        let off = start_args("c", &config(false), &[], None).expect("args");
        assert_eq!(after(&off, "--network"), ["none"]);
        let on = start_args("c", &config(true), &[], None).expect("args");
        assert_eq!(after(&on, "--network"), ["bridge"]);
    }

    #[test]
    fn only_the_project_is_mounted_and_writable_and_git_is_read_only() {
        let git = vec![format!("/home/me/my project/.git:{GUEST_PROJECT}/.git:ro")];
        let args = start_args("c", &config(false), &git, Some("1000:1000".into())).expect("args");
        assert_eq!(
            after(&args, "--volume"),
            [
                "/home/me/my project:/mnt/project",
                "/home/me/my project/.git:/mnt/project/.git:ro"
            ]
        );
        assert_eq!(after(&args, "--user"), ["1000:1000"]);
        assert!(args.contains(&"no-new-privileges".to_owned()));
        let image = args.iter().position(|arg| arg == IMAGE).expect("image");
        assert_eq!(
            args[image - 1],
            "/bin/sh",
            "the entrypoint comes just before"
        );
    }

    #[test]
    fn the_pinned_image_names_a_digest() {
        assert!(IMAGE.contains("@sha256:"));
        assert!(valid_image(IMAGE));
        for bad in ["", "--privileged", "a b", "x;rm", "$(id)"] {
            assert!(!valid_image(bad), "{bad}");
        }
    }

    #[test]
    fn each_run_carries_its_mark_and_reads_its_command_from_stdin() {
        let request = wire::Request {
            argv: vec![],
            cwd: "/mnt/project/src".into(),
            env: vec![("A".into(), "1".into())],
        };
        let args = exec_args("c", &request, "4");
        assert_eq!(after(&args, "--workdir"), ["/mnt/project/src"]);
        assert_eq!(after(&args, "--env"), ["A=1", "DRAGGY_RUN=4"]);
        assert_eq!(args.last().map(String::as_str), Some(RUN));
        assert_eq!(kill_args("c", "4").last().map(String::as_str), Some("4"));
    }

    /// The daemon tests below need a running Docker; without one they pass without checking. CI's Linux job has one
    /// and sets DRAGGY_REQUIRE_DOCKER, so there a missing daemon fails instead of skipping.
    async fn live() -> Option<PathBuf> {
        let required =
            std::env::var_os("DRAGGY_REQUIRE_DOCKER").is_some_and(|value| !value.is_empty());
        let Some(program) = find_program() else {
            assert!(
                !required,
                "DRAGGY_REQUIRE_DOCKER is set but docker is not installed"
            );
            return None;
        };
        if let Err(why) = daemon(&program).await {
            assert!(!required, "DRAGGY_REQUIRE_DOCKER is set but {why}");
            return None;
        }
        Some(program)
    }

    async fn started(network: bool) -> Option<(tempfile::TempDir, DockerSandbox)> {
        let program = live().await?;
        if !has_image(&program, IMAGE).await {
            pull(&program, IMAGE).await.expect("pulls the pinned image");
        }
        let dir = tempfile::tempdir().expect("temp dir");
        let config = DockerConfig {
            vm: VmConfig {
                project: dir.path().to_path_buf(),
                network,
                vcpus: 1,
                ram_mib: 256,
            },
            program,
            image: IMAGE.into(),
            docs: None,
        };
        let sandbox = DockerSandbox::start(config).await.expect("starts");
        Some((dir, sandbox))
    }

    async fn sh(sandbox: &DockerSandbox, command: &str) -> ExecOutput {
        let request = ExecRequest {
            command: command.into(),
            ..ExecRequest::default()
        };
        sandbox
            .exec(&request, &CancelToken::new(), CaptureLimits::unbounded())
            .await
            .expect("runs")
    }

    #[tokio::test]
    async fn a_write_inside_the_project_lands_and_one_outside_does_not() {
        let Some((dir, sandbox)) = started(false).await else {
            return;
        };
        let inside = sh(&sandbox, "echo hi > made.txt").await;
        assert_eq!(inside.exit.and_then(|exit| exit.code), Some(0));
        assert_eq!(
            std::fs::read_to_string(dir.path().join("made.txt")).expect("made"),
            "hi\n"
        );
        let outside = sh(&sandbox, "echo x > /etc/draggy-test").await;
        assert_ne!(outside.exit.and_then(|exit| exit.code), Some(0));
        sandbox.stop().await;
    }

    #[tokio::test]
    async fn with_the_network_off_nothing_connects() {
        let Some((_dir, sandbox)) = started(false).await else {
            return;
        };
        let output = sh(
            &sandbox,
            "bash -c 'exec 3<>/dev/tcp/1.1.1.1/80' 2>/dev/null && echo open || echo closed",
        )
        .await;
        assert!(
            !output.stdout.head.contains("open"),
            "{}",
            output.stdout.head
        );
        sandbox.stop().await;
    }

    #[tokio::test]
    async fn cancel_kills_the_run_in_the_container() {
        let Some((_dir, sandbox)) = started(false).await else {
            return;
        };
        let cancel = CancelToken::new();
        let later = cancel.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(500)).await;
            later.cancel();
        });
        let request = ExecRequest {
            command: "sleep 300".into(),
            ..ExecRequest::default()
        };
        let output = sandbox
            .exec(&request, &cancel, CaptureLimits::unbounded())
            .await
            .expect("ends");
        assert!(output.cancelled);
        let list = "for p in /proc/[0-9]*; do tr '\\0' ' ' < $p/cmdline; echo; done | grep -c '^sleep 300 $' || true";
        let left = sh(&sandbox, list).await;
        assert_eq!(left.stdout.head.trim(), "0");
        sandbox.stop().await;
    }
}
