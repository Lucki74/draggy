//! Draggy for Windows: a Tauri shell around the React renderer. The renderer keeps the Electron API
//! shape; `ipc` serves its channels.

pub mod agent;
mod app_pages;
#[cfg(target_os = "linux")]
pub mod appimage;
pub mod browser;
pub mod chat_gateway;
pub mod child_job;
pub mod draggy_scheme;
pub mod engines;
pub mod images;
pub mod ipc;
pub mod keep_awake;
pub mod legacy_local_storage;
pub mod mcp;
pub mod models;
pub mod page_crash;
pub mod paths;
pub mod pricing;
pub mod proc_log;
pub mod quit;
mod reload_key;
pub mod secrets;
pub mod splash;
pub mod storage;
pub mod terminals;
pub mod theme;
pub mod tray;
pub mod tts;
#[cfg(windows)]
mod unseen_menu;

use std::collections::hash_map::RandomState;
use std::ffi::OsString;
use std::hash::{BuildHasher, Hasher};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use draggy_diagnostics::{Config, Diagnostics, SystemClock, TracingBridge};
use draggy_tools::vm::git_guard::{GitGuard, GitOff, STATE_FILE};
use tauri::window::Color;
use tauri::{Manager, WindowEvent};
use tauri_plugin_dialog::{DialogExt, MessageDialogKind};

use app_pages::{Destination, SETUP_QUERY, destination, is_main_page, load_target};

pub struct AppState {
    pub agent: Arc<agent::Runs>,
    /// The Rust owner of the chats the window drives under the "core" runtime, made when it is first asked for.
    pub chats: std::sync::OnceLock<ipc::agent_tasks::CoreChats>,
    pub diag: Arc<Diagnostics>,
    pub registry: Arc<ipc::Registry>,
    pub quit: Arc<quit::Quit>,
    pub storage: Arc<storage::Db>,
    pub engines: Arc<engines::Engines>,
    pub mcp: Arc<mcp::Host>,
    pub voice: Arc<ipc::voice::VoiceManager>,
}

/// The process environment, skipping entries that are not UTF-8; `std::env::vars` panics on one.
pub fn env_vars() -> impl Iterator<Item = (String, String)> {
    utf8_only(std::env::vars_os())
}

fn utf8_only(
    vars: impl Iterator<Item = (std::ffi::OsString, std::ffi::OsString)>,
) -> impl Iterator<Item = (String, String)> {
    vars.filter_map(|(key, value)| Some((key.into_string().ok()?, value.into_string().ok()?)))
}

/// `logs/app.log`, `debug.log` and `events.jsonl` under the data folder.
fn open_log(data_dir: &Path) -> Diagnostics {
    let packaged = !cfg!(debug_assertions);
    let env_file = if packaged {
        None
    } else {
        std::fs::read_to_string("../.env.local").ok()
    };
    // A random id is enough to tell two runs apart in a log; no dependency needed for it.
    let session = format!("{:08x}", RandomState::new().build_hasher().finish() as u32);
    let config = Config::from_env(
        |key| std::env::var(key).ok(),
        session,
        std::process::id(),
        packaged,
        env_file.as_deref(),
    );
    Diagnostics::open(
        data_dir.join("logs"),
        config,
        Arc::new(SystemClock::default()),
    )
}

/// Reads the sandbox's git state, which the CLI shares, before any git call. An unreadable file turns git off by itself.
fn load_git_state(data_dir: &Path) -> Result<(), GitOff> {
    GitGuard::global().load(&data_dir.join(STATE_FILE))
}

/// Sets the window colour from the saved theme, then shows it, so no wrong-coloured frame flashes.
pub(crate) fn paint_and_show(window: &tauri::WebviewWindow, data_dir: &Path) -> tauri::Result<()> {
    let raw = theme::saved_settings(&data_dir.join("draggy.db"));
    let setting = theme::theme_setting(raw.as_deref());
    let system_dark = matches!(window.theme(), Ok(tauri::Theme::Dark));
    let [r, g, b] = theme::background_for(setting, system_dark);
    window.set_background_color(Some(Color(r, g, b, 255)))?;
    window.show()
}

