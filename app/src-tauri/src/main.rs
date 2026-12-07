// A console window behind the release build would just be noise.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::process::ExitCode;

fn main() -> ExitCode {
    // The installer's Path step and the AppImage started as `draggy` finish before any window exists.
    #[cfg(windows)]
    if let Some(code) = draggy_win::cli_path::run(&std::env::args_os().skip(1).collect::<Vec<_>>())
    {
        return ExitCode::from(code);
    }
    #[cfg(target_os = "linux")]
    if let Some(code) = draggy_win::appimage::run_cli() {
        return code;
    }
    draggy_win::run();
    ExitCode::SUCCESS
}
