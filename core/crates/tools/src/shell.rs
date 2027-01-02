//! Shell commands for the model: a real shell in the project folder, stoppable, with output cut to a size the model can
//! read.

use std::collections::BTreeMap;
use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};
use std::time::Duration;

use tokio::sync::mpsc;

use crate::spawn::{
    self, CancelToken, Capture, CaptureLimits, Captured, Left, Run, SpawnError, SpawnOptions,
};
use crate::vm::pool::Pool;
use crate::vm::{ExecRequest, OUTPUT_CHUNKS, Sandbox};

const DEFAULT_TIMEOUT_MS: f64 = 120_000.0;
const MIN_TIMEOUT_MS: f64 = 1_000.0;
const MAX_TIMEOUT_MS: f64 = 600_000.0;
pub const MAX_COMMAND_CHARS: usize = 8_000;
/// The ask of a background task in the VM, which runs until it ends or is stopped.
pub const NO_LIMIT_MS: f64 = f64::INFINITY;
/// How long a background task in the VM may run at most, so its watch never sleeps past what tokio can hold.
const BACKGROUND_LIMIT: Duration = Duration::from_secs(30 * 24 * 60 * 60);
const MAX_OUTPUT_CHARS: usize = 30_000;
const HEAD_CHARS: usize = 8_000;
pub(crate) const OUTPUT_LIMITS: CaptureLimits = CaptureLimits {
    limit: MAX_OUTPUT_CHARS,
    head: HEAD_CHARS,
    tail: MAX_OUTPUT_CHARS - HEAD_CHARS,
};
const LOGIN_ENV_TIMEOUT: Duration = Duration::from_secs(10);
const LOGIN_ENV_MARKER: &str = "__DRAGGY_LOGIN_ENV__";

/// Shell names the model may ask for. Anything else means the user's own shell.
const SHELLS: [&str; 5] = ["pwsh", "powershell", "cmd", "bash", "sh"];
const PWSH_UTF8_PREFIX: &str = "[Console]::OutputEncoding = [System.Text.Encoding]::UTF8; ";
const EXTRA_PATHS: [&str; 2] = ["/usr/local/bin", "/opt/homebrew/bin"];
/// Keeps commands from prompting: there is no terminal to answer one, so a prompt would only wait out the timeout.
pub const NON_INTERACTIVE_ENV: [(&str, &str); 6] = [
    ("GIT_TERMINAL_PROMPT", "0"),
    ("GH_PROMPT_DISABLED", "1"),
    ("GIT_PAGER", "cat"),
    ("PAGER", "cat"),
    ("NO_COLOR", "1"),
    ("TERM", "dumb"),
];

#[derive(Debug, thiserror::Error)]
pub enum ShellError {
    #[error("No command was given.")]
    NoCommand,
    #[error("That command is too long to run.")]
    TooLong,
    #[error("The project folder is not available.")]
    NoFolder,
    #[error("{0} is not installed on this computer.")]
    NotInstalled(String),
    #[error("cmd is only available on Windows.")]
    CmdWindowsOnly,
    #[error("The sandbox is not available, so the command was not run.")]
    SandboxUnavailable,
    #[error("The sandbox VM could not run the command: {0}")]
    Vm(String),
    /// The app's own words for a command it would not run.
    #[error("{0}")]
    Refused(String),
    /// The sandbox stopped answering; the words are the app's.
    #[error("{0}")]
    SandboxNotAnswering(String),
    #[error(transparent)]
    Spawn(#[from] SpawnError),
}

/// The program that runs a command, its arguments, and the shell's name for the report.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShellInvocation {
    pub shell: String,
    pub file: PathBuf,
    pub args: Vec<String>,
}

/// Where shells are found. `HostLookup` asks the system; tests answer from a fixed list.
pub trait ShellLookup {
    /// The user's login shell, from $SHELL.
    fn user_shell(&self) -> Option<PathBuf>;
    fn is_file(&self, path: &Path) -> bool;
    /// The first PATH folder that holds a file with this name.
    fn find(&self, name: &str) -> Option<PathBuf>;
}

/// The running system: $SHELL, the files on disk and this process's PATH.
#[derive(Debug)]
pub struct HostLookup {
    user_shell: Option<PathBuf>,
    path: Option<OsString>,
}