pub(crate) fn show_main_window(app: &tauri::AppHandle) -> tauri::Result<()> {
    let Some(window) = app.get_webview_window("main") else {
        return Ok(());
    };
    let data_dir = app.state::<AppState>().storage.data_dir().to_path_buf();
    paint_and_show(&window, &data_dir)?;
    window.set_focus()
}

/// Electron's MIN_WINDOW_WIDTH and MIN_WINDOW_HEIGHT; each is clamped to the work area.
const MIN_WINDOW_WIDTH: f64 = 760.0;
const MIN_WINDOW_HEIGHT: f64 = 480.0;
/// The traffic lights' inset: their center lands at y - 2, the middle of the 40px title bar above its border.
/// x leaves 12pt before the buttons and after them, up to the dragon mark at the title bar's 78px padding.
#[cfg(any(target_os = "macos", test))]
const TRAFFIC_LIGHTS: tauri::LogicalPosition<f64> = tauri::LogicalPosition { x: 12.0, y: 22.0 };

/// The minimum size, clamped to the work area as Electron did with Math.min.
fn window_minimum(area_width: f64, area_height: f64) -> (f64, f64) {
    (
        MIN_WINDOW_WIDTH.min(area_width),
        MIN_WINDOW_HEIGHT.min(area_height),
    )
}

/// The primary monitor's work area in logical pixels, or None when it cannot be read.
#[cfg(windows)]
fn work_area(scale: f64) -> Option<(f64, f64)> {
    use windows::Win32::Foundation::RECT;
    use windows::Win32::UI::WindowsAndMessaging::{
        SPI_GETWORKAREA, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS, SystemParametersInfoW,
    };
    let mut rect = RECT::default();
    // SAFETY: SPI_GETWORKAREA writes one RECT through the pointer, which lives for the call.
    unsafe {
        SystemParametersInfoW(
            SPI_GETWORKAREA,
            0,
            Some(std::ptr::addr_of_mut!(rect).cast()),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        )
        .ok()?;
    }
    let width = f64::from(rect.right - rect.left) / scale;
    let height = f64::from(rect.bottom - rect.top) / scale;
    Some((width, height))
}

#[cfg(not(windows))]
fn work_area(_scale: f64) -> Option<(f64, f64)> {
    None
}

fn minimum_for_screen(app: &tauri::AppHandle) -> (f64, f64) {
    let scale = app
        .primary_monitor()
        .ok()
        .flatten()
        .map_or(1.0, |monitor| monitor.scale_factor());
    let (width, height) = work_area(scale).unwrap_or((f64::INFINITY, f64::INFINITY));
    window_minimum(width, height)
}

