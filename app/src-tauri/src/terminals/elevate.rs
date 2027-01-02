//! One command as administrator. Draggy shows the whole command first, and then the system asks in its own way: UAC on
//! Windows, polkit on Linux, the password window on macOS.

use std::collections::HashMap;
use std::path::Path;
use std::sync::{LazyLock, Mutex, PoisonError};
use std::time::{Duration, Instant};

#[cfg(windows)]
use draggy_tools::elevated::{OutputPipe, cmd_args, cmd_path};
use draggy_tools::elevated_dialog::{Shown, shown};
#[cfg(unix)]
use draggy_tools::elevated_unix::{RootEnded, RootPrompt, run_as_root};
use draggy_tools::shell::{Clipped, timeout_for};
use draggy_tools::spawn::CancelToken;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tauri::AppHandle;
#[cfg(not(target_os = "linux"))]
use tauri_plugin_dialog::{DialogExt, MessageDialogButtons, MessageDialogKind};
use tokio::sync::oneshot;

use super::diag;

const SCOPE: &str = "proc.elevate";
const NOT_STARTED: &str = "The administrator run could not start.";
const SAID_NO: &str = "The user declined the administrator prompt.";
#[cfg(unix)]
const UNAVAILABLE: &str = "This computer has no way to ask for administrator rights.";

/// The exit code Windows gives when the UAC prompt is declined.
pub const DECLINED: i64 = 1223;

/// The runs a stop can reach, by the id of their row.
static RUNNING: LazyLock<Mutex<HashMap<String, CancelToken>>> = LazyLock::new(Mutex::default);

/// Held while a dialog is open, so that no second one opens over it just as the user presses Run.
static ASKING: LazyLock<tokio::sync::Mutex<()>> = LazyLock::new(tokio::sync::Mutex::default);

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

/// The dialog's question, its label for the folder, and its two buttons.
fn confirm_text(language: &str) -> [&'static str; 4] {
    match language {
        "fr" => [
            "Exécuter cette commande en tant qu'administrateur ? Le système vous demandera ensuite de confirmer.",
            "Dossier :",
            "Exécuter",
            "Annuler",
        ],
        "es" => [
            "¿Ejecutar este comando como administrador? Después el sistema te pedirá que lo confirmes.",
            "Carpeta:",
            "Ejecutar",
            "Cancelar",
        ],
        "ru" => [
            "Выполнить эту команду от имени администратора? Затем система попросит вас подтвердить это.",
            "Папка:",
            "Выполнить",
            "Отмена",
        ],
        _ => [
            "Run this command as administrator? The system will then ask you to confirm.",
            "Folder:",
            "Run",
            "Cancel",
        ],
    }
}

/// Opens the dialog, which hands its answer to the receiver. The page has no part in it, so nothing drawn there can
/// change what is shown. The folder comes first, where no line of the command can pass for it.
fn ask(app: &AppHandle, shown: &Shown) -> oneshot::Receiver<bool> {
    let [question, folder, run, stop] = confirm_text(&crate::page_crash::language(app));
    let (answer, answered) = oneshot::channel();
    let text = format!(
        "{question}\n\n{folder} {}\n\n{}",
        shown.folder, shown.command
    );
    open(app, text, run, stop, answer);
    answered
}

#[cfg(not(target_os = "linux"))]
fn open(app: &AppHandle, text: String, run: &str, stop: &str, answer: oneshot::Sender<bool>) {
    app.dialog()
        .message(text)
        .title("Draggy")
        .kind(MessageDialogKind::Warning)
        .buttons(MessageDialogButtons::OkCancelCustom(
            run.to_owned(),
            stop.to_owned(),
        ))
        .show(move |yes| {
            let _ = answer.send(yes);
        });
}