impl HostLookup {
    pub fn current() -> Self {
        Self {
            user_shell: std::env::var_os("SHELL").map(PathBuf::from),
            path: std::env::var_os("PATH"),
        }
    }
}

impl ShellLookup for HostLookup {
    fn user_shell(&self) -> Option<PathBuf> {
        self.user_shell.clone()
    }

    fn is_file(&self, path: &Path) -> bool {
        path.is_file()
    }

    fn find(&self, name: &str) -> Option<PathBuf> {
        let path = self.path.as_ref()?;
        std::env::split_paths(path)
            .filter(|dir| !dir.as_os_str().is_empty())
            .map(|dir| dir.join(name))
            .find(|candidate| candidate.is_file())
    }
}

/// The program and arguments that run `command` in the shell asked for, or in the user's own login shell.
pub fn shell_invocation(
    command: &str,
    requested: Option<&str>,
    lookup: &impl ShellLookup,
) -> Result<ShellInvocation, ShellError> {
    let Some(shell) = requested.filter(|name| SHELLS.contains(name)) else {
        return default_invocation(command, lookup);
    };
    match shell {
        "cmd" => Err(ShellError::CmdWindowsOnly),
        "pwsh" | "powershell" => Ok(ShellInvocation {
            shell: shell.to_string(),
            file: installed(shell, lookup)?,
            args: vec![
                "-NoLogo".to_string(),
                "-NoProfile".to_string(),
                "-NonInteractive".to_string(),
                "-Command".to_string(),
                format!("{PWSH_UTF8_PREFIX}{command}"),
            ],
        }),
        _ => Ok(ShellInvocation {
            shell: shell.to_string(),
            file: installed(shell, lookup)?,
            args: vec!["-c".to_string(), command.to_string()],
        }),
    }
}

fn default_invocation(
    command: &str,
    lookup: &impl ShellLookup,
) -> Result<ShellInvocation, ShellError> {
    // The user's own shell as a login shell, so PATH matches their terminal.
    let file = lookup
        .user_shell()
        .filter(|path| !path.as_os_str().is_empty() && lookup.is_file(path))
        .or_else(|| lookup.find("bash"))
        .unwrap_or_else(|| PathBuf::from("/bin/sh"));
    let shell = file
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    Ok(ShellInvocation {
        shell,
        file,
        args: vec!["-lc".to_string(), command.to_string()],
    })
}

fn installed(name: &str, lookup: &impl ShellLookup) -> Result<PathBuf, ShellError> {
    lookup
        .find(name)
        .ok_or_else(|| ShellError::NotInstalled(name.to_string()))
}

/// A command's time limit: the model's ask in milliseconds, held to one second to ten minutes. Missing or
/// non-positive asks get two minutes.
pub fn timeout_for(asked: Option<f64>) -> Duration {
    let ms = match asked {
        Some(value) if value.is_finite() && value > 0.0 => {
            value.clamp(MIN_TIMEOUT_MS, MAX_TIMEOUT_MS)
        }
        _ => DEFAULT_TIMEOUT_MS,
    };
    Duration::from_millis(ms as u64)
}

/// The text the model reads, and whether the middle of it was cut.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Clipped {
    pub text: String,
    pub truncated: bool,
}

/// Keeps the start and the end of a long output, where errors and summaries are.
// TS quirk: JavaScript counts UTF-16 units, so an emoji counts as two there and as one here.
pub fn clip(text: &str) -> Clipped {
    let mut capture = Capture::new(OUTPUT_LIMITS);
    capture.push(text);
    render(capture.finish())
}

pub(crate) fn render(captured: Captured) -> Clipped {
    if !captured.is_cut() {
        return Clipped {
            text: captured.head,
            truncated: false,
        };
    }
    Clipped {
        text: format!(
            "{}\n\n[... {} characters cut ...]\n\n{}",
            captured.head, captured.cut, captured.tail
        ),
        truncated: true,
    }
}

/// PATH with the Homebrew and /usr/local folders after the current ones, each folder once and empty entries dropped.
pub fn merge_path(current: &str) -> String {
    let mut folders: Vec<&str> = Vec::new();
    for entry in current.split(':').chain(EXTRA_PATHS) {
        if !entry.is_empty() && !folders.contains(&entry) {
            folders.push(entry);
        }
    }
    folders.join(":")
}

