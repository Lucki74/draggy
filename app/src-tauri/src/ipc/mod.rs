//! One dispatcher behind two Tauri commands. The renderer's channel names stay the Electron ones; a
//! channel is served by a handler in the registry, or is refused as an unknown channel.

use std::collections::{HashMap, HashSet};
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Instant;

use serde_json::Value;
use tauri::{AppHandle, Emitter, Manager};

use crate::AppState;

/// Adds a handler to a registry. This is the only way to register one, so the guard test sees all.
macro_rules! register {
    ($registry:expr, $channel:literal => $handler:path) => {
        $registry.insert(
            $channel,
            Box::new(|app, args| Box::pin($handler(app, args))),
        )
    };
}

pub(crate) mod again;
mod agent;
pub(crate) mod agent_tasks;
pub(crate) mod api_server;
mod app;
pub(crate) mod aside;
pub(crate) mod aux_engine;
mod broken;
pub(crate) mod browser;
mod call_log;
mod chats;
mod cli_link;
mod colibri;
pub(crate) mod commands;
mod documents;
mod e2e_dialog;
pub(crate) mod files;
pub(crate) mod gguf;
mod git;
pub(crate) mod github;
mod hardware;
mod heretic;
pub(crate) mod hooks;
mod images;
mod import;
pub(crate) mod keyring;
pub(crate) mod library;
mod logs;
pub(crate) mod lsp;
pub(crate) mod mcp;
pub(crate) mod media;
mod memory;
mod models;
pub mod page_key;
pub mod pdf_writer;
pub mod pending;
mod pricing;
mod project_files;
pub(crate) mod providers;
mod recipes;
pub(crate) mod remote;
pub(crate) mod repomap;
pub(crate) mod research;
mod risk;
pub(crate) mod sd;
pub(crate) mod shell;
pub(crate) mod skills;
mod splash;
mod staging;
pub(crate) mod storage;
pub(crate) mod terminals;
mod tier;
mod tts;
pub mod updater;
pub(crate) mod video;
pub mod voice;
pub(crate) mod web;
pub(crate) mod widgets;
pub(crate) mod worktree;

pub use call_log::{arg_bytes, correlation_id, is_silent, scope_for};

#[derive(Debug)]
pub enum IpcError {
    NotImplemented(String),
    Failed(String),
}

impl std::fmt::Display for IpcError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NotImplemented(channel) => write!(f, "unknown channel: {channel}"),
            Self::Failed(message) => f.write_str(message),
        }
    }
}

pub type HandlerFuture = Pin<Box<dyn Future<Output = Result<Value, IpcError>> + Send>>;
pub type Handler = Box<dyn Fn(AppHandle, Vec<Value>) -> HandlerFuture + Send + Sync>;

/// Renderer-chosen names must not grow the warn-once set without bound.
const MAX_WARNED: usize = 256;

pub struct Registry {
    handlers: HashMap<&'static str, Handler>,
    warned: Mutex<HashSet<String>>,
}

impl Registry {
    /// The registry with every ported handler. Built once at startup.
    pub fn build() -> Self {
        let mut registry = Self {
            handlers: HashMap::new(),
            warned: Mutex::new(HashSet::new()),
        };
        agent::register_all(&mut registry);
        agent_tasks::register_all(&mut registry);
        app::register_all(&mut registry);
        cli_link::register_all(&mut registry);
        browser::register_all(&mut registry);
        api_server::register_all(&mut registry);
        mcp::register_all(&mut registry);
        files::register_all(&mut registry);
        media::register_all(&mut registry);
        git::register_all(&mut registry);
        github::register_all(&mut registry);
        worktree::register_all(&mut registry);
        web::register_all(&mut registry);
        keyring::register_all(&mut registry);
        logs::register_all(&mut registry);
        shell::register_all(&mut registry);
        storage::register_all(&mut registry);
        chats::register_all(&mut registry);
        colibri::register_all(&mut registry);
        heretic::register_all(&mut registry);
        gguf::register_all(&mut registry);
        hardware::register_all(&mut registry);
        models::register_all(&mut registry);
        sd::register_all(&mut registry);
        images::register_all(&mut registry);
        tier::register_all(&mut registry);
        tts::register_all(&mut registry);
        updater::register_all(&mut registry);
        splash::register_all(&mut registry);
        terminals::register_all(&mut registry);
        pricing::register_all(&mut registry);
        risk::register_all(&mut registry);
        lsp::register_all(&mut registry);
        repomap::register_all(&mut registry);
        remote::register_all(&mut registry);
        aux_engine::register_all(&mut registry);
        providers::register_all(&mut registry);
        widgets::register_all(&mut registry);
        skills::register_all(&mut registry);
        import::register_all(&mut registry);
        library::register_all(&mut registry);
        project_files::register_all(&mut registry);
        research::register_all(&mut registry);
        documents::register_all(&mut registry);
        recipes::register_all(&mut registry);
        video::register_all(&mut registry);
        voice::register_all(&mut registry);
        commands::register_all(&mut registry);
        hooks::register_all(&mut registry);
        memory::register_all(&mut registry);
        registry
    }

