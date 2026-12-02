//! Where Draggy keeps its data, the folder the app and the CLI share.

use std::ffi::OsString;
use std::path::PathBuf;

/// The folder name Electron-era installs used under `%APPDATA%`.
const APP_FOLDER: &str = "Draggy";

/// `%APPDATA%\Draggy`. On Windows a missing `APPDATA` is an error: guessing another folder would start a
/// fresh, empty profile beside the real one.
pub fn data_dir(appdata: Option<OsString>) -> Result<PathBuf, String> {
    let base = appdata
        .filter(|value| !value.is_empty())
        .or_else(default_base)
        .ok_or_else(|| "APPDATA is not set".to_owned())?;
    Ok(PathBuf::from(base).join(APP_FOLDER))
}

#[cfg(windows)]
fn default_base() -> Option<OsString> {
    None
}

/// `$XDG_DATA_HOME`, or `~/.local/share` when it is unset.
#[cfg(all(unix, not(target_os = "macos")))]
fn default_base() -> Option<OsString> {
    if let Some(data) = std::env::var_os("XDG_DATA_HOME").filter(|value| !value.is_empty()) {
        return Some(data);
    }
    let home = std::env::var_os("HOME").filter(|value| !value.is_empty())?;
    Some(PathBuf::from(home).join(".local/share").into_os_string())
}

/// `~/Library/Application Support`, where the macOS app already keeps its models and settings.
#[cfg(target_os = "macos")]
fn default_base() -> Option<OsString> {
    let home = std::env::var_os("HOME").filter(|value| !value.is_empty())?;
    Some(
        PathBuf::from(home)
            .join("Library/Application Support")
            .into_os_string(),
    )
}
