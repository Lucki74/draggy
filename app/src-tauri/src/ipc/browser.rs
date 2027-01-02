//! The in-app browser pane's channels: where the pane sits, which tabs it holds and the pages in them.
//! Each tab is a child webview of the main window that stays hidden until the renderer shows the pane.

use std::collections::{HashMap, HashSet};
use std::future::Future;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use tauri::webview::{NewWindowResponse, PermissionKind, PermissionResponse, WebviewBuilder};
use tauri::{
    AppHandle, Emitter, EventTarget, LogicalPosition, LogicalSize, Manager, PhysicalPosition,
    PhysicalSize, Position, Rect, Size, Url, Webview, WebviewUrl,
};
use tauri_plugin_opener::OpenerExt;
#[cfg(windows)]
use tokio::sync::broadcast;
use tokio::sync::{oneshot, watch};
use tokio::time::sleep;

use super::{IpcError, Registry, emit};
use crate::AppState;
#[cfg(windows)]
use crate::browser::adblock;
use crate::browser::cdp::Cdp;
#[cfg(windows)]
use crate::browser::cdp_webview2::WebView2Cdp;
#[cfg(not(windows))]
use crate::browser::cdp_ws::WsSession;
use crate::browser::chrome_install::{ChromeInstaller, DriverStatus, OnProgress, Progress};
#[cfg(not(windows))]
use crate::browser::chrome_session::ChromeSession;
use crate::browser::dialogs::{self, DialogState};
use crate::browser::elements;
#[cfg(windows)]
use crate::browser::guard;
#[cfg(windows)]
use crate::browser::input_watch::{self, AgentInput, Input};
#[cfg(target_os = "macos")]
use crate::browser::load_watch;
use crate::browser::observe::{self, Fail, Observer};
#[cfg(target_os = "macos")]
use crate::browser::page_load::{LoadStep, PageLoad};
use crate::browser::pages;
use crate::browser::pane::{self, Bounds, MAX_TABS, OwnedTabs, TabOwner};
use crate::browser::policy;
use crate::browser::running_steps::RunningSteps;
use crate::browser::safety::{Grants, RateLimit, Standing};
use crate::browser::session_state::{
    AgentMode, AgentSession, ControlSignal, HandoffInfo, HandoffKind, StopCause,
};
use crate::browser::trace::Trace;
use crate::browser::{act, overlay, safety};

pub(crate) const PANE_LABEL: &str = "browser-pane-";
const MAIN_WINDOW: &str = "main";
const BLANK: &str = "about:blank";
/// How long a request waits for the renderer to open the pane before it gives up.
const OPEN_WAIT: Duration = Duration::from_secs(4);
const OPEN_POLL: Duration = Duration::from_millis(100);
const NAVIGATE_PACE: Duration = Duration::from_secs(2);
const HISTORY_PACE: Duration = Duration::from_millis(300);
const TABS_ACTION: &str = "The tabs action is list, new, select or close.";
const HISTORY_ACTION: &str = "The history action is back, forward or reload.";
/// The saved trusted sites, under the key the Electron build used.
const TRUSTED_SITES_KEY: &str = "browserTrustedSites";
/// A consent the user does not answer within this long is a no.
const CONSENT_WAIT: Duration = Duration::from_secs(120);
const DENY: &str = "deny";
/// The saved ad-block choice, under the key the Electron build used.
const ADBLOCK_KEY: &str = "adblockEnabled";
const SETTINGS_KEY: &str = "draggy_settings";
const TRACE_KIND: &str = "The trace kind is console or network.";
const PANE_TAB_ACTION: &str = "The tab action is list, new, select, close or select-agent.";
/// A sign-in, check or sensitive field the user leaves alone this long gives the agent its failure back.
const HANDOFF_WAIT: Duration = Duration::from_secs(300);
/// Page reads for the pane's agent view give up after this, so a stuck page never holds a step.
const FACTS_WAIT: Duration = Duration::from_secs(3);
/// How long a page without CDP has to say its address before the bar hands out nothing.
const HREF_WAIT: Duration = Duration::from_secs(1);
#[cfg(not(windows))]
const PREVIEW_QUALITY: u32 = 60;
const RESUMED: &str = "The user finished this in the browser and handed it back. Call browser_snapshot to see the page as it is now.";

/// The pane's tabs, one child webview each, the counter that names new ones, and what the user has
/// let the agent do. On macOS and Linux the agent's pages live in its own Chrome, so its tab set stays empty.
pub struct Panes {
    data_dir: PathBuf,
    installer: Arc<ChromeInstaller>,
    #[cfg(not(windows))]
    chrome: Arc<ChromeSession>,
    tabs: Mutex<OwnedTabs<Webview>>,
    labels: AtomicU64,
    observer: Arc<Observer>,
    actions: Arc<RateLimit>,
    grants: Mutex<Option<Grants>>,
    action_sessions: Mutex<Vec<String>>,
    consents: Mutex<HashMap<String, oneshot::Sender<String>>>,
    consent_seq: AtomicU64,
    steps: RunningSteps,
    #[cfg(windows)]
    dialogs: Mutex<HashMap<String, Arc<DialogState>>>,
    /// The agent's browsing as the pane's controls see it; steps wait on its changes.
    agent: watch::Sender<AgentSession>,
    traces: Mutex<HashMap<String, Arc<Mutex<Trace>>>>,
    /// Set by Esc in the pane; the agent's steps fail with `halted` until it passes.
    halted_until: Mutex<Option<Instant>>,
    /// The tabs whose user-input listener is installed.
    #[cfg(windows)]
    watched: Mutex<HashSet<String>>,
    /// The tabs sent to an address. Without CDP a tab with no address yet is empty only if it was never sent anywhere.
    sent: Mutex<HashSet<String>>,
    /// Where each tab's load stands. A tab whose loads cannot be watched has no entry and shows its plain address.
    #[cfg(target_os = "macos")]
    loads: Mutex<HashMap<String, PageLoad>>,
    /// Held while the bar's state or the strip's rows are read and sent, so that of two reports the later one is also
    /// sent last. The main thread never takes it, because sending may wait for that thread.
    #[cfg(target_os = "macos")]
    send_order: tokio::sync::Mutex<()>,
}

impl Panes {
    pub fn new(data_dir: &Path) -> Self {
        let agent = watch::Sender::new(AgentSession::new(cfg!(not(windows))));
        Self {
            data_dir: data_dir.to_path_buf(),
            installer: Arc::default(),
            #[cfg(not(windows))]
            chrome: Arc::new(ChromeSession::new(data_dir, agent.subscribe())),
            tabs: Mutex::default(),
            labels: AtomicU64::default(),
            observer: Arc::default(),
            actions: Arc::default(),
            grants: Mutex::default(),
            action_sessions: Mutex::default(),
            consents: Mutex::default(),
            consent_seq: AtomicU64::default(),
            steps: RunningSteps::default(),
            #[cfg(windows)]
            dialogs: Mutex::default(),
            agent,
            traces: Mutex::default(),
            halted_until: Mutex::default(),
            #[cfg(windows)]
            watched: Mutex::default(),
            sent: Mutex::default(),
            #[cfg(target_os = "macos")]
            loads: Mutex::default(),
            #[cfg(target_os = "macos")]
            send_order: tokio::sync::Mutex::default(),
        }
    }

