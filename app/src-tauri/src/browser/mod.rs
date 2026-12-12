//! Browser pane support: key parsing, the URL policy, pane geometry and tabs, and the CDP layer that
//! the pane's page answers to. The child webviews are created in `ipc::browser`.
//! On macOS and Linux the agent drives a pinned Chrome for Testing instead (`chrome_session`).

use std::path::Path;

pub mod act;
pub mod adblock;
pub mod cdp;
#[cfg(windows)]
pub mod cdp_webview2;
pub mod cdp_ws;
pub mod chrome_install;
pub mod chrome_pin;
#[cfg(not(windows))]
pub mod chrome_session;
pub mod dialogs;
pub mod elements;
pub mod input_watch;
pub mod keys;
pub mod observe;
pub mod overlay;
pub mod pages;
pub mod pane;
pub mod policy;
pub mod safety;
pub mod scriptlets;
pub mod session_state;
pub mod trace;

/// True where the agent's browser tools have a driver: WebView2 on Windows, an installed Chrome for
/// Testing elsewhere.
pub fn driver_available(data_dir: &Path) -> bool {
    cfg!(windows) || chrome_install::installed_binary(data_dir).is_some()
}

/// True where the agent's browser tools are offered: Windows, and wherever Chrome for Testing is pinned. A tool
/// call before setup fails at once and asks the Browser pane to offer the download.
pub fn driver_offered() -> bool {
    cfg!(windows)
        || chrome_pin::current_platform_key()
            .is_some_and(|key| chrome_pin::pinned_for(key).is_some())
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_driver_is_there_on_windows_or_once_chrome_is_set_up() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(super::driver_available(dir.path()), cfg!(windows));
    }

    #[test]
    fn the_tools_are_offered_before_chrome_is_set_up() {
        let pinned = super::chrome_pin::current_platform_key().is_some();
        assert_eq!(super::driver_offered(), cfg!(windows) || pinned);
    }
}