/// The main window, built here rather than from config so its links can reach the browser pane. Its
/// own pages stay in the window; any other top-level navigation or window.open goes to the pane instead.
/// With `setup`, it opens on first-run setup, as Electron's createWindow({ onboarding: true }) did.
pub(crate) fn build_main_window(app: &tauri::AppHandle, setup: bool) -> tauri::Result<()> {
    let navigating = app.clone();
    let opening = app.clone();
    let page = if setup {
        format!("index.html?{SETUP_QUERY}")
    } else {
        "index.html".to_owned()
    };
    let (min_width, min_height) = minimum_for_screen(app);
    // The WebView2 profile (localStorage, cookies) lives in the app's own data folder, not LOCALAPPDATA.
    let state = app.state::<AppState>();
    let profile = state.storage.data_dir().join("webview");
    // Electron's localStorage, copied in once before the first page script runs.
    let import = state.storage.handle().and_then(|db| {
        legacy_local_storage::import_script(state.storage.data_dir(), &db, &state.diag)
    });
    let url = tauri::WebviewUrl::App(page.into());
    #[cfg(not(target_os = "macos"))]
    let builder = tauri::webview::WebviewWindowBuilder::new(app, "main", url);
    // The traffic lights' place has to come with a window config. Set on the builder it goes to the webview, which
    // drops it where the webview is a child of the window, as with Tauri's `unstable` feature.
    #[cfg(target_os = "macos")]
    let config = tauri::utils::config::WindowConfig {
        label: "main".into(),
        url,
        traffic_light_position: Some(tauri::utils::config::LogicalPosition {
            x: TRAFFIC_LIGHTS.x,
            y: TRAFFIC_LIGHTS.y,
        }),
        ..Default::default()
    };
    #[cfg(target_os = "macos")]
    let builder = tauri::webview::WebviewWindowBuilder::from_config(app, &config)?;
    let mut window = builder
        .title("Draggy")
        .inner_size(1200.0, 800.0)
        .min_inner_size(min_width, min_height)
        .data_directory(profile)
        .shadow(true)
        .visible(false)
        .zoom_hotkeys_enabled(true)
        // Tauri's own drop handler keeps every drop from the page, which attaches files and moves tabs itself.
        .disable_drag_drop_handler()
        .on_navigation(move |url| match load_target(url) {
            Destination::Window => true,
            Destination::Nowhere => false,
            Destination::BrowserPane => {
                ipc::browser::open_from_main_window(&navigating, url.clone());
                false
            }
        })
        .on_new_window(move |url, _features| {
            if destination(&url) == Destination::BrowserPane {
                ipc::browser::open_from_main_window(&opening, url);
            }
            tauri::webview::NewWindowResponse::Deny
        })
        // A reload runs no cleanup in the page, so the voice models it had open are freed from here.
        .on_page_load(|window, payload| {
            if matches!(payload.event(), tauri::webview::PageLoadEvent::Started) {
                ipc::voice::page_started(window.app_handle());
                if is_main_page(payload.url()) {
                    window.state::<ipc::page_key::PageKey>().page_loads();
                }
            }
        });
    // On Windows and Linux the window is undecorated and the renderer's TitleBar draws the caption
    // buttons. On macOS the system's traffic lights sit over that title bar, which keeps full screen working.
    #[cfg(target_os = "macos")]
    {
        window = window
            .decorations(true)
            .title_bar_style(tauri::TitleBarStyle::Overlay)
            .hidden_title(true)
            // A page nobody sees is put to sleep otherwise, and with it a routine while the screen is locked.
            .background_throttling(tauri::utils::config::BackgroundThrottlingPolicy::Disabled);
    }
    #[cfg(not(target_os = "macos"))]
    {
        window = window.decorations(false);
    }
    // WebView2 runs start scripts in frames too, and a frame needs nothing of the app's.
    #[cfg(windows)]
    {
        window = window.initialization_script(FRAMES_HAVE_NO_CHANNEL);
    }
    if let Some(script) = &import {
        window = window.initialization_script(script);
    }
    let _window = window.build()?;
    #[cfg(any(target_os = "linux", windows))]
    page_crash::watch(&_window);
    #[cfg(windows)]
    unseen_menu::keep_shut(&_window.as_ref().window());
    Ok(())
}

/// Points the open main window at first-run setup: a reload with the setup query, then shown and focused.
pub fn show_setup_window(app: &tauri::AppHandle) -> tauri::Result<()> {
    let Some(window) = app.get_webview_window("main") else {
        return Ok(());
    };
    let mut url = window.url()?;
    url.set_query(Some(SETUP_QUERY));
    window.navigate(url)?;
    focus_main_window(app);
    Ok(())
}

#[cfg(windows)]
const FRAMES_HAVE_NO_CHANNEL: &str = r#"if (window.top !== window && window.chrome) {
    try { delete window.chrome.webview; } catch {}
    try { Object.defineProperty(window.chrome, "webview", { value: undefined }); } catch {}
    try { window.chrome.webview.postMessage = undefined; } catch {}
}"#;

/// The origin of the app's own pages. WebView2 serves the asset scheme as http://tauri.localhost and
/// WKWebView and WebKitGTK serve it as tauri://localhost.
pub(crate) const PAGE_ORIGIN: &str = if cfg!(windows) {
    "http://tauri.localhost"
} else {
    "tauri://localhost"
};