/// The environment a command runs in: the base with PATH widened and the non-interactive settings. The `ELECTRON_RUN_AS_NODE`
/// marker is removed, so a command never inherits it.
pub fn command_env(
    base: impl IntoIterator<Item = (OsString, OsString)>,
) -> Vec<(OsString, OsString)> {
    let mut env: BTreeMap<OsString, OsString> = base.into_iter().collect();
    let current = env
        .get(OsStr::new("PATH"))
        .map(|value| value.to_string_lossy().into_owned())
        .unwrap_or_default();
    env.insert(OsString::from("PATH"), OsString::from(merge_path(&current)));
    for (key, value) in NON_INTERACTIVE_ENV {
        env.insert(OsString::from(key), OsString::from(value));
    }
    env.remove(OsStr::new("ELECTRON_RUN_AS_NODE"));
    env.retain(|name, _| !name.to_str().is_some_and(spawn::withheld_from_children));
    env.into_iter().collect()
}

/// One command from the model. `base_env` is the environment to start from; None uses this process's.
#[derive(Debug)]
pub struct CommandRequest {
    pub cwd: PathBuf,
    pub command: String,
    /// The shell the model asked for, or None for the user's own login shell.
    pub shell: Option<String>,
    pub timeout_ms: Option<f64>,
    pub base_env: Option<Vec<(OsString, OsString)>>,
    pub cancel: CancelToken,
    /// Runs the command inside the host sandbox when set, and refuses when none is available.
    pub sandbox: Option<crate::sandbox::Boxed>,
}

/// A command that ran to an end, a timeout or a cancel.
#[derive(Debug)]
pub struct CommandOutput {
    pub success: bool,
    pub exit_code: Option<i32>,
    pub signal: Option<String>,
    pub timed_out: bool,
    pub cancelled: bool,
    pub output: String,
    pub truncated: bool,
    pub shell: String,
    pub duration: Duration,
}

/// Runs one command in the project folder. Refused before it starts when the command is empty or too long, or the
/// folder is missing or the shell is unavailable.
pub async fn run_command(request: CommandRequest) -> Result<CommandOutput, ShellError> {
    execute(request, false).await.map(|(output, _)| output)
}

/// `run_command` for a caller that can keep what the command leaves running. The output then has no exit code yet;
/// `Left` gives it back when it ends.
pub async fn run_command_or_leave(
    request: CommandRequest,
) -> Result<(CommandOutput, Option<Left>), ShellError> {
    execute(request, true).await
}

