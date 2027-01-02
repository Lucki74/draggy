//! The main window's page process can end on its own: a WebKit crash, or the system killing it. No
//! platform recovers by itself, so the window would keep its last frame. This reloads the page once,
//! and when that does not hold, offers a restart instead of reloading forever.

use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

use serde_json::json;
use tauri::{AppHandle, Manager};
use tauri_plugin_dialog::{DialogExt, MessageDialogButtons, MessageDialogKind};

use crate::AppState;

/// A second end this soon after the first means the reload brings the crash straight back.
const REPEAT: Duration = Duration::from_secs(60);

static LAST_END: Mutex<Option<Instant>> = Mutex::new(None);

fn reloads(last_end: Option<Instant>, now: Instant) -> bool {
    last_end.is_none_or(|last| now.duration_since(last) >= REPEAT)
}

/// Runs on the main thread when the main window's page process has ended. `reloadable` is false when
/// the whole web view went with it.
pub(crate) fn ended(app: &AppHandle, reason: &str, reloadable: bool) {
    let now = Instant::now();
    let reload = reloadable && {
        let mut last = LAST_END.lock().unwrap_or_else(PoisonError::into_inner);
        let first = reloads(*last, now);
        *last = Some(now);
        first
    };
    if let Some(state) = app.try_state::<AppState>() {
        let data = json!({ "reason": reason, "reload": reload });
        state
            .diag
            .warn("window", "the page process ended", Some(data));
    }
    // The turn that ran them died with the page; detached tasks are not in this list and keep going.
    crate::terminals::commands::stop_all();
    crate::terminals::elevate::stop_all();
    crate::terminals::vm::cancel_all();
    match app.get_webview_window("main") {
        Some(window) if reload => {
            if let Err(error) = window.reload() {
                if let Some(state) = app.try_state::<AppState>() {
                    let data = json!({ "error": error.to_string() });
                    state
                        .diag
                        .error("window", "the page could not be reloaded", Some(data));
                }
                offer_restart(app);
            }
        }
        _ => offer_restart(app),
    }
}

/// The language of the saved settings, for a dialog that the page cannot draw.
pub(crate) fn language(app: &AppHandle) -> String {
    let saved = app.try_state::<AppState>().and_then(|state| {
        let raw = crate::theme::saved_settings(&state.storage.data_dir().join("draggy.db"))?;
        let settings: serde_json::Value = serde_json::from_str(&raw).ok()?;
        settings.get("language")?.as_str().map(str::to_owned)
    });
    saved.unwrap_or_else(|| "en".to_owned())
}

fn offer_restart(app: &AppHandle) {
    let (body, restart, quit) = restart_text(&language(app));
    let app = app.clone();
    app.dialog()
        .message(body)
        .title("Draggy")
        .kind(MessageDialogKind::Error)
        .buttons(MessageDialogButtons::OkCancelCustom(
            restart.to_owned(),
            quit.to_owned(),
        ))
        .show(move |restart| {
            if restart {
                app.restart();
            } else {
                app.exit(0);
            }
        });
}

fn restart_text(language: &str) -> (&'static str, &'static str, &'static str) {
    match language {
        "fr" => (
            "Le contenu de la fenêtre s'est arrêté et n'a pas pu être rechargé. Redémarrez Draggy pour le retrouver.",
            "Redémarrer Draggy",
            "Quitter",
        ),
        "es" => (
            "El contenido de la ventana se detuvo y no se pudo recargar. Reinicia Draggy para recuperarlo.",
            "Reiniciar Draggy",
            "Salir",
        ),
        "ru" => (
            "Содержимое окна перестало работать, и его не удалось перезагрузить. Перезапустите Draggy, чтобы вернуть его.",
            "Перезапустить Draggy",
            "Выйти",
        ),
        _ => (
            "The window's content stopped and could not be reloaded. Restart Draggy to get it back.",
            "Restart Draggy",
            "Quit",
        ),
    }
}

