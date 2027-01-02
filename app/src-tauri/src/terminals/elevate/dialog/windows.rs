//! The dialog as a task dialog that Draggy's window owns. It has a thread of its own, because Tauri holds back every
//! event for the page while a dialog runs on the main thread, and then Stop would not arrive.

use tauri::{AppHandle, Manager};
use windows::Win32::Foundation::{HWND, LPARAM, S_OK, WPARAM};
use windows::Win32::UI::Controls::{
    TASKDIALOG_BUTTON, TASKDIALOG_NOTIFICATIONS, TASKDIALOGCONFIG, TASKDIALOGCONFIG_0,
    TD_WARNING_ICON, TDF_ALLOW_DIALOG_CANCELLATION, TDF_CALLBACK_TIMER, TDM_CLICK_BUTTON,
    TDN_TIMER, TaskDialogIndirect,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{EnableWindow, IsWindowEnabled};
use windows::Win32::UI::WindowsAndMessaging::{IDCANCEL, SendMessageW};
use windows::core::{HRESULT, HSTRING, PCWSTR, w};

use draggy_tools::elevated_dialog::widest;

use super::{Question, Words};

const RUN: i32 = 1_000;

/// The dialog's width in its own units: for everything beside the text, for each column of it, and at the least.
/// 5.5 units are 0.8 em in the system's font. Without a width Windows cuts a long word and ends it in dots.
const BESIDE: f32 = 50.0;
const COLUMN: f32 = 5.5;
const NARROWEST: f32 = 240.0;

pub fn open(app: &AppHandle, words: Words, text: String, question: Question) {
    let window = app.get_webview_window("main");
    // A dialog that could not open drops the question, which is a no.
    let _ = std::thread::Builder::new()
        .name("administrator dialog".to_owned())
        .spawn(move || {
            let Some(parent) = window.and_then(|window| window.hwnd().ok()) else {
                return;
            };
            if pressed_run(HWND(parent.0), &words, &text, &question) {
                question.yes();
            }
        });
}

/// What the dialog's callback needs.
struct Watched<'a> {
    parent: HWND,
    question: &'a Question,
}

/// Shows the dialog until it is answered. Everything but its Run button is a no, and so is a dialog that failed.
fn pressed_run(parent: HWND, words: &Words, text: &str, question: &Question) -> bool {
    let (ask, text) = (HSTRING::from(words.question), HSTRING::from(text));
    let (run, cancel) = (HSTRING::from(words.run), HSTRING::from(words.cancel));
    let button = |id, text: &HSTRING| TASKDIALOG_BUTTON {
        nButtonID: id,
        pszButtonText: PCWSTR(text.as_ptr()),
    };
    let buttons = [button(RUN, &run), button(IDCANCEL.0, &cancel)];
    let columns = widest(&text.to_string_lossy()) as f32;
    let watched = Watched { parent, question };
    let config = TASKDIALOGCONFIG {
        cbSize: size_of::<TASKDIALOGCONFIG>() as u32,
        hwndParent: parent,
        dwFlags: TDF_ALLOW_DIALOG_CANCELLATION | TDF_CALLBACK_TIMER,
        pszWindowTitle: w!("Draggy"),
        Anonymous1: TASKDIALOGCONFIG_0 {
            pszMainIcon: TD_WARNING_ICON,
        },
        pszMainInstruction: PCWSTR(ask.as_ptr()),
        pszContent: PCWSTR(text.as_ptr()),
        cButtons: buttons.len() as u32,
        pButtons: buttons.as_ptr(),
        // It can open while the user types in the chat, so Enter and the space bar must not press Run.
        nDefaultButton: IDCANCEL.0,
        pfCallback: Some(watch),
        lpCallbackData: (&raw const watched) as isize,
        cxWidth: (BESIDE + COLUMN * columns).max(NARROWEST) as u32,
        ..Default::default()
    };
    let mut pressed = 0;
    // SAFETY: `config` and all it points to live until the call returns, and the callback runs only during it.
    let shown =
        unsafe { TaskDialogIndirect(&raw const config, Some(&raw mut pressed), None, None) };
    shown.is_ok() && pressed == RUN
}

/// Runs about five times a second while the dialog is open. Presses Cancel once the run was stopped, and gives Draggy's
/// window its clicks back, which the dialog takes from it, so that Stop can be pressed.
unsafe extern "system" fn watch(
    dialog: HWND,
    event: TASKDIALOG_NOTIFICATIONS,
    _: WPARAM,
    _: LPARAM,
    watched: isize,
) -> HRESULT {
    if event == TDN_TIMER {
        // SAFETY: `pressed_run` passes its own `Watched`, which outlives the dialog, and both windows are only named.
        unsafe {
            let watched = &*(watched as *const Watched);
            if watched.question.is_given_up() {
                let cancel = WPARAM(IDCANCEL.0 as usize);
                SendMessageW(dialog, TDM_CLICK_BUTTON.0 as u32, Some(cancel), None);
            } else if !IsWindowEnabled(watched.parent).as_bool() {
                let _ = EnableWindow(watched.parent, true);
            }
        }
    }
    S_OK
}