    fn lock(&self) -> MutexGuard<'_, OwnedTabs<Webview>> {
        self.tabs.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// Whether a link the user clicked in the main window may open in their pane tab.
fn user_opens(url: &Url) -> bool {
    matches!(url.scheme(), "http" | "https") && policy::check_typed(url.as_str()).is_ok()
}

pub fn register_all(registry: &mut Registry) {
    register!(registry, "browser-pane:bounds" => pane_bounds);
    register!(registry, "browser-pane:visible" => pane_visible);
    register!(registry, "browser-pane:closed" => pane_closed);
    register!(registry, "browser-navigate" => navigate);
    register!(registry, "browser-tabs" => tabs);
    register!(registry, "browser-history" => history);
    register!(registry, "browser-close" => close_pane);
    register!(registry, "browser-snapshot" => snapshot);
    register!(registry, "browser-get-elements" => get_elements);
    register!(registry, "browser-get-text" => get_text);
    register!(registry, "browser-screenshot" => screenshot);
    register!(registry, "browser-click" => click);
    register!(registry, "browser-type" => type_text);
    register!(registry, "browser-press-key" => press_key);
    register!(registry, "browser-hover" => hover);
    register!(registry, "browser-drag" => drag);
    register!(registry, "browser-scroll" => scroll);
    register!(registry, "browser-select-option" => select_option);
    register!(registry, "browser-wait" => wait);
    register!(registry, "browser-consent:answer" => consent_answer);
    register!(registry, "browser-grants:list" => grants_list);
    register!(registry, "browser-grants:revoke" => grants_revoke);
    register!(registry, "browser-dialog" => answer_dialog);
    register!(registry, "browser-agent:stop" => agent_stop);
    register!(registry, "browser-agent:stop-step" => agent_stop_step);
    register!(registry, "browser-agent:release" => agent_release);
    register!(registry, "browser-agent:pause" => agent_pause);
    register!(registry, "browser-agent:resume" => agent_resume);
    register!(registry, "browser-agent:take-over" => agent_take_over);
    register!(registry, "browser-agent:input" => agent_input);
    register!(registry, "browser-pane:tab" => pane_tab);
    register!(registry, "browser-bar-action" => bar_action);
    register!(registry, "browser-bar-menu" => bar_menu);
    register!(registry, "browser-bar-set-adblock" => bar_set_adblock);
    register!(registry, "browser-trace" => trace);
    register!(registry, "browser-driver:status" => driver_status);
    register!(registry, "browser-driver:install" => driver_install);
    register!(registry, "browser-driver:cancel" => driver_cancel);
    register!(registry, "browser-driver:remove" => driver_remove);
}

async fn pane_bounds(app: AppHandle, args: Vec<Value>) -> Result<Value, IpcError> {
    let Some(limit) = window_limit(&app) else {
        return Ok(json!({ "success": false }));
    };
    let Some(rect) = args
        .first()
        .and_then(|raw| pane::sanitise_bounds(raw, limit))
    else {
        return Ok(json!({ "success": false }));
    };
    let panes = app.state::<Panes>();
    panes.lock().set_bounds(rect);
    apply_layout(&panes);
    Ok(json!({ "success": true }))
}

async fn pane_visible(app: AppHandle, args: Vec<Value>) -> Result<Value, IpcError> {
    let panes = app.state::<Panes>();
    let visible = args.first().is_some_and(truthy);
    panes.lock().set_visible(visible);
    apply_layout(&panes);
    if visible {
        update_session(&app, AgentSession::reopen);
    }
    // A pane that mounts again starts with an empty bar and strip, so it hears where the page is either way.
    broadcast_bar_state(&app).await;
    emit_user_tabs(&app).await;
    emit_agent_state(&app);
    Ok(json!({ "success": true }))
}

pub(crate) async fn navigate(app: AppHandle, args: Vec<Value>) -> Result<Value, IpcError> {
    let url = match policy::check(args.first().and_then(Value::as_str).unwrap_or("")) {
        Ok(url) => url,
        Err(message) => return Ok(pages::failure("refused_url", Some(message))),
    };
    Ok(agent_step(&app, "navigating", None, |_| async {
        let reply = open_page(&app, &url).await;
        refuse_login_wall(&app, reply).await
    })
    .await)
}

/// A navigation that lands on a sign-in form hands over to the user rather than reading on.
async fn refuse_login_wall(app: &AppHandle, reply: Value) -> Value {
    if reply.get("ok").and_then(Value::as_bool) != Some(true) {
        return reply;
    }
    let Some(cdp) = page_cdp(app) else {
        return reply;
    };
    let url = page_url(&cdp).await;
    match pages::page_state(&cdp).await {
        Ok(state) if state.is_login_wall(&url) => pages::failure("login_required", None),
        _ => reply,
    }
}

/// The agent's own headless Chrome loads the page; the user's pane is left alone.
#[cfg(not(windows))]
async fn open_page(app: &AppHandle, url: &Url) -> Value {
    match chrome(app).ensure_active_tab().await {
        Ok(page) => pages::navigate(&page, url.as_str(), NAVIGATE_PACE).await,
        Err(failed) => failed,
    }
}

/// The agent's own pane tab loads the page, so a tab the user has open is never taken.
#[cfg(windows)]
async fn open_page(app: &AppHandle, url: &Url) -> Value {
    let empty = app
        .state::<Panes>()
        .lock()
        .of(TabOwner::Agent)
        .views()
        .is_empty();
    if empty && let Err(failed) = add_tab(app, TabOwner::Agent) {
        return failed;
    }
    let Some(webview) = front_webview(app, TabOwner::Agent) else {
        return pages::failure("pane_unavailable", None);
    };
    if let Err(failed) = guarded(&webview).await {
        return failed;
    }
    let (shown, reply) = tokio::join!(show(app, TabOwner::Agent), load(&webview, url));
    if let Err(failed) = shown {
        return failed;
    }
    reply
}

pub(crate) async fn tabs(app: AppHandle, args: Vec<Value>) -> Result<Value, IpcError> {
    let action = args.first().and_then(Value::as_str).unwrap_or("");
    let options = args.get(1).cloned().unwrap_or(Value::Null);
    let reply = match action {
        "list" => json!({ "ok": true, "tabs": tab_rows(&app).await }),
        "new" | "select" | "close" => {
            agent_step(&app, "navigating", None, |_| async {
                let done = match action {
                    "new" => new_tab(&app, &options).await,
                    "select" => select_tab(&app, &options).await,
                    _ => close_tab(&app, &options).await,
                };
                pane::tabs_after(done, tab_rows(&app)).await
            })
            .await
        }
        _ => pages::failure("invalid_input", Some(TABS_ACTION)),
    };
    Ok(reply)
}

pub(crate) async fn history(app: AppHandle, args: Vec<Value>) -> Result<Value, IpcError> {
    let action = args.first().and_then(Value::as_str).unwrap_or("");
    if !matches!(action, "back" | "forward" | "reload") {
        return Ok(pages::failure("invalid_input", Some(HISTORY_ACTION)));
    }
    Ok(agent_step(&app, "navigating", None, |_| go_history(&app, action)).await)
}

#[cfg(not(windows))]
async fn go_history(app: &AppHandle, action: &str) -> Value {
    let Some(page) = chrome(app).page() else {
        return pages::failure("not_navigated", None);
    };
    if page_url(&page).await == BLANK {
        return pages::failure("not_navigated", None);
    }
    pages::history(&page, action, HISTORY_PACE).await
}

#[cfg(windows)]
async fn go_history(app: &AppHandle, action: &str) -> Value {
    let Some(webview) = front_webview(app, TabOwner::Agent) else {
        return pages::failure("not_navigated", None);
    };
    if webview
        .url()
        .map(|url| url.as_str() == BLANK)
        .unwrap_or(true)
    {
        return pages::failure("not_navigated", None);
    }
    if let Err(failed) = show(app, TabOwner::Agent).await {
        return failed;
    }
    step(&webview, action).await
}

/// The pane's agent driver ends with this; the pane itself stays where it is. The agent's own Chrome
/// quits, so its pages and memory go with the session.
pub(crate) async fn close_pane(app: AppHandle, _args: Vec<Value>) -> Result<Value, IpcError> {
    #[cfg(not(windows))]
    chrome(&app).shutdown().await;
    #[cfg(windows)]
    let _ = app;
    Ok(json!({ "ok": true }))
}

#[cfg(not(windows))]
fn chrome(app: &AppHandle) -> Arc<ChromeSession> {
    app.state::<Panes>().chrome.clone()
}

#[cfg(not(windows))]
async fn new_tab(app: &AppHandle, options: &Value) -> Result<(), Value> {
    let target = match options.get("url") {
        Some(raw) => match policy::check(raw.as_str().unwrap_or("")) {
            Ok(url) => Some(url),
            Err(message) => return Err(pages::failure("refused_url", Some(message))),
        },
        None => None,
    };
    let page = chrome(app).new_tab().await?;
    if let Some(url) = target {
        let _ = pages::navigate(&page, url.as_str(), NAVIGATE_PACE).await;
    }
    Ok(())
}

#[cfg(not(windows))]
async fn select_tab(app: &AppHandle, options: &Value) -> Result<(), Value> {
    match index_of(options.get("index")) {
        Some(at) if chrome(app).select_tab(at) => Ok(()),
        _ => Err(pages::failure("invalid_tab", None)),
    }
}

#[cfg(not(windows))]
async fn close_tab(app: &AppHandle, options: &Value) -> Result<(), Value> {
    match index_of(options.get("index")) {
        Some(at) if chrome(app).close_tab(at).await => Ok(()),
        _ => Err(pages::failure("invalid_tab", None)),
    }
}

#[cfg(not(windows))]
async fn tab_rows(app: &AppHandle) -> Vec<Value> {
    chrome(app).list_tabs().await
}

#[cfg(windows)]
async fn new_tab(app: &AppHandle, options: &Value) -> Result<(), Value> {
    let target = match options.get("url") {
        Some(raw) => match policy::check(raw.as_str().unwrap_or("")) {
            Ok(url) => Some(url),
            Err(message) => return Err(pages::failure("refused_url", Some(message))),
        },
        None => None,
    };
    add_tab(app, TabOwner::Agent)?;
    show(app, TabOwner::Agent).await?;
    if let (Some(url), Some(webview)) = (target, front_webview(app, TabOwner::Agent)) {
        guarded(&webview).await?;
        let _ = load(&webview, &url).await;
    }
    Ok(())
}

#[cfg(windows)]
async fn select_tab(app: &AppHandle, options: &Value) -> Result<(), Value> {
    let Some(at) = index_of(options.get("index")) else {
        return Err(pages::failure("invalid_tab", None));
    };
    let selected = app
        .state::<Panes>()
        .lock()
        .of_mut(TabOwner::Agent)
        .select(at);
    if !selected {
        return Err(pages::failure("invalid_tab", None));
    }
    apply_layout(&app.state::<Panes>());
    show(app, TabOwner::Agent).await
}

#[cfg(windows)]
async fn close_tab(app: &AppHandle, options: &Value) -> Result<(), Value> {
    match index_of(options.get("index")) {
        Some(at) if close_pane_tab(app, TabOwner::Agent, at) => Ok(()),
        _ => Err(pages::failure("invalid_tab", None)),
    }
}

/// Closes a tab's page and what listens to it.
fn close_page(webview: &Webview) {
    let _ = webview.close();
    #[cfg(windows)]
    crate::browser::cdp_webview2::forget(webview);
}

/// Closes one of an owner's tabs and forgets what was tracked for it. The owner's last tab stays.
fn close_pane_tab(app: &AppHandle, owner: TabOwner, at: usize) -> bool {
    let panes = app.state::<Panes>();
    let closed = panes.lock().of_mut(owner).close(at);
    let Some(gone) = closed else {
        return false;
    };
    #[cfg(windows)]
    {
        locked(&panes.dialogs).remove(gone.label());
        locked(&panes.watched).remove(gone.label());
    }
    locked(&panes.traces).remove(gone.label());
    locked(&panes.sent).remove(gone.label());
    #[cfg(target_os = "macos")]
    locked(&panes.loads).remove(gone.label());
    close_page(&gone);
    apply_layout(&panes);
    true
}

/// On Windows the agent browses in its own pane tabs, so closing the pane closes every one of them.
#[cfg(windows)]
fn close_agent_tabs(app: &AppHandle) {
    let panes = app.state::<Panes>();
    let gone = panes.lock().of_mut(TabOwner::Agent).clear();
    for webview in gone {
        locked(&panes.dialogs).remove(webview.label());
        locked(&panes.watched).remove(webview.label());
        locked(&panes.traces).remove(webview.label());
        locked(&panes.sent).remove(webview.label());
        close_page(&webview);
    }
    apply_layout(&panes);
}

#[cfg(windows)]
async fn tab_rows(app: &AppHandle) -> Vec<Value> {
    owner_rows(app, TabOwner::Agent).await
}

/// One row per tab of an owner, numbered within that owner's tabs.
async fn owner_rows(app: &AppHandle, owner: TabOwner) -> Vec<Value> {
    let snapshot: Vec<(Webview, bool)> = {
        let panes = app.state::<Panes>();
        let all = panes.lock();
        let tabs = all.of(owner);
        let front = tabs.front();
        let rows: Vec<(Webview, bool)> = tabs
            .views()
            .iter()
            .enumerate()
            .map(|(at, webview)| (webview.clone(), at == front))
            .collect();
        rows
    };
    let mut rows = Vec::with_capacity(snapshot.len());
    for (at, (webview, active)) in snapshot.into_iter().enumerate() {
        let url = tab_address(&webview);
        let title = page_title(&webview).await;
        rows.push(json!({ "index": at, "active": active, "title": title, "url": url }));
    }
    rows
}

/// The agent's Chrome must have a page open; there is no pane to show.
#[cfg(not(windows))]
async fn ensure_page(app: &AppHandle) -> Result<(), Value> {
    match chrome(app).page() {
        Some(_) => Ok(()),
        None => Err(pages::failure("not_navigated", None)),
    }
}

/// Makes sure the agent has a tab of its own, then that the pane shows it.
#[cfg(windows)]
async fn ensure_page(app: &AppHandle) -> Result<(), Value> {
    let empty = app
        .state::<Panes>()
        .lock()
        .of(TabOwner::Agent)
        .views()
        .is_empty();
    if empty {
        add_tab(app, TabOwner::Agent)?;
    }
    show(app, TabOwner::Agent).await
}

/// Waits, up to `OPEN_WAIT`, for the renderer to put the owner's tab on screen after asking it to.
async fn show(app: &AppHandle, owner: TabOwner) -> Result<(), Value> {
    let ready = app.state::<Panes>().lock().shown(owner);
    if ready {
        return Ok(());
    }
    if owner == TabOwner::Agent && app.state::<Panes>().agent.borrow().is_closed() {
        return Err(closed_failure());
    }
    emit(app, "browser-pane-open", Value::Null);
    let deadline = Instant::now() + OPEN_WAIT;
    loop {
        let ready = app.state::<Panes>().lock().shown(owner);
        if ready {
            return Ok(());
        }
        // The pane mounts after the open event and misses earlier states, so the user's page is resent.
        if let Some(webview) =
            front_webview(app, TabOwner::User).filter(|_| owner == TabOwner::User)
        {
            let url = webview.url().map(|url| url.to_string()).unwrap_or_default();
            let blank = url.is_empty() || url == BLANK;
            if blank || !cfg!(target_os = "macos") {
                emit_load_state(app, &webview, &url, blank, None).await;
            } else {
                broadcast_state(app, &webview).await;
            }
        }
        if Instant::now() >= deadline {
            return Err(pages::failure("pane_unavailable", None));
        }
        tokio::time::sleep(OPEN_POLL).await;
    }
}

fn add_tab(app: &AppHandle, owner: TabOwner) -> Result<(), Value> {
    add_tab_at(app, owner, None).map(|_| ())
}

/// Adds a tab in front: at the end, or at place `at`.
fn add_tab_at(app: &AppHandle, owner: TabOwner, at: Option<usize>) -> Result<Webview, Value> {
    let panes = app.state::<Panes>();
    if panes.lock().of(owner).views().len() >= MAX_TABS {
        return Err(pages::failure("tab_limit", None));
    }
    let webview = create_tab(app, &panes, owner)
        .map_err(|error| pages::failure("pane_unavailable", Some(&error)))?;
    // Checked under the tab lock, so a popup racing the pane's close cannot add a tab after the close cleared them.
    let opened = {
        let mut tabs = panes.lock();
        if owner == TabOwner::Agent && panes.agent.borrow().is_closed() {
            Err((webview, closed_failure()))
        } else {
            let tabs = tabs.of_mut(owner);
            let shown = webview.clone();
            match at {
                Some(at) => tabs.open_at(webview, at),
                None => tabs.open(webview),
            }
            .map(|_| shown)
            .map_err(|extra| (extra, pages::failure("tab_limit", None)))
        }
    };
    let webview = match opened {
        Ok(webview) => webview,
        Err((extra, failed)) => {
            close_page(&extra);
            return Err(failed);
        }
    };
    apply_layout(&panes);
    Ok(webview)
}

/// No page gets the microphone or the camera. A Mac grants them to the whole app, and its web views then say yes to
/// every page that asks. Anything else keeps the web view's own answer.
fn page_permission(kind: PermissionKind) -> PermissionResponse {
    match kind {
        PermissionKind::Microphone | PermissionKind::Camera => PermissionResponse::Deny,
        _ => PermissionResponse::Default,
    }
}

/// A hidden child webview of the main window, allowed to browse only http, https and about pages, and no private
/// address in the agent's tabs.
fn create_tab(app: &AppHandle, panes: &Panes, owner: TabOwner) -> Result<Webview, String> {
    let window = app
        .get_window(MAIN_WINDOW)
        .ok_or("the main window is not open")?;
    let label = format!(
        "{PANE_LABEL}{}",
        panes.labels.fetch_add(1, Ordering::Relaxed)
    );
    let blank = Url::parse(BLANK).map_err(|error| error.to_string())?;
    let opener = app.clone();
    let from = label.clone();
    let agent_owned = owner == TabOwner::Agent;
    // Set only on Windows, the first time the hook that reads WebView2's click flag runs in the person's tab.
    let hook_ran = Arc::new(AtomicBool::new(false));
    let builder = WebviewBuilder::new(&label, WebviewUrl::External(blank))
        // Tauri's own drop handler would keep a file from a page that takes uploads.
        .disable_drag_drop_handler()
        .on_navigation(move |url: &Url| may_navigate(url, agent_owned))
        .on_permission_request(|_, kind| page_permission(kind))
        .on_new_window({
            let hook_ran = hook_ran.clone();
            move |url: Url, _features| {
                let via = Via::Closure {
                    hook_ran: hook_ran.load(Ordering::Relaxed),
                };
                let app = opener.clone();
                let from = from.clone();
                tauri::async_runtime::spawn(async move {
                    open_link(&app, url, owner, &from, via).await
                });
                NewWindowResponse::Deny
            }
        });
    let builder = if agent_owned {
        builder
    } else {
        builder.initialization_script(LINK_CLICKS)
    };
    // With no CDP events to watch, the bar follows the page through its load events.
    #[cfg(not(windows))]
    let builder = {
        let watcher = app.clone();
        builder.on_page_load(move |webview, payload| {
            let loading = matches!(payload.event(), tauri::webview::PageLoadEvent::Started);
            #[cfg(target_os = "macos")]
            {
                let url = payload.url().to_string();
                let step = if loading {
                    LoadStep::Shown { url }
                } else {
                    LoadStep::Finished
                };
                if follow_load(&watcher, &webview, step) {
                    return;
                }
            }
            emit_bar_state(
                &watcher,
                &webview,
                bar_state(payload.url().as_str(), "", loading, None, [true, true]),
            );
            let app = watcher.clone();
            tauri::async_runtime::spawn(async move { emit_user_tabs(&app).await });
        })
    };
    let webview = window
        .add_child(
            builder,
            LogicalPosition::new(0.0, 0.0),
            LogicalSize::new(1.0, 1.0),
        )
        .map_err(|error| error.to_string())?;
    webview.hide().map_err(|error| error.to_string())?;
    #[cfg(windows)]
    crate::browser::adblock::install(&webview);
    #[cfg(not(windows))]
    crate::browser::content_rules::apply(&webview);
    #[cfg(windows)]
    if owner == TabOwner::User {
        watch_new_windows(app, &webview, hook_ran);
    }
    #[cfg(windows)]
    if agent_owned {
        guard::guard_pane(WebView2Cdp::new(webview.clone()));
    }
    #[cfg(target_os = "linux")]
    crate::reload_key::watch(&webview);
    #[cfg(target_os = "macos")]
    {
        locked(&panes.loads).insert(label.clone(), PageLoad::default());
        let (follower, tab) = (app.clone(), webview.clone());
        let refused = app.clone();
        load_watch::watch(
            &webview,
            move |step| {
                follow_load(&follower, &tab, step);
            },
            move || {
                tracing::warn!(target: "window.browser.pane", "failed page loads are not reported");
                locked(&refused.state::<Panes>().loads).remove(&label);
            },
        )
        .map_err(|error| error.to_string())?;
    }
    // The trace starts with the tab, as Electron's does, so early console lines are kept.
    trace_of(app, &webview);
    watch_tab(app, &webview);
    app.state::<AppState>()
        .diag
        .info("window.browser.pane", "pane tab created", None);
    Ok(webview)
}

/// Settles each page as it loads: repaints the agent frame, adds cosmetic rules and updates the bar.
#[cfg(windows)]
fn watch_tab(app: &AppHandle, webview: &Webview) {
    let app = app.clone();
    let label = webview.label().to_owned();
    let page = webview.clone();
    let cdp = WebView2Cdp::new(webview.clone());
    let mut loaded = cdp.subscribe("Page.domContentEventFired");
    let mut navigated = cdp.subscribe("Page.frameNavigated");
    let mut requested = cdp.subscribe("Page.frameRequestedNavigation");
    tauri::async_runtime::spawn(async move {
        loop {
            tokio::select! {
                event = loaded.recv() => {
                    if matches!(event, Err(broadcast::error::RecvError::Closed)) {
                        break;
                    }
                    settle_page(&app, &cdp).await;
                }
                event = requested.recv() => {
                    let Ok(event) = event else { break };
                    if let Some(url) = event["url"].as_str() {
                        register_pre_script(&cdp, &label, &event, url).await;
                    }
                }
                event = navigated.recv() => {
                    let Ok(event) = event else { break };
                    // Only the top frame counts; the host is logged, never the path or query.
                    let frame = &event["frame"];
                    if frame.get("parentId").is_some() {
                        continue;
                    }
                    if let Some(host) = frame["url"].as_str().and_then(host_of) {
                        app.state::<AppState>().diag.info(
                            "window.browser.pane",
                            "page navigated",
                            Some(json!({ "host": host })),
                        );
                    }
                    if front_label(&app).as_deref() == Some(label.as_str())
                        || popout_bar_of(&label).is_some()
                    {
                        broadcast_state(&app, &page).await;
                        emit_user_tabs(&app).await;
                    }
                }
            }
        }
    });
}

/// The page scripts installed before a page's own scripts, by page label, so each can be replaced.
#[cfg(windows)]
static PRE_SCRIPTS: Mutex<Option<HashMap<String, String>>> = Mutex::new(None);

/// Before a top-frame navigation starts, installs the page's scriptlets so they run before page
/// scripts. Subframe navigations are ignored.
#[cfg(windows)]
async fn register_pre_script(cdp: &WebView2Cdp, label: &str, event: &Value, url: &str) {
    let top = cdp.call("Page.getFrameTree", json!({})).await;
    let top_id = top
        .ok()
        .and_then(|tree| tree["frameTree"]["frame"]["id"].as_str().map(str::to_owned));
    if top_id.as_deref() != event["frameId"].as_str() {
        return;
    }
    install_pre_script(cdp, label, url).await;
}

/// Replaces the page's pre-document script with the one for `url`, or removes it when there is none.
#[cfg(windows)]
async fn install_pre_script(cdp: &WebView2Cdp, label: &str, url: &str) {
    let previous = {
        let mut map = PRE_SCRIPTS.lock().unwrap_or_else(PoisonError::into_inner);
        map.get_or_insert_with(HashMap::new).remove(label)
    };
    if let Some(identifier) = previous {
        let _ = cdp
            .call(
                "Page.removeScriptToEvaluateOnNewDocument",
                json!({ "identifier": identifier }),
            )
            .await;
    }
    let Some(rules) = adblock::page_rules(url) else {
        return;
    };
    if rules.script.is_empty() {
        return;
    }
    if let Ok(result) = cdp
        .call(
            "Page.addScriptToEvaluateOnNewDocument",
            json!({ "source": rules.script }),
        )
        .await
        && let Some(identifier) = result["identifier"].as_str()
    {
        let mut map = PRE_SCRIPTS.lock().unwrap_or_else(PoisonError::into_inner);
        map.get_or_insert_with(HashMap::new)
            .insert(label.to_owned(), identifier.to_owned());
    }
}

#[cfg(not(windows))]
fn watch_tab(_app: &AppHandle, _webview: &Webview) {}

/// Notes what WebKit reported about a tab's page, and shows it in the bar and the strip. False if the tab's loads are
/// not watched.
#[cfg(target_os = "macos")]
fn follow_load(app: &AppHandle, webview: &Webview, step: LoadStep) -> bool {
    if with_load(webview, |load| load.step(step)).is_none() {
        return false;
    }
    send_load(app, webview);
    true
}

#[cfg(target_os = "macos")]
fn send_load(app: &AppHandle, webview: &Webview) {
    let app = app.clone();
    let webview = webview.clone();
    tauri::async_runtime::spawn(async move {
        broadcast_state(&app, &webview).await;
        emit_user_tabs(&app).await;
    });
}

/// Runs `act` on the state of a tab's load, if the tab is open and its loads are watched.
#[cfg(target_os = "macos")]
fn with_load<T>(webview: &Webview, act: impl FnOnce(&mut PageLoad) -> T) -> Option<T> {
    let panes = webview.try_state::<Panes>()?;
    locked(&panes.loads).get_mut(webview.label()).map(act)
}

/// The process behind a page ended, and with it any load, about which WebKit then reports nothing more. Reloading would
/// bring back the page before the address that the tab still waits for, so that address is asked for again.
#[cfg(target_os = "macos")]
pub(crate) fn load_again(webview: &Webview) {
    let repeat = with_load(webview, PageLoad::repeat).flatten();
    let done = match repeat.and_then(|address| Url::parse(&address).ok()) {
        Some(url) => begin_load(webview, &url),
        None => {
            // A failure shown over the page goes with it, as if the person had gone back.
            if with_load(webview, PageLoad::leave).is_some() {
                send_load(webview.app_handle(), webview);
            }
            webview.reload()
        }
    };
    if let Err(error) = done {
        tracing::warn!(target: "window.browser.pane", %error, "a page whose process ended did not load again");
    }
}

/// The address a tab was sent to and does not show, because its page is not there yet or failed.
#[cfg(target_os = "macos")]
fn missing_address(webview: &Webview) -> Option<Url> {
    let address = with_load(webview, |load| load.missing_address().map(str::to_owned))??;
    Url::parse(&address).ok()
}

/// The address of a tab, as its row in the strip shows it.
fn tab_address(webview: &Webview) -> String {
    let url = webview.url().map(|url| url.to_string()).unwrap_or_default();
    #[cfg(target_os = "macos")]
    if let Some(address) = with_load(webview, |load| load.address(&url).to_owned()) {
        return address;
    }
    url
}

/// The user's front tab, the one whose state the bar shows.
fn front_label(app: &AppHandle) -> Option<String> {
    front_webview(app, TabOwner::User).map(|webview| webview.label().to_owned())
}

fn host_of(raw: &str) -> Option<String> {
    Url::parse(raw).ok()?.host_str().map(str::to_owned)
}

#[cfg(windows)]
async fn settle_page(app: &AppHandle, cdp: &WebView2Cdp) {
    if let Some(script) = overlay::repaint_script(accent(app)) {
        let _ = overlay::run(cdp, &script).await;
    }
    let Ok(href) = pages::evaluate(cdp, "location.href").await else {
        return;
    };
    let Some(rules) = href.as_str().and_then(adblock::page_rules) else {
        return;
    };
    // Scriptlets patch the page's own globals, so they run in the main world, not the isolated one.
    if !rules.script.is_empty() {
        let _ = cdp
            .call(
                "Runtime.evaluate",
                json!({ "expression": rules.script, "returnByValue": true }),
            )
            .await;
    }
    let mut css = rules.css.clone();
    if !rules.generichide {
        let probe = "({ classes: [...new Set([...document.querySelectorAll('[class]')].flatMap((el) => [...el.classList]))], ids: [...document.querySelectorAll('[id]')].map((el) => el.id) })";
        if let Ok(page) = pages::evaluate(cdp, probe).await {
            let names = |key: &str| -> Vec<String> {
                page[key]
                    .as_array()
                    .map(|items| {
                        items
                            .iter()
                            .filter_map(Value::as_str)
                            .map(str::to_owned)
                            .collect()
                    })
                    .unwrap_or_default()
            };
            css.push_str(&adblock::generic_css(
                &names("classes"),
                &names("ids"),
                &rules.exceptions,
            ));
        }
    }
    let _ = overlay::run(cdp, &adblock::style_script(&css)).await;
}

/// Puts each tab where the pane says: the front tab at the stored rectangle while shown, the rest hidden.
fn apply_layout(panes: &Panes) {
    let tabs = panes.lock();
    for (webview, slot) in tabs.layout() {
        match slot {
            Some(bounds) => {
                let _ = webview.set_bounds(rect_of(bounds));
                let _ = webview.show();
            }
            None => {
                let _ = webview.hide();
            }
        }
    }
}

fn rect_of(bounds: Bounds) -> Rect {
    Rect {
        position: Position::Physical(PhysicalPosition::new(bounds.x as i32, bounds.y as i32)),
        size: Size::Physical(PhysicalSize::new(bounds.width as u32, bounds.height as u32)),
    }
}

fn window_limit(app: &AppHandle) -> Option<(f64, f64)> {
    let size = app.get_window(MAIN_WINDOW)?.inner_size().ok()?;
    Some((f64::from(size.width), f64::from(size.height)))
}

fn front_webview(app: &AppHandle, owner: TabOwner) -> Option<Webview> {
    app.state::<Panes>().lock().of(owner).current().cloned()
}

/// The tab index a renderer sent, read the way `Number(index)` reads it.
fn index_of(value: Option<&Value>) -> Option<usize> {
    let number = match value? {
        Value::Number(number) => number.as_f64()?,
        Value::String(text) => text.trim().parse::<f64>().ok()?,
        _ => return None,
    };
    (number.is_finite() && number >= 0.0 && number.fract() == 0.0).then_some(number as usize)
}

/// JavaScript truthiness for the visibility flag.
fn truthy(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(flag) => *flag,
        Value::Number(number) => number.as_f64().is_some_and(|n| n != 0.0),
        Value::String(text) => !text.is_empty(),
        Value::Array(_) | Value::Object(_) => true,
    }
}