    /// Call through `register!`. A duplicate channel is a programming error.
    pub(crate) fn insert(&mut self, channel: &'static str, handler: Handler) {
        let previous = self.handlers.insert(channel, handler);
        assert!(previous.is_none(), "channel registered twice: {channel}");
    }

    pub fn channels(&self) -> Vec<&'static str> {
        let mut names: Vec<_> = self.handlers.keys().copied().collect();
        names.sort_unstable();
        names
    }

    /// True the first time a channel is seen.
    fn first_miss(&self, channel: &str) -> bool {
        let mut warned = self.warned.lock().unwrap_or_else(PoisonError::into_inner);
        warned.len() < MAX_WARNED && warned.insert(channel.to_owned())
    }

    async fn dispatch(
        &self,
        app: AppHandle,
        diag: &draggy_diagnostics::Diagnostics,
        channel: &str,
        args: Vec<Value>,
    ) -> Result<Value, IpcError> {
        let Some(handler) = self.handlers.get(channel) else {
            if self.first_miss(channel) {
                let shown: String = channel.chars().take(64).collect();
                diag.warn(
                    "ipc",
                    "unknown channel",
                    Some(serde_json::json!({ "channel": shown })),
                );
            }
            return Err(IpcError::NotImplemented(channel.to_owned()));
        };
        if is_silent(channel) {
            return answered(diag, channel, handler(app, args)).await;
        }
        let stats = call_log::ArgStats::of(&args);
        let started = Instant::now();
        let result = answered(diag, channel, handler(app, args)).await;
        let dur_ms = started.elapsed().as_millis() as u64;
        let message = result.as_ref().err().map(ToString::to_string);
        call_log::finish(diag, channel, dur_ms, &stats, message.as_deref());
        result
    }
}

/// The handler's answer, or a failure when it panicked.
async fn answered(
    diag: &draggy_diagnostics::Diagnostics,
    channel: &str,
    work: impl Future<Output = Result<Value, IpcError>>,
) -> Result<Value, IpcError> {
    broken::caught(work).await.unwrap_or_else(|place| {
        diag.error(
            &scope_for(channel),
            "a handler panicked",
            Some(serde_json::json!({ "channel": channel, "at": place })),
        );
        Err(IpcError::Failed(broken::BROKEN.to_owned()))
    })
}

async fn run(app: AppHandle, channel: String, args: Vec<Value>) -> Result<Value, String> {
    let (registry, diag): (Arc<Registry>, Arc<_>) = {
        let state = app.state::<AppState>();
        (Arc::clone(&state.registry), Arc::clone(&state.diag))
    };
    registry
        .dispatch(app, &diag, &channel, args)
        .await
        .map_err(|error| error.to_string())
}

const NOT_THE_PAGE: &str = "only the page itself may call commands";

/// Gives the main window's page the key its commands carry. The page asks as it loads, before it shows a frame.
#[tauri::command]
pub fn ipc_open(
    webview: tauri::Webview,
    keys: tauri::State<'_, page_key::PageKey>,
) -> Result<String, String> {
    is_main_window(webview.label())
        .then(|| keys.take())
        .flatten()
        .ok_or_else(|| NOT_THE_PAGE.to_owned())
}

/// Refuses a command of the main window that does not carry its page's key.
pub(crate) fn check_page(app: &AppHandle, label: &str, page: Option<&str>) -> Result<(), String> {
    if !is_main_window(label) || app.state::<page_key::PageKey>().is_held_by(page) {
        return Ok(());
    }
    Err(NOT_THE_PAGE.to_owned())
}

#[tauri::command]
pub async fn ipc_invoke(
    app: AppHandle,
    webview: tauri::Webview,
    page: Option<String>,
    channel: String,
    args: Vec<Value>,
    staged_id: Option<String>,
) -> Result<Value, String> {
    let label = webview.label().to_owned();
    check_page(&app, &label, page.as_deref())?;
    let args = match staged_id {
        Some(id) => staging::take(&id)?,
        None => args,
    };
    if let Some(reason) = refusal(&label, &channel) {
        return Err(reason.to_owned());
    }
    // A popout bar runs its channels against the page it belongs to.
    if let Some(page) = browser::popout_page_of(&label) {
        let diag = Arc::clone(&app.state::<AppState>().diag);
        let work = browser::popout_bar_call(&app, &page, &channel, args);
        return answered(&diag, &channel, work)
            .await
            .map_err(|error| error.to_string());
    }
    run(app, channel, args).await
}