/// The main window, or the splash while the main window does not exist yet. Asked for as a plain window, which it
/// stays with the Browser pane open.
pub(crate) fn focus_main_window(app: &tauri::AppHandle) {
    let window = app
        .get_window("main")
        .or_else(|| app.get_window(splash::LABEL));
    if let Some(window) = window {
        let _ = window.unminimize();
        let _ = window.show();
        let _ = window.set_focus();
    }
}

/// Shows why Draggy cannot start and exits. The app has no console, so a panic here would just vanish.
fn startup_failed(message: &str) -> ! {
    #[cfg(windows)]
    {
        use windows::Win32::UI::WindowsAndMessaging::{MB_ICONERROR, MB_OK, MessageBoxW};
        use windows::core::HSTRING;
        // SAFETY: both strings live for the call and no owner window is passed.
        unsafe {
            MessageBoxW(
                None,
                &HSTRING::from(message),
                &HSTRING::from("Draggy"),
                MB_OK | MB_ICONERROR,
            );
        }
    }
    eprintln!("{message}");
    std::process::exit(1);
}

/// The data folder, made if it is missing, and what was carried over from an older install. The error is for the user.
fn prepare_data_dir(appdata: Option<OsString>) -> Result<(PathBuf, Vec<String>), String> {
    let data_dir = paths::data_dir(appdata)
        .map_err(|error| format!("Draggy cannot find its data folder: {error}."))?;
    // Before anything writes, so a legacy folder moves into an empty one.
    let adopted = data_dir
        .parent()
        .map(|parent| paths::adopt_legacy_data_folder(parent, &data_dir))
        .unwrap_or_default();
    std::fs::create_dir_all(data_dir.join("logs")).map_err(|error| {
        format!(
            "Draggy cannot write to its data folder {}: {error}. Check that you may change this folder and that the disk is not full, then open Draggy again.",
            data_dir.display()
        )
    })?;
    Ok((data_dir, adopted))
}

/// Apps opened from Finder or a desktop launcher get a bare PATH without Homebrew or ~/.local/bin,
/// so commands, MCP servers and git would not be found. The login shell's PATH replaces it.
#[cfg(unix)]
fn adopt_login_path() {
    let shell = std::env::var("SHELL").unwrap_or_else(|_| "/bin/sh".to_owned());
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let args = ["-l", "-c", "printf %s \"$PATH\""].map(String::from);
        let out = draggy_tools::spawn::output_blocking(&shell, &args);
        let _ = tx.send(out);
    });
    if let Ok(Ok(out)) = rx.recv_timeout(std::time::Duration::from_secs(3))
        && out.status.success()
    {
        let path = String::from_utf8_lossy(&out.stdout).trim().to_owned();
        if !path.is_empty() {
            // SAFETY: runs first in run(), before any other thread reads the environment.
            unsafe { std::env::set_var("PATH", path) };
        }
    }
}

/// WebKit's heap spins on its locks from a realtime IPC thread, so under load the kernel's RT limit kills Draggy.
/// `Malloc` set to anything makes WebKit use the system heap, whose locks sleep; a user's own value is kept.
#[cfg(target_os = "linux")]
fn needs_system_heap(current: Option<std::ffi::OsString>) -> bool {
    current.is_none()
}

/// The app's Tauri context, made in one place because a binary may embed it only once.
pub fn context() -> tauri::Context {
    tauri::generate_context!()
}