#[cfg(windows)]
async fn load(webview: &Webview, url: &Url) -> Value {
    locked(&webview.state::<Panes>().sent).insert(webview.label().to_owned());
    let cdp = WebView2Cdp::new(webview.clone());
    // Our own navigations skip the frame request event, so the scriptlets are set here.
    install_pre_script(&cdp, webview.label(), url.as_str()).await;
    pages::navigate(&cdp, url.as_str(), NAVIGATE_PACE).await
}

/// WKWebView and WebKitGTK have no CDP, so the pane loads the address directly and the page-load
/// handler set in `create_tab` reports back to the bar.
#[cfg(not(windows))]
async fn load(webview: &Webview, url: &Url) -> Value {
    locked(&webview.state::<Panes>().sent).insert(webview.label().to_owned());
    match begin_load(webview, url) {
        Ok(()) => json!({ "ok": true, "title": "", "url": url.as_str() }),
        Err(error) => pages::failure("navigation_failed", Some(&error.to_string())),
    }
}

/// Waits for the request guard before the agent's tab leaves its blank page.
#[cfg(windows)]
async fn guarded(webview: &Webview) -> Result<(), Value> {
    if guard::arm(&WebView2Cdp::new(webview.clone())).await {
        return Ok(());
    }
    Err(pages::failure(
        "pane_unavailable",
        Some("The browser's address check could not start, so nothing was loaded."),
    ))
}

#[cfg(not(any(windows, target_os = "macos")))]
fn begin_load(webview: &Webview, url: &Url) -> tauri::Result<()> {
    webview.navigate(url.clone())
}

#[cfg(target_os = "macos")]
fn begin_load(webview: &Webview, url: &Url) -> tauri::Result<()> {
    let Some(request) = with_load(webview, |load| load.ask(url.as_str())) else {
        return webview.navigate(url.clone());
    };
    load_watch::load(webview, url, request)?;
    let webview = webview.clone();
    tauri::async_runtime::spawn(async move {
        let awaits = || with_load(&webview, |load| load.awaits(request)) == Some(true);
        load_watch::end_dropped(&webview, request, awaits).await;
    });
    Ok(())
}

#[cfg(windows)]
async fn step(webview: &Webview, action: &str) -> Value {
    pages::history(&WebView2Cdp::new(webview.clone()), action, HISTORY_PACE).await
}

#[cfg(not(windows))]
async fn step(webview: &Webview, action: &str) -> Value {
    #[cfg(target_os = "macos")]
    if let Some(done) = step_off_history(webview, action).await {
        return done;
    }
    let done = match history_script(action) {
        Some(script) => webview.eval(script),
        None if action == "reload" => webview.reload(),
        None => {
            return pages::failure(
                "invalid_input",
                Some("The history action is back, forward or reload."),
            );
        }
    };
    match done {
        Ok(()) => json!({ "ok": true }),
        Err(error) => pages::failure("navigation_failed", Some(&error.to_string())),
    }
}

/// A page that failed or is not there yet is not in WebKit's history: the page before it still is, under the error
/// panel. So reload asks for the missing address again, and back only uncovers that page.
#[cfg(target_os = "macos")]
async fn step_off_history(webview: &Webview, action: &str) -> Option<Value> {
    match action {
        "reload" => Some(load(webview, &missing_address(webview)?).await),
        "back" if with_load(webview, |load| load.failure().is_some())? => {
            with_load(webview, PageLoad::leave);
            Some(json!({ "ok": true }))
        }
        _ => None,
    }
}

/// The page script for a history step where there is no CDP to ask. Reload has none: the webview's own reload
/// retries an address that failed, where the page's location.reload() reloads WebKit's error page as about:blank.
#[cfg(any(not(windows), test))]
fn history_script(action: &str) -> Option<&'static str> {
    match action {
        "back" => Some("history.back()"),
        "forward" => Some("history.forward()"),
        _ => None,
    }
}

#[cfg(windows)]
async fn page_title(webview: &Webview) -> String {
    pages::title(&WebView2Cdp::new(webview.clone())).await
}

/// WKWebView and WebKitGTK pages cannot be asked for their title, so the strip shows the host.
#[cfg(not(windows))]
async fn page_title(_webview: &Webview) -> String {
    String::new()
}

// The agent's page steps. Reads run straight; acting steps go through `acting`, which applies the
// rate limit, the site gate and the after-check for a verification page.

/// The page driver on this platform: the WebView2 pane on Windows, the agent's own Chrome elsewhere.
#[cfg(windows)]
type PageCdp = AgentInput<WebView2Cdp>;

#[cfg(not(windows))]
type PageCdp = WsSession;

#[cfg(windows)]
fn page_cdp(app: &AppHandle) -> Option<PageCdp> {
    front_webview(app, TabOwner::Agent).map(|webview| AgentInput::new(WebView2Cdp::new(webview)))
}

#[cfg(windows)]
fn cdp_of(webview: &Webview) -> Option<PageCdp> {
    Some(AgentInput::new(WebView2Cdp::new(webview.clone())))
}

#[cfg(not(windows))]
fn cdp_of(_webview: &Webview) -> Option<PageCdp> {
    None
}

#[cfg(not(windows))]
fn page_cdp(app: &AppHandle) -> Option<PageCdp> {
    chrome(app).page()
}

/// Installs the user-input listener once per tab and re-arms the page's part of it.
#[cfg(windows)]
async fn arm_input(app: &AppHandle, cdp: &PageCdp) {
    let Some(webview) = front_webview(app, TabOwner::Agent) else {
        return;
    };
    let label = webview.label().to_owned();
    if locked(&app.state::<Panes>().watched).insert(label) {
        start_input_watch(app, webview);
    }
    let _ = pages::evaluate(cdp, input_watch::WATCH).await;
}

#[cfg(not(windows))]
async fn arm_input(_app: &AppHandle, _cdp: &PageCdp) {}

/// Listens for the page's binding calls for as long as the tab lives, as the trace pump does.
#[cfg(windows)]
fn start_input_watch(app: &AppHandle, webview: Webview) {
    let cdp = Arc::new(WebView2Cdp::new(webview));
    let mut rx = cdp.subscribe("Runtime.bindingCalled");
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        let _ = cdp.call("Runtime.enable", json!({})).await;
        let _ = cdp
            .call(
                "Runtime.addBinding",
                json!({ "name": input_watch::BINDING }),
            )
            .await;
        loop {
            match rx.recv().await {
                Ok(params) => {
                    if let Some(input) = input_watch::classify(&params) {
                        on_input(&app, input);
                    }
                }
                Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {}
                Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
            }
        }
    });
}

/// Esc stops the agent and keeps it off for a while; any other press in its tab takes it over.
#[cfg(windows)]
fn on_input(app: &AppHandle, input: Input) {
    if input == Input::Escape {
        halt(app);
        update_session(app, AgentSession::stop);
    } else if update_session(app, AgentSession::take_over) {
        let app = app.clone();
        tauri::async_runtime::spawn(async move { hide_overlay(&app).await });
    }
}

fn halt(app: &AppHandle) {
    *locked(&app.state::<Panes>().halted_until) =
        Some(Instant::now() + crate::browser::input_watch::HALT);
}

fn halted(app: &AppHandle) -> bool {
    locked(&app.state::<Panes>().halted_until).is_some_and(|until| Instant::now() < until)
}

/// Paints the agent's frame, moving the cursor to a point when one is given. A failed paint is not a failed step.
#[cfg(windows)]
async fn paint(cdp: &impl Cdp, point: Option<(f64, f64)>, click: bool, accent: &str) {
    overlay::hold(point);
    let script = overlay::paint_script(point, click, false, accent);
    let _ = overlay::run(cdp, &script).await;
}

/// Nobody watches the headless Chrome, so nothing is painted and screenshots stay clean.
#[cfg(not(windows))]
async fn paint(_cdp: &impl Cdp, _point: Option<(f64, f64)>, _click: bool, _accent: &str) {}

/// Shows the cursor travel to the point, then the press, before a click.
#[cfg(windows)]
async fn point_at(cdp: &impl Cdp, point: (f64, f64), accent: &str) {
    paint(cdp, Some(point), false, accent).await;
    sleep(Duration::from_millis(400)).await;
    paint(cdp, Some(point), true, accent).await;
}

#[cfg(not(windows))]
async fn point_at(_cdp: &impl Cdp, _point: (f64, f64), _accent: &str) {}

/// The saved accent colour, which the agent's frame is painted in.
fn accent(app: &AppHandle) -> &'static str {
    let raw = app
        .state::<AppState>()
        .storage
        .handle()
        .and_then(|store| store.get_value(SETTINGS_KEY).ok().flatten());
    overlay::accent_of(raw.as_deref())
}

/// Takes the agent's frame off the page once the run is over or the user has taken it.
#[cfg(not(windows))]
async fn hide_overlay(_app: &AppHandle) {}

#[cfg(windows)]
async fn hide_overlay(app: &AppHandle) {
    let Some(cdp) = page_cdp(app) else {
        return;
    };
    overlay::release();
    let _ = overlay::run(&cdp, &overlay::hide_script()).await;
}

async fn with_page<F, Fut>(app: &AppHandle, f: F) -> Value
where
    F: FnOnce(Arc<PageCdp>) -> Fut,
    Fut: Future<Output = Value>,
{
    let Some(cdp) = page_cdp(app) else {
        return pages::failure("pane_unavailable", None);
    };
    arm_input(app, &cdp).await;
    // A dialog freezes the page, so every step hears about it first.
    if let Some(open) = dialogs_of(app).and_then(|state| state.pending()) {
        let message = format!(
            "A {} dialog is open: \"{}\". Call browser_dialog to answer it.",
            open.kind, open.message
        );
        return pages::failure("dialog_open", Some(&message));
    }
    f(Arc::new(cdp)).await
}

fn settle(result: Result<Value, Fail>) -> Value {
    result.unwrap_or_else(|failure| failure.reply())
}

fn panes_parts(app: &AppHandle) -> (Arc<Observer>, Arc<RateLimit>) {
    let panes = app.state::<Panes>();
    (panes.observer.clone(), panes.actions.clone())
}

tokio::task_local! {
    /// The chat whose model runs the acting step, so a question the step asks can say which chat it is.
    static ASKING_CHAT: String;
}

/// Who runs an acting step: the chat, and an id for the step that a stop can name.
struct Caller {
    chat: String,
    step: String,
}

impl Caller {
    fn of(arg: Option<&Value>) -> Self {
        let text = |key: &str| {
            let value = arg.and_then(|arg| arg.get(key)).and_then(Value::as_str);
            value.unwrap_or_default().to_owned()
        };
        Self {
            chat: text("chatId"),
            step: text("stepId"),
        }
    }
}

/// Runs one acting step for `caller`: the rate limit, the site gate, then the step and a check for a verification page.
async fn acting<F, Fut>(
    app: &AppHandle,
    caller: Caller,
    step: &'static str,
    target_ref: Option<String>,
    f: F,
) -> Value
where
    F: FnOnce(Arc<PageCdp>) -> Fut,
    Fut: Future<Output = Result<Value, Fail>>,
{
    if halted(app) {
        return pages::failure("halted", None);
    }
    let (_, actions) = panes_parts(app);
    if !actions.take() {
        return pages::failure("rate_limited", None);
    }
    let gate = app.clone();
    let panes = app.state::<Panes>();
    let running = panes.steps.begin(&caller.step);
    let run = agent_step(app, step, target_ref, |since| async move {
        let work = with_page(app, move |cdp| async move {
            let before = pages::evaluate(&*cdp, SIGNATURE)
                .await
                .unwrap_or(Value::Null);
            let url = before
                .get("url")
                .and_then(Value::as_str)
                .unwrap_or_default();
            let allowed = tokio::select! {
                biased;
                signal = ended(&gate, since) => return stop_failure(signal),
                allowed = site_gate(&gate, url) => allowed,
            };
            if !allowed {
                return pages::failure("site_denied", None);
            }
            let Some(dialogs) = dialogs_of(&gate) else {
                return pages::failure("pane_unavailable", None);
            };
            paint(&*cdp, None, false, accent(app)).await;
            // A click that raises an alert never returns until the alert is answered.
            let mut out = tokio::select! {
                // First, so a stop or take-over that is there already comes before the action's first call.
                biased;
                signal = interrupted(&gate, since) => {
                    if signal == ControlSignal::Takeover {
                        return wait_takeover(&gate, since, &cdp).await;
                    }
                    return stop_failure(signal);
                }
                result = f(cdp.clone()) => match result {
                    Ok(out) => out,
                    Err(failure) => return failure.reply(),
                },
                () = dialogs.opened() => json!({}),
            };
            sleep(Duration::from_millis(500)).await;
            if let Some(open) = dialogs.pending() {
                return json!({
                    "ok": true,
                    "url": page_url(&cdp).await,
                    "dialog": open.to_value(),
                });
            }
            let state = pages::page_state(&*cdp).await.ok();
            if state.as_ref().is_some_and(|state| state.is_bot_challenge()) {
                return pages::failure("human_verification", None);
            }
            let after = pages::evaluate(&*cdp, SIGNATURE)
                .await
                .unwrap_or(Value::Null);
            let after_url = after.get("url").and_then(Value::as_str).unwrap_or_default();
            // Only a step that lands on a sign-in page hands over, so a resumed page does not ask again.
            if before.get("url") != after.get("url")
                && state.is_some_and(|state| state.is_login_wall(after_url))
            {
                return pages::failure("login_required", None);
            }
            let changed = if before.get("url") != after.get("url") {
                format!(
                    "The page navigated to {}.",
                    after.get("url").and_then(Value::as_str).unwrap_or_default()
                )
            } else if before != after {
                "The page changed in place. Call browser_snapshot to see what is new.".to_owned()
            } else {
                "Nothing visibly changed on the page.".to_owned()
            };
            if let Some(map) = out.as_object_mut() {
                map.insert("ok".into(), json!(true));
                map.insert(
                    "title".into(),
                    after.get("title").cloned().unwrap_or(Value::Null),
                );
                map.insert(
                    "url".into(),
                    after.get("url").cloned().unwrap_or(Value::Null),
                );
                map.insert("changed".into(), json!(changed));
            }
            out
        });
        let done = running.run(work).await;
        done.unwrap_or_else(|| pages::failure(StopCause::User.failure_code(), None))
    });
    ASKING_CHAT.scope(caller.chat, run).await
}

/// Where a pane page may go. A page in the agent's tab cannot send it to a loopback or private address,
/// which the agent may not open itself.
fn may_navigate(url: &Url, agent_owned: bool) -> bool {
    match url.scheme() {
        "about" => true,
        "http" | "https" => !agent_owned || policy::check(url.as_str()).is_ok(),
        _ => false,
    }
}

/// One agent step as the pane shows it: held while the user has the browser, announced, run, then handed to
/// the user when it reached a sign-in, a check or a sensitive field. `run` gets the stop count it started at.
async fn agent_step<F, Fut>(
    app: &AppHandle,
    step: &'static str,
    target_ref: Option<String>,
    run: F,
) -> Value
where
    F: FnOnce(u64) -> Fut,
    Fut: Future<Output = Value>,
{
    #[cfg(not(windows))]
    if let Some(reply) = missing_driver(&app.state::<Panes>()) {
        // A renderer that read a stale Ready still offers the tools, so it hears the status again.
        if let Some(status) = step_blocked(&app.state::<Panes>(), &reply) {
            emit(app, "browser-driver:status", json!(status));
        }
        return reply;
    }
    let since = app.state::<Panes>().agent.borrow().stops();
    if let Err(stopped) = await_control(app, since).await {
        return stopped;
    }
    let mut began = None;
    update_session(app, |session| {
        began = session.begin_step(step, target_ref);
        began.is_some()
    });
    let Some(starting) = began else {
        return closed_failure();
    };
    // The pane opens as the agent starts browsing, so the user can watch and step in.
    if starting {
        emit(app, "browser-pane-open", Value::Null);
    }
    let rx = app.state::<Panes>().agent.subscribe();
    let reply = match unless_closed(rx, since, run(since)).await {
        Ok(reply) => reply,
        Err(closed) => return closed,
    };
    // Chrome can be removed while a step waits for it, and its launch can find the sandbox blocked.
    #[cfg(not(windows))]
    if let Some("driver_not_installed" | "sandbox_blocked") =
        reply.pointer("/error/code").and_then(Value::as_str)
    {
        if let Some(status) = step_blocked(&app.state::<Panes>(), &reply) {
            emit(app, "browser-driver:status", json!(status));
        }
        if starting {
            update_session(app, AgentSession::release);
        }
        return reply;
    }
    let reply = match handoff_kind(&reply) {
        Some(kind) => hand_off(app, since, kind, reply).await,
        None => reply,
    };
    let (url, title, preview) = page_facts(app).await;
    update_session(app, |session| session.end_step(url, title, preview));
    reply
}

/// Runs a step unless the user closes the pane first, which ends it at once with the closed failure.
async fn unless_closed(
    rx: watch::Receiver<AgentSession>,
    since: u64,
    step: impl Future<Output = Value>,
) -> Result<Value, Value> {
    let closed = signal_where(rx, since, |signal| {
        signal == ControlSignal::Stopped(StopCause::PaneClosed)
    });
    tokio::select! {
        reply = step => Ok(reply),
        signal = closed => Err(stop_failure(signal)),
    }
}

/// The status every view must hear when a step found Chrome's sandbox blocked, by its own launch or an earlier one.
/// The browser stays off until a probe passes.
#[cfg(not(windows))]
fn step_blocked(panes: &Panes, reply: &Value) -> Option<DriverStatus> {
    (reply.pointer("/error/code")? == "sandbox_blocked").then(|| {
        panes.installer.sandbox_failed_at_launch();
        panes.installer.status(&panes.data_dir)
    })
}

/// A step's reply when the agent's Chrome is not set up or cannot start here. It ends the step before the session
/// starts.
#[cfg(not(windows))]
fn missing_driver(panes: &Panes) -> Option<Value> {
    match panes.installer.status(&panes.data_dir) {
        DriverStatus::Ready { .. } => None,
        DriverStatus::Unavailable(crate::browser::chrome_install::Unavailable::Sandbox {
            ..
        }) => Some(pages::failure("sandbox_blocked", None)),
        _ => Some(pages::failure("driver_not_installed", None)),
    }
}

/// The failures only the user can get past. The agent never solves a check or fills a password.
fn handoff_kind(reply: &Value) -> Option<HandoffKind> {
    match reply.pointer("/error/code").and_then(Value::as_str)? {
        "human_verification" => Some(HandoffKind::Captcha),
        "login_required" => Some(HandoffKind::Login),
        "needs_user" => Some(HandoffKind::SensitiveField),
        _ => None,
    }
}