async fn execute(
    request: CommandRequest,
    may_leave: bool,
) -> Result<(CommandOutput, Option<Left>), ShellError> {
    let text = request.command.as_str();
    if text.trim().is_empty() {
        tracing::warn!(target: "tools.shell", reason = "NoCommand", "command refused");
        return Err(ShellError::NoCommand);
    }
    let chars = text.chars().count();
    if chars > MAX_COMMAND_CHARS {
        tracing::warn!(target: "tools.shell", reason = "TooLong", chars, limit = MAX_COMMAND_CHARS, "command refused");
        return Err(ShellError::TooLong);
    }
    if !request.cwd.exists() {
        tracing::warn!(target: "tools.shell", reason = "NoFolder", "command refused");
        return Err(ShellError::NoFolder);
    }

    let invocation = shell_invocation(text, request.shell.as_deref(), &HostLookup::current())?;
    let limit = timeout_for(request.timeout_ms);
    tracing::info!(target: "tools.shell", shell = %invocation.shell, chars, timeout_ms = %limit.as_millis(), "command spawning");

    let base = request
        .base_env
        .unwrap_or_else(|| std::env::vars_os().collect());
    let env = command_env(base);
    let (file, args) = match &request.sandbox {
        None => (invocation.file.clone(), invocation.args.clone()),
        Some(boxed) => {
            let pairs = env
                .iter()
                .map(|(key, value)| {
                    (
                        key.to_string_lossy().into_owned(),
                        value.to_string_lossy().into_owned(),
                    )
                })
                .collect();
            let mut command = vec![invocation.file.to_string_lossy().into_owned()];
            command.extend(invocation.args.iter().cloned());
            let (program, args) = crate::sandbox::host_wrap(boxed, &request.cwd, pairs, command)
                .ok_or_else(|| {
                    tracing::warn!(target: "tools.shell", reason = "SandboxUnavailable", shell = %invocation.shell, "command refused");
                    ShellError::SandboxUnavailable
                })?;
            (PathBuf::from(program), args)
        }
    };
    let options = SpawnOptions {
        cwd: Some(request.cwd),
        env: Some(env),
        timeout: limit,
        cancel: request.cancel,
        merge_output: true,
        capture: OUTPUT_LIMITS,
    };
    let (output, left) = if may_leave {
        match spawn::run_or_leave(&file, args.as_slice(), options).await? {
            Run::Ended(output) => (output, None),
            Run::Left(output, left) => (output, Some(left)),
        }
    } else {
        (spawn::run(&file, args.as_slice(), options).await?, None)
    };

    let success = output.success();
    if output.exit_code.is_some_and(|code| code != 0) {
        tracing::info!(target: "tools.shell", exit_code = ?output.exit_code, duration_ms = %output.duration.as_millis(), "command exited non-zero");
    }
    if output.timed_out {
        tracing::warn!(target: "tools.shell", limit_ms = %limit.as_millis(), "command timed out");
    }
    tracing::info!(
        target: "tools.shell",
        duration_ms = %output.duration.as_millis(),
        exit_code = ?output.exit_code,
        timed_out = output.timed_out,
        cancelled = output.cancelled,
        left_running = left.is_some(),
        "command finished"
    );
    let rendered = render(output.stdout);
    let output = CommandOutput {
        success,
        exit_code: output.exit_code,
        signal: output.signal,
        timed_out: output.timed_out,
        cancelled: output.cancelled,
        output: rendered.text,
        truncated: rendered.truncated,
        shell: invocation.shell,
        duration: output.duration,
    };
    Ok((output, left))
}

/// Why a VM run stopped before its command ended.
enum Stop {
    Cancelled,
    TimedOut,
}

/// Runs one command in the project's VM from `pool`, with the same checks, timeout, cancel and output limits as a
/// host command. Nothing from this process's environment goes in. `on_output` sees each chunk as it arrives.
pub async fn run_in_vm<B>(
    pool: &Pool<B>,
    project: &Path,
    network: bool,
    request: CommandRequest,
    on_output: Option<&(dyn Fn(&str) + Sync)>,
) -> Result<CommandOutput, ShellError>
where
    B: Sandbox + Send + Sync + 'static,
    B::Config: Send,
{
    let text = request.command.as_str();
    if text.trim().is_empty() {
        return Err(ShellError::NoCommand);
    }
    if text.chars().count() > MAX_COMMAND_CHARS {
        return Err(ShellError::TooLong);
    }
    // Debian's /bin/sh is dash; bash is what the model and the user's own shell usually mean.
    let (shell, command) = match request.shell.as_deref() {
        Some("sh") => ("sh", text.to_owned()),
        None | Some("bash") => ("bash", format!("exec /bin/bash -c {}", sh_quote(text))),
        Some(other) => return Err(ShellError::NotInstalled(other.to_owned())),
    };
    let cwd = request
        .cwd
        .strip_prefix(project)
        .map(Path::to_path_buf)
        .unwrap_or(request.cwd);
    let limit = if request.timeout_ms == Some(NO_LIMIT_MS) {
        BACKGROUND_LIMIT
    } else {
        timeout_for(request.timeout_ms)
    };
    tracing::info!(target: "tools.shell", shell, network, timeout_ms = %limit.as_millis(), "vm command starting");
    let started = std::time::Instant::now();
    let (sender, mut chunks) = mpsc::channel(OUTPUT_CHUNKS);
    let inner = CancelToken::new();
    let run = async {
        let exec = ExecRequest {
            command,
            cwd,
            env: NON_INTERACTIVE_ENV
                .iter()
                .map(|(name, value)| ((*name).to_owned(), (*value).to_owned()))
                .collect(),
            output: Some(sender),
        };
        let watch = async {
            let stop = tokio::select! {
                () = request.cancel.cancelled() => Stop::Cancelled,
                () = tokio::time::sleep(limit) => Stop::TimedOut,
            };
            inner.cancel();
            stop
        };
        let running = pool.exec(project, network, &exec, &inner, OUTPUT_LIMITS);
        tokio::pin!(running);
        tokio::select! {
            result = &mut running => (result, None),
            stop = watch => (running.await, Some(stop)),
        }
    };
    let collect = async {
        let mut capture = Capture::new(OUTPUT_LIMITS);
        while let Some((_, chunk)) = chunks.recv().await {
            if let Some(on_output) = on_output {
                on_output(&chunk);
            }
            capture.push(&chunk);
        }
        capture.finish()
    };
    let ((result, stop), captured) = tokio::join!(run, collect);
    let output = result.map_err(|error| ShellError::Vm(error.to_string()))?;
    let timed_out = matches!(stop, Some(Stop::TimedOut));
    let cancelled = matches!(stop, Some(Stop::Cancelled));
    let exit_code = output.exit.and_then(|exit| exit.code);
    let signal = output
        .exit
        .and_then(|exit| exit.signal)
        .map(|signal| signal.to_string());
    let duration = started.elapsed();
    tracing::info!(target: "tools.shell", duration_ms = %duration.as_millis(), exit_code = ?exit_code, timed_out, cancelled, "vm command finished");
    let rendered = render(captured);
    Ok(CommandOutput {
        success: exit_code == Some(0) && !timed_out && !cancelled,
        exit_code,
        signal,
        timed_out,
        cancelled,
        output: rendered.text,
        truncated: rendered.truncated,
        shell: shell.to_owned(),
        duration,
    })
}

