//! Browser pane support: key parsing, the URL policy, pane geometry and tabs, and the CDP layer that
//! the pane's page answers to. The child webviews are created in `ipc::browser`.

pub mod act;
pub mod adblock;
pub mod cdp;
#[cfg(windows)]
pub mod cdp_webview2;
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
pub mod trace;

/// True where the browser pane has a driver. Only WebView2 has one until the cross-platform driver lands.
pub const fn driver_available() -> bool {
    cfg!(windows)
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_driver_is_there_on_windows_only() {
        assert_eq!(super::driver_available(), cfg!(windows));
    }
}