/// Waits for the user to deal with the page. Resume gives the model the page as it is now; Stop or
/// silence gives it a failure.
async fn hand_off(app: &AppHandle, since: u64, kind: HandoffKind, reply: Value) -> Value {
    let Some(cdp) = page_cdp(app) else {
        return reply;
    };
    let host = host_of(&page_url(&cdp).await).unwrap_or_default();
    update_session(app, |session| {
        session.needs_user(HandoffInfo { kind, host })
    });
    let (url, title, preview) = page_facts(app).await;
    update_session(app, |session| session.show_page(url, title, preview));
    let rx = app.state::<Panes>().agent.subscribe();
    match handoff_end(rx, since, HANDOFF_WAIT).await {
        ControlSignal::Running => json!({
            "ok": true,
            "resumed": true,
            "url": page_url(&cdp).await,
            "title": pages::title(&cdp).await,
            "changed": RESUMED,
        }),
        signal @ ControlSignal::Stopped(_) => stop_failure(signal),
        _ => {
            update_session(app, AgentSession::resume);
            reply
        }
    }
}

/// How a hand-off ends: `Running` on Resume, `Stopped` on Stop, `NeedsUser` when nobody came within `wait`.
/// Once the user takes over there is no deadline, as signing in can take a while.
async fn handoff_end(
    mut rx: watch::Receiver<AgentSession>,
    since: u64,
    wait: Duration,
) -> ControlSignal {
    let deadline = sleep(wait);
    tokio::pin!(deadline);
    loop {
        let signal = rx.borrow_and_update().signal(since);
        match signal {
            ControlSignal::Running | ControlSignal::Stopped(_) => return signal,
            ControlSignal::NeedsUser => tokio::select! {
                changed = rx.changed() => if changed.is_err() { return ControlSignal::Stopped(StopCause::User) },
                () = &mut deadline => return ControlSignal::NeedsUser,
            },
            ControlSignal::Paused | ControlSignal::Takeover => {
                if rx.changed().await.is_err() {
                    return ControlSignal::Stopped(StopCause::User);
                }
            }
        }
    }
}

/// Resolves with the first signal that `done` accepts for a step started at `since`.
async fn signal_where(
    mut rx: watch::Receiver<AgentSession>,
    since: u64,
    done: impl Fn(ControlSignal) -> bool,
) -> ControlSignal {
    loop {
        let signal = rx.borrow_and_update().signal(since);
        if done(signal) {
            return signal;
        }
        if rx.changed().await.is_err() {
            return ControlSignal::Stopped(StopCause::User);
        }
    }
}

/// Holds a step while the user has paused, taken over or been asked; a Stop fails it.
async fn await_control(app: &AppHandle, since: u64) -> Result<(), Value> {
    let rx = app.state::<Panes>().agent.subscribe();
    let initial = rx.borrow().signal(since);
    if matches!(
        initial,
        ControlSignal::Paused | ControlSignal::Takeover | ControlSignal::NeedsUser
    ) {
        emit(app, "browser-pane-open", Value::Null);
    }
    match signal_where(rx, since, |signal| {
        matches!(signal, ControlSignal::Running | ControlSignal::Stopped(_))
    })
    .await
    {
        ControlSignal::Running => Ok(()),
        signal => Err(stop_failure(signal)),
    }
}

/// Holds an interrupted action while the user is in control, with no deadline, until Resume or Stop.
async fn wait_takeover(app: &AppHandle, since: u64, cdp: &PageCdp) -> Value {
    let (url, title, preview) = page_facts(app).await;
    update_session(app, |session| session.show_page(url, title, preview));
    let rx = app.state::<Panes>().agent.subscribe();
    match signal_where(rx, since, |signal| {
        matches!(signal, ControlSignal::Running | ControlSignal::Stopped(_))
    })
    .await
    {
        ControlSignal::Running => json!({
            "ok": true,
            "resumed": true,
            "url": page_url(cdp).await,
            "title": pages::title(cdp).await,
            "changed": RESUMED,
        }),
        signal => stop_failure(signal),
    }
}

/// Resolves with `Takeover` or `Stopped` once the user interrupts a running step.
async fn interrupted(app: &AppHandle, since: u64) -> ControlSignal {
    let rx = app.state::<Panes>().agent.subscribe();
    signal_where(rx, since, |signal| {
        matches!(signal, ControlSignal::Takeover | ControlSignal::Stopped(_))
    })
    .await
}

/// Resolves once the session a step started in is over. A question to the user can stay open while they have the page.
async fn ended(app: &AppHandle, since: u64) -> ControlSignal {
    let rx = app.state::<Panes>().agent.subscribe();
    signal_where(rx, since, |signal| {
        matches!(signal, ControlSignal::Stopped(_))
    })
    .await
}

fn closed_failure() -> Value {
    pages::failure(StopCause::PaneClosed.failure_code(), None)
}

/// The failure a step gives once its session stopped: the user stopped it, or closed the pane.
fn stop_failure(signal: ControlSignal) -> Value {
    let cause = match signal {
        ControlSignal::Stopped(cause) => cause,
        _ => StopCause::User,
    };
    pages::failure(cause.failure_code(), None)
}

/// Applies a change to the session and tells the main window when it changed anything.
fn update_session(app: &AppHandle, change: impl FnOnce(&mut AgentSession) -> bool) -> bool {
    let changed = app.state::<Panes>().agent.send_if_modified(change);
    if changed {
        emit_agent_state(app);
    }
    changed
}

/// The session goes to the main window only: a popout bar has no agent to show.
fn emit_agent_state(app: &AppHandle) {
    let snapshot = app.state::<Panes>().agent.borrow().snapshot().clone();
    let _ = app.emit_to(
        EventTarget::webview(MAIN_WINDOW),
        "browser-agent-state",
        snapshot,
    );
}

/// The agent's page address, title and, off Windows, a picture of it. Empty when there is no page or it hangs.
async fn page_facts(app: &AppHandle) -> (String, String, Option<String>) {
    let Some(cdp) = page_cdp(app) else {
        return Default::default();
    };
    // A page with a dialog open answers no script, so it keeps the last picture.
    if dialogs_of(app).is_some_and(|state| state.pending().is_some()) {
        return Default::default();
    }
    let read = async {
        (
            page_url(&cdp).await,
            pages::title(&cdp).await,
            capture_preview(&cdp).await,
        )
    };
    tokio::time::timeout(FACTS_WAIT, read)
        .await
        .unwrap_or_default()
}

/// Off Windows the agent's Chrome has no window, so the pane shows it as a picture.
#[cfg(not(windows))]
async fn capture_preview(cdp: &PageCdp) -> Option<String> {
    let shot = cdp
        .call(
            "Page.captureScreenshot",
            json!({ "format": "jpeg", "quality": PREVIEW_QUALITY }),
        )
        .await
        .ok()?;
    let data = shot.get("data").and_then(Value::as_str)?;
    Some(format!("data:image/jpeg;base64,{data}"))
}

/// On Windows the agent's tab is a real view in the pane, so no picture is needed.
#[cfg(windows)]
async fn capture_preview(_cdp: &PageCdp) -> Option<String> {
    None
}

/// The pane's Stop: ends the session and keeps the agent off for a while, as Esc does.
async fn agent_stop(app: AppHandle, _args: Vec<Value>) -> Result<Value, IpcError> {
    halt(&app);
    end_session(&app, AgentSession::stop).await;
    Ok(json!({ "success": true }))
}

/// The turn behind one step was stopped. Its open question goes, and an answer to it does nothing any more.
async fn agent_stop_step(app: AppHandle, args: Vec<Value>) -> Result<Value, IpcError> {
    Ok(json!({ "success": stop_step(&app, &text_arg(&args, 0)) }))
}

pub(crate) fn stop_step(app: &AppHandle, id: &str) -> bool {
    app.state::<Panes>().steps.stop(id)
}

/// The user closed the Browser pane: a running step ends at once and the agent's browser quits.
pub(crate) async fn pane_closed(app: AppHandle, _args: Vec<Value>) -> Result<Value, IpcError> {
    end_session(&app, AgentSession::close).await;
    #[cfg(not(windows))]
    chrome(&app).shutdown().await;
    #[cfg(windows)]
    close_agent_tabs(&app);
    Ok(json!({ "success": true }))
}

async fn end_session(app: &AppHandle, end: fn(&mut AgentSession) -> bool) {
    update_session(app, end);
    hide_overlay(app).await;
    show_owner(app, TabOwner::User);
}

async fn agent_pause(app: AppHandle, _args: Vec<Value>) -> Result<Value, IpcError> {
    Ok(json!({ "success": update_session(&app, AgentSession::pause) }))
}

async fn agent_resume(app: AppHandle, _args: Vec<Value>) -> Result<Value, IpcError> {
    Ok(json!({ "success": update_session(&app, AgentSession::resume) }))
}

/// Hands the browser to the user: the agent's frame comes off and its step waits for Resume or Stop.
async fn agent_take_over(app: AppHandle, _args: Vec<Value>) -> Result<Value, IpcError> {
    let taken = update_session(&app, AgentSession::take_over);
    if taken {
        hide_overlay(&app).await;
    }
    Ok(json!({ "success": taken }))
}

/// The user's own click, typing, key or scroll on the agent's page while they are in control. Points
/// arrive as fractions of the picture, so they land the same at any pane size.
async fn agent_input(app: AppHandle, args: Vec<Value>) -> Result<Value, IpcError> {
    if app.state::<Panes>().agent.borrow().mode() != AgentMode::Takeover {
        return Ok(json!({ "success": false }));
    }
    let Some(cdp) = page_cdp(&app) else {
        return Ok(json!({ "success": false }));
    };
    let input = args.first().cloned().unwrap_or(Value::Null);
    let done = relay_input(&cdp, &input).await.is_ok();
    let (url, title, preview) = page_facts(&app).await;
    update_session(&app, |session| session.show_page(url, title, preview));
    Ok(json!({ "success": done }))
}

async fn relay_input(cdp: &PageCdp, input: &Value) -> Result<(), Fail> {
    let number = |key: &str| input.get(key).and_then(Value::as_f64).unwrap_or(0.0);
    match input
        .get("kind")
        .and_then(Value::as_str)
        .unwrap_or_default()
    {
        "click" => {
            let size = pages::evaluate(cdp, "({ w: innerWidth, h: innerHeight })").await?;
            let width = size.get("w").and_then(Value::as_f64).unwrap_or(0.0);
            let height = size.get("h").and_then(Value::as_f64).unwrap_or(0.0);
            let x = number("x").clamp(0.0, 1.0) * width;
            let y = number("y").clamp(0.0, 1.0) * height;
            act::click_at(cdp, x, y, "left", None, &[]).await
        }
        "type" => {
            let text = input
                .get("text")
                .and_then(Value::as_str)
                .unwrap_or_default();
            cdp.call("Input.insertText", json!({ "text": text }))
                .await?;
            Ok(())
        }
        "key" => {
            let key = input.get("key").and_then(Value::as_str).unwrap_or_default();
            act::press_key(cdp, key, None).await
        }
        "scroll" => act::scroll(cdp, number("dx"), number("dy"), None)
            .await
            .map(drop),
        "history" => {
            let action = input
                .get("action")
                .and_then(Value::as_str)
                .unwrap_or_default();
            let reply = pages::history(cdp, action, HISTORY_PACE).await;
            match reply.get("ok").and_then(Value::as_bool) {
                Some(true) => Ok(()),
                _ => Err(Fail::new("navigation_failed", "")),
            }
        }
        _ => Err(Fail::new("invalid_input", "")),
    }
}

/// Stops what the browser is doing for an agent turn, as the window's stop button does.
pub(crate) fn abort_agent_action(app: &AppHandle) {
    let app = app.clone();
    tauri::async_runtime::spawn(async move { end_session(&app, AgentSession::stop).await });
}

/// Takes the agent's frame off the pane once an agent turn that drove it is over.
pub(crate) fn release_agent(app: &AppHandle) {
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        let _ = agent_release(app, Vec::new()).await;
    });
}

/// The run that drove the pane is over, so the session ends and the agent's frame comes off.
async fn agent_release(app: AppHandle, _args: Vec<Value>) -> Result<Value, IpcError> {
    update_session(&app, AgentSession::release);
    hide_overlay(&app).await;
    show_owner(&app, TabOwner::User);
    Ok(json!({ "success": true }))
}

const SIGNATURE: &str = "({ url: location.href, title: document.title || '', nodes: document.getElementsByTagName('*').length, text: document.body ? document.body.innerText.length : 0 })";

/// A ref or an x and y point in the last screenshot, as a page point.
async fn locate(observer: &Observer, cdp: &PageCdp, target: &Value) -> Result<(f64, f64), Fail> {
    if let Some(reference) = target.as_str().filter(|t| observe::is_ref(t)) {
        return observer.point_of(cdp, reference).await;
    }
    match (
        target.get("x").and_then(Value::as_f64),
        target.get("y").and_then(Value::as_f64),
    ) {
        (Some(x), Some(y)) => observer.shot_point(x, y),
        _ => Err(Fail::new(
            "invalid_input",
            "Give a ref from browser_snapshot, or x and y from the last screenshot.",
        )),
    }
}

fn text_arg(args: &[Value], at: usize) -> String {
    args.get(at)
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned()
}

pub(crate) async fn snapshot(app: AppHandle, args: Vec<Value>) -> Result<Value, IpcError> {
    let options = observe::SnapshotOptions::from_value(args.first());
    let (observer, _) = panes_parts(&app);
    Ok(agent_step(&app, "reading", None, |_| {
        with_page(&app, |cdp| async move {
            settle(observer.snapshot(&*cdp, options).await)
        })
    })
    .await)
}

pub(crate) async fn get_elements(app: AppHandle, _args: Vec<Value>) -> Result<Value, IpcError> {
    Ok(agent_step(&app, "reading", None, |_| {
        with_page(&app, |cdp| async move {
            match read_json(&cdp, &elements::list_script()).await {
                Ok(list) => json!({ "ok": true, "elements": list }),
                Err(failure) => {
                    let mut reply = failure.reply();
                    reply["elements"] = json!([]);
                    reply
                }
            }
        })
    })
    .await)
}

pub(crate) async fn screenshot(app: AppHandle, args: Vec<Value>) -> Result<Value, IpcError> {
    let options = match observe::ScreenshotOptions::from_value(args.first()) {
        Ok(options) => options,
        Err(failure) => return Ok(failure.reply()),
    };
    let (observer, _) = panes_parts(&app);
    Ok(agent_step(&app, "reading", None, |_| {
        with_page(&app, |cdp| async move {
            settle(observer.screenshot(&*cdp, options).await)
        })
    })
    .await)
}

/// The agent browser's installer and the folder it installs under, held apart from the app's state across awaits.
pub(crate) fn driver_parts(app: &AppHandle) -> (Arc<ChromeInstaller>, PathBuf) {
    let panes = app.state::<Panes>();
    (panes.installer.clone(), panes.data_dir.clone())
}

/// Whether the browser tools are offered, read after the turn's checked status.
pub(crate) fn driver_available(app: &AppHandle) -> bool {
    let panes = app.state::<Panes>();
    matches!(
        panes.installer.status(&panes.data_dir),
        DriverStatus::Ready { .. }
    )
}

async fn driver_status(app: AppHandle, _args: Vec<Value>) -> Result<Value, IpcError> {
    let (installer, data_dir) = driver_parts(&app);
    Ok(json!(installer.checked_status(&data_dir).await))
}

/// Downloads, checks and unpacks the pinned Chrome for Testing, once the user agreed to it.
async fn driver_install(app: AppHandle, _args: Vec<Value>) -> Result<Value, IpcError> {
    let (installer, data_dir) = {
        let panes = app.state::<Panes>();
        (panes.installer.clone(), panes.data_dir.clone())
    };
    let emitter = app.clone();
    let on_progress: OnProgress = Arc::new(move |progress: Progress| {
        emit(&emitter, "browser-driver:progress", json!(progress));
    });
    let diag = app.state::<AppState>().diag.clone();
    diag.info("browser.driver", "install started", None);
    Ok(match installer.install(&data_dir, on_progress).await {
        Ok(_) => {
            diag.info("browser.driver", "install finished", None);
            json!({ "success": true })
        }
        Err(error) => {
            diag.warn(
                "browser.driver",
                "install failed",
                Some(json!({ "code": error.code() })),
            );
            json!({ "success": false, "error": error.code(), "detail": error.detail() })
        }
    })
}

async fn driver_cancel(app: AppHandle, _args: Vec<Value>) -> Result<Value, IpcError> {
    Ok(json!({ "success": app.state::<Panes>().installer.cancel() }))
}

/// Quits the agent's Chrome, then deletes it and its profile.
async fn driver_remove(app: AppHandle, _args: Vec<Value>) -> Result<Value, IpcError> {
    #[cfg(not(windows))]
    chrome(&app).shutdown().await;
    let panes = app.state::<Panes>();
    Ok(match panes.installer.remove(&panes.data_dir) {
        Ok(()) => json!({ "success": true }),
        Err(error) => json!({ "success": false, "error": error }),
    })
}

/// Stops an install and the agent's Chrome as the app quits.
pub async fn shutdown(app: &AppHandle) {
    let Some(panes) = app.try_state::<Panes>() else {
        return;
    };
    panes.installer.cancel();
    #[cfg(not(windows))]
    panes.chrome.shutdown().await;
}

pub(crate) async fn get_text(app: AppHandle, args: Vec<Value>) -> Result<Value, IpcError> {
    let options = args.first().cloned().unwrap_or(Value::Null);
    let (observer, _) = panes_parts(&app);
    let reference = options
        .get("ref")
        .and_then(Value::as_str)
        .filter(|r| !r.is_empty())
        .map(str::to_owned);
    let selector = options
        .get("selector")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned();
    Ok(agent_step(&app, "reading", None, |_| with_page(&app, |cdp| async move {
        let text = match reference {
            Some(reference) => match observer.text_of(&*cdp, &reference).await {
                Ok(text) => text,
                Err(failure) => return failure.reply(),
            },
            None => {
                let script = if selector.is_empty() {
                    "document.body ? document.body.innerText : ''".to_owned()
                } else {
                    format!("(() => {{ const el = document.querySelector({}); return el ? el.innerText : null; }})()", json!(selector))
                };
                match pages::evaluate(&*cdp, &script).await {
                    Ok(Value::Null) => return pages::failure("element_not_found", Some("Nothing on the page matches that selector.")),
                    Ok(value) => value.as_str().unwrap_or_default().to_owned(),
                    Err(error) => return pages::failure("script_failed", Some(&error.0)),
                }
            }
        };
        let text: String = text.chars().take(12000).collect();
        json!({
            "ok": true,
            "title": pages::title(&*cdp).await,
            "url": pages::evaluate(&*cdp, "location.href").await.ok().and_then(|v| v.as_str().map(str::to_owned)).unwrap_or_default(),
            "text": text,
        })
    }))
    .await)
}