/// The plugin's dialog takes every click from Draggy's window on Linux, so Stop could not be pressed. This one leaves
/// them alone, stays above that window, and closes when nobody waits for its answer any more.
#[cfg(target_os = "linux")]
fn open(
    app: &AppHandle,
    text: String,
    run: &'static str,
    stop: &'static str,
    mut answer: oneshot::Sender<bool>,
) {
    use gtk::prelude::*;
    use tauri::Manager;

    let window = app.get_webview_window("main");
    // A dialog that could not open drops `answer`, which is a no.
    let _ = app.run_on_main_thread(move || {
        let parent = window.and_then(|window| window.gtk_window().ok());
        let dialog = message(parent.as_ref(), &text);
        dialog.add_button(run, gtk::ResponseType::Ok);
        let no = dialog.add_button(stop, gtk::ResponseType::Cancel);
        // It can open while the user types in the chat, so Enter and the space bar must not press Run.
        dialog.set_default_response(gtk::ResponseType::Cancel);
        no.grab_focus();
        gtk::glib::MainContext::default().spawn_local(async move {
            let yes = tokio::select! {
                biased;
                () = answer.closed() => false,
                pressed = dialog.run_future() => pressed == gtk::ResponseType::Ok,
            };
            let _ = answer.send(yes);
            // SAFETY: nothing uses the dialog after this.
            unsafe { dialog.destroy() };
        });
    });
}

/// The dialog without its buttons. A word longer than a row goes on in the next one, where GTK would make the dialog
/// wider than the screen.
#[cfg(target_os = "linux")]
fn message(parent: Option<&gtk::ApplicationWindow>, text: &str) -> gtk::MessageDialog {
    use gtk::prelude::*;

    let dialog = gtk::MessageDialog::new(
        parent,
        gtk::DialogFlags::empty(),
        gtk::MessageType::Warning,
        gtk::ButtonsType::None,
        "Draggy",
    );
    dialog.set_title("Draggy");
    dialog.set_secondary_text(Some(text));
    let area = dialog.message_area().downcast::<gtk::Container>();
    for child in area.iter().flat_map(ContainerExt::children) {
        if let Ok(label) = child.downcast::<gtk::Label>() {
            label.set_line_wrap_mode(gtk::pango::WrapMode::WordChar);
        }
    }
    dialog
}