/// Why the webview `label` may not call `channel`, or `None` when it may.
fn refusal(label: &str, channel: &str) -> Option<&'static str> {
    // A popout bar may only run bar channels.
    if browser::popout_page_of(label).is_some() {
        return (!browser::may_call(label, channel))
            .then_some("a popout bar may only call browser-bar channels");
    }
    // The splash reads its own state and nothing else.
    if label == crate::splash::LABEL && !splash::may_call(channel) {
        return Some("the splash may only call splash channels");
    }
    // Browser channels drive the pane's pages, so only the main window may call them.
    if channel.starts_with("browser-") && !is_main_window(label) {
        return Some("browser channels are only accepted from the main window");
    }
    // Chat channels write the user's chats and queues, so only the main window may call them.
    if channel.starts_with("chats:") && !is_main_window(label) {
        return Some("chat channels are only accepted from the main window");
    }
    // Agent channels run tools and answer the user's approvals, so only the main window may call them.
    if channel.starts_with("agent:") && !is_main_window(label) {
        return Some("agent channels are only accepted from the main window");
    }
    // What the memory channels write, every later turn reads in its prompt, so only the main window may write it.
    if channel.starts_with("memory:") && !is_main_window(label) {
        return Some("memory channels are only accepted from the main window");
    }
    // Voice channels hear the user and speak for the assistant, so only the main window may call them.
    if channel.starts_with("voice:") && !is_main_window(label) {
        return Some("voice channels are only accepted from the main window");
    }
    None
}

/// One chunk of a large invoke's arguments; `ipc_invoke` with the same `id` assembles them.
#[tauri::command]
pub fn ipc_stage(
    webview: tauri::Webview,
    page: Option<String>,
    id: String,
    index: usize,
    total: usize,
    chunk: String,
) -> Result<(), String> {
    if !is_main_window(webview.label()) {
        return Err("ipc_stage is only accepted from the main window".to_owned());
    }
    check_page(webview.app_handle(), webview.label(), page.as_deref())?;
    staging::stage(&id, index, total, chunk)
}

/// Fire and forget from the renderer; a failure is logged there and in the file.
#[tauri::command]
pub async fn ipc_send(
    app: AppHandle,
    webview: tauri::Webview,
    page: Option<String>,
    channel: String,
    args: Vec<Value>,
) -> Result<(), String> {
    if !is_main_window(webview.label()) {
        return Err("ipc_send is only accepted from the main window".to_owned());
    }
    check_page(&app, webview.label(), page.as_deref())?;
    run(app, channel, args).await.map(|_| ())
}

/// Only the main window may send; the api-server reply channels rely on this.
fn is_main_window(label: &str) -> bool {
    label == "main"
}

/// Pushes an event to the window, as `webContents.send` did. A closed window is not an error.
pub fn emit(app: &AppHandle, channel: &str, value: Value) -> bool {
    match app.emit(channel, value) {
        Ok(()) => true,
        Err(error) => {
            if let Some(state) = app.try_state::<AppState>() {
                state.diag.debug(
                    "ipc.send",
                    &format!("{channel} failed"),
                    Some(serde_json::json!({ "channel": channel, "error": error.to_string() })),
                );
            }
            false
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{is_main_window, refusal};

    #[test]
    fn agent_and_memory_channels_are_refused_outside_the_main_window() {
        for channel in [
            "agent:task",
            "agent:host-reply",
            "agent:abort",
            "agent:approve",
            "agent:answer",
            "agent:sandbox",
            "agent:subagent-stop",
            "agent:subagent-message",
            "memory:change",
        ] {
            assert_eq!(refusal("main", channel), None, "{channel}");
            for label in [
                "splash",
                "browser-pane-1",
                "browser-popout-bar-1",
                "settings",
            ] {
                assert!(refusal(label, channel).is_some(), "{label} {channel}");
            }
        }
    }

    #[test]
    fn voice_channels_are_main_window_only() {
        for channel in [
            "voice:status",
            "voice:open",
            "voice:feed",
            "voice:speak-push",
        ] {
            assert_eq!(refusal("main", channel), None, "{channel}");
            for label in [
                "splash",
                "browser-pane-1",
                "browser-popout-bar-1",
                "settings",
            ] {
                assert!(refusal(label, channel).is_some(), "{label} {channel}");
            }
        }
    }

    #[test]
    fn only_the_main_window_may_send() {
        assert!(is_main_window("main"));
        assert!(!is_main_window("settings"));
        assert!(!is_main_window(""));
    }

    #[test]
    fn only_the_main_window_may_pause_take_over_or_drive_the_agents_page() {
        for channel in [
            "browser-agent:pause",
            "browser-agent:resume",
            "browser-agent:take-over",
            "browser-agent:input",
            "browser-pane:tab",
        ] {
            assert_eq!(refusal("main", channel), None, "{channel}");
            for other in [
                "settings",
                "splash",
                "browser-pane-3",
                "browser-popout-bar-1",
                "",
            ] {
                assert!(refusal(other, channel).is_some(), "{other} {channel}");
            }
        }
    }

    #[test]
    fn chat_and_browser_channels_are_main_window_only() {
        for channel in [
            "chats:patch-meta",
            "chats:fork",
            "chats:queues-import",
            "chats:folder",
            "browser-navigate",
            "browser-pane:closed",
        ] {
            assert_eq!(refusal("main", channel), None, "{channel}");
            for label in [
                "splash",
                "browser-pane-1",
                "browser-popout-bar-1",
                "settings",
            ] {
                assert!(refusal(label, channel).is_some(), "{label} {channel}");
            }
        }
        assert_eq!(refusal("settings", "db:load-chats"), None);
        assert_eq!(refusal("splash", "splash:state"), None);
    }
}
