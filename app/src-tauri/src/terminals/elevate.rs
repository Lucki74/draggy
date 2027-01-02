//! One command as administrator. Draggy shows the whole command first, and then the system asks in its own way: UAC on
//! Windows, polkit on Linux, the password window on macOS.

use std::collections::HashMap;
use std::path::Path;
use std::sync::{LazyLock, Mutex, PoisonError};
use std::time::{Duration, Instant};

#[cfg(windows)]
use draggy_tools::elevated::{OutputPipe, cmd_args, cmd_path, pipe_name};
use draggy_tools::elevated_dialog::shown;
#[cfg(unix)]
use draggy_tools::elevated_unix::{RootEnded, RootPrompt, run_as_root};
use draggy_tools::shell::{Clipped, timeout_for};
use draggy_tools::spawn::CancelToken;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tauri::AppHandle;

use super::diag;

mod dialog;

const SCOPE: &str = "proc.elevate";
const NOT_STARTED: &str = "The administrator run could not start.";
const SAID_NO: &str = "The user declined the administrator prompt.";
#[cfg(unix)]
const REFUSED: &str = "The system gave no administrator rights, so nothing ran. The password window was closed, the password was wrong, or this account may not become administrator.";
#[cfg(unix)]
const TOO_LATE: &str = "The password did not come in time, so nothing ran.";
#[cfg(unix)]
const NO_RESULT: &str = "The administrator run ended without a result. Nobody knows whether the command ran or how far it got.";
#[cfg(unix)]
const UNAVAILABLE: &str = "This computer has no way to ask for administrator rights.";

/// The exit code Windows gives when the UAC prompt is declined.
pub const DECLINED: i64 = 1223;

/// The runs a stop can reach, by the id of their row.
static RUNNING: LazyLock<Mutex<HashMap<String, CancelToken>>> = LazyLock::new(Mutex::default);

/// How the elevated run ended.
#[cfg_attr(not(windows), allow(dead_code))]
enum Ended {
    Exit(i64),
    Declined,
    TimedOut,
    Stopped,
    Failed(String),
}

/// Whether this computer has a way to ask for administrator rights.
pub fn available() -> bool {
    #[cfg(unix)]
    return RootPrompt::find().is_some();
    #[cfg(windows)]
    return true;
}

/// Stops the run with this id. False when there is none that can be stopped.
pub fn cancel(run_id: &str) -> bool {
    let running = RUNNING.lock().unwrap_or_else(PoisonError::into_inner);
    running.get(run_id).map(CancelToken::cancel).is_some()
}

/// Stops every run that can be stopped, and closes their dialogs, when the page that asked for them is gone.
pub fn stop_all() {
    let running = RUNNING.lock().unwrap_or_else(PoisonError::into_inner);
    running.values().for_each(CancelToken::cancel);
}

/// A run that a stop can reach, until this is dropped. Made before anything is waited for, so that no stop is missed.
pub struct Listed {
    run_id: String,
    cancel: CancelToken,
}

impl Listed {
    pub fn new(run_id: &str) -> Self {
        let cancel = CancelToken::new();
        let mut running = RUNNING.lock().unwrap_or_else(PoisonError::into_inner);
        running.insert(run_id.to_owned(), cancel.clone());
        Self {
            run_id: run_id.to_owned(),
            cancel,
        }
    }
}

/// The run's place on the list once the user has agreed. On Windows nothing here can end it any more, so it has none.
fn stoppable(listed: Listed) -> Option<Listed> {
    cfg!(unix).then_some(listed)
}

impl Drop for Listed {
    fn drop(&mut self) {
        let mut running = RUNNING.lock().unwrap_or_else(PoisonError::into_inner);
        running.remove(&self.run_id);
    }
}

