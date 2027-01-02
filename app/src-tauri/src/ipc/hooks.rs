//! The hook runner: one command with its JSON payload on stdin, a timeout that stops the whole tree, output capped.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, LazyLock, Mutex, PoisonError};
use std::time::Duration;

use draggy_agent::task_manager::CancelSignal;

use serde_json::{Value, json};
use tauri::AppHandle;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWriteExt};

use super::commands::{chat_dir, flag, opt_text};
use super::storage::workspace_root;
use super::terminals::text;
use super::{IpcError, Registry};
use crate::terminals::launch::{Launch, Spawn};
use crate::terminals::shells::{self, Env, build_env};
use draggy_tools::spawn::{STOP_GRACE, end_now, ended, kill_tree, spawn_hidden_with_input};

const OUTPUT_CAP: usize = 64 * 1024;
const DEFAULT_TIMEOUT_MS: f64 = 60_000.0;
const MAX_TIMEOUT_MS: f64 = 600_000.0;
/// How often a turn's hook looks for a stop: `CancelSignal` has no waker.
const STOP_POLL: Duration = Duration::from_millis(50);

pub fn register_all(registry: &mut Registry) {
    register!(registry, "hooks:run" => hooks_run);
    register!(registry, "hooks:cancel" => hooks_cancel);
}

/// Hook runs not yet answered, keyed by the run id the renderer chose, with the process id once the hook started.
static RUNNING: LazyLock<Mutex<HashMap<String, Option<u32>>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

/// Lists the run before its hook starts, so a stop that comes first keeps the hook from starting.
fn expect_run(run_id: &str) {
    if let Ok(mut running) = RUNNING.lock() {
        running.insert(run_id.to_owned(), None);
    }
}

/// Ends the hook run with this id and its process tree. Returns false when nothing was running under it.
async fn cancel_run(run_id: &str) -> bool {
    let (found, slow) = {
        let Ok(mut running) = RUNNING.lock() else {
            return false;
        };
        match running.remove(run_id) {
            // Under the lock, since a hook that ended is collected once its number is off this list.
            Some(Some(pid)) => (true, (!end_now(pid)).then_some(pid)),
            Some(None) => (true, None),
            None => (false, None),
        }
    };
    if let Some(pid) = slow {
        kill_tree(pid, false).await;
    }
    found
}

/// Takes the number of a hook off the list, before the hook is collected and the number may go to another process.
fn release_run(run_id: &str) {
    if let Ok(mut running) = RUNNING.lock()
        && let Some(slot) = running.get_mut(run_id)
    {
        *slot = None;
    }
}

/// Ends every hook still running, with its whole tree, and keeps any not yet started from starting. For the quit: the
/// window's hooks have no turn whose stop would end them.
pub(crate) async fn stop_all() {
    let slow: Vec<u32> = RUNNING
        .lock()
        .map(|mut running| {
            let pids = running.drain().filter_map(|(_, pid)| pid);
            pids.filter(|pid| !end_now(*pid)).collect()
        })
        .unwrap_or_default();
    for pid in slow {
        kill_tree(pid, false).await;
    }
}

async fn hooks_cancel(_app: AppHandle, args: Vec<Value>) -> Result<Value, IpcError> {
    let run_id = text(args.first());
    Ok(json!({ "cancelled": cancel_run(&run_id).await }))
}

/// Args: workspace, runId, command, options `{chatId, chatFolder, payload, timeoutMs, shell, defaultShell}`.
async fn hooks_run(app: AppHandle, args: Vec<Value>) -> Result<Value, IpcError> {
    let workspace = text(args.first());
    let command = text(args.get(2));
    let options = args.get(3);
    if command.trim().is_empty() {
        return Ok(cannot_start("No hook command was given."));
    }

    let run_id = text(args.get(1));
    expect_run(&run_id);
    let chat_id = opt_text(options, "chatId").unwrap_or_else(|| "default".to_owned());
    let root = match hook_root(&app, &workspace, &chat_id, flag(options, "chatFolder")).await {
        Ok(root) => root,
        Err(error) => {
            forget_run(&run_id);
            return Ok(cannot_start(&error));
        }
    };

    let hook = Hook {
        command: &command,
        shell: opt_text(options, "shell"),
        default_shell: opt_text(options, "defaultShell"),
        root: &root,
    };
    let payload = opt_text(options, "payload").unwrap_or_default();
    let limit = Duration::from_millis(timeout_ms(options) as u64);
    let result = run_in(&Env::system(), &run_id, &hook, &payload, limit).await;
    forget_run(&run_id);
    Ok(result)
}