pub fn run() {
    #[cfg(target_os = "linux")]
    if needs_system_heap(std::env::var_os("Malloc")) {
        // SAFETY: runs first in run(), before any thread starts or WebKit reads the environment.
        unsafe { std::env::set_var("Malloc", "1") };
        draggy_tools::spawn::withhold_from_children("Malloc");
    }
    #[cfg(unix)]
    adopt_login_path();
    // The port must be known before the window, so the CSP can name the gateway's origin.
    child_job::install();
    let mut context = context();
    let listener = match chat_gateway::bind() {
        Ok(listener) => listener,
        Err(error) => startup_failed(&format!("The local chat gateway could not start: {error}")),
    };
    if let Err(error) = chat_gateway::restrict_csp(&mut context, listener.port()) {
        startup_failed(&format!(
            "The local chat gateway could not be set up: {error}"
        ));
    }
    let builder = tauri::Builder::default();
    #[cfg(target_os = "macos")]
    let builder = builder
        .menu(reload_key::menu)
        .on_menu_event(|app, event| reload_key::on_menu(app, event.id.as_ref()));
    let builder = builder
        // Must come first so a second launch is caught before anything else starts.
        .plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| {
            focus_main_window(app);
        }))
        // Its link script would catch new-window clicks in the Browser pane, where it may not run; the main
        // window opens its own system-browser links through the plugin.
        .plugin(
            tauri_plugin_opener::Builder::new()
                .open_js_links_on_click(false)
                .build(),
        )
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_notification::init())
        .plugin(tauri_plugin_updater::Builder::new().build())
        .manage(ipc::page_key::PageKey::default())
        .register_uri_scheme_protocol("widget", |_ctx, request| {
            ipc::widgets::serve(&request.uri().to_string())
        })
        .register_asynchronous_uri_scheme_protocol("draggy", |ctx, request, responder| {
            draggy_scheme::handle(
                ctx.app_handle().clone(),
                request.uri().to_string(),
                request
                    .headers()
                    .get(tauri::http::header::RANGE)
                    .and_then(|value| value.to_str().ok())
                    .map(str::to_owned),
                request
                    .headers()
                    .get(tauri::http::header::ORIGIN)
                    .and_then(|value| value.to_str().ok())
                    .map(str::to_owned),
                responder,
            )
        })
        .invoke_handler(tauri::generate_handler![
            ipc::ipc_open,
            ipc::ipc_invoke,
            ipc::ipc_send,
            ipc::ipc_stage,
            chat_gateway::gateway_info
        ]);
    #[cfg(target_os = "macos")]
    let builder = builder.on_web_content_process_terminate(|webview| {
        if webview.label() == "main" {
            page_crash::ended(webview.app_handle(), "web content process terminated", true);
        } else {
            // A hook replaces Tauri's own reload for every webview, so the others get it back here.
            ipc::browser::load_again(webview);
        }
    });
    builder
        .setup(move |app| {
            // The window stands still while this thread waits.
            draggy_storage::held::never_wait_on_this_thread();
            let (data_dir, adopted) = match prepare_data_dir(std::env::var_os("APPDATA")) {
                Ok(prepared) => prepared,
                // An error returned from here would be a panic, and with no window yet nobody would see it.
                Err(message) => {
                    let handle = app.handle().clone();
                    app.dialog()
                        .message(message)
                        .title("Draggy")
                        .kind(MessageDialogKind::Error)
                        .show(move |_| handle.exit(1));
                    return Ok(());
                }
            };
            let diag = Arc::new(open_log(&data_dir));
            // Core's crates log through `tracing`; without this their warnings and the sandbox's retries reach no file.
            TracingBridge::new(Arc::clone(&diag)).install();
            terminals::install_diagnostics(Arc::clone(&diag));
            if let Err(off) = load_git_state(&data_dir) {
                diag.warn("sandbox", &off.to_string(), None);
            }
            for note in &adopted {
                diag.info("appData", note, None);
            }
            let storage = Arc::new(storage::Db::open(&data_dir, &diag));
            if let Err(error) = ipc::shell::open_on_click(app.handle()) {
                diag.warn(
                    "app",
                    &format!("clicks on notifications do nothing: {error}"),
                    None,
                );
            }
            let auto_update = ipc::updater::auto_update(&storage);
            let engines = Arc::new(engines::Engines::new(&data_dir));
            let mcp = Arc::new(mcp::Host::new(
                app.handle().clone(),
                Arc::clone(&diag),
                &data_dir,
            )?);
            let agent = Arc::new(agent::Runs::new(
                Arc::new(agent::events::TauriEventSink {
                    app: app.handle().clone(),
                }),
                Box::new(agent::AppBrowser(app.handle().clone())),
            ));
            app.manage(AppState {
                agent,
                chats: std::sync::OnceLock::new(),
                engines,
                mcp,
                storage,
                diag,
                registry: Arc::new(ipc::Registry::build()),
                quit: Arc::new(quit::Quit::default()),
                voice: Arc::new(ipc::voice::VoiceManager::new(&data_dir)),
            });
            let gateway = chat_gateway::start(
                listener,
                chat_gateway::engine_port(app.handle().clone()),
                chat_gateway::production_serve(app.handle().clone()),
            );
            app.manage(gateway);
            app.manage(ipc::browser::Panes::new(&data_dir));
            // An install or an agent browser a crash left behind goes before anything uses them.
            let leftovers = data_dir.clone();
            tauri::async_runtime::spawn(async move {
                let staging = leftovers.clone();
                let _ = tauri::async_runtime::spawn_blocking(move || {
                    browser::chrome_install::sweep_staging(&staging)
                })
                .await;
                #[cfg(not(windows))]
                browser::chrome_session::sweep_stale_process(&leftovers).await;
            });
            ipc::keyring::start(app.handle());
            ipc::storage::finish_clearing(app.handle());
            ipc::research::prune_at_start(app.handle());
            ipc::providers::start_auto_refresh(app.handle());
            tray::install(app.handle());
            #[cfg(unix)]
            quit_on_signals(app.handle());
            // The update checks and the filter lists wait for a finished setup; onboarding:complete starts them.
            let show_setup = app.state::<AppState>().storage.show_setup();
            if !show_setup {
                browser::adblock::start(app.handle());
            }
            // The splash opens first and builds the main window once the update step is done.
            splash::open(app.handle(), &data_dir)?;
            splash::start(app.handle(), show_setup, auto_update);
            Ok(())
        })
        .on_window_event(|window, event| {
            if window.label() == splash::LABEL {
                if let WindowEvent::CloseRequested { api, .. } = event {
                    api.prevent_close();
                    splash::close_requested();
                }
                return;
            }
            if window.label() != "main" {
                return;
            }
            if let WindowEvent::CloseRequested { api, .. } = event {
                api.prevent_close();
                // On macOS closing the window keeps the app running, as Mac apps do; Cmd-Q quits it.
                if cfg!(target_os = "macos") {
                    let _ = window.hide();
                    // Talk stops listening then.
                    ipc::emit(
                        window.app_handle(),
                        "window-closed",
                        serde_json::Value::Null,
                    );
                    return;
                }
                begin_quit(window.app_handle());
            }
        })
        .build(context)
        .unwrap_or_else(|error| startup_failed(&format!("Draggy could not start: {error}")))
        .run(|app, event| match event {
            // Cmd-Q and the Quit menu item: save first, then exit. A code means the app is already exiting.
            tauri::RunEvent::ExitRequested {
                code: None, api, ..
            } => {
                if app.get_webview_window("main").is_some() {
                    api.prevent_exit();
                    begin_quit(app);
                }
            }
            // A click on the Dock icon brings the hidden window back.
            #[cfg(target_os = "macos")]
            tauri::RunEvent::Reopen {
                has_visible_windows: false,
                ..
            } => focus_main_window(app),
            // Every exit path ends here; without the marker the next launch reports a crash.
            tauri::RunEvent::Exit => shutdown(app),
            _ => {}
        });
}