pub(crate) async fn click(app: AppHandle, args: Vec<Value>) -> Result<Value, IpcError> {
    let caller = Caller::of(args.get(2));
    let target = args.first().cloned().unwrap_or(Value::Null);
    let options = args.get(1).cloned().unwrap_or(Value::Null);
    let by_ref = target
        .as_str()
        .filter(|t| observe::is_ref(t))
        .map(str::to_owned);
    let by_point = options.get("x").and_then(Value::as_f64).is_some()
        && options.get("y").and_then(Value::as_f64).is_some();
    let by_index = if by_ref.is_none() && !by_point {
        elements::parse_index(&target)
    } else {
        None
    };
    if by_ref.is_none() && !by_point && by_index.is_none() {
        return Ok(pages::failure("invalid_index", None));
    }
    let (observer, _) = panes_parts(&app);
    let gate = app.clone();
    let color = accent(&app);
    let shown_ref = by_ref.clone();
    Ok(
        acting(&app, caller, "clicking", shown_ref, move |cdp| async move {
            let point = match (&by_ref, by_index) {
                (Some(reference), _) => {
                    let entry = observer.resolve(&*cdp, reference).await?;
                    update_session(&gate, |session| session.label_target(&entry.name));
                    if let Some(why) = safety::risky_action(&entry.role, &entry.name, "") {
                        confirm(&gate, &cdp, &why).await?;
                    }
                    observer.point_of(&*cdp, reference).await?
                }
                (None, Some(index)) => {
                    let spot = read_json(&cdp, &elements::click_target_script(index)).await?;
                    let point = point_of(&spot).ok_or_else(no_such_element)?;
                    let info = read_json(&cdp, &elements::index_info_script(index)).await?;
                    if let Some(why) = risky_index(&info) {
                        confirm(&gate, &cdp, &why).await?;
                    }
                    point
                }
                (None, None) => {
                    let point = observer.shot_point(
                        options.get("x").and_then(Value::as_f64).unwrap_or(0.0),
                        options.get("y").and_then(Value::as_f64).unwrap_or(0.0),
                    )?;
                    if let Some(why) = act::click_why(&*cdp, point).await? {
                        confirm(&gate, &cdp, &why).await?;
                    }
                    point
                }
            };
            let button = options
                .get("button")
                .and_then(Value::as_str)
                .unwrap_or("left");
            let modifiers: Vec<&str> = options
                .get("modifiers")
                .and_then(Value::as_array)
                .map(|a| a.iter().filter_map(Value::as_str).collect())
                .unwrap_or_default();
            point_at(&*cdp, point, color).await;
            act::click_at(
                &*cdp,
                point.0,
                point.1,
                button,
                options.get("count"),
                &modifiers,
            )
            .await?;
            Ok(json!({}))
        })
        .await,
    )
}

pub(crate) async fn type_text(app: AppHandle, args: Vec<Value>) -> Result<Value, IpcError> {
    let target_value = args.first().cloned().unwrap_or(Value::Null);
    let text = text_arg(&args, 1);
    let caller = Caller::of(args.get(3));
    let Some(target) = target_value
        .as_str()
        .filter(|t| observe::is_ref(t))
        .map(str::to_owned)
    else {
        return Ok(match elements::parse_index(&target_value) {
            Some(index) => type_by_index(&app, caller, index, &text).await,
            None => pages::failure("invalid_index", None),
        });
    };
    let options = args.get(2).cloned().unwrap_or(Value::Null);
    let clear = options
        .get("clear")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let submit = options
        .get("submit")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let slowly = options
        .get("slowly")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let (observer, _) = panes_parts(&app);
    let gate = app.clone();
    Ok(acting(
        &app,
        caller,
        "typing",
        Some(target.clone()),
        move |cdp| async move {
            let entry = observer.resolve(&*cdp, &target).await?;
            // The field's name only: what is typed never reaches the pane's status line.
            update_session(&gate, |session| session.label_target(&entry.name));
            let object = observe::object_of(&*cdp, entry.backend_id).await?;
            if let Some(what) = safety::sensitive_field(&act::field_attrs(&*cdp, &object).await?) {
                return Err(Fail::new(
                    "needs_user",
                    format!(
                        "That is {what}. Ask the user to fill it in themselves in the browser pane."
                    ),
                ));
            }
            if submit {
                let why = act::enter_why(&*cdp, &object).await?;
                confirm(&gate, &cdp, &why).await?;
            }
            let (value, landed) =
                act::type_into(&*cdp, &object, &text, clear, submit, slowly).await?;
            Ok(json!({ "value": value, "landed": landed }))
        },
    )
    .await)
}

pub(crate) async fn press_key(app: AppHandle, args: Vec<Value>) -> Result<Value, IpcError> {
    let caller = Caller::of(args.get(2));
    let key = text_arg(&args, 0);
    let repeat = args.get(1).and_then(|o| o.get("repeat")).cloned();
    let gate = app.clone();
    Ok(
        acting(&app, caller, "pressing", None, move |cdp| async move {
            let ask = |why: String| {
                let (gate, cdp) = (&gate, &cdp);
                async move { confirm(gate, cdp, &why).await }
            };
            act::press_key_asking(&*cdp, &key, repeat.as_ref(), ask).await?;
            sleep(Duration::from_millis(300)).await;
            Ok(json!({}))
        })
        .await,
    )
}

pub(crate) async fn hover(app: AppHandle, args: Vec<Value>) -> Result<Value, IpcError> {
    let caller = Caller::of(args.get(1));
    let target = args.first().cloned().unwrap_or(Value::Null);
    let (observer, _) = panes_parts(&app);
    let color = accent(&app);
    let shown_ref = target
        .as_str()
        .filter(|value| observe::is_ref(value))
        .map(str::to_owned);
    Ok(
        acting(&app, caller, "hovering", shown_ref, move |cdp| async move {
            let (x, y) = locate(&observer, &cdp, &target).await?;
            act::hover(&*cdp, x, y).await?;
            paint(&*cdp, Some((x, y)), false, color).await;
            Ok(json!({}))
        })
        .await,
    )
}

pub(crate) async fn drag(app: AppHandle, args: Vec<Value>) -> Result<Value, IpcError> {
    let caller = Caller::of(args.get(2));
    let from = args.first().cloned().unwrap_or(Value::Null);
    let to = args.get(1).cloned().unwrap_or(Value::Null);
    let (observer, _) = panes_parts(&app);
    let gate = app.clone();
    Ok(
        acting(&app, caller, "dragging", None, move |cdp| async move {
            let a = locate(&observer, &cdp, &from).await?;
            let b = locate(&observer, &cdp, &to).await?;
            // A drag that ends where it began is a click, and one onto a button may do what the button does.
            if let Some(why) = act::click_why(&*cdp, b).await? {
                confirm(&gate, &cdp, &why).await?;
            }
            act::drag(&*cdp, a, b).await?;
            Ok(json!({}))
        })
        .await,
    )
}

pub(crate) async fn scroll(app: AppHandle, args: Vec<Value>) -> Result<Value, IpcError> {
    let caller = Caller::of(args.get(1));
    let options = args.first().cloned().unwrap_or(Value::Null);
    let reference = options
        .get("ref")
        .and_then(Value::as_str)
        .filter(|r| !r.is_empty())
        .map(str::to_owned);
    let dx = options.get("dx").and_then(Value::as_f64).unwrap_or(0.0);
    let dy = options.get("dy").and_then(Value::as_f64).unwrap_or(0.0);
    let to = options.get("to").and_then(Value::as_str).map(str::to_owned);
    let (observer, _) = panes_parts(&app);
    Ok(
        acting(&app, caller, "scrolling", None, move |cdp| async move {
            let position = match reference {
                Some(reference) => {
                    observer.point_of(&*cdp, &reference).await?;
                    act::position(&*cdp).await
                }
                None => act::scroll(&*cdp, dx, dy, to.as_deref()).await?,
            };
            Ok(json!({ "scroll": position }))
        })
        .await,
    )
}

pub(crate) async fn select_option(app: AppHandle, args: Vec<Value>) -> Result<Value, IpcError> {
    let caller = Caller::of(args.get(2));
    let reference = args
        .first()
        .and_then(Value::as_str)
        .filter(|r| observe::is_ref(r))
        .map(str::to_owned);
    let Some(reference) = reference else {
        return Ok(pages::failure(
            "invalid_input",
            Some("Give the ref of a dropdown from browser_snapshot."),
        ));
    };
    let choice = args.get(1).cloned().unwrap_or(Value::Null);
    let value = choice
        .get("value")
        .and_then(Value::as_str)
        .map(str::to_owned);
    let label = choice
        .get("label")
        .and_then(Value::as_str)
        .map(str::to_owned);
    let (observer, _) = panes_parts(&app);
    Ok(acting(
        &app,
        caller,
        "selecting",
        Some(reference.clone()),
        move |cdp| async move {
            let entry = observer.resolve(&*cdp, &reference).await?;
            let object = observe::object_of(&*cdp, entry.backend_id).await?;
            act::select_option(&*cdp, &object, value.as_deref(), label.as_deref()).await
        },
    )
    .await)
}

pub(crate) async fn wait(app: AppHandle, args: Vec<Value>) -> Result<Value, IpcError> {
    let caller = Caller::of(args.get(1));
    let options = args.first().cloned().unwrap_or(Value::Null);
    let text = options
        .get("text")
        .and_then(Value::as_str)
        .filter(|t| !t.is_empty())
        .map(str::to_owned);
    let url = options
        .get("url")
        .and_then(Value::as_str)
        .filter(|t| !t.is_empty())
        .map(str::to_owned);
    let ms = options.get("ms").cloned();
    let timeout = options.get("timeoutMs").cloned();
    Ok(
        acting(&app, caller, "waiting", None, move |cdp| async move {
            let spent = act::wait(
                &*cdp,
                text.as_deref(),
                url.as_deref(),
                ms.as_ref(),
                timeout.as_ref(),
            )
            .await?;
            Ok(json!({ "waited": spent }))
        })
        .await,
    )
}

/// Locks a slot, reading through a poisoned lock.
fn locked<T>(slot: &Mutex<T>) -> MutexGuard<'_, T> {
    slot.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The saved trusted sites, read from the app store.
fn saved_trusted(app: &AppHandle) -> Vec<String> {
    let raw = app
        .state::<AppState>()
        .storage
        .handle()
        .and_then(|store| store.get_value(TRUSTED_SITES_KEY).ok().flatten());
    safety::parse_trusted(raw.as_deref())
}

fn save_trusted(app: &AppHandle, trusted: &[String]) {
    let Some(store) = app.state::<AppState>().storage.handle() else {
        return;
    };
    if let Ok(text) = serde_json::to_string(trusted) {
        let _ = store.set_value(TRUSTED_SITES_KEY, &text);
    }
}

/// Reads or changes the grants; the saved trusted sites follow any change to them.
fn with_grants<T>(app: &AppHandle, f: impl FnOnce(&mut Grants) -> T) -> T {
    let panes = app.state::<Panes>();
    let mut slot = locked(&panes.grants);
    let grants = slot.get_or_insert_with(|| Grants::new(saved_trusted(app)));
    let before = grants.list().to_vec();
    let out = f(&mut *grants);
    if grants.list() != before.as_slice() {
        save_trusted(app, grants.list());
    }
    out
}

/// The first thing the agent does on a site needs the user's word. Returns whether it may go on.
async fn site_gate(app: &AppHandle, url: &str) -> bool {
    let Some(origin) = safety::origin_of(url) else {
        return true;
    };
    if with_grants(app, |g| g.standing(&origin)) != Standing::Unknown {
        return true;
    }
    let host = safety::host_of(&origin);
    match ask_consent(app, "site", &host, "").await.as_str() {
        "always" => with_grants(app, |g| g.trust(&origin)),
        "session" => with_grants(app, |g| g.allow_session(&origin)),
        "once" => {}
        _ => return false,
    }
    true
}

/// A click or submit that pays, deletes or sends needs the user's word unless they trust the site.
async fn action_gate(app: &AppHandle, url: &str, why: &str) -> bool {
    let origin = safety::origin_of(url);
    // A search box is asked about too, so a yes to sending a form for the session does not cover paying or deleting.
    let granted = |origin: &str| match safety::only_submits(why) {
        true => format!("submit {origin}"),
        false => origin.to_owned(),
    };
    if let Some(origin) = origin.as_deref() {
        let trusted = with_grants(app, |g| g.standing(origin) == Standing::Trusted);
        let session = locked(&app.state::<Panes>().action_sessions)
            .iter()
            .any(|o| o == origin || *o == granted(origin));
        if trusted || session {
            return true;
        }
    }
    let host = safety::host_of(origin.as_deref().unwrap_or(""));
    let choice = ask_consent(app, "action", &host, why).await;
    if let Some(origin) = origin.as_deref() {
        match choice.as_str() {
            "always" => with_grants(app, |g| g.trust(origin)),
            "session" => {
                let panes = app.state::<Panes>();
                locked(&panes.action_sessions).push(granted(origin));
            }
            _ => {}
        }
    }
    matches!(choice.as_str(), "once" | "always" | "session")
}

/// Asks the user through the main window and waits for the answer. No answer in time is a deny.
async fn ask_consent(app: &AppHandle, kind: &str, host: &str, detail: &str) -> String {
    let panes = app.state::<Panes>().inner();
    let seq = panes.consent_seq.fetch_add(1, Ordering::Relaxed) + 1;
    let (asked, waiting) = PendingConsent::ask(panes, format!("consent-{seq}"), |id| {
        emit(app, "browser-consent", consent_settled(id));
    });
    let chat = ASKING_CHAT.try_with(Clone::clone).unwrap_or_default();
    emit(
        app,
        "browser-consent",
        json!({ "id": asked.id, "chatId": chat, "kind": kind, "host": host, "detail": detail }),
    );
    match tokio::time::timeout(CONSENT_WAIT, waiting).await {
        Ok(Ok(choice)) => choice,
        _ => DENY.to_owned(),
    }
}

/// Takes one question's card down. Another chat's question stays open.
fn consent_settled(id: &str) -> Value {
    json!({ "id": id, "settled": true })
}

/// A consent the user has not answered yet. Dropping it, when the wait times out or the step is cut off by the pane
/// closing, takes the card down.
struct PendingConsent<'a, F: FnMut(&str)> {
    panes: &'a Panes,
    id: String,
    withdraw: F,
}

impl<'a, F: FnMut(&str)> PendingConsent<'a, F> {
    fn ask(panes: &'a Panes, id: String, withdraw: F) -> (Self, oneshot::Receiver<String>) {
        let (tx, rx) = oneshot::channel();
        locked(&panes.consents).insert(id.clone(), tx);
        let asked = Self {
            panes,
            id,
            withdraw,
        };
        (asked, rx)
    }
}

impl<F: FnMut(&str)> Drop for PendingConsent<'_, F> {
    fn drop(&mut self) {
        if locked(&self.panes.consents).remove(&self.id).is_some() {
            (self.withdraw)(&self.id);
        }
    }
}

async fn consent_answer(app: AppHandle, args: Vec<Value>) -> Result<Value, IpcError> {
    let id = text_arg(&args, 0);
    let success = answer_consent(&app.state::<Panes>(), &id, &text_arg(&args, 1));
    if success {
        emit(&app, "browser-consent", consent_settled(&id));
    }
    Ok(json!({ "success": success }))
}

/// Settles the consent a step is waiting on. Anything but a known choice is a deny; an unknown id is not
/// an answer at all.
fn answer_consent(panes: &Panes, id: &str, choice: &str) -> bool {
    let choice = if matches!(choice, "session" | "once" | "always") {
        choice
    } else {
        DENY
    };
    let sender = locked(&panes.consents).remove(id);
    sender.is_some_and(|tx| tx.send(choice.to_owned()).is_ok())
}

async fn grants_list(app: AppHandle, _args: Vec<Value>) -> Result<Value, IpcError> {
    Ok(json!(with_grants(&app, |g| g.list().to_vec())))
}

async fn grants_revoke(app: AppHandle, args: Vec<Value>) -> Result<Value, IpcError> {
    let Some(origin) = args.first().and_then(Value::as_str).map(str::to_owned) else {
        return Ok(json!({ "success": false }));
    };
    with_grants(&app, |g| g.revoke(&origin));
    Ok(json!({ "success": true }))
}

pub(crate) async fn answer_dialog(app: AppHandle, args: Vec<Value>) -> Result<Value, IpcError> {
    let Some(accept) = dialog_accepts(args.first().and_then(Value::as_str)) else {
        return Ok(pages::failure(
            "invalid_input",
            Some("The dialog action is accept or dismiss."),
        ));
    };
    let text = args.get(1).and_then(Value::as_str).map(str::to_owned);
    Ok(agent_step(&app, "clicking", None, |_| async {
        if let Err(failed) = ensure_page(&app).await {
            return failed;
        }
        let (Some(cdp), Some(state)) = (page_cdp(&app), dialogs_of(&app)) else {
            return pages::failure("pane_unavailable", None);
        };
        match dialogs::answer(&state, &cdp, accept, text.as_deref()).await {
            Ok(Some(dialog)) => {
                sleep(Duration::from_millis(300)).await;
                json!({ "ok": true, "answered": dialog.kind, "url": page_url(&cdp).await })
            }
            Ok(None) => pages::failure("no_dialog", None),
            Err(error) => Fail::from(error).reply(),
        }
    })
    .await)
}

/// The renderer's dialog action: accept is true, dismiss is false, anything else is refused.
fn dialog_accepts(action: Option<&str>) -> Option<bool> {
    match action {
        Some("accept") => Some(true),
        Some("dismiss") => Some(false),
        _ => None,
    }
}

/// The dialog tracker of the agent's front page, started with the page.
#[cfg(not(windows))]
fn dialogs_of(app: &AppHandle) -> Option<Arc<DialogState>> {
    chrome(app).dialogs()
}

/// The dialog tracker of the page in the front tab, started on first use.
#[cfg(windows)]
fn dialogs_of(app: &AppHandle) -> Option<Arc<DialogState>> {
    let webview = front_webview(app, TabOwner::Agent)?;
    let label = webview.label().to_owned();
    let panes = app.state::<Panes>();
    if let Some(state) = locked(&panes.dialogs).get(&label) {
        return Some(state.clone());
    }
    let state = watch_page(&webview);
    let mut map = locked(&panes.dialogs);
    let tracked = map.entry(label).or_insert(state).clone();
    Some(tracked)
}

#[cfg(windows)]
fn watch_page(webview: &Webview) -> Arc<DialogState> {
    dialogs::watch(Arc::new(WebView2Cdp::new(webview.clone())))
}

async fn page_url(cdp: &PageCdp) -> String {
    pages::evaluate(cdp, "location.href")
        .await
        .ok()
        .and_then(|value| value.as_str().map(str::to_owned))
        .unwrap_or_default()
}

/// Runs a script that answers with JSON text and reads the answer.
async fn read_json(cdp: &PageCdp, script: &str) -> Result<Value, Fail> {
    read_json_from(cdp, script).await
}

async fn read_json_from(cdp: &impl Cdp, script: &str) -> Result<Value, Fail> {
    let raw = pages::evaluate(cdp, script).await?;
    let text = raw.as_str().unwrap_or_default();
    serde_json::from_str(text).map_err(|_| Fail::new("script_failed", ""))
}