fn forget_run(run_id: &str) {
    if let Ok(mut running) = RUNNING.lock() {
        running.remove(run_id);
    }
}

/// Where a hook runs: the project's folder, or the chat's own folder when the chat has no project.
pub(crate) async fn hook_root(
    app: &AppHandle,
    workspace: &str,
    chat_id: &str,
    chat_folder: bool,
) -> Result<PathBuf, String> {
    match workspace_root(app, workspace).await {
        Some(root) => Ok(root),
        None if chat_folder => chat_dir(app, chat_id),
        None => Err("Hooks run inside a project, and this conversation has none.".to_owned()),
    }
}

/// Runs one hook as `hooks:run` runs the renderer's, on the calling thread, and answers as it does. Stopping the turn
/// ends the hook's whole tree.
pub(crate) fn run_hook_blocking(
    root: &Path,
    command: &str,
    payload: &str,
    timeout_seconds: u32,
    cancel: &CancelSignal,
) -> Value {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    let run_id = format!("turn-hook-{}", NEXT.fetch_add(1, Ordering::Relaxed));
    expect_run(&run_id);
    let hook = Hook {
        command,
        shell: None,
        default_shell: None,
        root,
    };
    let limit = json!({ "timeoutMs": f64::from(timeout_seconds) * 1000.0 });
    let limit = Duration::from_millis(timeout_ms(Some(&limit)) as u64);
    let env = Env::system();
    let result = tauri::async_runtime::block_on(async {
        let run = run_in(&env, &run_id, &hook, payload, limit);
        tokio::pin!(run);
        loop {
            // Looked at before the run is first polled, since that poll starts the process.
            if cancel.is_aborted() && cancel_run(&run_id).await {
                break run.await;
            }
            tokio::select! {
                result = &mut run => break result,
                () = tokio::time::sleep(STOP_POLL) => {}
            }
        }
    });
    forget_run(&run_id);
    result
}

/// A hook that never ran its command. The renderer blocks what the hook guards and shows `error` in the chat.
fn cannot_start(error: &str) -> Value {
    json!({ "success": false, "error": error })
}

struct Hook<'a> {
    command: &'a str,
    shell: Option<String>,
    default_shell: Option<String>,
    root: &'a Path,
}

/// Runs a hook on the host, or says why it cannot start: no project folder, or no shell to run it.
async fn run_in(env: &Env, run_id: &str, hook: &Hook<'_>, payload: &str, limit: Duration) -> Value {
    if !hook.root.is_dir() {
        let folder = hook.root.display();
        return cannot_start(&format!("The folder {folder} does not exist."));
    }
    match host_launch(
        env,
        hook.command,
        hook.shell.as_deref(),
        hook.default_shell.as_deref(),
        hook.root,
    ) {
        Ok((launch, shell)) => run_hook_for(run_id, &launch, &shell, payload, limit).await,
        Err(error) => cannot_start(&error),
    }
}

/// Hooks come from the user's settings or a trusted project file, so they run on the host in every mode. With no
/// shell named they get the one `run_command` gets: a Windows bash, else PowerShell (macOS and Linux: bash, else sh).
fn host_launch(
    env: &Env,
    command: &str,
    shell: Option<&str>,
    default_shell: Option<&str>,
    root: &Path,
) -> Result<(Launch, String), String> {
    let invocation = shells::invocation(env, command, shell, default_shell)?;
    let launch = Launch::direct(&Spawn {
        file: &invocation.file,
        args: &invocation.args,
        verbatim: invocation.verbatim,
        cwd: root,
        env: &build_env(&invocation.env),
    });
    Ok((launch, invocation.shell))
}

/// Whether the shell's exit code says it found no command to run: 127, or 126 (found, not runnable), from POSIX shells
/// and the PowerShell wrapper in `shells::invocation`. cmd exits 1 then, like most failures, so it cannot tell.
fn command_missing(shell: &str, code: i32) -> bool {
    matches!(code, 126 | 127) && shell != "cmd"
}

