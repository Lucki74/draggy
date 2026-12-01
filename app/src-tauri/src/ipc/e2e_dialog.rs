//! Lets the e2e suite answer native Open folder and Save dialogs, which a CDP session cannot reach.
//! Debug builds only: tests/e2e_hook.rs fails if this reaches a release build.

use std::path::PathBuf;

/// The path a native dialog should return without opening, from `DRAGGY_E2E_DIALOG`.
#[cfg(debug_assertions)]
pub(crate) fn answer() -> Option<PathBuf> {
    std::env::var_os("DRAGGY_E2E_DIALOG")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
}

#[cfg(not(debug_assertions))]
pub(crate) fn answer() -> Option<PathBuf> {
    None
}