fn point_of(spot: &Value) -> Option<(f64, f64)> {
    Some((spot.get("x")?.as_f64()?, spot.get("y")?.as_f64()?))
}

fn no_such_element() -> Fail {
    Fail::new("element_not_found", "No element has that index.")
}

fn risky_index(info: &Value) -> Option<String> {
    let role = info.get("role").and_then(Value::as_str).unwrap_or_default();
    let name = info.get("name").and_then(Value::as_str).unwrap_or_default();
    let input = info
        .get("inputType")
        .and_then(Value::as_str)
        .unwrap_or_default();
    safety::risky_action(role, name, input)
}

/// Asks before an action that pays, deletes, sends, posts or submits. A refusal is `needs_confirmation`.
async fn confirm(app: &AppHandle, cdp: &PageCdp, why: &str) -> Result<(), Fail> {
    let url = page_url(cdp).await;
    if action_gate(app, &url, why).await {
        return Ok(());
    }
    Err(Fail::new("needs_confirmation", ""))
}

/// Types into a numbered field. A password or payment field is left to the user.
async fn type_by_index(app: &AppHandle, caller: Caller, index: i64, text: &str) -> Value {
    let text = text.to_owned();
    acting(app, caller, "typing", None, move |cdp| async move {
        type_at(&*cdp, index, &text).await
    })
    .await
}

/// Types into a numbered field of the page. A password or payment field is left to the user.
async fn type_at(cdp: &impl Cdp, index: i64, text: &str) -> Result<Value, Fail> {
    let info = read_json_from(cdp, &elements::index_info_script(index)).await?;
    let attrs = info.get("attrs").cloned().unwrap_or(Value::Null);
    if let Some(what) = safety::sensitive_field(&attrs) {
        return Err(Fail::new(
            "needs_user",
            format!("That is {what}. Ask the user to fill it in themselves in the browser pane."),
        ));
    }
    let typed = pages::evaluate(cdp, &elements::type_into_script(index, text)).await?;
    if typed.as_bool() != Some(true) {
        return Err(no_such_element());
    }
    Ok(json!({ "ok": true }))
}

/// The toolbar's buttons. The Tauri bar lives in the window, so it needs nothing from the pane.
/// The bar's height in the popout, as Electron's toolbar.
const BAR_HEIGHT: f64 = 48.0;
const POPOUT_WINDOW_PREFIX: &str = "browser-popout-window-";
const POPOUT_BAR_PREFIX: &str = "browser-popout-bar-";
const POPOUT_PAGE_PREFIX: &str = "browser-pane-popout-";

/// The page a popout bar drives, from the bar's label. `None` for any other label.
pub fn popout_page_of(bar: &str) -> Option<String> {
    let number = bar.strip_prefix(POPOUT_BAR_PREFIX)?;
    is_number(number).then(|| format!("{POPOUT_PAGE_PREFIX}{number}"))
}

/// The page in a popout window, from the window's label. `None` for any other window.
pub(crate) fn popout_page_in(window: &str) -> Option<String> {
    let number = window.strip_prefix(POPOUT_WINDOW_PREFIX)?;
    is_number(number).then(|| format!("{POPOUT_PAGE_PREFIX}{number}"))
}

/// Reloads one page as the bar's button does.
pub(crate) fn reload_page(app: &AppHandle, page: &str) {
    let Some(webview) = app.get_webview(page) else {
        return;
    };
    tauri::async_runtime::spawn(async move { step(&webview, "reload").await });
}

/// The bar that belongs to a popout page, from the page's label. `None` for any other label.
pub fn popout_bar_of(page: &str) -> Option<String> {
    let number = page.strip_prefix(POPOUT_PAGE_PREFIX)?;
    is_number(number).then(|| format!("{POPOUT_BAR_PREFIX}{number}"))
}

fn is_number(text: &str) -> bool {
    !text.is_empty() && text.bytes().all(|byte| byte.is_ascii_digit())
}

/// Whether a webview may call a browser channel: the main window any, a popout bar its bar channels.
pub fn may_call(label: &str, channel: &str) -> bool {
    label == MAIN_WINDOW || (popout_page_of(label).is_some() && channel.starts_with("browser-bar-"))
}

/// Runs a bar channel from a popout bar against the page that bar belongs to, and no other page.
pub async fn popout_bar_call(
    app: &AppHandle,
    page: &str,
    channel: &str,
    args: Vec<Value>,
) -> Result<Value, IpcError> {
    let Some(webview) = app.get_webview(page) else {
        return Ok(json!({ "success": false }));
    };
    match channel {
        "browser-bar-action" => bar_action_on(app, webview, args).await,
        "browser-bar-set-adblock" => set_adblock(app, &args, Some(webview)).await,
        "browser-bar-menu" => popout_menu(app, page, args),
        _ => Ok(json!({ "success": false })),
    }
}

async fn bar_action(app: AppHandle, args: Vec<Value>) -> Result<Value, IpcError> {
    // An address typed into an empty pane opens the user's first tab.
    let empty = front_webview(&app, TabOwner::User).is_none();
    if empty && text_arg(&args, 0) == "navigate" && add_tab(&app, TabOwner::User).is_err() {
        return Ok(json!({ "success": false }));
    }
    show_owner(&app, TabOwner::User);
    let Some(webview) = front_webview(&app, TabOwner::User) else {
        return Ok(json!({ "success": false }));
    };
    let reply = bar_action_on(&app, webview, args).await;
    emit_user_tabs(&app).await;
    reply
}

/// Runs one bar action against one page, then pushes that page's state to its bar.
async fn bar_action_on(
    app: &AppHandle,
    webview: Webview,
    args: Vec<Value>,
) -> Result<Value, IpcError> {
    let action = text_arg(&args, 0);
    let value = text_arg(&args, 1);
    let done = match action.as_str() {
        "back" | "forward" | "reload" => {
            step(&webview, &action).await;
            true
        }
        "stop" => {
            match cdp_of(&webview) {
                Some(cdp) => {
                    let _ = cdp.call("Page.stopLoading", json!({})).await;
                }
                None => stop_loading(&webview),
            }
            true
        }
        "navigate" => {
            if let Some(url) = policy::typed_url(&value) {
                load(&webview, &url).await;
            }
            true
        }
        "external" => {
            open_current(app, &webview).await;
            true
        }
        "popout" => {
            popout_current(app, &webview).await;
            true
        }
        _ => false,
    };
    if done {
        broadcast_state(app, &webview).await;
    }
    Ok(json!({ "success": done }))
}

#[cfg(target_os = "macos")]
fn stop_loading(webview: &Webview) {
    let _ = load_watch::stop(webview);
    // The bar does not wait for WebKit to report it.
    with_load(webview, PageLoad::leave);
}

#[cfg(not(target_os = "macos"))]
fn stop_loading(webview: &Webview) {
    let _ = webview.eval("window.stop()");
}

/// Opens the page in a window of its own. Only web addresses qualify, as in the bar's pop-out.
async fn popout_current(app: &AppHandle, webview: &Webview) {
    let Some(cdp) = cdp_of(webview) else {
        return;
    };
    let url = page_url(&cdp).await;
    if let Ok(parsed) = Url::parse(&url)
        && matches!(parsed.scheme(), "http" | "https")
    {
        let _ = open_popout(app, parsed);
    }
}

/// The address of the document on screen, for the system browser, read as on Windows.
async fn current_web_address(webview: &Webview) -> Option<String> {
    let href = match cdp_of(webview) {
        Some(cdp) => page_url(&cdp).await,
        None => shown_href(webview).await?,
    };
    web_address(href)
}

/// `location.href` through the webview's own script call, which answers in JSON, or None if it does not answer.
async fn shown_href(webview: &Webview) -> Option<String> {
    let (send, answer) = oneshot::channel();
    let send = Mutex::new(Some(send));
    let asked = webview.eval_with_callback("location.href", move |json| {
        if let Some(send) = locked(&send).take() {
            let _ = send.send(json);
        }
    });
    asked.ok()?;
    let json = tokio::time::timeout(HREF_WAIT, answer).await.ok()?.ok()?;
    href_of(&json)
}

/// The page's JSON answer as text. A failed or empty evaluation answers with nothing that parses.
fn href_of(json: &str) -> Option<String> {
    serde_json::from_str(json).ok()
}

/// Only an http or https address leaves the pane, passed on exactly as the page gave it.
fn web_address(href: String) -> Option<String> {
    if href
        .chars()
        .any(|letter| letter.is_control() || letter.is_whitespace())
    {
        return None;
    }
    let url = Url::parse(&href).ok()?;
    matches!(url.scheme(), "http" | "https").then_some(href)
}

/// A window with the app's bar on top, 48px tall, and one page below it. The page gets the pane's
/// rules: http, https and about pages only.
fn open_popout(app: &AppHandle, url: Url) -> Result<(), String> {
    let number = app.state::<Panes>().labels.fetch_add(1, Ordering::Relaxed);
    let window_label = format!("{POPOUT_WINDOW_PREFIX}{number}");
    let page_label = format!("{POPOUT_PAGE_PREFIX}{number}");
    let bar_label = format!("{POPOUT_BAR_PREFIX}{number}");
    let window = tauri::window::WindowBuilder::new(app, &window_label)
        .title("Draggy")
        .inner_size(1200.0, 820.0)
        .build()
        .map_err(|error| error.to_string())?;
    let bar = WebviewBuilder::new(
        &bar_label,
        WebviewUrl::App("index.html?browserbar=true".into()),
    );
    window
        .add_child(
            bar,
            LogicalPosition::new(0.0, 0.0),
            LogicalSize::new(1200.0, BAR_HEIGHT),
        )
        .map_err(|error| error.to_string())?;
    let opener = app.clone();
    let page = WebviewBuilder::new(&page_label, WebviewUrl::External(url))
        .disable_drag_drop_handler()
        .on_navigation(|url: &Url| matches!(url.scheme(), "http" | "https" | "about"))
        .on_permission_request(|_, kind| page_permission(kind))
        .on_new_window(move |url: Url, _features| {
            open_from_main_window(&opener, url);
            NewWindowResponse::Deny
        });
    let page = window
        .add_child(
            page,
            LogicalPosition::new(0.0, BAR_HEIGHT),
            LogicalSize::new(1200.0, 820.0 - BAR_HEIGHT),
        )
        .map_err(|error| error.to_string())?;
    #[cfg(windows)]
    {
        crate::browser::adblock::install(&page);
        watch_tab(app, &page);
        crate::unseen_menu::keep_shut(&window);
    }
    #[cfg(not(windows))]
    crate::browser::content_rules::apply(&page);
    #[cfg(target_os = "linux")]
    crate::reload_key::watch(&page);
    let resize_app = app.clone();
    window.on_window_event(move |event| {
        if let tauri::WindowEvent::Resized(size) = event {
            layout_popout(&resize_app, &window_label, &bar_label, &page_label, *size);
        }
    });
    Ok(())
}

/// Keeps the bar across the top and the page under it when the popout is resized.
fn layout_popout(
    app: &AppHandle,
    window_label: &str,
    bar_label: &str,
    page_label: &str,
    size: tauri::PhysicalSize<u32>,
) {
    let Some(window) = app.get_window(window_label) else {
        return;
    };
    let scale = window.scale_factor().unwrap_or(1.0);
    let logical = size.to_logical::<f64>(scale);
    let menu_open = popout_menu_is_open(bar_label);
    place_child(
        app,
        bar_label,
        0.0,
        0.0,
        logical.width,
        bar_height_for(menu_open, logical.height),
    );
    let (page_y, page_height) = page_bounds(logical.height);
    place_child(app, page_label, 0.0, page_y, logical.width, page_height);
}

/// The menu's extra height under the bar, as Electron's TOOLBAR_MENU_HEIGHT.
const MENU_HEIGHT: f64 = 260.0;

/// Bars whose menu is open; the bar grows over the page while it is in here.
static OPEN_MENUS: Mutex<Option<HashSet<String>>> = Mutex::new(None);

fn popout_menu_is_open(bar: &str) -> bool {
    OPEN_MENUS
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .as_ref()
        .is_some_and(|open| open.contains(bar))
}

fn set_popout_menu(bar: &str, open: bool) {
    let mut guard = OPEN_MENUS.lock().unwrap_or_else(PoisonError::into_inner);
    let set = guard.get_or_insert_with(HashSet::new);
    if open {
        set.insert(bar.to_owned());
    } else {
        set.remove(bar);
    }
}

/// The bar's height: the bar alone, or bar plus menu capped at the window height.
fn bar_height_for(menu_open: bool, window_height: f64) -> f64 {
    if menu_open {
        (BAR_HEIGHT + MENU_HEIGHT).min(window_height)
    } else {
        BAR_HEIGHT
    }
}

/// The page's top and height. It never moves for a menu; the bar overlays it.
fn page_bounds(window_height: f64) -> (f64, f64) {
    (BAR_HEIGHT, (window_height - BAR_HEIGHT).max(0.0))
}

fn place_child(app: &AppHandle, label: &str, x: f64, y: f64, width: f64, height: f64) {
    if let Some(view) = app.get_webview(label) {
        let _ = view.set_bounds(Rect {
            position: Position::Logical(LogicalPosition::new(x, y)),
            size: Size::Logical(LogicalSize::new(width, height)),
        });
    }
}

/// A Ctrl, Shift or Cmd click on a link in the person's tab. WebKit leaves it to the app and loads the link in
/// place, so it becomes a window.open inside the click, which keeps the click's user gesture.
const LINK_CLICKS: &str = r#"(() => {
  const open = window.open.bind(window);
  addEventListener("click", (event) => {
    if (event.defaultPrevented || event.button !== 0 || event.altKey) return;
    if (!event.ctrlKey && !event.shiftKey && !event.metaKey) return;
    const link = event.composedPath().find((node) => node instanceof HTMLAnchorElement && node.href);
    if (!link || !["http:", "https:"].includes(link.protocol)) return;
    event.preventDefault();
    open(link.href, "_blank");
  });
})();"#;

/// How a page's request for a new window reached the app.
#[derive(Clone, Copy)]
enum Via {
    /// Tauri's closure. `hook_ran` says the tab's Windows hook has run, so the hook handles the request instead.
    Closure { hook_ran: bool },
    /// The Windows hook, with WebView2's IsUserInitiated, or None when it could not be read.
    #[cfg_attr(not(windows), allow(dead_code))]
    Hook { clicked: Option<bool> },
}

/// Where a page's request for a new window lands: the place a new tab takes among its owner's `count` tabs, which
/// is also the tab the address loads into, or None for no tab. `from` is the requesting tab's place, and `shown`
/// says whether the pane shows that owner's tabs.
fn link_tab(
    via: Via,
    owner: TabOwner,
    from: Option<usize>,
    front: usize,
    count: usize,
    shown: bool,
    allowed: bool,
) -> Option<usize> {
    // Each request is handled once: by the Windows hook once it has run, otherwise by Tauri's closure.
    let clicked = match via {
        Via::Closure { hook_ran: true } => return None,
        Via::Closure { hook_ran: false } => None,
        Via::Hook { clicked } => clicked,
    };
    // Refused only when WebView2 says for certain that no click started it; an unknown flag opens as before.
    if !allowed || clicked == Some(false) {
        return None;
    }
    match owner {
        TabOwner::Agent => Some(count),
        // A click only comes from the tab on screen, so a background or hidden page's popup opens nothing.
        TabOwner::User => from.filter(|&at| shown && at == front).map(|at| at + 1),
    }
}

/// A link that asks for a new window. From the agent's tab it opens another agent tab; from the person's front tab
/// it opens a tab right after it, which keeps its page. A refused address opens nothing, as typed.
async fn open_link(app: &AppHandle, url: Url, owner: TabOwner, from: &str, via: Via) {
    let allowed = match owner {
        TabOwner::Agent => policy::check(url.as_str()).is_ok(),
        TabOwner::User => user_opens(&url),
    };
    let place = {
        let panes = app.state::<Panes>();
        let all = panes.lock();
        let tabs = all.of(owner);
        let at = tabs.views().iter().position(|view| view.label() == from);
        link_tab(
            via,
            owner,
            at,
            tabs.front(),
            tabs.views().len(),
            all.shown(owner),
            allowed,
        )
    };
    let Some(webview) = place.and_then(|at| add_tab_at(app, owner, Some(at)).ok()) else {
        return;
    };
    if owner == TabOwner::User {
        emit_load_state(app, &webview, url.as_str(), true, None).await;
    }
    load(&webview, &url).await;
    broadcast_bar_state(app).await;
    emit_user_tabs(app).await;
}

/// Opens the tab's new-window requests itself, because only WebView2's own event says whether a click started one.
/// It reads the address and the flag from the same event, so two quick requests cannot swap flags.
#[cfg(windows)]
fn watch_new_windows(app: &AppHandle, webview: &Webview, hook_ran: Arc<AtomicBool>) {
    use webview2_com::Microsoft::Web::WebView2::Win32::{
        ICoreWebView2, ICoreWebView2NewWindowRequestedEventArgs,
    };
    use webview2_com::{NewWindowRequestedEventHandler, take_pwstr};
    use windows::core::{BOOL, PWSTR};

    let app = app.clone();
    let from = webview.label().to_owned();
    let _ = webview.with_webview(move |platform| {
        let Ok(core) = (unsafe { platform.controller().CoreWebView2() }) else {
            return;
        };
        let handler = NewWindowRequestedEventHandler::create(Box::new(
            move |_: Option<ICoreWebView2>,
                  args: Option<ICoreWebView2NewWindowRequestedEventArgs>| {
                // Set inside the event, before the closure for this request runs from a message posted to the loop.
                hook_ran.store(true, Ordering::Relaxed);
                let Some(args) = args else {
                    return Ok(());
                };
                let mut uri = PWSTR::null();
                if unsafe { args.Uri(&mut uri) }.is_err() {
                    return Ok(());
                }
                let uri = take_pwstr(uri);
                // Read as Tauri reads it before its closure, which skips the request when this fails.
                let Ok(url) = Url::parse(if uri.is_empty() { BLANK } else { &uri }) else {
                    return Ok(());
                };
                let mut user = BOOL::default();
                let clicked = unsafe { args.IsUserInitiated(&mut user) }
                    .ok()
                    .map(|()| user.as_bool());
                let (app, from) = (app.clone(), from.clone());
                tauri::async_runtime::spawn(async move {
                    open_link(&app, url, TabOwner::User, &from, Via::Hook { clicked }).await
                });
                Ok(())
            },
        ));
        let mut token = 0i64;
        let _ = unsafe { core.add_NewWindowRequested(&handler, &mut token) };
    });
}

/// A link the main window asked to open (window.open or a navigation away from the app). It goes to the
/// browser pane, as Electron's openLink did, and only http and https addresses that the policy allows.
pub fn open_from_main_window(app: &AppHandle, url: Url) {
    let app = app.clone();
    tauri::async_runtime::spawn(async move { open_main_link(&app, url).await });
}