/// The hook's time limit in milliseconds: the default when missing or invalid, never above the maximum.
fn timeout_ms(options: Option<&Value>) -> f64 {
    options
        .and_then(|value| value.get("timeoutMs"))
        .and_then(Value::as_f64)
        .filter(|ms| ms.is_finite() && *ms > 0.0)
        .unwrap_or(DEFAULT_TIMEOUT_MS)
        .min(MAX_TIMEOUT_MS)
}

/// Windows job that kills every process in it when closed, so grandchildren cannot outlive the hook.
#[cfg(windows)]
struct Job(std::os::windows::io::OwnedHandle);

#[cfg(windows)]
impl Job {
    /// Puts the hook into a new job. Processes started before this call are not covered.
    fn adopt(process: std::os::windows::io::RawHandle) -> Option<Self> {
        use std::os::windows::io::{FromRawHandle, OwnedHandle};
        use windows_sys::Win32::System::JobObjects::{
            AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
            JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation,
            SetInformationJobObject,
        };
        // SAFETY: plain Win32 calls on handles this function owns; the job handle is closed by OwnedHandle.
        unsafe {
            let raw = CreateJobObjectW(std::ptr::null(), std::ptr::null());
            if raw.is_null() {
                return None;
            }
            let job = OwnedHandle::from_raw_handle(raw);
            let mut info: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed();
            info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
            let size = std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32;
            let set = SetInformationJobObject(
                raw,
                JobObjectExtendedLimitInformation,
                (&info as *const JOBOBJECT_EXTENDED_LIMIT_INFORMATION).cast(),
                size,
            );
            if set == 0 || AssignProcessToJobObject(raw, process) == 0 {
                return None;
            }
            Some(Self(job))
        }
    }

    /// Ends every process still in the job, including ones holding the hook's pipes.
    fn end(&self) {
        use std::os::windows::io::AsRawHandle;
        use windows_sys::Win32::System::JobObjects::TerminateJobObject;
        // SAFETY: the handle stays open for the life of self.
        unsafe {
            TerminateJobObject(self.0.as_raw_handle(), 1);
        }
    }
}

/// Runs a prepared launch with the payload on stdin and returns the hook's result, never an error.
#[cfg(test)]
async fn run_hook(launch: &Launch, payload: &str, limit: Duration) -> Value {
    run_hook_for("", launch, "", payload, limit).await
}