/// The answer to the dialog that `ask` opens once no other is open, or no once the run is stopped: a later Run then has
/// nobody to tell. No answer at all is a no.
async fn agreed(ask: impl FnOnce() -> oneshot::Receiver<bool>, cancel: &CancelToken) -> bool {
    let answered = async {
        let _only = ASKING.lock().await;
        ask().await.unwrap_or(false)
    };
    tokio::select! {
        biased;
        () = cancel.cancelled() => false,
        yes = answered => yes,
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

/// Runs `command` through an elevated cmd. The error is one for the user, and then nothing ran.
#[cfg(windows)]
async fn run_command(
    command: &str,
    cwd: &Path,
    limit: Duration,
    _cancel: &CancelToken,
) -> Result<(Ended, Clipped), String> {
    let pipe = OutputPipe::open(&token()?).map_err(|_| NOT_STARTED.to_owned())?;
    let cmd = cmd_path();
    let args = cmd_args(&cmd, cwd, command, pipe.name()).map_err(|error| error.to_string())?;
    let program = cmd.display().to_string();
    let run = tokio::task::spawn_blocking(move || elevate_and_wait(&program, &args, limit));
    let (ended, output) = pipe.collect(run).await;
    let ended = ended.unwrap_or_else(|error| Ended::Failed(error.to_string()));
    Ok((ended, output))
}

/// Runs `command` as root through the system's password prompt.
#[cfg(unix)]
async fn run_command(
    command: &str,
    cwd: &Path,
    limit: Duration,
    cancel: &CancelToken,
) -> Result<(Ended, Clipped), String> {
    let prompt = RootPrompt::find().ok_or_else(|| UNAVAILABLE.to_owned())?;
    let (ended, output) = run_as_root(prompt, &token()?, cwd, command, limit, cancel).await;
    Ok((ended.into(), output))
}

#[cfg(unix)]
impl From<RootEnded> for Ended {
    fn from(ended: RootEnded) -> Self {
        match ended {
            RootEnded::Exit(code) => Self::Exit(i64::from(code)),
            RootEnded::Declined => Self::Declined,
            RootEnded::TimedOut => Self::TimedOut,
            RootEnded::Stopped => Self::Stopped,
            RootEnded::Failed(why) => {
                Self::Failed(format!("{NOT_STARTED} {why}").trim().to_owned())
            }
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
    #[cfg(unix)]
    if !available() {
        if let Some(diag) = diag() {
            diag.debug(SCOPE, "refused", Some(json!({ "reason": "no-prompt" })));
        }
        return refused(UNAVAILABLE);
    }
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
    let shown = match shown(cwd, text) {
        Ok(shown) => shown,
        Err(error) => return refused(&error.to_string()),
    };
    let cancel = listed.cancel.clone();
    let agreed = agreed(|| ask(app, &shown), &cancel).await;
    let _listed = stoppable(listed);
    let started = Instant::now();
    let ran = if cancel.is_cancelled() {
        Ok((Ended::Stopped, Clipped::default()))
    } else if agreed {
        run_command(text, cwd, limit, &cancel).await
    } else {
        Ok((Ended::Declined, Clipped::default()))
    };
    let (ended, clipped) = match ran {
        Ok(ran) => ran,
        Err(error) => return refused(&error),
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
        Ended::Stopped => Some(json!({
            "success": false,
            "cancelled": true,
            "error": "The command was cancelled.",
        })),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The list and the turn to ask are the app's own, so the tests that use them take turns.
    static TURN: LazyLock<tokio::sync::Mutex<()>> = LazyLock::new(tokio::sync::Mutex::default);

    #[tokio::test]
    async fn a_stop_does_not_wait_for_the_dialog_and_a_late_run_starts_nothing() {
        let _turn = TURN.lock().await;
        let cancel = CancelToken::new();
        let (dialog, answered) = oneshot::channel();
        let stop = async {
            tokio::task::yield_now().await;
            cancel.cancel();
        };
        let (yes, ()) = tokio::join!(agreed(|| answered, &cancel), stop);
        assert!(!yes);
        assert_eq!(dialog.send(true), Err(true));
    }

    #[tokio::test]
    async fn a_run_stopped_before_its_dialog_never_opens_one() {
        let _turn = TURN.lock().await;
        let listed = Listed::new("chat-admin-0");
        assert!(cancel("chat-admin-0"));
        assert!(!agreed(|| unreachable!("it asked"), &listed.cancel).await);
    }

    #[tokio::test]
    async fn a_second_dialog_waits_until_the_first_is_answered() {
        let _turn = TURN.lock().await;
        let cancel = CancelToken::new();
        let opened = std::cell::Cell::new(false);
        let (first, first_answer) = oneshot::channel();
        let (second, second_answer) = oneshot::channel();
        let ask_second = || {
            opened.set(true);
            second_answer
        };
        let user = async {
            tokio::task::yield_now().await;
            assert!(!opened.get());
            first.send(false).expect("still asked");
            second.send(true).expect("still waits");
        };
        let answers = tokio::join!(
            agreed(|| first_answer, &cancel),
            agreed(ask_second, &cancel),
            user
        );
        assert_eq!(answers, (false, true, ()));
        assert!(opened.get());
    }

    #[tokio::test]
    async fn only_a_yes_in_the_dialog_is_a_yes() {
        let _turn = TURN.lock().await;
        let cancel = CancelToken::new();
        for (answer, expected) in [(Some(true), true), (Some(false), false), (None, false)] {
            let (dialog, answered) = oneshot::channel();
            if let Some(answer) = answer {
                dialog.send(answer).expect("still asked");
            } else {
                drop(dialog);
            }
            assert_eq!(agreed(|| answered, &cancel).await, expected);
        }
    }

    #[cfg(target_os = "linux")]
    #[test]
    #[ignore = "needs a display"]
    fn a_command_without_spaces_does_not_widen_the_dialog() {
        use gtk::prelude::*;

        gtk::init().expect("a display");
        let width = |text: &str| message(None, text).preferred_width().1;
        let words = width(&"word ".repeat(340));
        assert!(width(&"x".repeat(1_700)) <= words * 11 / 10);
    }

    fn says_declined(ended: &Ended) -> bool {
        without_result(ended) == Some(refused("The user declined the administrator prompt."))
    }

    #[test]
    fn cancel_in_draggys_dialog_says_declined() {
        assert!(says_declined(&Ended::Declined));
        assert!(!says_declined(&Ended::Stopped));
    }

    #[cfg(unix)]
    #[test]
    fn a_closed_password_window_says_declined() {
        assert!(says_declined(&RootEnded::Declined.into()));
        assert!(!says_declined(
            &RootEnded::Failed("Not authorized".into()).into()
        ));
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