async fn open_main_link(app: &AppHandle, url: Url) {
    if !user_opens(&url) {
        return;
    }
    let empty = app
        .state::<Panes>()
        .lock()
        .of(TabOwner::User)
        .views()
        .is_empty();
    if empty && add_tab(app, TabOwner::User).is_err() {
        return;
    }
    show_owner(app, TabOwner::User);
    if let Some(webview) = front_webview(app, TabOwner::User) {
        emit_load_state(app, &webview, url.as_str(), true, None).await;
        load(&webview, &url).await;
    }
    let _ = show(app, TabOwner::User).await;
    broadcast_bar_state(app).await;
    emit_user_tabs(app).await;
}

/// Opens the page's own web address in the system browser, and nothing else.
async fn open_current(app: &AppHandle, webview: &Webview) {
    if let Some(url) = current_web_address(webview).await {
        let _ = app.opener().open_url(url, None::<&str>);
    }
}

/// Pushes the user's front page state to the main window's bar.
async fn broadcast_bar_state(app: &AppHandle) {
    if let Some(webview) = front_webview(app, TabOwner::User) {
        broadcast_state(app, &webview).await;
    }
}

/// Puts the owner's front tab on screen. The user's bar and strip always act in the user's tabs.
fn show_owner(app: &AppHandle, owner: TabOwner) {
    let panes = app.state::<Panes>();
    panes.lock().show(owner);
    apply_layout(&panes);
}

/// Sends the user's tabs to the strip. The agent's tabs never appear in it.
async fn emit_user_tabs(app: &AppHandle) {
    #[cfg(target_os = "macos")]
    let panes = app.state::<Panes>();
    #[cfg(target_os = "macos")]
    let _order = panes.send_order.lock().await;
    let rows = owner_rows(app, TabOwner::User).await;
    let _ = app.emit_to(EventTarget::webview(MAIN_WINDOW), "browser-pane-tabs", rows);
}

/// The strip's actions on the user's tabs, and on Windows the switch to the agent's own tab.
async fn pane_tab(app: AppHandle, args: Vec<Value>) -> Result<Value, IpcError> {
    let action = text_arg(&args, 0);
    let options = args.get(1).cloned().unwrap_or(Value::Null);
    let index = index_of(options.get("index"));
    let panes = app.state::<Panes>();
    let done = match action.as_str() {
        "list" => true,
        "new" => add_tab(&app, TabOwner::User).is_ok(),
        "select" => index.is_some_and(|at| panes.lock().of_mut(TabOwner::User).select(at)),
        "close" => index.is_some_and(|at| close_pane_tab(&app, TabOwner::User, at)),
        "select-agent" => {
            show_owner(&app, TabOwner::Agent);
            return Ok(json!({ "success": true }));
        }
        _ => return Ok(json!({ "success": false, "error": PANE_TAB_ACTION })),
    };
    if done && action != "list" {
        show_owner(&app, TabOwner::User);
        broadcast_bar_state(&app).await;
    }
    let tabs = owner_rows(&app, TabOwner::User).await;
    if done && action != "list" {
        emit_user_tabs(&app).await;
    }
    Ok(json!({ "success": done, "tabs": tabs }))
}

/// Pushes one page's state to the bar that belongs to it: the main window's bar, or a popout's.
async fn broadcast_state(app: &AppHandle, webview: &Webview) {
    let Some(cdp) = cdp_of(webview) else {
        #[cfg(target_os = "macos")]
        let panes = app.state::<Panes>();
        #[cfg(target_os = "macos")]
        let _order = panes.send_order.lock().await;
        // No CDP: the address the pane is on, and the page-load handler fills in the rest.
        let url = webview.url().map(|url| url.to_string()).unwrap_or_default();
        let sent = locked(&app.state::<Panes>().sent).contains(webview.label());
        if let Some(state) = followed_state(webview, &url).or_else(|| plain_state(&url, sent)) {
            emit_bar_state(app, webview, state);
        }
        return;
    };
    let script = "({ url: location.href, title: document.title || '', loading: document.readyState !== 'complete' })";
    let Ok(page) = pages::evaluate(&cdp, script).await else {
        return;
    };
    let history = [can_go_back(&cdp).await, pages::can_go_forward(&cdp).await];
    let state = bar_state(
        page["url"].as_str().unwrap_or_default(),
        page["title"].as_str().unwrap_or_default(),
        page["loading"].as_bool().unwrap_or_default(),
        None,
        history,
    );
    emit_bar_state(app, webview, state);
}

/// The bar's state of a tab whose loads are watched, which only macOS needs.
#[cfg(target_os = "macos")]
fn followed_state(webview: &Webview, url: &str) -> Option<Value> {
    with_load(webview, |load| {
        let address = load.address(url);
        bar_state(address, "", load.loading(), load.failure(), [true, true])
    })
}

#[cfg(not(target_os = "macos"))]
fn followed_state(_webview: &Webview, _url: &str) -> Option<Value> {
    None
}

/// The bar's state from the address a tab without CDP gives. A tab sent to its first page may have no address yet,
/// and says nothing rather than flash empty.
fn plain_state(url: &str, sent: bool) -> Option<Value> {
    if url.is_empty() && sent {
        return None;
    }
    Some(bar_state(url, "", false, None, [true, true]))
}

/// Shows a navigation's loading or failed state before the page itself reports back.
async fn emit_load_state(
    app: &AppHandle,
    webview: &Webview,
    url: &str,
    loading: bool,
    error: Option<&str>,
) {
    let history = match cdp_of(webview) {
        Some(cdp) => [can_go_back(&cdp).await, pages::can_go_forward(&cdp).await],
        None => [true, true],
    };
    emit_bar_state(app, webview, bar_state(url, "", loading, error, history));
}

/// The bar's state. Without CDP the history is unknown, so back and forward stay on. A blank address is a tab with
/// no page: no address and no history.
fn bar_state(
    url: &str,
    title: &str,
    loading: bool,
    error: Option<&str>,
    history: [bool; 2],
) -> Value {
    let blank = url.is_empty() || url == BLANK;
    json!({
        "url": if blank { "" } else { url },
        "title": title,
        "loading": loading,
        "error": error,
        "canGoBack": history[0] && !blank,
        "canGoForward": history[1] && !blank,
        "adblock": crate::browser::adblock::enabled(),
    })
}

/// Sends a page's state to its bar. Only the user's front tab speaks for the main window's bar.
fn emit_bar_state(app: &AppHandle, webview: &Webview, state: Value) {
    let target = match popout_bar_of(webview.label()) {
        Some(bar) => bar,
        None if front_label(app).as_deref() == Some(webview.label()) => MAIN_WINDOW.to_owned(),
        None => return,
    };
    let _ = app.emit_to(EventTarget::webview(target), "browser-bar-state", state);
}

/// Back is possible when the history cursor is past its first entry.
async fn can_go_back(cdp: &impl Cdp) -> bool {
    match cdp.call("Page.getNavigationHistory", json!({})).await {
        Ok(list) => {
            list.get("currentIndex")
                .and_then(Value::as_u64)
                .unwrap_or(0)
                > 0
        }
        Err(_) => false,
    }
}

/// The toolbar menu grows the bar in Electron. The Tauri bar is part of the window, so there is nothing to move.
async fn bar_menu(_app: AppHandle, _args: Vec<Value>) -> Result<Value, IpcError> {
    Ok(json!({ "success": true }))
}

/// A popout bar's menu open or close: records it and resizes that bar against its window.
fn popout_menu(app: &AppHandle, page: &str, args: Vec<Value>) -> Result<Value, IpcError> {
    let Some(bar) = popout_bar_of(page) else {
        return Ok(json!({ "success": false }));
    };
    set_popout_menu(&bar, args.first().is_some_and(truthy));
    let Some(view) = app.get_webview(&bar) else {
        return Ok(json!({ "success": false }));
    };
    let window = view.window();
    let scale = window.scale_factor().unwrap_or(1.0);
    let Ok(size) = window.inner_size() else {
        return Ok(json!({ "success": false }));
    };
    let logical = size.to_logical::<f64>(scale);
    let page_label = popout_page_of(&bar).unwrap_or_default();
    place_child(
        app,
        &bar,
        0.0,
        0.0,
        logical.width,
        bar_height_for(popout_menu_is_open(&bar), logical.height),
    );
    let (page_y, page_height) = page_bounds(logical.height);
    place_child(app, &page_label, 0.0, page_y, logical.width, page_height);
    Ok(json!({ "success": true }))
}

#[cfg(test)]
mod menu_bounds_tests {
    use super::*;

    #[test]
    fn a_closed_menu_keeps_the_bar_at_its_height() {
        assert_eq!(bar_height_for(false, 820.0), BAR_HEIGHT);
    }

    #[test]
    fn an_open_menu_grows_the_bar_by_the_menu_height() {
        assert_eq!(bar_height_for(true, 820.0), BAR_HEIGHT + MENU_HEIGHT);
    }

    #[test]
    fn an_open_menu_never_exceeds_a_short_window() {
        assert_eq!(bar_height_for(true, 200.0), 200.0);
    }

    #[test]
    fn the_page_stays_under_the_bar_and_fills_the_rest() {
        assert_eq!(page_bounds(820.0), (BAR_HEIGHT, 820.0 - BAR_HEIGHT));
        assert_eq!(page_bounds(10.0), (BAR_HEIGHT, 0.0));
    }
}

async fn bar_set_adblock(app: AppHandle, args: Vec<Value>) -> Result<Value, IpcError> {
    let target = front_webview(&app, TabOwner::User);
    set_adblock(&app, &args, target).await
}

/// Stores the adblock switch, then reloads and reports the target page only.
async fn set_adblock(
    app: &AppHandle,
    args: &[Value],
    target: Option<Webview>,
) -> Result<Value, IpcError> {
    let on = args.first().is_some_and(truthy);
    if let Some(store) = app.state::<AppState>().storage.handle() {
        let _ = store.set_value(ADBLOCK_KEY, if on { "on" } else { "off" });
    }
    crate::browser::adblock::set_enabled(on);
    if on {
        crate::browser::adblock::start(app);
    }
    #[cfg(not(windows))]
    crate::browser::content_rules::apply_all(app);
    // The filters apply to requests as they are made, so the page shows the change after a reload.
    if let Some(webview) = target {
        step(&webview, "reload").await;
        broadcast_state(app, &webview).await;
    }
    Ok(json!({ "success": true, "enabled": on }))
}

/// Electron's `Math.min(Math.max(Number(limit) || 50, 1), 200)`.
fn trace_limit(value: Option<&Value>) -> usize {
    let number = match value {
        Some(Value::Number(n)) => n.as_f64().unwrap_or(f64::NAN),
        Some(Value::String(text)) => text.trim().parse::<f64>().unwrap_or(f64::NAN),
        _ => f64::NAN,
    };
    let number = if number.is_nan() || number == 0.0 {
        50.0
    } else {
        number
    };
    number.clamp(1.0, 200.0) as usize
}

pub(crate) async fn trace(app: AppHandle, args: Vec<Value>) -> Result<Value, IpcError> {
    let kind = args.first().and_then(Value::as_str).unwrap_or("");
    if !matches!(kind, "console" | "network") {
        return Ok(pages::failure("invalid_input", Some(TRACE_KIND)));
    }
    let options = args.get(1).cloned().unwrap_or(Value::Null);
    let count = trace_limit(options.get("limit"));
    let only_failed = options.get("onlyFailed") == Some(&Value::Bool(true));
    let Some(trace) = front_trace(&app) else {
        return Ok(pages::failure("pane_unavailable", None));
    };
    let entries = if kind == "console" {
        locked(&trace).console(count)
    } else {
        locked(&trace).network(count, only_failed)
    };
    Ok(json!({ "ok": true, "entries": entries }))
}

#[cfg(not(windows))]
fn front_trace(app: &AppHandle) -> Option<Arc<Mutex<Trace>>> {
    chrome(app).trace()
}

#[cfg(windows)]
fn front_trace(app: &AppHandle) -> Option<Arc<Mutex<Trace>>> {
    let webview = front_webview(app, TabOwner::Agent)?;
    let _ = dialogs_of(app);
    Some(trace_of(app, &webview))
}

/// The trace of the page in the front tab, started on first use.
fn trace_of(app: &AppHandle, webview: &Webview) -> Arc<Mutex<Trace>> {
    let label = webview.label().to_owned();
    let panes = app.state::<Panes>();
    let mut map = locked(&panes.traces);
    if let Some(trace) = map.get(&label) {
        return trace.clone();
    }
    let trace = Arc::new(Mutex::new(Trace::default()));
    start_trace(webview, trace.clone());
    map.insert(label, trace.clone());
    trace
}

#[cfg(windows)]
fn start_trace(webview: &Webview, trace: Arc<Mutex<Trace>>) {
    crate::browser::trace::pump(Arc::new(WebView2Cdp::new(webview.clone())), trace);
}