/// As `run_hook`, for a run `expect_run` listed first: `hooks:cancel` can then end it, and a run no longer listed never
/// starts.
pub(crate) async fn run_hook_for(
    run_id: &str,
    launch: &Launch,
    shell: &str,
    payload: &str,
    limit: Duration,
) -> Value {
    // A stop that came first took the run off the list, so the hook never starts.
    if !run_id.is_empty()
        && RUNNING
            .lock()
            .is_ok_and(|running| !running.contains_key(run_id))
    {
        return json!({ "success": false, "exitCode": null, "stdout": "", "stderr": "", "timedOut": false });
    }
    let no_args: [&str; 0] = [];
    let spawned = spawn_hidden_with_input(&launch.file, &no_args, |command| {
        #[cfg(windows)]
        if launch.verbatim {
            for arg in &launch.args {
                command.raw_arg(arg);
            }
        } else {
            command.args(&launch.args);
        }
        #[cfg(not(windows))]
        command.args(&launch.args);
        command
            .current_dir(&launch.cwd)
            .env_clear()
            .envs(&launch.env);
    });
    let mut child = match spawned {
        Ok(child) => child,
        Err(error) => {
            let file = launch.file.display();
            return cannot_start(&format!("Draggy could not run {file}: {error}"));
        }
    };
    let pid = child.id();
    if let (Some(pid), false) = (pid, run_id.is_empty()) {
        let listed = RUNNING.lock().map_or(true, |mut running| {
            running
                .get_mut(run_id)
                .map(|slot| *slot = Some(pid))
                .is_some()
        });
        // Stopped while the process started, so the stop found no process to end.
        if !listed {
            kill_tree(pid, false).await;
        }
    }
    #[cfg(windows)]
    let job = child.raw_handle().and_then(Job::adopt);
    if let Some(mut stdin) = child.stdin.take() {
        let payload = payload.to_owned();
        tauri::async_runtime::spawn(async move {
            // A hook that never reads stdin closes the pipe early; that is not a failure.
            let _ = stdin.write_all(payload.as_bytes()).await;
        });
    }
    let mut stdout = Reading::start(child.stdout.take());
    let mut stderr = Reading::start(child.stderr.take());

    if tokio::time::timeout(limit, ended(&mut child))
        .await
        .is_err()
    {
        if let Some(pid) = pid
            && !end_now(pid)
        {
            kill_tree(pid, false).await;
        }
        release_run(run_id);
        return json!({ "success": false, "exitCode": null, "stdout": "", "stderr": "", "timedOut": true });
    }
    // The hook is done: end whatever it left behind so the pipes reach their end.
    #[cfg(windows)]
    if let Some(job) = &job {
        job.end();
    }
    // Elsewhere a program it left on purpose keeps running and may hold the pipes open; the hook's answer is in.
    let rest = async { tokio::join!(stdout.finished(), stderr.finished()) };
    let _ = tokio::time::timeout(STOP_GRACE, rest).await;
    release_run(run_id);
    let code = child.wait().await.ok().and_then(|status| status.code());
    let (stdout, stderr) = (stdout.text(), stderr.text());
    if let Some(code) = code.filter(|code| command_missing(shell, *code)) {
        // The shell's own line names the command, such as "./g.sh: 3: jq: not found".
        return match stderr.lines().map(str::trim).find(|line| !line.is_empty()) {
            Some(said) => cannot_start(said),
            None => cannot_start(&format!(
                "{shell} could not find or run the command (exit {code})."
            )),
        };
    }
    json!({
        "success": code == Some(0),
        "exitCode": code,
        "stdout": stdout,
        "stderr": stderr,
        "timedOut": false,
    })
}

/// A stream read to its end so the child never blocks, keeping at most the cap and noting a cut. The reading goes on
/// after this is dropped, for a program the hook left running.
struct Reading {
    kept: Arc<Mutex<Kept>>,
    reader: Option<tauri::async_runtime::JoinHandle<()>>,
}

#[derive(Default)]
struct Kept {
    bytes: Vec<u8>,
    cut: bool,
}