/// Starts `program` hidden through the UAC prompt with ShellExecuteEx and waits for it. No PowerShell in between,
/// since a hidden PowerShell with an encoded command is what antivirus heuristics flag.
#[cfg(windows)]
fn elevate_and_wait(program: &str, args: &str, limit: Duration) -> Ended {
    use windows::Win32::Foundation::{CloseHandle, WAIT_OBJECT_0};
    use windows::Win32::System::Threading::{GetExitCodeProcess, WaitForSingleObject};
    use windows::Win32::UI::Shell::{
        SEE_MASK_FLAG_NO_UI, SEE_MASK_NOASYNC, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW,
        ShellExecuteExW,
    };
    use windows::Win32::UI::WindowsAndMessaging::SW_HIDE;
    use windows::core::{HSTRING, PCWSTR, w};

    let file = HSTRING::from(program);
    let params = HSTRING::from(args);
    let mut info = SHELLEXECUTEINFOW {
        cbSize: u32::try_from(std::mem::size_of::<SHELLEXECUTEINFOW>()).unwrap_or(0),
        fMask: SEE_MASK_NOCLOSEPROCESS | SEE_MASK_NOASYNC | SEE_MASK_FLAG_NO_UI,
        lpVerb: w!("runas"),
        lpFile: PCWSTR(file.as_ptr()),
        lpParameters: PCWSTR(params.as_ptr()),
        nShow: SW_HIDE.0,
        ..Default::default()
    };
    // SAFETY: `info` and the strings it points to live until the call returns.
    if let Err(error) = unsafe { ShellExecuteExW(&raw mut info) } {
        return not_begun(&error);
    }
    let process = info.hProcess;
    if process.is_invalid() {
        return Ended::Failed("The administrator run did not start.".into());
    }
    let millis = u32::try_from(limit.as_millis()).unwrap_or(u32::MAX - 1);
    // SAFETY: `process` is the handle ShellExecuteEx returned, closed once below.
    let ended = unsafe {
        if WaitForSingleObject(process, millis) == WAIT_OBJECT_0 {
            let mut code = 0u32;
            match GetExitCodeProcess(process, &raw mut code) {
                Ok(()) => Ended::Exit(i64::from(code)),
                Err(error) => Ended::Failed(error.message()),
            }
        } else {
            Ended::TimedOut
        }
    };
    // SAFETY: as above.
    let _ = unsafe { CloseHandle(process) };
    ended
}

/// Why ShellExecuteEx started nothing. A declined UAC prompt has a code of its own.
#[cfg(windows)]
fn not_begun(error: &windows::core::Error) -> Ended {
    if error.code() == windows::Win32::Foundation::ERROR_CANCELLED.to_hresult() {
        Ended::Declined
    } else {
        Ended::Failed(error.message())
    }
}

#[cfg(not(windows))]
fn elevate_and_wait(_program: &str, _args: &str, _limit: Duration) -> Ended {
    Ended::Failed("Administrator rights are only available on Windows.".into())
}

/// A command that can run as administrator. Made before the user is asked, so that nothing they agree to is refused.
struct Ready {
    token: String,
    #[cfg(windows)]
    args: String,
    #[cfg(unix)]
    prompt: RootPrompt,
}

impl Ready {
    /// The error is one for the user and the model.
    #[cfg(windows)]
    fn new(command: &str, cwd: &Path) -> Result<Self, String> {
        let token = token()?;
        let args = cmd_args(&cmd_path(), cwd, command, &pipe_name(&token))
            .map_err(|error| error.to_string())?;
        Ok(Self { token, args })
    }

    #[cfg(unix)]
    fn new(_command: &str, _cwd: &Path) -> Result<Self, String> {
        let prompt = RootPrompt::find().ok_or_else(|| UNAVAILABLE.to_owned())?;
        Ok(Self {
            token: token()?,
            prompt,
        })
    }

    /// Runs the command through an elevated cmd.
    #[cfg(windows)]
    async fn run(
        self,
        _command: &str,
        _cwd: &Path,
        limit: Duration,
        _cancel: &CancelToken,
        _asking: &str,
    ) -> (Ended, Clipped) {
        let Ok(pipe) = OutputPipe::open(&self.token) else {
            return (Ended::Failed(NOT_STARTED.to_owned()), Clipped::default());
        };
        let (program, args) = (cmd_path().display().to_string(), self.args);
        let wait = tokio::task::spawn_blocking(move || elevate_and_wait(&program, &args, limit));
        let (ended, output) = pipe.collect(wait).await;
        let ended = ended.unwrap_or_else(|error| Ended::Failed(error.to_string()));
        (ended, output)
    }

    /// Runs the command as root through the system's password prompt, which says `asking` where it can.
    #[cfg(unix)]
    async fn run(
        self,
        command: &str,
        cwd: &Path,
        limit: Duration,
        cancel: &CancelToken,
        asking: &str,
    ) -> (Ended, Clipped) {
        let (ended, output) = run_as_root(
            self.prompt,
            asking,
            &self.token,
            cwd,
            command,
            limit,
            cancel,
        )
        .await;
        (ended.into(), output)
    }
}