/// One single-quoted word for a POSIX shell.
fn sh_quote(text: &str) -> String {
    format!("'{}'", text.replace('\'', "'\\''"))
}

/// The environment a login shell gives, as the user's terminal would have it. A marker before and after the listing
/// makes anything an rc file prints harmless.
pub async fn login_shell_env(shell: Option<&Path>) -> Result<BTreeMap<String, String>, SpawnError> {
    let file = shell
        .map(Path::to_path_buf)
        .or_else(|| HostLookup::current().user_shell())
        .unwrap_or_else(|| PathBuf::from("/bin/sh"));
    let probe =
        format!("printf '%s\\n' {LOGIN_ENV_MARKER}; env; printf '%s\\n' {LOGIN_ENV_MARKER}");
    let output = spawn::run(
        &file,
        &["-lc".to_string(), probe],
        SpawnOptions {
            cwd: None,
            env: None,
            timeout: LOGIN_ENV_TIMEOUT,
            cancel: CancelToken::new(),
            merge_output: false,
            capture: CaptureLimits::unbounded(),
        },
    )
    .await?;
    let stdout = output.stdout;
    Ok(parse_login_env(&format!("{}{}", stdout.head, stdout.tail)))
}

/// The variables between the first and second marker lines of `raw`. A line that is not `NAME=value` continues the
/// value before it, since variables can span lines.
pub fn parse_login_env(raw: &str) -> BTreeMap<String, String> {
    let mut env: BTreeMap<String, String> = BTreeMap::new();
    let mut last: Option<String> = None;
    let mut inside = false;
    for line in raw.lines() {
        if line == LOGIN_ENV_MARKER {
            if inside {
                break;
            }
            inside = true;
            continue;
        }
        if !inside {
            continue;
        }
        match split_entry(line) {
            Some((name, value)) => {
                env.insert(name.to_string(), value.to_string());
                last = Some(name.to_string());
            }
            None => {
                if let Some(value) = last.as_ref().and_then(|name| env.get_mut(name)) {
                    value.push('\n');
                    value.push_str(line);
                }
            }
        }
    }
    env
}

