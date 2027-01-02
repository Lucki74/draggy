//! Browser pane support: key parsing, the URL policy, pane geometry and tabs, and the CDP layer that
//! the pane's page answers to. The child webviews are created in `ipc::browser`.
//! On macOS and Linux the agent drives a pinned Chrome for Testing instead (`chrome_session`).

pub mod act;
pub mod adblock;
pub mod cdp;
#[cfg(windows)]
pub mod cdp_webview2;
pub mod cdp_ws;
pub mod chrome_install;
pub mod chrome_pin;
pub mod chrome_sandbox;
#[cfg(not(windows))]
pub mod chrome_session;
pub mod content_rules;
pub mod dialogs;
pub mod elements;
pub mod filter_lists;
pub mod guard;
pub mod input_watch;
pub mod keys;
#[cfg(target_os = "linux")]
pub mod load_errors;
#[cfg(target_os = "macos")]
pub mod load_watch;
pub mod observe;
pub mod overlay;
#[cfg(any(not(windows), test))]
pub mod page_load;
pub mod pages;
pub mod pane;
pub mod policy;
pub mod running_steps;
pub mod safety;
pub mod scriptlets;
pub mod session_state;
pub mod site_hides;
pub mod trace;