impl Reading {
    fn start<R: AsyncRead + Unpin + Send + 'static>(stream: Option<R>) -> Self {
        let kept = Arc::new(Mutex::new(Kept::default()));
        let reader = stream.map(|mut stream| {
            let kept = Arc::clone(&kept);
            tauri::async_runtime::spawn(async move {
                let mut chunk = [0u8; 8_192];
                while let Ok(read @ 1..) = stream.read(&mut chunk).await {
                    let mut kept = kept.lock().unwrap_or_else(PoisonError::into_inner);
                    let room = OUTPUT_CAP.saturating_sub(kept.bytes.len());
                    kept.bytes.extend_from_slice(&chunk[..read.min(room)]);
                    kept.cut |= read > room;
                }
            })
        });
        Self { kept, reader }
    }

    async fn finished(&mut self) {
        if let Some(reader) = &mut self.reader {
            let _ = reader.await;
        }
    }

    fn text(&self) -> String {
        let kept = self.kept.lock().unwrap_or_else(PoisonError::into_inner);
        let mut text = String::from_utf8_lossy(&kept.bytes).into_owned();
        if kept.cut {
            text.push_str("\n[output cut]");
        }
        text
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    /// What a hook that must answer gets: a loaded Windows runner has taken over ten seconds to start a shell.
    const LIMIT: Duration = Duration::from_secs(60);

    fn direct(file: &str, args: &[&str], verbatim: bool) -> Launch {
        Launch {
            file: PathBuf::from(file),
            args: args.iter().map(|arg| (*arg).to_owned()).collect(),
            verbatim,
            cwd: std::env::temp_dir(),
            env: build_env(&[]),
        }
    }

    #[cfg(windows)]
    fn echo_stdin() -> Launch {
        direct("cmd", &["/D", "/S", "/C", "findstr ."], true)
    }

    #[cfg(not(windows))]
    fn echo_stdin() -> Launch {
        direct("cat", &[], false)
    }

    #[tokio::test]
    async fn hook_reads_the_payload_from_stdin() {
        let result = run_hook(&echo_stdin(), "{\"hook_event_name\":\"Stop\"}", LIMIT).await;
        assert_eq!(result["success"], json!(true));
        assert!(
            result["stdout"]
                .as_str()
                .unwrap_or_default()
                .contains("Stop")
        );
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn exit_two_maps_to_exit_code_two() {
        let launch = direct("cmd", &["/D", "/S", "/C", "exit 2"], true);
        let result = run_hook(&launch, "{}", LIMIT).await;
        assert_eq!(result["exitCode"], json!(2));
        assert_eq!(result["success"], json!(false));
    }

    #[tokio::test]
    async fn timeout_stops_a_sleeping_hook() {
        let launch = if cfg!(windows) {
            direct(
                "cmd",
                &["/D", "/S", "/C", "ping -n 30 127.0.0.1 >nul"],
                true,
            )
        } else {
            direct("sleep", &["30"], false)
        };
        let result = run_hook(&launch, "{}", Duration::from_millis(300)).await;
        assert_eq!(result["timedOut"], json!(true));
        assert!(
            result.get("error").is_none(),
            "a hook that timed out did start: {result}"
        );
    }

    // The renderer blocks on no exit code without a timeout. Windows ends a killed process with a code, so Unix only.
    #[cfg(unix)]
    #[tokio::test]
    async fn a_hook_killed_by_a_signal_has_no_exit_code() {
        let launch = direct("sh", &["-c", "kill -KILL $$"], false);
        let result = run_hook(&launch, "{}", LIMIT).await;
        assert_eq!(result["exitCode"], json!(null), "{result}");
        assert_eq!(result["timedOut"], json!(false), "{result}");
        assert!(result.get("error").is_none(), "{result}");
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn grandchild_holding_the_pipes_is_ended_with_the_hook() {
        let marker =
            std::env::temp_dir().join(format!("draggy-hook-grandchild-{}.txt", std::process::id()));
        let _ = std::fs::remove_file(&marker);
        let script = format!(
            "start /b cmd /d /c \"ping -n 4 127.0.0.1 >nul && echo done > {}\" & exit 0",
            marker.display()
        );
        let launch = direct("cmd", &["/D", "/S", "/C", script.as_str()], true);
        let result = run_hook(&launch, "{}", LIMIT).await;
        assert_eq!(result["timedOut"], json!(false));
        tokio::time::sleep(Duration::from_secs(5)).await;
        assert!(!marker.exists(), "grandchild survived the hook");
    }

    #[tokio::test]
    async fn cancel_ends_a_running_hook() {
        let launch = if cfg!(windows) {
            direct(
                "cmd",
                &["/D", "/S", "/C", "ping -n 30 127.0.0.1 >nul"],
                true,
            )
        } else {
            direct("sleep", &["30"], false)
        };
        let started = std::time::Instant::now();
        expect_run("cancel-test");
        let hook = run_hook_for("cancel-test", &launch, "", "{}", Duration::from_secs(60));
        let cancel = async {
            tokio::time::sleep(Duration::from_millis(500)).await;
            assert!(cancel_run("cancel-test").await);
        };
        let (result, ()) = tokio::join!(hook, cancel);
        assert!(started.elapsed() < Duration::from_secs(20));
        assert_eq!(result["timedOut"], json!(false));
        assert!(
            result.get("error").is_none(),
            "a killed hook did start: {result}"
        );
    }

    /// A hook that starts a child of its own and is still running when the app quits.
    #[tokio::test]
    async fn quitting_ends_every_running_hook_and_its_children() {
        const NAME: &str = "ipc::hooks::tests::quitting_ends_every_running_hook_and_its_children";
        // The quit ends every hook in the process, so the test runs again as its own process, alone.
        let Some(folder) = std::env::var_os("DRAGGY_TEST_HOOKS_QUIT") else {
            let exe = std::env::current_exe().expect("test binary");
            let dir = tempfile::tempdir().expect("folder");
            let args = ["--exact", NAME, "--test-threads=1", "--nocapture"];
            let alone = draggy_tools::spawn::spawn_hidden(&exe, &args, |command| {
                command.env("DRAGGY_TEST_HOOKS_QUIT", dir.path());
            })
            .expect("the test starts again")
            .wait_with_output()
            .await
            .expect("the test ends");
            let said = [alone.stdout, alone.stderr].concat();
            let said = String::from_utf8_lossy(&said);
            assert!(alone.status.success(), "{said}");
            assert!(said.contains("1 passed"), "{said}");
            return;
        };
        let folder = PathBuf::from(folder);
        let started = folder.join("started");
        let child = folder.join("child-ran");
        let (started_text, child_text) = (started.display(), child.display());
        let launch = if cfg!(windows) {
            let script = format!(
                "echo x > {started_text} & start /b cmd /d /c \"ping -n 3 127.0.0.1 >nul && echo x > {child_text}\" & ping -n 30 127.0.0.1 >nul"
            );
            direct("cmd", &["/D", "/S", "/C", &script], true)
        } else {
            let script =
                format!("echo x > '{started_text}'; (sleep 2; echo x > '{child_text}') & sleep 30");
            direct("sh", &["-c", &script], false)
        };
        expect_run("quit-test");
        let hook = run_hook_for("quit-test", &launch, "", "{}", LIMIT);
        let quit = async {
            let begun = std::time::Instant::now();
            while !started.exists() {
                assert!(begun.elapsed() < LIMIT, "the hook never started");
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            stop_all().await;
        };
        let (result, ()) = tokio::join!(hook, quit);
        assert_eq!(result["timedOut"], json!(false));
        tokio::time::sleep(Duration::from_secs(4)).await;
        assert!(
            !child.exists(),
            "the hook's child outlived the quit: {result}"
        );
    }

    /// The order a Stop pressed while `hooks:run` waits on the project folder or the shell gives.
    #[tokio::test]
    async fn a_hook_stopped_before_it_starts_never_runs() {
        let folder = tempfile::tempdir().expect("folder");
        let ran = folder.path().join("ran");
        let ran_text = ran.to_str().expect("utf-8");
        let launch = if cfg!(windows) {
            let command = format!("type nul > \"{ran_text}\"");
            direct("cmd", &["/D", "/S", "/C", &command], true)
        } else {
            direct("touch", &[ran_text], false)
        };
        expect_run("stop-first");
        let stopped = cancel_run("stop-first").await;
        let result = run_hook_for("stop-first", &launch, "", "{}", LIMIT).await;
        assert!(!ran.exists(), "the hook ran after its stop: {result}");
        assert!(stopped);
        assert_eq!(result["timedOut"], json!(false));
        assert!(result.get("error").is_none(), "{result}");
    }

    /// A turn stopped while its hook's folder was looked up: the stop is already set when the hook is called.
    #[test]
    fn a_turns_hook_stopped_before_it_is_called_never_runs() {
        let root = tempfile::tempdir().expect("folder");
        let cancel = CancelSignal::new();
        cancel.abort();
        let turn = run_hook_blocking(root.path(), "echo ran > ran", "{}", 60, &cancel);
        assert!(
            !root.path().join("ran").exists(),
            "the hook ran after its stop: {turn}"
        );
        let killed = json!({ "success": false, "exitCode": null, "stdout": "", "stderr": "", "timedOut": false });
        assert_eq!(turn, killed);
    }

    #[test]
    fn a_turns_hook_answers_as_the_channel_does() {
        let root = tempfile::tempdir().expect("folder");
        let command = "echo said; exit 3";
        let hook = Hook {
            command,
            shell: None,
            default_shell: None,
            root: root.path(),
        };
        expect_run("same");
        let channel =
            tauri::async_runtime::block_on(run_in(&Env::system(), "same", &hook, "{}", LIMIT));
        let turn = run_hook_blocking(root.path(), command, "{}", 60, &CancelSignal::new());
        assert_eq!(turn, channel);
        assert_eq!(turn["exitCode"], json!(3), "{turn}");
    }

    /// A hook may start a program on purpose, such as a daemon. Its answer does not wait for that, or for the limit.
    #[cfg(unix)]
    #[tokio::test]
    async fn a_hook_that_leaves_a_program_running_answers_and_the_program_runs_on() {
        let launch = direct("sh", &["-c", "sleep 20 & echo $!; exit 2"], false);
        let started = std::time::Instant::now();
        let result = run_hook(&launch, "{}", LIMIT).await;
        assert!(started.elapsed() < Duration::from_secs(15), "{result}");
        assert_eq!(result["timedOut"], json!(false), "{result}");
        assert_eq!(result["exitCode"], json!(2), "{result}");
        let pid = result["stdout"].as_str().unwrap_or_default().trim();
        let pid: u32 = pid.parse().expect("the program's number");
        assert!(draggy_tools::spawn::pid_alive(pid));
        let _ = draggy_tools::spawn::exec_hidden("kill", &[pid.to_string()], |_| {}).await;
    }

    #[tokio::test]
    async fn output_is_capped_and_marked() {
        let big = vec![b'a'; OUTPUT_CAP + 1_000];
        let mut reading = Reading::start(Some(std::io::Cursor::new(big)));
        reading.finished().await;
        let text = reading.text();
        assert!(text.ends_with("[output cut]"));
        assert_eq!(text.len(), OUTPUT_CAP + "\n[output cut]".len());
    }

    #[test]
    fn timeout_defaults_and_caps() {
        assert_eq!(timeout_ms(None), DEFAULT_TIMEOUT_MS);
        assert_eq!(
            timeout_ms(Some(&json!({"timeoutMs": -5}))),
            DEFAULT_TIMEOUT_MS
        );
        assert_eq!(
            timeout_ms(Some(&json!({"timeoutMs": 1e12}))),
            MAX_TIMEOUT_MS
        );
        assert_eq!(timeout_ms(Some(&json!({"timeoutMs": 2500}))), 2500.0);
    }

    #[tokio::test]
    async fn a_deny_hook_runs_on_the_host_and_reads_outside_the_project() {
        let base = std::env::temp_dir().join(format!("draggy-hook-host-{}", std::process::id()));
        let project = base.join("project");
        std::fs::create_dir_all(&project).unwrap();
        let outside = base.join("outside.txt");
        std::fs::write(&outside, "host-fact").unwrap();
        let (shell, command) = if cfg!(windows) {
            (
                "cmd",
                format!("type \"{}\" 1>&2 & exit /b 2", outside.display()),
            )
        } else {
            ("sh", format!("cat '{}' >&2; exit 2", outside.display()))
        };
        let (launch, _) =
            host_launch(&Env::system(), &command, Some(shell), None, &project).unwrap();
        let result = run_hook(&launch, "{}", LIMIT).await;
        let _ = std::fs::remove_dir_all(&base);
        assert_eq!(result["exitCode"], json!(2), "{result}");
        assert!(
            result["stderr"]
                .as_str()
                .unwrap_or_default()
                .contains("host-fact")
        );
    }

    #[test]
    fn a_hook_with_no_shell_named_never_runs_in_the_wsl_launcher() {
        let dir = tempfile::tempdir().expect("tempdir");
        let apps = dir.path().join("WindowsApps");
        std::fs::create_dir_all(&apps).expect("apps");
        for program in ["bash.exe", "powershell.exe"] {
            std::fs::write(apps.join(program), b"").expect(program);
        }
        let env = Env {
            path: apps.to_string_lossy().into_owned(),
            pathext: ".EXE".into(),
            ..Env::default()
        };
        let picked =
            host_launch(&env, "exit 2", None, None, dir.path()).map(|(launch, _)| launch.file);
        if cfg!(windows) {
            assert_eq!(picked, Ok(apps.join("powershell.exe")));
        } else {
            assert_ne!(picked, Ok(apps.join("bash.exe")));
        }
    }

    #[tokio::test]
    async fn missing_program_returns_a_refusal_not_an_error() {
        let launch = direct("draggy-no-such-hook-binary", &[], false);
        let result = run_hook(&launch, "{}", Duration::from_secs(5)).await;
        assert_eq!(result["success"], json!(false));
        let error = result["error"].as_str().unwrap_or_default();
        assert!(
            error.starts_with("Draggy could not run draggy-no-such-hook-binary: "),
            "{result}"
        );
    }

    async fn run_at(env: &Env, command: &str, shell: Option<&str>, root: &Path) -> Value {
        let hook = Hook {
            command,
            shell: shell.map(str::to_owned),
            default_shell: None,
            root,
        };
        // A first PowerShell start on a busy Windows runner took over 20 s, so the limit is far above any real run.
        run_in(env, "", &hook, "{}", Duration::from_secs(120)).await
    }

    #[tokio::test]
    async fn a_command_the_shell_cannot_find_cannot_start_and_a_failing_one_did_start() {
        let dir = tempfile::tempdir().expect("tempdir");
        let missing = run_at(
            &Env::system(),
            "draggy-no-such-hook-command",
            None,
            dir.path(),
        )
        .await;
        let error = missing["error"].as_str().unwrap_or_default();
        assert!(error.contains("draggy-no-such-hook-command"), "{missing}");
        let failing = run_at(&Env::system(), "exit 3", None, dir.path()).await;
        assert_eq!(failing["exitCode"], json!(3), "{failing}");
        assert!(failing.get("error").is_none(), "{failing}");
    }

    #[tokio::test]
    async fn a_missing_shell_cannot_start() {
        // The only bash is WSL's launcher and there is no PowerShell or sh, so nothing can run the hook.
        let dir = tempfile::tempdir().expect("tempdir");
        let apps = dir.path().join("WindowsApps");
        std::fs::create_dir_all(&apps).expect("apps");
        std::fs::write(apps.join("bash.exe"), b"").expect("bash");
        let env = Env {
            path: apps.to_string_lossy().into_owned(),
            pathext: ".EXE".into(),
            ..Env::default()
        };
        let result = run_at(&env, "exit 0", None, dir.path()).await;
        let error = result["error"].as_str().unwrap_or_default();
        assert!(
            error.ends_with(" is not installed on this computer."),
            "{result}"
        );
    }

    #[tokio::test]
    async fn a_missing_project_folder_cannot_start() {
        let dir = tempfile::tempdir().expect("tempdir");
        let gone = dir.path().join("gone");
        let result = run_at(&Env::system(), "exit 0", None, &gone).await;
        let error = format!("The folder {} does not exist.", gone.display());
        assert_eq!(result["error"], json!(error), "{result}");
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_hook_script_without_run_permission_cannot_start() {
        let dir = tempfile::tempdir().expect("tempdir");
        std::fs::write(dir.path().join("hook.sh"), "#!/bin/sh\nexit 0\n").expect("script");
        let result = run_at(&Env::system(), "./hook.sh", Some("sh"), dir.path()).await;
        let error = result["error"].as_str().unwrap_or_default();
        assert!(
            error.contains("./hook.sh") && error.contains("ermission denied"),
            "{result}"
        );
    }

    /// Writes an executable script through a child `sh`, so no fork in another test thread holds its write handle.
    #[cfg(unix)]
    fn write_program(path: &std::path::Path, text: &str) {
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

    #[cfg(unix)]
    #[tokio::test]
    async fn a_hook_script_whose_own_command_is_missing_cannot_start() {
        // The shell cannot tell this from a missing hook command; both exit 127, and its line names the culprit.
        let dir = tempfile::tempdir().expect("tempdir");
        let script = "#!/bin/sh\ndraggy-no-such-tool\n";
        let path = dir.path().join("g.sh");
        write_program(&path, script);
        let result = run_at(&Env::system(), "./g.sh", Some("sh"), dir.path()).await;
        let error = result["error"].as_str().unwrap_or_default();
        assert!(
            error.contains("draggy-no-such-tool") && error.contains("not found"),
            "{result}"
        );
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn powershell_tells_an_unknown_command_from_a_failing_one() {
        let dir = tempfile::tempdir().expect("tempdir");
        let shell = Some("powershell");
        let missing = run_at(
            &Env::system(),
            "draggy-no-such-hook-command",
            shell,
            dir.path(),
        )
        .await;
        let error = missing["error"].as_str().unwrap_or_default();
        assert!(error.contains("draggy-no-such-hook-command"), "{missing}");
        let failing = run_at(&Env::system(), "exit 3", shell, dir.path()).await;
        assert_eq!(failing["exitCode"], json!(3), "{failing}");
        let item = "Get-Item C:\\draggy-no-such-file";
        let failing = run_at(&Env::system(), item, shell, dir.path()).await;
        assert_eq!(failing["exitCode"], json!(1), "{failing}");
    }
}