#[cfg(unix)]
impl From<RootEnded> for Ended {
    fn from(ended: RootEnded) -> Self {
        match ended {
            RootEnded::Exit(code) => Self::Exit(i64::from(code)),
            RootEnded::Declined => Self::Declined,
            RootEnded::Refused => Self::Failed(REFUSED.to_owned()),
            RootEnded::TimedOut => Self::TimedOut,
            RootEnded::Stopped => Self::Stopped,
            RootEnded::TooLate => Self::Failed(TOO_LATE.to_owned()),
            RootEnded::Failed(why) => {
                Self::Failed(format!("{NOT_STARTED} {why}").trim().to_owned())
            }
            RootEnded::Unknown(why) => Self::Failed(format!("{NO_RESULT} {why}").trim().to_owned()),
        }
    }
}

/// A name nothing else can guess.
fn token() -> Result<String, String> {
    let mut bytes = [0u8; 16];
    getrandom::fill(&mut bytes).map_err(|_| NOT_STARTED.to_owned())?;
    Ok(hex(&bytes))
}

/// Runs `program` with `args` as administrator, as the installer's `ExecShellWait "runas"` does: its exit code, with
/// a declined prompt as `DECLINED`. No output, since an elevated process cannot share pipes.
#[cfg_attr(not(windows), allow(dead_code))]
pub async fn run_program(
    program: &Path,
    args: &str,
    limit: Duration,
) -> Result<(Option<i32>, String), String> {
    let (file, params) = (program.display().to_string(), args.to_owned());
    let ended = tokio::task::spawn_blocking(move || elevate_and_wait(&file, &params, limit))
        .await
        .unwrap_or_else(|error| Ended::Failed(error.to_string()));
    match ended {
        Ended::Exit(code) => Ok((i32::try_from(code).ok(), format!("exit code {code:#x}"))),
        Ended::Declined => Ok((i32::try_from(DECLINED).ok(), String::new())),
        Ended::Stopped => Err("The command was cancelled.".into()),
        Ended::TimedOut => Err(format!(
            "{} {args} did not finish in {} min.",
            program.display(),
            limit.as_secs() / 60
        )),
        Ended::Failed(error) => Err(error),
    }
}