#[cfg(not(windows))]
fn start_trace(_webview: &Webview, _trace: Arc<Mutex<Trace>>) {}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::browser::cdp::fake::FakeCdp;

    #[test]
    fn a_link_from_the_persons_tab_opens_only_what_a_typed_address_may() {
        let opens = |raw: &str| user_opens(&Url::parse(raw).unwrap());
        for web in ["https://example.com/a", "http://192.168.1.4:8080/"] {
            assert!(opens(web), "{web}");
            assert!(policy::typed_url(web).is_some(), "{web}");
        }
        for refused in [
            "file:///etc/passwd",
            "javascript:alert(1)",
            "mailto:someone@example.com",
            "draggy://settings",
            "about:blank",
            "data:text/html,hi",
            "ftp://example.com/",
        ] {
            assert!(!opens(refused), "{refused}");
        }
        assert!(policy::typed_url("file:///etc/passwd").is_none());
        assert!(policy::typed_url("ftp://example.com/").is_none());
    }

    /// A request through Tauri's closure before any Windows hook has run, which is every request before this change.
    const CLOSURE: Via = Via::Closure { hook_ran: false };

    #[test]
    fn a_link_from_the_persons_front_tab_opens_a_new_tab_right_after_it() {
        // Tabs a, b, c with b in front: the address loads into a new tab at place 2, so b keeps its page.
        assert_eq!(
            link_tab(CLOSURE, TabOwner::User, Some(1), 1, 3, true, true),
            Some(2)
        );
        assert_eq!(
            link_tab(CLOSURE, TabOwner::User, Some(2), 2, 3, true, true),
            Some(3)
        );
    }

    #[test]
    fn a_link_from_a_background_or_hidden_tab_opens_nothing() {
        assert_eq!(
            link_tab(CLOSURE, TabOwner::User, Some(0), 1, 3, true, true),
            None
        );
        assert_eq!(
            link_tab(CLOSURE, TabOwner::User, Some(1), 1, 3, false, true),
            None
        );
        assert_eq!(
            link_tab(CLOSURE, TabOwner::User, None, 1, 3, true, true),
            None
        );
    }

    #[test]
    fn a_refused_address_opens_nothing() {
        assert_eq!(
            link_tab(CLOSURE, TabOwner::User, Some(1), 1, 3, true, false),
            None
        );
        assert_eq!(
            link_tab(CLOSURE, TabOwner::Agent, Some(0), 0, 1, true, false),
            None
        );
    }

    #[test]
    fn a_link_from_the_agents_tab_opens_an_agent_tab_at_the_end() {
        assert_eq!(
            link_tab(CLOSURE, TabOwner::Agent, Some(0), 0, 2, false, true),
            Some(2)
        );
    }

    /// Every request the tests compare: owner, requesting tab, front tab, tab count, pane shown, address allowed.
    fn requests() -> Vec<(TabOwner, Option<usize>, usize, usize, bool, bool)> {
        let mut all = Vec::new();
        for owner in [TabOwner::User, TabOwner::Agent] {
            for from in [None, Some(0), Some(1)] {
                for front in 0..2 {
                    for shown in [true, false] {
                        for allowed in [true, false] {
                            all.push((owner, from, front, 2, shown, allowed));
                        }
                    }
                }
            }
        }
        all
    }

    #[test]
    fn a_click_or_an_unknown_flag_opens_as_before_the_hook() {
        for (owner, from, front, count, shown, allowed) in requests() {
            let before = link_tab(CLOSURE, owner, from, front, count, shown, allowed);
            for clicked in [Some(true), None] {
                let via = Via::Hook { clicked };
                assert_eq!(
                    link_tab(via, owner, from, front, count, shown, allowed),
                    before,
                    "{clicked:?} {owner:?} {from:?} {front} {shown} {allowed}"
                );
            }
        }
        let clicked = Via::Hook {
            clicked: Some(true),
        };
        assert_eq!(
            link_tab(clicked, TabOwner::User, Some(1), 1, 3, true, true),
            Some(2)
        );
    }

    #[test]
    fn a_request_webview2_says_no_click_started_opens_nothing() {
        let unclicked = Via::Hook {
            clicked: Some(false),
        };
        for (owner, from, front, count, shown, allowed) in requests() {
            assert_eq!(
                link_tab(unclicked, owner, from, front, count, shown, allowed),
                None
            );
        }
    }

    #[test]
    fn once_the_hook_has_run_the_closure_opens_nothing() {
        let hook_ran = Via::Closure { hook_ran: true };
        for (owner, from, front, count, shown, allowed) in requests() {
            assert_eq!(
                link_tab(hook_ran, owner, from, front, count, shown, allowed),
                None
            );
        }
    }

    // A hook that failed to install and one WebView2 never calls both leave `hook_ran` false.
    #[test]
    fn until_the_hook_runs_the_closure_opens_the_tab() {
        assert_eq!(
            link_tab(CLOSURE, TabOwner::User, Some(1), 1, 3, true, true),
            Some(2)
        );
        assert_eq!(
            link_tab(CLOSURE, TabOwner::Agent, Some(0), 0, 2, false, true),
            Some(2)
        );
    }

    /// The bar's address and its back and forward buttons for one state.
    fn shown(state: &Value) -> (&str, bool, bool, bool) {
        (
            state["url"].as_str().unwrap_or("missing"),
            state["canGoBack"].as_bool().unwrap_or(true),
            state["canGoForward"].as_bool().unwrap_or(true),
            state["loading"].as_bool().unwrap_or(true),
        )
    }

    #[test]
    fn a_tab_with_no_page_shows_no_address_and_no_history() {
        for blank in ["", BLANK] {
            assert_eq!(
                shown(&bar_state(blank, "", false, None, [true, true])),
                ("", false, false, false)
            );
        }
    }

    #[test]
    fn a_page_keeps_its_address_and_history_while_it_loads_and_after() {
        let url = "https://example.com/a";
        assert_eq!(
            shown(&bar_state(url, "", true, None, [true, false])),
            (url, true, false, true)
        );
        assert_eq!(
            shown(&bar_state(url, "A", false, None, [false, true])),
            (url, false, true, false)
        );
    }

    #[test]
    fn a_tab_without_cdp_reports_empty_only_until_it_is_sent_to_a_page() {
        assert_eq!(
            plain_state("", false).as_ref().map(shown),
            Some(("", false, false, false))
        );
        assert_eq!(
            plain_state(BLANK, true).as_ref().map(shown),
            Some(("", false, false, false))
        );
        // Sent to its first page, a tab with no address yet keeps the bar on the load it showed.
        assert_eq!(plain_state("", true), None);
        let url = "https://example.com/";
        assert_eq!(
            plain_state(url, true).as_ref().map(shown),
            Some((url, true, true, false))
        );
    }

    #[test]
    fn only_a_web_address_leaves_the_pane_as_the_page_gave_it() {
        let opens = |href: &str| web_address(href.to_owned());
        for web in [
            "https://example.com/a?b#c",
            "http://localhost:8080/",
            "https://example.com/{x}^'",
        ] {
            assert_eq!(opens(web).as_deref(), Some(web));
        }
        for refused in [
            "",
            BLANK,
            "file:///etc/hosts",
            "data:text/html,x",
            "javascript:alert(1)",
            "tauri://localhost/",
            "not an address",
            " https://example.com/",
            "https://example.com/a b",
            "https://example.com/\n",
            "https://exa\tmple.com/",
        ] {
            assert_eq!(opens(refused), None, "{refused:?}");
        }
    }

    #[test]
    fn the_pages_answer_is_a_json_string_or_nothing() {
        let read = |json: &str| href_of(json).and_then(web_address);
        let web = "https://example.com/a?b#c";
        assert_eq!(read(&json!(web).to_string()).as_deref(), Some(web));
        // A failed evaluation answers with an empty string; only a JSON string is an answer.
        for refused in [
            "",
            "null",
            "{}",
            "42",
            web,
            "\"about:blank\"",
            "\"file:///etc/hosts\"",
        ] {
            assert_eq!(read(refused), None, "{refused}");
        }
        for unsafe_href in [
            " https://example.com/",
            "https://example.com/\u{0}",
            "https://example.com/\n",
        ] {
            assert_eq!(
                read(&json!(unsafe_href).to_string()),
                None,
                "{unsafe_href:?}"
            );
        }
    }

    #[test]
    fn a_numbered_element_gives_its_click_point() {
        assert_eq!(point_of(&json!({ "x": 4.0, "y": 9.0 })), Some((4.0, 9.0)));
        assert_eq!(point_of(&json!({ "missing": true })), None);
    }

    #[test]
    fn a_consent_answer_reaches_the_step_waiting_on_it() {
        let panes = Panes::new(&std::env::temp_dir());
        let (tx, mut rx) = oneshot::channel();
        locked(&panes.consents).insert("consent-1".to_owned(), tx);
        assert!(answer_consent(&panes, "consent-1", "bogus"));
        assert_eq!(rx.try_recv().ok().as_deref(), Some(DENY));
        assert!(!answer_consent(&panes, "consent-1", "always"));
    }

    #[test]
    fn a_consent_left_unanswered_takes_its_card_down_once() {
        let panes = Panes::new(&std::env::temp_dir());
        let withdrawn = std::cell::Cell::new(0);
        let withdraw = |_: &str| withdrawn.set(withdrawn.get() + 1);
        let (cut_off, _waiting) = PendingConsent::ask(&panes, "consent-1".to_owned(), withdraw);
        drop(cut_off);
        assert!(locked(&panes.consents).is_empty());
        assert_eq!(
            withdrawn.get(),
            1,
            "a step cut off mid-question clears its card"
        );
        assert!(
            !answer_consent(&panes, "consent-1", "always"),
            "a late Always records nothing"
        );

        let (answered, mut waiting) = PendingConsent::ask(&panes, "consent-2".to_owned(), withdraw);
        assert!(answer_consent(&panes, "consent-2", "once"));
        drop(answered);
        assert_eq!(waiting.try_recv().ok().as_deref(), Some("once"));
        assert_eq!(
            withdrawn.get(),
            1,
            "an answered card was already taken down"
        );
    }

    #[test]
    fn two_consents_at_once_are_settled_one_by_one() {
        let panes = Panes::new(&std::env::temp_dir());
        let settled = std::cell::RefCell::new(Vec::new());
        let withdraw = |id: &str| settled.borrow_mut().push(consent_settled(id));
        let (first, mut first_waits) =
            PendingConsent::ask(&panes, "consent-1".to_owned(), withdraw);
        let (second, _) = PendingConsent::ask(&panes, "consent-2".to_owned(), withdraw);
        drop(second);
        assert_eq!(
            *settled.borrow(),
            [json!({ "id": "consent-2", "settled": true })],
            "only the question that ended loses its card"
        );
        assert!(first_waits.try_recv().is_err(), "the other one still waits");
        assert!(answer_consent(&panes, "consent-1", "once"));
        assert_eq!(first_waits.try_recv().ok().as_deref(), Some("once"));
        drop(first);
        assert_eq!(settled.borrow().len(), 1);
    }

    #[test]
    fn history_steps_map_to_page_scripts() {
        assert_eq!(history_script("back"), Some("history.back()"));
        // Reload goes through the webview, so an error page retries its address.
        assert_eq!(history_script("reload"), None);
        assert_eq!(history_script("sideways"), None);
    }

    #[tokio::test]
    async fn back_is_possible_past_the_first_history_entry() {
        let at_start = FakeCdp::default();
        at_start.answer("Page.getNavigationHistory", json!({ "currentIndex": 0 }));
        assert!(!can_go_back(&at_start).await);
        let second = FakeCdp::default();
        second.answer("Page.getNavigationHistory", json!({ "currentIndex": 1 }));
        assert!(can_go_back(&second).await);
    }

    #[cfg(not(windows))]
    #[test]
    fn a_launch_without_a_sandbox_fails_every_later_step_on_its_own_code() {
        let dir = tempfile::tempdir().unwrap();
        if !crate::browser::chrome_install::fake_install(dir.path()) {
            return;
        }
        let panes = Panes::new(dir.path());
        assert_eq!(missing_driver(&panes), None);

        assert_eq!(step_blocked(&panes, &json!({ "success": true })), None);
        let launch = pages::failure("sandbox_blocked", None);
        let status = json!(step_blocked(&panes, &launch));
        assert_eq!(status["state"], "unavailable");
        assert_eq!(status["reason"], "sandbox");
        assert_eq!(status["installed"], true);
        let reply = missing_driver(&panes).expect("the browser is off for the run");
        // Later steps end before Chrome starts, and still announce the status to a renderer that missed it.
        assert_eq!(
            step_blocked(&panes, &reply),
            Some(panes.installer.status(&panes.data_dir))
        );
        // The shared fixture shows this reply's sentence under the failed step in both runtimes.
        let fixture: Value = serde_json::from_str(include_str!(
            "../../../../shared/fixtures/tools/browser-steps.json"
        ))
        .unwrap();
        let shown = fixture["cases"]
            .as_array()
            .unwrap()
            .iter()
            .map(|case| &case["input"]["reply"])
            .find(|reply| reply["error"]["code"] == "sandbox_blocked");
        assert_eq!(Some(&reply), shown);
    }

    #[cfg(not(windows))]
    #[test]
    fn a_step_without_chrome_points_the_model_at_the_pane() {
        let dir = tempfile::tempdir().unwrap();
        let reply = missing_driver(&Panes::new(dir.path())).expect("no Chrome in an empty folder");
        assert_eq!(reply["error"]["code"], "driver_not_installed");
        let hint = reply["error"]["hint"].as_str().unwrap();
        assert!(
            hint.contains("Browser pane")
                && hint.contains("read_url")
                && hint.contains("this turn"),
            "{hint}"
        );
    }

    #[test]
    fn host_of_keeps_only_the_host() {
        assert_eq!(
            host_of("https://news.test/a?token=secret").as_deref(),
            Some("news.test")
        );
        assert_eq!(host_of("not a url"), None);
    }

    #[test]
    fn a_caller_names_its_chat_and_its_step() {
        let caller = Caller::of(Some(&json!({ "chatId": "trip", "stepId": "s1" })));
        assert_eq!((caller.chat.as_str(), caller.step.as_str()), ("trip", "s1"));
        for nobody in [None, Some(&Value::Null), Some(&json!({ "chatId": 4 }))] {
            let caller = Caller::of(nobody);
            assert_eq!((caller.chat.as_str(), caller.step.as_str()), ("", ""));
        }
    }

    #[test]
    fn a_consent_for_an_unknown_step_is_not_an_answer() {
        let panes = Panes::new(&std::env::temp_dir());
        assert!(!answer_consent(&panes, "consent-9", "once"));
    }

    #[test]
    fn dialog_actions_map_to_accept_or_dismiss() {
        assert_eq!(dialog_accepts(Some("accept")), Some(true));
        assert_eq!(dialog_accepts(Some("dismiss")), Some(false));
        assert_eq!(dialog_accepts(Some("ok")), None);
        assert_eq!(dialog_accepts(None), None);
    }

    #[tokio::test]
    async fn typing_into_a_numbered_field_reads_it_then_types() {
        let cdp = FakeCdp::default();
        cdp.answer(
            "Runtime.evaluate",
            json!({ "result": { "value": "{\"attrs\":{\"type\":\"text\"}}" } }),
        )
        .answer("Runtime.evaluate", json!({ "result": { "value": true } }));
        assert_eq!(
            type_at(&cdp, 7, "hello").await.ok(),
            Some(json!({ "ok": true }))
        );
        let scripts: Vec<Value> = cdp.params_of("Runtime.evaluate");
        assert_eq!(scripts.len(), 2);
        assert_eq!(
            scripts[1]["expression"].as_str(),
            Some(elements::type_into_script(7, "hello").as_str())
        );
    }

    #[tokio::test]
    async fn a_password_field_is_left_to_the_user_without_typing() {
        let cdp = FakeCdp::default();
        cdp.answer(
            "Runtime.evaluate",
            json!({ "result": { "value": "{\"attrs\":{\"type\":\"password\"}}" } }),
        );
        let Err(failed) = type_at(&cdp, 3, "secret").await else {
            panic!("the password field was typed into");
        };
        assert_eq!(failed.reply()["error"]["code"], json!("needs_user"));
        assert_eq!(cdp.params_of("Runtime.evaluate").len(), 1);
    }

    fn live_session() -> watch::Sender<AgentSession> {
        let tx = watch::Sender::new(AgentSession::new(true));
        tx.send_modify(|session| {
            session.begin_step("clicking", None);
        });
        tx
    }

    fn interrupts(signal: ControlSignal) -> bool {
        matches!(signal, ControlSignal::Takeover | ControlSignal::Stopped(_))
    }

    #[tokio::test]
    async fn a_takeover_ends_a_running_step() {
        let tx = live_session();
        let waiting = tokio::spawn(signal_where(tx.subscribe(), 0, interrupts));
        tx.send_modify(|session| {
            session.take_over();
        });
        assert_eq!(waiting.await.unwrap(), ControlSignal::Takeover);
    }

    #[tokio::test]
    async fn closing_the_pane_ends_a_running_step_at_once_and_stop_does_not() {
        let tx = live_session();
        let stopped = tokio::spawn(unless_closed(tx.subscribe(), 0, std::future::pending()));
        tx.send_modify(|session| {
            session.stop();
        });
        tokio::task::yield_now().await;
        assert!(
            !stopped.is_finished(),
            "Stop leaves a running step as it was"
        );
        stopped.abort();

        let since = tx.borrow().stops();
        let running = tokio::spawn(unless_closed(tx.subscribe(), since, std::future::pending()));
        tokio::task::yield_now().await;
        tx.send_modify(|session| {
            session.close();
        });
        let closed = running.await.unwrap().unwrap_err();
        assert_eq!(closed["error"]["code"], "browser_closed");

        tx.send_modify(|session| {
            session.release();
        });
        let after = tx.borrow().stops();
        let next = unless_closed(tx.subscribe(), after, async { json!({ "ok": true }) }).await;
        assert_eq!(
            next,
            Ok(json!({ "ok": true })),
            "the next step runs as usual"
        );
    }

    #[tokio::test]
    async fn a_pause_lets_the_running_step_finish() {
        let tx = live_session();
        tx.send_modify(|session| {
            session.pause();
        });
        let waiting = tokio::spawn(signal_where(tx.subscribe(), 0, interrupts));
        tokio::task::yield_now().await;
        assert!(!waiting.is_finished(), "a pause does not cut a step short");
        tx.send_modify(|session| {
            session.stop();
        });
        assert_eq!(
            waiting.await.unwrap(),
            ControlSignal::Stopped(StopCause::User)
        );
    }

    #[tokio::test(start_paused = true)]
    async fn a_handoff_ends_on_resume_stop_or_silence() {
        let tx = live_session();
        tx.send_modify(|session| {
            session.needs_user(HandoffInfo {
                kind: HandoffKind::Captcha,
                host: "a.test".into(),
            });
        });
        let resumed = tokio::spawn(handoff_end(tx.subscribe(), 0, HANDOFF_WAIT));
        tokio::task::yield_now().await;
        tx.send_modify(|session| {
            session.resume();
        });
        assert_eq!(resumed.await.unwrap(), ControlSignal::Running);

        tx.send_modify(|session| {
            session.needs_user(HandoffInfo {
                kind: HandoffKind::Login,
                host: "a.test".into(),
            });
        });
        let ignored = handoff_end(tx.subscribe(), 0, HANDOFF_WAIT).await;
        assert_eq!(
            ignored,
            ControlSignal::NeedsUser,
            "nobody came before the deadline"
        );

        let stopped = tokio::spawn(handoff_end(tx.subscribe(), 0, HANDOFF_WAIT));
        tokio::task::yield_now().await;
        tx.send_modify(|session| {
            session.stop();
        });
        assert_eq!(
            stopped.await.unwrap(),
            ControlSignal::Stopped(StopCause::User)
        );
    }

    #[tokio::test(start_paused = true)]
    async fn a_user_who_took_over_has_no_deadline() {
        let tx = live_session();
        tx.send_modify(|session| {
            session.needs_user(HandoffInfo {
                kind: HandoffKind::Login,
                host: "a.test".into(),
            });
            session.take_over();
        });
        let signing_in = tokio::spawn(handoff_end(tx.subscribe(), 0, HANDOFF_WAIT));
        tokio::time::sleep(HANDOFF_WAIT * 3).await;
        assert!(!signing_in.is_finished());
        tx.send_modify(|session| {
            session.resume();
        });
        assert_eq!(signing_in.await.unwrap(), ControlSignal::Running);
    }

    #[test]
    fn only_checks_sign_ins_and_sensitive_fields_go_to_the_user() {
        let kind = |code: &str| handoff_kind(&pages::failure(code, None));
        assert_eq!(kind("human_verification"), Some(HandoffKind::Captcha));
        assert_eq!(kind("login_required"), Some(HandoffKind::Login));
        assert_eq!(kind("needs_user"), Some(HandoffKind::SensitiveField));
        assert_eq!(kind("needs_confirmation"), None);
        assert_eq!(handoff_kind(&json!({ "ok": true })), None);
    }

    #[test]
    fn a_page_in_the_agents_tab_cannot_redirect_it_to_a_private_address() {
        let to = |raw: &str| Url::parse(raw).expect("url");
        for private in [
            "http://127.0.0.1:8080/admin",
            "http://localhost:3000/",
            "http://192.168.1.1/",
            "http://10.0.0.5/",
            "http://[::1]/",
        ] {
            assert!(!may_navigate(&to(private), true), "{private}");
            assert!(
                may_navigate(&to(private), false),
                "the user's own {private}"
            );
        }
        assert!(may_navigate(&to("https://example.com/next"), true));
        assert!(may_navigate(&to("about:blank"), true));
        assert!(!may_navigate(&to("file:///etc/passwd"), false));
    }

    #[test]
    fn a_chat_link_the_user_clicks_opens_a_local_address_in_their_tab() {
        let local = Url::parse("http://localhost:5173/").expect("url");
        assert!(user_opens(&local));
        assert!(may_navigate(&local, false));
        assert!(!user_opens(&Url::parse("file:///etc/passwd").expect("url")));
    }

    #[test]
    fn the_agent_starts_idle_with_the_captioner_off() {
        let panes = Panes::new(&std::env::temp_dir());
        let session = panes.agent.borrow();
        assert!(!session.snapshot().active);
        assert!(!session.snapshot().vision_captioner);
        assert_eq!(session.snapshot().isolated, cfg!(not(windows)));
    }
}

#[cfg(test)]
mod popout_routing_tests {
    use super::*;

    #[test]
    fn a_bar_and_its_page_pair_by_number() {
        assert_eq!(
            popout_page_of("browser-popout-bar-3").as_deref(),
            Some("browser-pane-popout-3")
        );
        assert_eq!(
            popout_bar_of("browser-pane-popout-3").as_deref(),
            Some("browser-popout-bar-3")
        );
    }

    #[test]
    fn malformed_labels_pair_with_nothing() {
        assert_eq!(popout_page_of("browser-popout-bar-"), None);
        assert_eq!(popout_page_of("browser-popout-bar-3x"), None);
        assert_eq!(
            popout_page_in("browser-popout-window-3").as_deref(),
            Some("browser-pane-popout-3")
        );
        assert_eq!(popout_page_in("main"), None);
        assert_eq!(popout_page_of("main"), None);
        assert_eq!(popout_bar_of("browser-pane-popout-"), None);
        assert_eq!(popout_bar_of("browser-pane-1"), None);
    }

    #[test]
    fn the_main_window_may_call_any_browser_channel() {
        assert!(may_call(MAIN_WINDOW, "browser-action"));
        assert!(may_call(MAIN_WINDOW, "browser-bar-action"));
    }

    #[test]
    fn a_popout_bar_may_call_only_bar_channels() {
        assert!(may_call("browser-popout-bar-1", "browser-bar-action"));
        assert!(may_call("browser-popout-bar-1", "browser-bar-set-adblock"));
        assert!(!may_call("browser-popout-bar-1", "browser-action"));
        assert!(!may_call("browser-popout-bar-1", "browser-navigate"));
    }

    const AGENT_CONTROLS: [&str; 5] = [
        "browser-agent:pause",
        "browser-agent:resume",
        "browser-agent:take-over",
        "browser-agent:input",
        "browser-pane:tab",
    ];

    #[test]
    fn no_page_gets_the_microphone_or_the_camera() {
        for kind in [PermissionKind::Microphone, PermissionKind::Camera] {
            assert!(matches!(page_permission(kind), PermissionResponse::Deny));
        }
        assert!(matches!(
            page_permission(PermissionKind::Geolocation),
            PermissionResponse::Default
        ));
    }

    #[test]
    fn the_agent_controls_belong_to_the_main_window_alone() {
        let registered = crate::ipc::Registry::build().channels();
        for channel in AGENT_CONTROLS {
            assert!(registered.contains(&channel), "{channel} is served");
            assert!(channel.starts_with("browser-") && !channel.starts_with("browser-bar-"));
            assert!(may_call(MAIN_WINDOW, channel));
            assert!(!may_call("browser-popout-bar-1", channel), "{channel}");
        }
    }

    #[test]
    fn a_page_or_malformed_bar_label_may_call_no_bar_channel() {
        assert!(!may_call("browser-pane-popout-1", "browser-bar-action"));
        assert!(!may_call("browser-popout-bar-", "browser-bar-action"));
        assert!(!may_call("browser-pane-1", "browser-bar-menu"));
    }
}