/// SIGTERM (a logout or `kill`), SIGHUP and SIGINT quit the way the Quit menu does, so `shutdown` stops every engine.
/// A second signal exits at once.
#[cfg(unix)]
fn quit_on_signals(app: &tauri::AppHandle) {
    use std::sync::atomic::{AtomicBool, Ordering};
    use tokio::signal::unix::{SignalKind, signal};
    let asked = Arc::new(AtomicBool::new(false));
    for kind in [
        SignalKind::terminate(),
        SignalKind::hangup(),
        SignalKind::interrupt(),
    ] {
        let (app, asked) = (app.clone(), Arc::clone(&asked));
        tauri::async_runtime::spawn(async move {
            let Ok(mut received) = signal(kind) else {
                return;
            };
            while received.recv().await.is_some() {
                if asked.swap(true, Ordering::SeqCst) {
                    app.exit(0);
                } else {
                    begin_quit(&app);
                }
            }
        });
    }
}

/// Holds the quit until the window has saved, or the timeout passes, then exits.
pub(crate) fn begin_quit(app: &tauri::AppHandle) {
    let Some(state) = app.try_state::<AppState>() else {
        return;
    };
    if state.quit.begin() {
        let app = app.clone();
        let quit = Arc::clone(&state.quit);
        let db = Arc::clone(&state.storage);
        tauri::async_runtime::spawn(async move {
            quit.flush(&app).await;
            flush_core_chats(&app).await;
            // The window's last saves have landed by now, so nothing writes after this.
            db.close();
            app.exit(0);
        });
    }
}

