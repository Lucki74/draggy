// A console window behind the release build would just be noise.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() -> std::process::ExitCode {
    #[cfg(windows)]
    if let Some(code) = draggy_win::cli_path::from_args() {
        return code;
    }
    // Linux AppImage: `~/.local/bin/draggy` is a symlink to `$APPIMAGE`, which `AppRun` serves
    // by re-execing the Tauri binary. When that re-exec's ARGV0 was `draggy`, hand off to the
    // real CLI next to us so no GUI window opens.
    #[cfg(unix)]
    if let Some(code) = draggy_win::appimage::dispatch_cli() {
        return code;
    }
    draggy_win::run();
    std::process::ExitCode::SUCCESS
}
