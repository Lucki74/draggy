//! The tray icon, so routines keep a visible handle while the window is shut.

use serde_json::Value;
use tauri::menu::{Menu, MenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Manager, Wry};

const SHOW: &str = "tray-show";
const QUIT: &str = "tray-quit";

/// The menu's two lines, kept so their words can follow the app's language.
struct Lines {
    show: MenuItem<Wry>,
    quit: MenuItem<Wry>,
}

/// Show and Quit in the language of the saved settings, English without one.
fn words(raw_settings: Option<&str>) -> (&'static str, &'static str) {
    let settings: Value = raw_settings
        .and_then(|raw| serde_json::from_str(raw).ok())
        .unwrap_or_default();
    match settings["language"].as_str() {
        Some("fr") => ("Afficher Draggy", "Quitter"),
        Some("es") => ("Mostrar Draggy", "Salir"),
        Some("ru") => ("Показать Draggy", "Выйти"),
        _ => ("Show Draggy", "Quit"),
    }
}

/// Puts the menu in the language of settings that were just saved. Without a tray there is nothing to do.
pub fn follow_language(app: &AppHandle, raw_settings: &str) {
    let Some(lines) = app.try_state::<Lines>() else {
        return;
    };
    let (show, quit) = words(Some(raw_settings));
    let changed = lines
        .show
        .set_text(show)
        .and_then(|()| lines.quit.set_text(quit));
    if let Err(error) = changed
        && let Some(state) = app.try_state::<crate::AppState>()
    {
        let message = format!("tray menu kept its language: {error}");
        state.diag.warn("tray", &message, None);
    }
}

/// Adds the icon with Show Draggy and Quit. A failure only costs the tray, so it is logged and skipped.
pub fn install(app: &AppHandle) {
    if let Err(error) = build(app)
        && let Some(state) = app.try_state::<crate::AppState>()
    {
        state
            .diag
            .warn("tray", &format!("tray unavailable: {error}"), None);
    }
}

fn build(app: &AppHandle) -> tauri::Result<()> {
    let saved = app.try_state::<crate::AppState>().and_then(|state| {
        crate::theme::saved_settings(&state.storage.data_dir().join("draggy.db"))
    });
    let (show, quit) = words(saved.as_deref());
    let show = MenuItem::with_id(app, SHOW, show, true, None::<&str>)?;
    let quit = MenuItem::with_id(app, QUIT, quit, true, None::<&str>)?;
    let menu = Menu::with_items(app, &[&show, &quit])?;
    let mut builder = TrayIconBuilder::with_id("main")
        .tooltip("Draggy")
        .menu(&menu)
        .show_menu_on_left_click(false)
        .on_menu_event(|app, event| match event.id.as_ref() {
            SHOW => crate::focus_main_window(app),
            QUIT => crate::begin_quit(app),
            _ => {}
        })
        .on_tray_icon_event(|tray, event| {
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = event
            {
                crate::focus_main_window(tray.app_handle());
            }
        });
    if let Some(icon) = app.default_window_icon() {
        builder = builder.icon(icon.clone());
    }
    builder.build(app)?;
    app.manage(Lines { show, quit });
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_menu_is_in_the_saved_language() {
        let said = |language: &str| words(Some(&format!(r#"{{"language":"{language}"}}"#)));
        assert_eq!(said("en"), ("Show Draggy", "Quit"));
        assert_eq!(said("fr"), ("Afficher Draggy", "Quitter"));
        assert_eq!(said("es"), ("Mostrar Draggy", "Salir"));
        assert_eq!(said("ru"), ("Показать Draggy", "Выйти"));
    }

    #[test]
    fn the_menu_is_english_without_a_language_it_knows() {
        for raw in [
            None,
            Some(""),
            Some("{not json"),
            Some("{}"),
            Some(r#"{"language":"de"}"#),
        ] {
            assert_eq!(words(raw), ("Show Draggy", "Quit"));
        }
    }
}