/// Saves the chats Rust drives as they stand and lets their turns go, without marking them stopped, while the
/// database is still open. Live research runs are let go first, so none is cancelled by its stopped turn.
async fn flush_core_chats(app: &tauri::AppHandle) {
    let Some(state) = app.try_state::<AppState>() else {
        return;
    };
    let turns = state.chats.get().map(|core| Arc::clone(&core.turns));
    let runs = Arc::clone(&state.agent);
    let stopped = tauri::async_runtime::spawn_blocking(move || {
        agent::stop_for_quit(turns.as_deref(), &runs, &ipc::research::SESSIONS);
    });
    if let Err(error) = stopped.await {
        tracing::error!(target: "agent.chats", %error, "chats not flushed at quit");
    }
}

/// Stops every child and port and writes the clean-exit marker. Runs on exit, and before the updater
/// hands over to the installer, which ends the process without an exit event.
pub(crate) fn shutdown(app: &tauri::AppHandle) {
    let Some(state) = app.try_state::<AppState>() else {
        return;
    };
    // The updater's hand-over and a restart skip the quit's flush, so the same step runs here, and does nothing a
    // second time after a quit. A turn still running stops before the gateway and engines it uses go away.
    let core = state.chats.get().map(|core| core.turns.as_ref());
    agent::stop_for_quit(core, &state.agent, &ipc::research::SESSIONS);
    // No engine child or open port may outlive the window.
    if let Some(gateway) = app.try_state::<chat_gateway::ChatGateway>() {
        gateway.stop();
    }
    ipc::remote::stop();
    ipc::api_server::stop_all();
    tauri::async_runtime::block_on(state.engines.shutdown());
    terminals::stop_all();
    tauri::async_runtime::block_on(ipc::hooks::stop_all());
    tauri::async_runtime::block_on(terminals::vm::stop_all());
    tauri::async_runtime::block_on(state.mcp.stop_all());
    ipc::lsp::stop_all();
    state.voice.shutdown();
    tauri::async_runtime::block_on(ipc::browser::shutdown(app));
    state.diag.end_session(true);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_data_folder_that_cannot_be_made_is_named_with_the_reason() {
        let dir = tempfile::tempdir().expect("tempdir");
        let blocked = dir.path().join("a-file");
        std::fs::write(&blocked, "in the way").expect("write");

        let message = prepare_data_dir(Some(blocked.clone().into())).expect_err("no folder");

        let reason = std::fs::create_dir_all(blocked.join("Draggy")).expect_err("no folder");
        assert!(message.contains(&blocked.join("Draggy").display().to_string()));
        assert!(message.contains(&reason.to_string()), "{message}");
    }

    #[test]
    fn a_missing_data_folder_is_made() {
        let dir = tempfile::tempdir().expect("tempdir");
        let (made, adopted) = prepare_data_dir(Some(dir.path().into())).expect("a folder");
        assert!(made.join("logs").is_dir());
        assert!(adopted.is_empty());
    }

    #[test]
    #[cfg(target_os = "linux")]
    fn webkit_uses_the_system_heap_unless_the_user_chose() {
        assert!(needs_system_heap(None));
        assert!(!needs_system_heap(Some("0".into())));
    }

    #[cfg(unix)]
    #[test]
    fn an_environment_entry_that_is_not_utf8_is_skipped() {
        use std::ffi::OsString;
        use std::os::unix::ffi::OsStringExt;
        let vars = vec![
            (OsString::from("A"), OsString::from("1")),
            (
                OsString::from("PWD"),
                OsString::from_vec(b"/home/Jos\xe9".to_vec()),
            ),
            (OsString::from_vec(b"\xff".to_vec()), OsString::from("x")),
            (OsString::from("B"), OsString::from("2")),
        ];
        let kept: Vec<(String, String)> = utf8_only(vars.into_iter()).collect();
        assert_eq!(kept, [("A".into(), "1".into()), ("B".into(), "2".into())]);
    }

    #[test]
    fn traffic_lights_center_in_the_title_bar() {
        let app = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
        let read = |file: &str| std::fs::read_to_string(app.join(file)).expect(file);
        assert!(read("src/app/TitleBar.tsx").contains(" h-10 "));
        assert!(read("src/app/windowChrome.ts").contains("\"ps-[78px]\""));
        // AppKit's buttons are 14pt wide and 20pt apart, and their center sits at y - 2 from the window's top.
        let (button, spacing, content_center) = (14.0, 20.0, (40.0 - 1.0) / 2.0);
        assert!((TRAFFIC_LIGHTS.y - 2.0 - content_center).abs() <= 0.5);
        assert_eq!(
            78.0 - (TRAFFIC_LIGHTS.x + 2.0 * spacing + button),
            TRAFFIC_LIGHTS.x
        );
    }

    #[test]
    fn the_page_gets_what_is_dropped_on_it() {
        // A builder's setting can't be read back, and Tauri takes every drop unless each builder says otherwise.
        let src = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let read = |file: &str| std::fs::read_to_string(src.join(file)).expect(file);
        let call = [".disable_drag_drop", "_handler()"].concat();
        assert_eq!(read("lib.rs").matches(&call).count(), 1);
        assert_eq!(read("ipc/browser.rs").matches(&call).count(), 2);
    }

    #[test]
    fn no_source_file_reads_the_environment_with_the_panicking_call() {
        let mut found = Vec::new();
        let mut pending = vec![std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("src")];
        while let Some(dir) = pending.pop() {
            for entry in std::fs::read_dir(&dir).expect("src").flatten() {
                let path = entry.path();
                if path.is_dir() {
                    pending.push(path);
                } else if path.extension().is_some_and(|ext| ext == "rs") {
                    let text = std::fs::read_to_string(&path).unwrap_or_default();
                    let call = ["std::env::", "vars()"].concat();
                    if text.contains(&call) {
                        found.push(path);
                    }
                }
            }
        }
        assert!(found.is_empty(), "use crate::env_vars instead in {found:?}");
    }

    #[test]
    fn the_minimum_is_clamped_to_a_small_work_area() {
        assert_eq!(window_minimum(1920.0, 1040.0), (760.0, 480.0));
        assert_eq!(window_minimum(600.0, 400.0), (600.0, 400.0));
    }

    #[test]
    fn git_stays_off_where_the_sandbox_state_in_the_data_folder_says_so() {
        let (data, folder) = (
            tempfile::tempdir().expect("temp"),
            tempfile::tempdir().expect("temp"),
        );
        let real = folder.path().canonicalize().expect("real path");
        // The guard keys projects by real path, without Windows' `\\?\` prefix.
        let text = real.to_string_lossy();
        let project = std::path::PathBuf::from(text.strip_prefix(r"\\?\").unwrap_or(&text));
        for part in ["objects", "refs"] {
            std::fs::create_dir_all(project.join(".git").join(part)).expect("layout");
        }
        std::fs::write(project.join(".git/HEAD"), "ref: refs/heads/main\n").expect("HEAD");
        let projects = serde_json::json!({ project.to_string_lossy(): {"pin": null} });
        let state = serde_json::json!({"version": 1, "projects": projects});
        std::fs::write(data.path().join(STATE_FILE), state.to_string()).expect("state");
        load_git_state(data.path()).expect("readable");
        let notice = GitGuard::global().notice(&project);
        assert_eq!(notice.git_off, Some(GitOff::Unpinned(project.join(".git"))));
    }
}
