//! The reload key while a page in the Browser pane has the keys, where Draggy's own page hears nothing.
//! macOS catches it with a menu item, Linux on the page's widget. On Windows WebView2 reloads the page itself.

use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

use tauri::menu::{Menu, MenuItem, PredefinedMenuItem, Submenu};
use tauri::{AppHandle, Emitter, Manager};

use crate::ipc::browser;

const MENU_ID: &str = "reload";
/// A held key repeats faster than this, so one press reloads once however long it is held.
const HELD: Duration = Duration::from_millis(700);

/// Tauri's own menu with Reload in View. Installed on macOS only.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub(crate) fn menu(app: &AppHandle) -> tauri::Result<Menu<tauri::Wry>> {
    let menu = Menu::default(app)?;
    let reload = MenuItem::with_id(app, MENU_ID, "Reload", true, Some("CmdOrCtrl+R"))?;
    let view = menu.items()?.into_iter().find_map(|item| {
        let submenu = item.as_submenu()?;
        (submenu.text().ok()? == "View").then(|| submenu.clone())
    });
    match view {
        Some(view) => view.prepend_items(&[&reload, &PredefinedMenuItem::separator(app)?])?,
        None => menu.append(&Submenu::with_items(app, "View", true, &[&reload])?)?,
    }
    Ok(menu)
}

/// The menu's Reload, clicked or pressed.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub(crate) fn on_menu(app: &AppHandle, id: &str) {
    if id != MENU_ID {
        return;
    }
    let focused = app
        .windows()
        .into_values()
        .find(|window| window.is_focused().unwrap_or(false));
    let popout = focused.and_then(|window| browser::popout_page_in(window.label()));
    pressed(app, popout.as_deref());
}

/// Reloads the popout's page, or lets the main window decide between its pane's page and itself.
#[cfg_attr(windows, allow(dead_code))]
fn pressed(app: &AppHandle, popout_page: Option<&str>) {
    static LAST: Mutex<Option<Instant>> = Mutex::new(None);
    let now = Instant::now();
    let before = LAST
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .replace(now);
    if is_held(before, now) {
        return;
    }
    match popout_page {
        Some(page) => browser::reload_page(app, page),
        None => {
            if let Err(error) = app.emit_to("main", "app:reload-key", ()) {
                app.state::<crate::AppState>().diag.warn(
                    "window",
                    "the reload key did not reach the window",
                    Some(serde_json::json!({ "error": error.to_string() })),
                );
            }
        }
    }
}

fn is_held(before: Option<Instant>, now: Instant) -> bool {
    before.is_some_and(|before| now.duration_since(before) < HELD)
}

/// Ctrl+R and F5 on a pane's page. WebKitGTK gives neither a meaning of its own, but a page may, so it is taken first.
#[cfg(target_os = "linux")]
pub(crate) fn watch(page: &tauri::Webview) {
    use gtk::prelude::WidgetExt;

    let app = page.app_handle().clone();
    let label = page.label().to_owned();
    let watched = page.with_webview(move |platform| {
        platform.inner().connect_key_press_event(move |_, event| {
            if !is_reload(event.keyval(), event.state()) {
                return gtk::glib::Propagation::Proceed;
            }
            pressed(&app, browser::popout_bar_of(&label).map(|_| label.as_str()));
            gtk::glib::Propagation::Stop
        });
    });
    if let Err(error) = watched {
        page.app_handle().state::<crate::AppState>().diag.warn(
            "window",
            "the page's reload key is not watched",
            Some(serde_json::json!({ "error": error.to_string() })),
        );
    }
}

#[cfg(target_os = "linux")]
fn is_reload(key: gtk::gdk::keys::Key, held: gtk::gdk::ModifierType) -> bool {
    use gtk::gdk::ModifierType;
    use gtk::gdk::keys::constants::{F5, R, r};

    if held.intersects(ModifierType::MOD1_MASK | ModifierType::SUPER_MASK) {
        return false;
    }
    key == F5 || (held.contains(ModifierType::CONTROL_MASK) && (key == r || key == R))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_held_key_reloads_once() {
        let first = Instant::now();
        assert!(!is_held(None, first));
        assert!(is_held(Some(first), first + Duration::from_millis(30)));
        assert!(is_held(Some(first), first + Duration::from_millis(500)));
        assert!(!is_held(Some(first), first + HELD));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn ctrl_r_and_f5_reload_and_neighbours_do_not() {
        use gtk::gdk::ModifierType;
        use gtk::gdk::keys::constants::{F5, F6, R, r};

        let (none, control) = (ModifierType::empty(), ModifierType::CONTROL_MASK);
        assert!(is_reload(F5, none));
        assert!(is_reload(r, control));
        assert!(is_reload(R, control | ModifierType::LOCK_MASK));
        assert!(!is_reload(r, none));
        assert!(!is_reload(F6, none));
        assert!(!is_reload(r, control | ModifierType::MOD1_MASK));
    }
}