fn split_entry(line: &str) -> Option<(&str, &str)> {
    let (name, value) = line.split_once('=')?;
    let mut chars = name.chars();
    let first = chars.next()?;
    let valid = (first.is_ascii_alphabetic() || first == '_')
        && chars.all(|ch| ch.is_ascii_alphanumeric() || ch == '_');
    valid.then_some((name, value))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn request(dir: &Path, command: &str, shell: &str, timeout_ms: Option<f64>) -> CommandRequest {
        CommandRequest {
            cwd: dir.to_path_buf(),
            command: command.to_string(),
            shell: Some(shell.to_string()),
            timeout_ms,
            base_env: None,
            cancel: CancelToken::new(),
            sandbox: None,
        }
    }

    /// Whether a process has ended. A zombie counts as ended: it is dead and only waits to be reaped.
    #[cfg(target_os = "linux")]
    fn is_gone(pid: i32) -> bool {
        match std::fs::read_to_string(format!("/proc/{pid}/stat")) {
            Ok(stat) => stat
                .rsplit(')')
                .next()
                .is_some_and(|rest| rest.trim_start().starts_with('Z')),
            Err(_) => true,
        }
    }

    #[cfg(all(unix, not(target_os = "linux")))]
    fn is_gone(pid: i32) -> bool {
        use nix::errno::Errno;
        use nix::sys::signal::kill;
        use nix::unistd::Pid;

        matches!(kill(Pid::from_raw(pid), None), Err(Errno::ESRCH))
    }

    #[cfg(unix)]
    async fn wait_until_gone(pid: i32) -> bool {
        for _ in 0..50 {
            if is_gone(pid) {
                return true;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        false
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn echo_returns_output_and_success() {
        let dir = tempfile::tempdir().expect("tempdir");
        let result = run_command(request(dir.path(), "echo hello", "sh", None))
            .await
            .expect("sh runs");
        assert!(result.success);
        assert_eq!(result.exit_code, Some(0));
        assert_eq!(result.output, "hello\n");
        assert_eq!(result.shell, "sh");
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_failing_command_reports_its_exit_code() {
        let dir = tempfile::tempdir().expect("tempdir");
        let result = run_command(request(dir.path(), "echo oops >&2; exit 3", "sh", None))
            .await
            .expect("sh runs");
        assert!(!result.success);
        assert_eq!(result.exit_code, Some(3));
        assert!(result.output.contains("oops"));
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn stderr_is_part_of_the_output() {
        let dir = tempfile::tempdir().expect("tempdir");
        let result = run_command(request(
            dir.path(),
            "echo one; echo two >&2; echo three",
            "sh",
            None,
        ))
        .await
        .expect("sh runs");
        for word in ["one", "two", "three"] {
            assert!(result.output.contains(word), "missing {word}");
        }
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn the_command_runs_in_the_project_folder() {
        let dir = tempfile::tempdir().expect("tempdir");
        let result = run_command(request(dir.path(), "pwd -P", "sh", None))
            .await
            .expect("sh runs");
        let expected = dir.path().canonicalize().expect("canonical path");
        assert_eq!(result.output.trim(), expected.display().to_string());
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_long_output_keeps_its_start_and_end() {
        let dir = tempfile::tempdir().expect("tempdir");
        let result = run_command(request(
            dir.path(),
            "head -c 100000 /dev/zero | tr '\\0' x; echo END",
            "sh",
            None,
        ))
        .await
        .expect("sh runs");
        assert!(result.truncated);
        assert!(result.output.starts_with("xxxxxxxx"));
        assert!(result.output.ends_with("END\n"));
        assert!(
            result
                .output
                .contains("\n\n[... 70004 characters cut ...]\n\n")
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_command_past_its_limit_is_stopped_with_its_children() {
        let dir = tempfile::tempdir().expect("tempdir");
        let pid_file = dir.path().join("child.pid");
        let command = format!("sleep 30 & echo $! > '{}'; wait", pid_file.display());
        let started = std::time::Instant::now();

        let result = run_command(request(dir.path(), &command, "sh", Some(1_000.0)))
            .await
            .expect("sh runs");

        assert!(result.timed_out);
        assert!(!result.success);
        assert!(started.elapsed() < Duration::from_secs(20));
        let pid: i32 = std::fs::read_to_string(&pid_file)
            .expect("the child wrote its pid")
            .trim()
            .parse()
            .expect("a pid");
        assert!(
            wait_until_gone(pid).await,
            "grandchild {pid} is still running"
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn cancel_stops_the_command_and_its_children() {
        let dir = tempfile::tempdir().expect("tempdir");
        let pid_file = dir.path().join("child.pid");
        let command = format!("sleep 30 & echo $! > '{}'; wait", pid_file.display());
        let req = request(dir.path(), &command, "sh", None);
        let trigger = req.cancel.clone();
        let stopper = tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(800)).await;
            trigger.cancel();
        });

        let result = run_command(req).await.expect("sh runs");
        stopper.await.expect("stopper finishes");

        assert!(result.cancelled);
        assert!(!result.timed_out);
        assert!(!result.success);
        let pid: i32 = std::fs::read_to_string(&pid_file)
            .expect("the child wrote its pid")
            .trim()
            .parse()
            .expect("a pid");
        assert!(
            wait_until_gone(pid).await,
            "grandchild {pid} is still running"
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_command_cancelled_before_it_starts_stops_at_once() {
        let dir = tempfile::tempdir().expect("tempdir");
        let req = request(dir.path(), "sleep 30", "sh", None);
        req.cancel.cancel();
        let started = std::time::Instant::now();
        let result = run_command(req).await.expect("sh runs");
        assert!(result.cancelled);
        assert!(started.elapsed() < Duration::from_secs(10));
    }

    #[tokio::test]
    async fn bad_requests_are_refused_before_anything_starts() {
        let dir = tempfile::tempdir().expect("tempdir");
        let empty = run_command(request(dir.path(), "   ", "sh", None)).await;
        assert!(matches!(empty, Err(ShellError::NoCommand)));

        let long = "x".repeat(MAX_COMMAND_CHARS + 1);
        let too_long = run_command(request(dir.path(), &long, "sh", None)).await;
        assert!(matches!(too_long, Err(ShellError::TooLong)));

        let missing = dir.path().join("missing");
        let no_folder = run_command(CommandRequest {
            cwd: missing,
            command: "ls".into(),
            shell: Some("sh".into()),
            timeout_ms: None,
            base_env: None,
            cancel: CancelToken::new(),
            sandbox: None,
        })
        .await;
        let message = no_folder.expect_err("no folder").to_string();
        assert_eq!(message, "The project folder is not available.");

        let cmd = run_command(request(dir.path(), "dir", "cmd", None)).await;
        assert_eq!(
            cmd.expect_err("cmd").to_string(),
            "cmd is only available on Windows."
        );
    }

    #[test]
    fn login_env_ignores_what_comes_before_the_marker() {
        let raw = format!(
            "Welcome to the shell\nmotd: updates available\n{LOGIN_ENV_MARKER}\nPATH=/usr/bin:/bin\nHOME=/home/me\n{LOGIN_ENV_MARKER}\n"
        );
        let env = parse_login_env(&raw);
        assert_eq!(env.get("PATH").map(String::as_str), Some("/usr/bin:/bin"));
        assert_eq!(env.get("HOME").map(String::as_str), Some("/home/me"));
        assert!(!env.contains_key("motd"));
        assert_eq!(env.len(), 2);
    }

    #[test]
    fn login_env_keeps_a_value_that_spans_lines_and_keeps_equals_signs() {
        let raw =
            format!("{LOGIN_ENV_MARKER}\nMULTI=first\nsecond line\nEQ=a=b\n{LOGIN_ENV_MARKER}\n");
        let env = parse_login_env(&raw);
        assert_eq!(
            env.get("MULTI").map(String::as_str),
            Some("first\nsecond line")
        );
        assert_eq!(env.get("EQ").map(String::as_str), Some("a=b"));
    }

    #[test]
    fn login_env_without_a_marker_is_empty() {
        assert!(parse_login_env("PATH=/usr/bin\n").is_empty());
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn login_shell_env_reads_the_shells_environment() {
        let env = login_shell_env(Some(Path::new("/bin/sh")))
            .await
            .expect("sh starts");
        assert!(env.contains_key("PATH"));
    }
}

#[cfg(test)]
mod vm_tests {
    use super::*;
    use crate::spawn::Stream;
    use crate::vm::{ExecOutput, LiveStream, SandboxError, VmConfig, guest_request, wire};
    use std::sync::{Arc, Mutex};

    /// Records what reaches the VM and plays the command: `wait` runs until cancelled, anything else prints and exits 3.
    struct Recorder {
        seen: Arc<Mutex<Vec<wire::Request>>>,
    }

    impl Sandbox for Recorder {
        type Config = Arc<Mutex<Vec<wire::Request>>>;

        async fn start(seen: Self::Config) -> Result<Self, SandboxError> {
            Ok(Self { seen })
        }

        async fn exec(
            &self,
            request: &ExecRequest,
            cancel: &CancelToken,
            _: CaptureLimits,
        ) -> Result<ExecOutput, SandboxError> {
            self.seen.lock().expect("log").push(guest_request(request)?);
            let output = request.output.as_ref().expect("the caller streams");
            LiveStream::new(Stream::Stdout).send(output, "out ".into());
            LiveStream::new(Stream::Stderr).send(output, "err".into());
            let waits = request.command.contains("wait");
            if waits {
                cancel.cancelled().await;
            }
            Ok(ExecOutput {
                exit: (!waits).then_some(wire::Exit {
                    code: Some(3),
                    signal: None,
                }),
                cancelled: waits,
                stdout: Captured::default(),
                stderr: Captured::default(),
            })
        }

        async fn stop(self) {}
    }

    fn pool() -> (Arc<Pool<Recorder>>, Arc<Mutex<Vec<wire::Request>>>) {
        let seen = Arc::new(Mutex::new(Vec::new()));
        let config = seen.clone();
        let pool = Pool::new(Duration::from_secs(60), move |_: VmConfig| config.clone());
        (pool, seen)
    }

    fn request(command: &str, cwd: &str) -> CommandRequest {
        CommandRequest {
            cwd: PathBuf::from(cwd),
            command: command.into(),
            shell: None,
            timeout_ms: None,
            base_env: Some(vec![("SECRET_TOKEN".into(), "x".into())]),
            cancel: CancelToken::new(),
            sandbox: None,
        }
    }

    #[tokio::test]
    async fn a_command_runs_in_the_vm_in_bash_without_the_host_environment() {
        let (pool, seen) = pool();
        let shown = Mutex::new(String::new());
        let on_output = |chunk: &str| shown.lock().expect("log").push_str(chunk);
        let output = run_in_vm(
            &pool,
            Path::new("/work/app"),
            false,
            request("echo 'hi'", "/work/app/src"),
            Some(&on_output),
        )
        .await
        .expect("runs");
        assert_eq!(output.exit_code, Some(3));
        assert!(!output.success);
        assert_eq!(output.output, "out err");
        assert_eq!(*shown.lock().expect("log"), "out err");
        let seen = seen.lock().expect("log");
        assert_eq!(seen[0].cwd, "/mnt/project/src");
        assert_eq!(seen[0].argv[2], r#"exec /bin/bash -c 'echo '\''hi'\'''"#);
        assert!(seen[0].env.iter().all(|(name, _)| name != "SECRET_TOKEN"));
        assert!(
            seen[0]
                .env
                .iter()
                .any(|(name, _)| name == "GIT_TERMINAL_PROMPT")
        );
    }

    #[tokio::test]
    async fn a_cancel_stops_a_vm_command() {
        let (pool, _) = pool();
        let request = request("wait", "/p");
        let cancel = request.cancel.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(50)).await;
            cancel.cancel();
        });
        let output = run_in_vm(&pool, Path::new("/p"), false, request, None)
            .await
            .expect("ends");
        assert!(output.cancelled);
        assert!(!output.timed_out);
        assert_eq!(output.output, "out err", "output before the cancel is kept");
    }

    #[tokio::test]
    async fn a_vm_command_past_its_time_limit_is_stopped() {
        let (pool, _) = pool();
        let mut request = request("wait", "/p");
        request.timeout_ms = Some(1.0);
        let started = std::time::Instant::now();
        let output = run_in_vm(&pool, Path::new("/p"), false, request, None)
            .await
            .expect("ends");
        assert!(output.timed_out);
        assert!(!output.cancelled);
        assert!(started.elapsed() < Duration::from_secs(5));
    }

    #[tokio::test]
    async fn a_folder_outside_the_project_or_a_windows_shell_is_refused() {
        let (pool, seen) = pool();
        let outside = run_in_vm(&pool, Path::new("/p"), false, request("ls", "/etc"), None).await;
        assert!(matches!(outside, Err(ShellError::Vm(_))), "{outside:?}");
        let mut pwsh = request("ls", "/p");
        pwsh.shell = Some("pwsh".into());
        let pwsh = run_in_vm(&pool, Path::new("/p"), false, pwsh, None).await;
        assert!(matches!(pwsh, Err(ShellError::NotInstalled(_))), "{pwsh:?}");
        assert!(seen.lock().expect("log").is_empty());
    }
}
