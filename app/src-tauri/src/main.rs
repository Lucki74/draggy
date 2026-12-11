// A console window behind the release build would just be noise.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::process::ExitCode;

fn main() -> ExitCode {
    // The AppImage started as `draggy` finishes before any window exists.
    #[cfg(target_os = "linux")]
    if let Some(code) = draggy_win::appimage::run_cli() {
        return code;
    }
    draggy_win::run();
    ExitCode::SUCCESS
}