fn refused(error: &str) -> Value {
    json!({ "success": false, "error": error })
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// A command is never logged: only its length and a short hash, so one run can be matched up later.
fn fingerprint(text: &str) -> Value {
    let digest = Sha256::digest(text.as_bytes());
    json!({ "cmdLen": text.chars().count(), "cmdHash": hex(&digest[..4]) })
}

/// Runs `command` in `cwd` as administrator, once the user has seen it and agreed. Resolves with the same shape the
/// renderer reads for a foreground run. `listed` is its place on the list for `cancel`.
pub async fn run_elevated(
    app: &AppHandle,
    listed: Listed,
    command: &str,
    cwd: &Path,
    timeout_ms: Option<f64>,
) -> Value {
    let text = command.trim();
    if text.is_empty() {
        if let Some(diag) = diag() {
            diag.debug(SCOPE, "refused", Some(json!({ "reason": "empty-command" })));
        }
        return refused("No command was given.");
    }
    if !cwd.exists() {
        if let Some(diag) = diag() {
            diag.warn(
                SCOPE,
                "refused",
                Some(json!({ "reason": "no-project-folder" })),
            );
        }
        return refused("The project folder is not available.");
    }
    let mut data = fingerprint(text);
    let limit = timeout_for(timeout_ms);
    data["timeoutMs"] = json!(u64::try_from(limit.as_millis()).unwrap_or(u64::MAX));
    if let Some(diag) = diag() {
        diag.debug(SCOPE, "request", Some(data.clone()));
    }
    let words = dialog::words(&crate::page_crash::language(app));
    let checked = Ready::new(text, cwd).and_then(|ready| {
        let shown = shown(words.folder, cwd, text).map_err(|error| error.to_string())?;
        Ok((ready, shown))
    });
    let (ready, shown) = match checked {
        Ok(checked) => checked,
        Err(error) => {
            if let Some(diag) = diag() {
                diag.debug(SCOPE, "refused", Some(data));
            }
            return refused(&error);
        }
    };
    let cancel = listed.cancel.clone();
    let password = words.password;
    let ask = |question| dialog::open(app, words, shown, question);
    // Held until the run has ended, so that no dialog opens over this one's password window.
    let turn = dialog::agreed(ask, &cancel).await;
    let _listed = stoppable(listed);
    let started = Instant::now();
    let (ended, clipped) = match &turn {
        _ if cancel.is_cancelled() => (Ended::Stopped, Clipped::default()),
        Some(_) => ready.run(text, cwd, limit, &cancel, password).await,
        None => (Ended::Declined, Clipped::default()),
    };
    if let Some(result) = without_result(&ended) {
        if let Some(diag) = diag() {
            match ended {
                Ended::Stopped => diag.info(SCOPE, "stopped", Some(data)),
                Ended::Declined => diag.warn(SCOPE, "declined", Some(data)),
                _ => diag.error(SCOPE, "could not start the elevated shell", Some(data)),
            }
        }
        return result;
    }
    let code = match ended {
        Ended::Exit(code) => Some(code),
        _ => None,
    };
    let timed_out = code.is_none();
    let dur_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
    if let Some(diag) = diag() {
        let mut logged = data.clone();
        logged["durMs"] = json!(dur_ms);
        logged["exitCode"] = json!(code);
        if timed_out {
            diag.warn(SCOPE, "timed out", Some(logged));
        } else if code == Some(0) {
            logged["outputLen"] = json!(clipped.text.len());
            logged["truncated"] = json!(clipped.truncated);
            diag.info(SCOPE, "finished", Some(logged));
        } else {
            logged["truncated"] = json!(clipped.truncated);
            diag.warn(SCOPE, "finished with error", Some(logged));
        }
    }
    json!({
        "success": code == Some(0),
        "exitCode": code,
        "timedOut": timed_out,
        // Nothing here can end a command that has administrator rights on Windows.
        "left": timed_out && cfg!(windows),
        "elevated": true,
        "output": clipped.text,
        "truncated": clipped.truncated,
        "shell": if cfg!(windows) { "cmd" } else { "sh" },
        "durationMs": dur_ms,
    })
}

/// What the renderer and the model read of a run that has no exit code or output, and None for one that has.
fn without_result(ended: &Ended) -> Option<Value> {
    match ended {
        Ended::Exit(_) | Ended::TimedOut => None,
        Ended::Declined => Some(refused(SAID_NO)),
        Ended::Failed(error) => Some(refused(error)),
        // With an error and no exit code the window would call it a command that could not run.
        Ended::Stopped => Some(json!({
            "success": false,
            "cancelled": true,
            "exitCode": null,
            "output": "",
        })),
    }
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;

    use super::dialog::{Question, agreed};
    use super::*;

    /// The list and the turn to ask are the app's own, so the tests that use them take turns.
    static TURN: LazyLock<tokio::sync::Mutex<()>> = LazyLock::new(tokio::sync::Mutex::default);

    fn yes(question: Question) {
        question.yes();
    }

    #[tokio::test]
    async fn a_stop_does_not_wait_for_the_dialog_and_a_late_run_starts_nothing() {
        let _turn = TURN.lock().await;
        let cancel = CancelToken::new();
        let open = Cell::new(None);
        let stop = async {
            tokio::task::yield_now().await;
            cancel.cancel();
        };
        let ask = |question| open.set(Some(question));
        let (turn, ()) = tokio::join!(agreed(ask, &cancel), stop);
        assert!(turn.is_none());
        let question = open.take().expect("it asked");
        assert!(question.is_given_up());
        question.yes();
        assert!(agreed(yes, &CancelToken::new()).await.is_some());
    }

    #[tokio::test]
    async fn a_run_stopped_before_its_dialog_never_opens_one() {
        let _turn = TURN.lock().await;
        let listed = Listed::new("chat-admin-0");
        assert!(cancel("chat-admin-0"));
        let ask = |_| unreachable!("it asked");
        assert!(agreed(ask, &listed.cancel).await.is_none());
    }

    #[tokio::test(start_paused = true)]
    async fn a_second_dialog_waits_until_the_first_run_has_ended() {
        let _turn = TURN.lock().await;
        let cancel = CancelToken::new();
        let opened = Cell::new(false);
        let first = agreed(yes, &cancel).await.expect("agreed");
        let second = agreed(
            |question| {
                opened.set(true);
                question.yes();
            },
            &cancel,
        );
        tokio::pin!(second);
        let wait = tokio::time::timeout(Duration::from_secs(600), &mut second);
        assert!(wait.await.is_err() && !opened.get());
        drop(first);
        assert!(second.await.is_some());
    }

    #[tokio::test]
    async fn a_dialog_that_is_still_closing_keeps_the_next_one_away() {
        let _turn = TURN.lock().await;
        let (open, stopped) = (Cell::new(None), CancelToken::new());
        let stop = async {
            tokio::task::yield_now().await;
            stopped.cancel();
        };
        let ask = |question| open.set(Some(question));
        tokio::join!(agreed(ask, &stopped), stop);
        let cancel = CancelToken::new();
        let next = agreed(yes, &cancel);
        tokio::pin!(next);
        assert!(futures_util::poll!(&mut next).is_pending());
        drop(open.take());
        assert!(next.await.is_some());
    }

    #[tokio::test]
    async fn a_stop_reaches_a_run_that_waits_for_another() {
        let _turn = TURN.lock().await;
        let _first = agreed(yes, &CancelToken::new()).await.expect("agreed");
        let cancel = CancelToken::new();
        let stop = async {
            tokio::task::yield_now().await;
            cancel.cancel();
        };
        let ask = |_| unreachable!("it asked");
        let (turn, ()) = tokio::join!(agreed(ask, &cancel), stop);
        assert!(turn.is_none());
    }

    #[tokio::test]
    async fn only_a_yes_in_the_dialog_is_a_yes() {
        let _turn = TURN.lock().await;
        let cancel = CancelToken::new();
        assert!(agreed(yes, &cancel).await.is_some());
        assert!(agreed(drop, &cancel).await.is_none());
    }

    /// What Windows cannot run is refused before anybody is asked.
    #[cfg(windows)]
    #[test]
    fn a_command_on_two_lines_is_never_asked_about() {
        assert!(Ready::new("echo a\necho b", Path::new("C:\\")).is_err());
        assert!(Ready::new("echo a", Path::new("C:\\")).is_ok());
    }

    fn says_declined(ended: &Ended) -> bool {
        without_result(ended) == Some(refused("The user declined the administrator prompt."))
    }

    #[test]
    fn cancel_in_draggys_dialog_says_declined() {
        assert!(says_declined(&Ended::Declined));
        assert!(!says_declined(&Ended::Stopped));
    }

    /// The shape that the shared fixture "a command the user stopped says Stopped" reads in both loops.
    #[test]
    fn a_stopped_run_is_not_one_that_failed() {
        let result = without_result(&Ended::Stopped).expect("nothing to show");
        let stopped =
            json!({ "success": false, "cancelled": true, "exitCode": null, "output": "" });
        assert_eq!(result, stopped);
    }

    #[cfg(unix)]
    #[test]
    fn a_closed_password_window_says_declined() {
        assert!(says_declined(&RootEnded::Declined.into()));
        for other in [
            RootEnded::Failed("Not authorized".into()),
            RootEnded::Refused,
            RootEnded::Unknown(String::new()),
            RootEnded::TooLate,
        ] {
            assert!(!says_declined(&other.into()));
        }
    }

    /// KDE's password window ends this way when it is closed, so the chat must not call it a fault.
    #[cfg(unix)]
    #[test]
    fn a_refusal_says_that_nothing_ran_and_why_it_can_be() {
        let result = without_result(&RootEnded::Refused.into()).expect("nothing to show");
        assert_eq!(result, refused(REFUSED));
        assert!(REFUSED.contains("nothing ran") && REFUSED.contains("closed"));
    }

    #[cfg(windows)]
    #[test]
    fn no_in_the_uac_prompt_says_declined() {
        use windows::Win32::Foundation::{ERROR_CANCELLED, ERROR_FILE_NOT_FOUND};
        assert!(says_declined(&not_begun(
            &ERROR_CANCELLED.to_hresult().into()
        )));
        assert!(!says_declined(&not_begun(
            &ERROR_FILE_NOT_FOUND.to_hresult().into()
        )));
    }

    #[test]
    fn a_stop_says_yes_only_where_it_can_end_the_run() {
        let _turn = TURN.blocking_lock();
        let listed = Listed::new("chat-admin-3");
        let token = listed.cancel.clone();
        let _listed = stoppable(listed);
        assert_eq!(cancel("chat-admin-3"), cfg!(unix));
        assert_eq!(token.is_cancelled(), cfg!(unix));
    }

    #[test]
    fn a_stop_reaches_only_a_run_that_is_listed() {
        let _turn = TURN.blocking_lock();
        let listed = Listed::new("chat-admin-1");
        assert!(!cancel("chat-admin-2"));
        assert!(!listed.cancel.is_cancelled());
        assert!(cancel("chat-admin-1"));
        assert!(listed.cancel.is_cancelled());
        drop(listed);
        assert!(!cancel("chat-admin-1"));
    }

    #[test]
    fn every_run_stops_with_the_page_that_asked_for_it() {
        let _turn = TURN.blocking_lock();
        let runs = ["chat-admin-4", "chat-admin-5"].map(Listed::new);
        stop_all();
        assert!(runs.iter().all(|run| run.cancel.is_cancelled()));
    }
}