/// Hooks the main window's page process on Linux and Windows. macOS has its hook on the app builder.
#[cfg(any(target_os = "linux", windows))]
pub(crate) fn watch(window: &tauri::WebviewWindow) {
    let app = window.app_handle().clone();
    #[cfg(target_os = "linux")]
    let watched = window.with_webview(move |platform| {
        use webkit2gtk::WebViewExt;
        platform
            .inner()
            .connect_web_process_terminated(move |_, reason| {
                ended(&app, &format!("{reason:?}"), true);
            });
    });
    #[cfg(windows)]
    let watched = window.with_webview(move |platform| windows_watch(platform, app));
    if let Err(error) = watched
        && let Some(state) = window.app_handle().try_state::<AppState>()
    {
        let data = json!({ "error": error.to_string() });
        state
            .diag
            .warn("window", "the page process is not watched", Some(data));
    }
}

#[cfg(windows)]
fn windows_watch(platform: tauri::webview::PlatformWebview, app: AppHandle) {
    use webview2_com::Microsoft::Web::WebView2::Win32::{
        COREWEBVIEW2_PROCESS_FAILED_KIND, COREWEBVIEW2_PROCESS_FAILED_KIND_BROWSER_PROCESS_EXITED,
        COREWEBVIEW2_PROCESS_FAILED_KIND_RENDER_PROCESS_EXITED, COREWEBVIEW2_PROCESS_FAILED_REASON,
        ICoreWebView2, ICoreWebView2ProcessFailedEventArgs, ICoreWebView2ProcessFailedEventArgs2,
    };
    use webview2_com::ProcessFailedEventHandler;
    use windows::core::Interface;

    let handler = ProcessFailedEventHandler::create(Box::new(
        move |_: Option<ICoreWebView2>, args: Option<ICoreWebView2ProcessFailedEventArgs>| {
            let Some(args) = args else { return Ok(()) };
            let mut kind = COREWEBVIEW2_PROCESS_FAILED_KIND::default();
            unsafe { args.ProcessFailedKind(&mut kind) }?;
            // WebView2 restarts its GPU and utility processes itself; frames are not the page.
            let reloadable = kind == COREWEBVIEW2_PROCESS_FAILED_KIND_RENDER_PROCESS_EXITED;
            if !reloadable && kind != COREWEBVIEW2_PROCESS_FAILED_KIND_BROWSER_PROCESS_EXITED {
                return Ok(());
            }
            let mut reason = COREWEBVIEW2_PROCESS_FAILED_REASON::default();
            let mut exit_code = 0i32;
            if let Ok(more) = args.cast::<ICoreWebView2ProcessFailedEventArgs2>() {
                let _ = unsafe { more.Reason(&mut reason) };
                let _ = unsafe { more.ExitCode(&mut exit_code) };
            }
            let text = format!("kind {} reason {} exit code {exit_code}", kind.0, reason.0);
            ended(&app, &text, reloadable);
            Ok(())
        },
    ));
    let mut token = 0i64;
    if let Ok(core) = unsafe { platform.controller().CoreWebView2() } {
        let _ = unsafe { core.add_ProcessFailed(&handler, &mut token) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_first_end_reloads() {
        assert!(reloads(None, Instant::now()));
    }

    #[test]
    fn a_second_end_within_a_minute_stops_reloading() {
        let first = Instant::now();
        assert!(!reloads(Some(first), first + Duration::from_secs(59)));
    }

    #[test]
    fn an_end_a_minute_later_reloads_again() {
        let first = Instant::now();
        assert!(reloads(Some(first), first + REPEAT));
    }

    #[test]
    fn the_restart_offer_is_in_four_languages_and_english_otherwise() {
        let bodies: std::collections::HashSet<_> = ["en", "fr", "es", "ru"]
            .map(|language| restart_text(language).0)
            .into();
        assert_eq!(bodies.len(), 4);
        assert_eq!(restart_text("de"), restart_text("en"));
    }
}
