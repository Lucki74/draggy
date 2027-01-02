//! Keeps Windows' menu mode shut. A lone Alt or F10 starts it, there is no menu bar to show,
//! and the page stands still until the next key.

use tauri::Window;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::UI::Shell::{DefSubclassProc, SetWindowSubclass};
use windows::Win32::UI::WindowsAndMessaging::{SC_KEYMENU, WM_SYSCOMMAND};

pub(crate) fn keep_shut(window: &Window) {
    let target = window.clone();
    let _ = window.run_on_main_thread(move || {
        if let Ok(hwnd) = target.hwnd() {
            let _ = unsafe { SetWindowSubclass(hwnd, Some(messages), 0, 0) };
        }
    });
}

unsafe extern "system" fn messages(
    window: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    _: usize,
    _: usize,
) -> LRESULT {
    if starts_menu_mode(message, wparam, lparam) {
        return LRESULT(0);
    }
    unsafe { DefSubclassProc(window, message, wparam, lparam) }
}

/// With Alt and another key, `lparam` is that key's character: Alt+Space still opens the window's menu.
fn starts_menu_mode(message: u32, wparam: WPARAM, lparam: LPARAM) -> bool {
    // Windows uses the lowest four bits of the command for itself.
    message == WM_SYSCOMMAND && wparam.0 & 0xFFF0 == SC_KEYMENU as usize && lparam.0 == 0
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::UI::WindowsAndMessaging::{SC_CLOSE, WM_SYSKEYUP};

    fn stopped(message: u32, command: u32, key: u8) -> bool {
        starts_menu_mode(message, WPARAM(command as usize), LPARAM(key.into()))
    }

    #[test]
    fn only_alt_or_f10_alone_is_stopped() {
        assert!(stopped(WM_SYSCOMMAND, SC_KEYMENU, 0));
        assert!(stopped(WM_SYSCOMMAND, SC_KEYMENU | 2, 0));
        assert!(!stopped(WM_SYSCOMMAND, SC_KEYMENU, b' '));
        assert!(!stopped(WM_SYSCOMMAND, SC_KEYMENU, b'k'));
        assert!(!stopped(WM_SYSCOMMAND, SC_CLOSE, 0));
        assert!(!stopped(WM_SYSKEYUP, SC_KEYMENU, 0));
    }
}
