//! Updater channels: the state stream, the check on request and the install trigger.
//! Checks run at launch and every six hours; a download starts only when the user asks to install.
//! Each check also runs the local engine's own updater. With "Auto-update at startup" on it installs a newer llama.cpp
//! build by itself; with it off, checks still run but nothing installs or downloads by itself.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use draggy_engine::engine_updater::UpdateStatus;
use serde::Serialize;
use serde_json::{Value, json};
use tauri::{AppHandle, Manager};
use tauri_plugin_updater::{Error, Update, UpdaterExt};

use super::{IpcError, Registry, emit};
use crate::AppState;

const CHECK_INTERVAL: Duration = Duration::from_secs(6 * 60 * 60);
/// Per request, so a stalled connection fails the check instead of holding it forever. The window names it.
const REQUEST_TIMEOUT: Duration = Duration::from_secs(30);
const CHANNEL: &str = "updater-state";
/// When a check last got an answer, in milliseconds, kept in the data folder.
const CHECKED_FILE: &str = "last-update-check.txt";

pub fn register_all(registry: &mut Registry) {
    register!(registry, "updater:state" => state);
    register!(registry, "updater:check" => check_now);
    register!(registry, "updater:install" => install);
    register!(registry, "updater:install-engine" => install_engine_now);
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct State {
    status: &'static str,
    version: Option<String>,
    percent: u8,
    notes: Option<String>,
    released_at: Option<i64>,
    /// Bytes to download, when the feed says.
    size: Option<u64>,
    /// With status "error": "check", "download" or "install".
    failed: Option<&'static str>,
    /// Why, as a code the window words: timeout, unreachable, server, feed or other.
    reason: Option<&'static str>,
    /// A newer local engine build that was found and not installed.
    engine: Option<String>,
    /// Whether the last try to install `engine` failed.
    engine_failed: bool,
    /// Whether the user clicked Install on `engine` and it is downloading/swapping now.
    engine_installing: bool,
    /// Whether the user asked to install `engine` while a local model server was still running.
    engine_busy: bool,
    /// The build the last engine check installed, so the tab reads its engine row again.
    engine_installed: Option<String>,
    checked_at: Option<i64>,
}

impl State {
    const fn idle() -> Self {
        Self {
            status: "idle",
            version: None,
            percent: 0,
            notes: None,
            released_at: None,
            size: None,
            failed: None,
            reason: None,
            engine: None,
            engine_failed: false,
            engine_installing: false,
            engine_busy: false,
            engine_installed: None,
            checked_at: None,
        }
    }
}

/// What a check came back with.
enum Answer {
    Offer {
        version: String,
        notes: Option<String>,
        released_at: Option<i64>,
        size: Option<u64>,
    },
    Current,
    Failed(&'static str),
}

impl State {
    /// A background re-check of a standing offer keeps it on screen; any other check shows as checking.
    fn begin_check(&mut self, forced: bool) {
        if forced || self.status != "available" {
            self.status = "checking";
            self.failed = None;
            self.reason = None;
        }
    }

    /// A failed background check leaves a standing offer up: the update it found is still there.
    fn settle(&mut self, forced: bool, answer: Answer) {
        match answer {
            Answer::Offer {
                version,
                notes,
                released_at,
                size,
            } => {
                *self = Self {
                    status: "available",
                    version: Some(version),
                    notes,
                    released_at,
                    size,
                    engine: self.engine.take(),
                    engine_failed: self.engine_failed,
                    engine_installing: self.engine_installing,
                    engine_busy: self.engine_busy,
                    engine_installed: self.engine_installed.take(),
                    ..Self::idle()
                };
            }
            Answer::Current => {
                *self = Self {
                    status: "current",
                    engine: self.engine.take(),
                    engine_failed: self.engine_failed,
                    engine_installing: self.engine_installing,
                    engine_busy: self.engine_busy,
                    engine_installed: self.engine_installed.take(),
                    ..Self::idle()
                }
            }
            Answer::Failed(_) if !forced && self.status == "available" => {}
            Answer::Failed(reason) => {
                self.status = "error";
                self.failed = Some("check");
                self.reason = Some(reason);
            }
        }
    }

    /// Applies an engine update check outcome to the state shown under Updates in Settings.
    /// Background `Recent` leaves a standing notice or failure intact so it does not vanish inside the three-day window.
    fn apply_engine_status(&mut self, status: UpdateStatus, user_triggered: bool) {
        self.engine_installing = false;
        if let UpdateStatus::Installed { tag, .. } = &status {
            self.engine_installed = Some(tag.clone());
        }
        match status {
            UpdateStatus::Recent if !user_triggered => {}
            UpdateStatus::Available { tag } => {
                self.engine = Some(tag);
                self.engine_failed = false;
                self.engine_busy = user_triggered;
            }
            UpdateStatus::Failed { tag, .. } => {
                self.engine = Some(tag);
                self.engine_failed = true;
                self.engine_busy = false;
            }
            UpdateStatus::NoEngine
            | UpdateStatus::Recent
            | UpdateStatus::Current { .. }
            | UpdateStatus::Installed { .. } => {
                self.engine = None;
                self.engine_failed = false;
                self.engine_busy = false;
            }
        }
    }
}

static STATE: Mutex<State> = Mutex::new(State::idle());
/// Set by the first `start`, so the launch check runs once whichever of boot or setup comes first.
/// Until then updates are held, and a check on request does nothing.
static STARTED: AtomicBool = AtomicBool::new(false);
/// One engine check or install at a time.
static ENGINE_CHECK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
static FOUND: Mutex<Option<Arc<Update>>> = Mutex::new(None);

async fn state(app: AppHandle, _args: Vec<Value>) -> Result<Value, IpcError> {
    Ok(json!(published(&app)))
}

/// The Settings button's check. Does nothing while updates are held.
/// `{ auto: true }` is the window's own check on reconnecting, which keeps a standing offer up if it fails.
async fn check_now(app: AppHandle, args: Vec<Value>) -> Result<Value, IpcError> {
    let auto = args
        .first()
        .and_then(|o| o.get("auto"))
        .and_then(Value::as_bool)
        == Some(true);
    // The tab passes the channel it just switched to, since the settings save may not have landed yet.
    let main = args
        .first()
        .and_then(|o| o.get("main"))
        .and_then(Value::as_bool);
    if STARTED.load(Ordering::SeqCst) {
        check(&app, !auto, main).await;
    }
    Ok(json!(published(&app)))
}

/// Whether a check may run from this status: not while one runs or an update is on its way in.
fn checkable(status: &str) -> bool {
    !matches!(
        status,
        "disabled" | "checking" | "downloading" | "installing"
    )
}

/// A background re-check leaves Install enabled, so its answer can arrive after a download started.
fn answer_lands(status: &str) -> bool {
    !matches!(status, "downloading" | "installing")
}

/// Downloads the found update, installs it and restarts. A download starts only here.
async fn install(app: AppHandle, _args: Vec<Value>) -> Result<Value, IpcError> {
    let now = snapshot();
    if may_install(now.status, now.version.as_deref(), &current_version(&app)) {
        start_install(&app);
    }
    Ok(json!(published(&app)))
}

/// Installs the newer engine build the tab names when the user presses Install, with auto-update on or off.
async fn install_engine_now(app: AppHandle, _args: Vec<Value>) -> Result<Value, IpcError> {
    let snap = snapshot();
    if snap.engine.is_some() {
        // Reuse the cached `available` release unless retrying after a failure. A running server answers `Available`,
        // which shows as busy.
        run_engine_update(&app, snap.engine_failed, true, true);
    }
    Ok(json!(published(&app)))
}

/// The "Auto-update at startup" setting, read from the saved settings so the splash has it before any window.
pub(crate) fn auto_update(storage: &crate::storage::Db) -> bool {
    let raw = storage
        .handle()
        .and_then(|db| db.get_value(crate::theme::SETTINGS_KEY).ok().flatten());
    auto_update_in(raw.as_deref())
}

/// On unless the settings say `autoUpdate: false`; missing or broken settings keep the default.
fn auto_update_in(raw: Option<&str>) -> bool {
    raw.and_then(|raw| serde_json::from_str::<Value>(raw).ok())
        .and_then(|settings| settings.get("autoUpdate")?.as_bool())
        != Some(false)
}

/// Starts the launch check and the six-hour checks. Disabled in debug builds. Only the first call starts them.
pub fn start(app: &AppHandle) {
    start_with(app, Duration::ZERO);
}

/// Starts the six-hour checks once the splash is done. The first one waits six hours only if the splash's
/// launch check left an answer; a timeout, a skip or the "updated" notice leave none.
pub fn start_after_splash(app: &AppHandle) {
    start_with(app, first_check_after_splash(&snapshot()));
}

fn first_check_after_splash(state: &State) -> Duration {
    if state.status == "idle" {
        Duration::ZERO
    } else {
        CHECK_INTERVAL
    }
}

/// The "Updates from main" setting: off unless the settings say `mainUpdates: true`.
fn main_updates(app: &AppHandle) -> bool {
    let raw = app.try_state::<AppState>().and_then(|state| {
        state
            .storage
            .handle()
            .and_then(|db| db.get_value(crate::theme::SETTINGS_KEY).ok().flatten())
    });
    main_updates_in(raw.as_deref())
}

fn main_updates_in(raw: Option<&str>) -> bool {
    raw.and_then(|raw| serde_json::from_str::<Value>(raw).ok())
        .and_then(|settings| settings.get("mainUpdates")?.as_bool())
        == Some(true)
}

/// The dev channel's feed for this system, in the build-latest-dev prerelease the Release workflow refreshes
/// after app changes land on main. The stable feed stays in the config files.
fn main_feed() -> &'static str {
    if cfg!(target_os = "windows") {
        "https://github.com/Lucki74/draggy/releases/download/build-latest-dev/latest-windows.json"
    } else if cfg!(target_os = "macos") {
        "https://github.com/Lucki74/draggy/releases/download/build-latest-dev/latest-macos.json"
    } else {
        "https://github.com/Lucki74/draggy/releases/download/build-latest-dev/latest-linux.json"
    }
}

/// The updater with a request timeout, and the exit hook the installer hand-off needs: on Windows the
/// install ends the process itself, so nothing else would stop the children or write the exit marker.
pub(crate) fn updater_with(
    app: &AppHandle,
    timeout: Duration,
) -> tauri_plugin_updater::Result<tauri_plugin_updater::Updater> {
    updater_for(app, timeout, main_updates(app))
}

/// `main` reads the dev channel's feed instead of the release one.
fn updater_for(
    app: &AppHandle,
    timeout: Duration,
    main: bool,
) -> tauri_plugin_updater::Result<tauri_plugin_updater::Updater> {
    let exiting = app.clone();
    let mut builder = app
        .updater_builder()
        .timeout(timeout)
        .on_before_exit(move || crate::shutdown(&exiting));
    if main {
        let feed = main_feed().parse().expect("the dev feed is a valid URL");
        builder = builder.endpoints(vec![feed])?;
    }
    builder.build()
}

/// An update the splash found but the user started without, offered in the app like a found one.
pub(crate) fn adopt(app: &AppHandle, update: Update) {
    record_check(app);
    offer(app, update);
}

/// What the splash's launch check found, so the tab shows it: an answer is a check, a failure has its reason.
pub(crate) fn launch_checked(app: &AppHandle, result: Result<(), &Error>) {
    let answer = match result {
        Ok(()) => {
            record_check(app);
            Answer::Current
        }
        Err(error) => Answer::Failed(reason_of(error)),
    };
    set(app, |s| s.settle(true, answer));
}

fn start_with(app: &AppHandle, first_delay: Duration) {
    if STARTED.swap(true, Ordering::SeqCst) {
        return;
    }
    if cfg!(debug_assertions) {
        set(app, |s| s.status = "disabled");
        return;
    }
    if app.updater().is_err() {
        warn(app, "updater plugin unavailable", None);
        set(app, |s| s.status = "disabled");
        return;
    }
    // The engine keeps its own three-day pace, so it is asked at every launch and with every app check.
    check_engine(app, false);
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(first_delay).await;
        loop {
            check(&app, false, None).await;
            tokio::time::sleep(CHECK_INTERVAL).await;
        }
    });
}

fn snapshot() -> State {
    lock(&STATE).clone()
}

/// The state with the stored time of the last answered check, as the window gets it.
fn published(app: &AppHandle) -> State {
    State {
        checked_at: checked_file(app).and_then(|file| read_checked(&file)),
        ..snapshot()
    }
}

fn read_checked(file: &Path) -> Option<i64> {
    std::fs::read_to_string(file).ok()?.trim().parse().ok()
}

fn checked_file(app: &AppHandle) -> Option<PathBuf> {
    let state = app.try_state::<AppState>()?;
    Some(state.storage.data_dir().join(CHECKED_FILE))
}

fn record_check(app: &AppHandle) {
    if let Some(file) = checked_file(app)
        && let Err(error) = write_checked(&file, crate::engines::now_ms())
    {
        warn(app, "last check time not saved", Some(error.to_string()));
    }
}

fn write_checked(file: &Path, ms: i64) -> std::io::Result<()> {
    std::fs::write(file, ms.to_string())
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Applies a change to the state and pushes the result to the window.
fn set(app: &AppHandle, change: impl FnOnce(&mut State)) {
    change(&mut lock(&STATE));
    emit(app, CHANNEL, json!(published(app)));
}

fn fail(app: &AppHandle, failed: &'static str, reason: &'static str) {
    set(app, |s| {
        s.status = "error";
        s.failed = Some(failed);
        s.reason = Some(reason);
    });
}

fn current_version(app: &AppHandle) -> String {
    app.package_info().version.to_string()
}

// The endpoint is `releases/latest/download/latest-<os>.json`: each b-N release carries every system's feed under its own name.
/// `forced` is a check the user asked for, which shows its failure even over a standing offer. `main` picks the
/// channel when the caller knows it; otherwise the saved setting does.
async fn check(app: &AppHandle, forced: bool, main: Option<bool>) {
    if !checkable(snapshot().status) {
        return;
    }
    check_engine(app, forced);
    set(app, |s| s.begin_check(forced));
    let main = main.unwrap_or_else(|| main_updates(app));
    let found = match updater_for(app, REQUEST_TIMEOUT, main) {
        Ok(updater) => updater.check().await,
        Err(error) => Err(error),
    };
    if !answer_lands(snapshot().status) {
        return;
    }
    match found {
        Ok(Some(update)) => {
            record_check(app);
            offer(app, update);
        }
        Ok(None) => {
            record_check(app);
            withdraw(app);
        }
        Err(error) => {
            warn(app, "update check failed", Some(error.to_string()));
            set(app, |s| s.settle(forced, Answer::Failed(reason_of(&error))));
        }
    }
}

/// Runs the engine updater in the background. It installs only with auto-update on; with it off it only reports a
/// newer build. `force` is the user's own check, which skips the updater's three-day pause.
fn check_engine(app: &AppHandle, force: bool) {
    let auto = app
        .try_state::<AppState>()
        .is_some_and(|state| auto_update(&state.storage));
    run_engine_update(app, force, auto, false);
}

/// The turn to run an engine check. A background check is skipped while another runs; Install waits for it, so a
/// press during a background check is not lost.
fn engine_turn(
    user_triggered: bool,
) -> Option<impl Future<Output = tokio::sync::MutexGuard<'static, ()>>> {
    let held = ENGINE_CHECK.try_lock().ok();
    (held.is_some() || user_triggered).then_some(async move {
        match held {
            Some(guard) => guard,
            None => ENGINE_CHECK.lock().await,
        }
    })
}

fn run_engine_update(app: &AppHandle, force: bool, allow_install: bool, user_triggered: bool) {
    let Some(turn) = engine_turn(user_triggered) else {
        return;
    };
    if user_triggered {
        set(app, |s| {
            s.engine_installing = true;
            s.engine_failed = false;
            s.engine_busy = false;
        });
    }
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        let _guard = turn.await;
        let status = super::gguf::check_engine(&app, force, allow_install).await;
        // A check that got no answer leaves the last one on the tab.
        if let Some(status) = status {
            set(&app, |s| s.apply_engine_status(status, user_triggered));
        } else if user_triggered {
            set(&app, |s| {
                s.engine_installing = false;
                s.engine_failed = true;
                s.engine_busy = false;
            });
        }
    });
}

fn offer(app: &AppHandle, update: Update) {
    if !is_newer(&update.version, &current_version(app)) {
        return withdraw(app);
    }
    let answer = Answer::Offer {
        version: update.version.clone(),
        notes: notes_text(update.body.as_deref()),
        released_at: update
            .date
            .map(|date| date.unix_timestamp().saturating_mul(1000)),
        size: feed_size(&update.raw_json, update.download_url.as_str()),
    };
    *lock(&FOUND) = Some(Arc::new(update));
    set(app, |s| s.settle(true, answer));
}

/// Nothing newer: an offer made earlier goes, with its version, notes and download.
fn withdraw(app: &AppHandle) {
    *lock(&FOUND) = None;
    set(app, |s| s.settle(true, Answer::Current));
}

/// Downloads the found update, publishing progress, then installs it and restarts.
fn start_install(app: &AppHandle) {
    let Some(update) = lock(&FOUND).clone() else {
        return;
    };
    set(app, |s| {
        s.status = "downloading";
        s.percent = 0;
    });
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        let mut downloaded: u64 = 0;
        let mut last: u8 = 0;
        let progress_app = app.clone();
        let result = update
            .download(
                |chunk, total| {
                    downloaded = downloaded.saturating_add(chunk as u64);
                    let percent = percent_of(downloaded, total);
                    if percent != last {
                        last = percent;
                        set(&progress_app, |s| s.percent = percent);
                    }
                },
                || {},
            )
            .await;
        let bytes = match result {
            Ok(bytes) => bytes,
            Err(error) => {
                warn(&app, "update download failed", Some(error.to_string()));
                return fail(&app, "download", reason_of(&error));
            }
        };
        set(&app, |s| s.status = "installing");
        let outcome = tauri::async_runtime::spawn_blocking(move || update.install(bytes)).await;
        match outcome {
            Ok(Ok(())) => app.restart(),
            Ok(Err(error)) => {
                warn(&app, "update install failed", Some(error.to_string()));
                fail(&app, "install", "other");
            }
            Err(error) => {
                warn(&app, "update install failed", Some(error.to_string()));
                fail(&app, "install", "other");
            }
        }
    });
}

fn warn(app: &AppHandle, message: &str, reason: Option<String>) {
    if let Some(state) = app.try_state::<AppState>() {
        state
            .diag
            .warn("updater", message, reason.map(|r| json!({ "reason": r })));
    }
}

/// What the user can do about a failure, as a code: wait for GitHub, fix the connection, or try later.
/// The error's own text stays in the log.
fn reason_of(error: &Error) -> &'static str {
    match error {
        Error::Reqwest(error) if error.is_timeout() => "timeout",
        Error::Reqwest(error) if error.is_connect() => "unreachable",
        Error::Reqwest(_) | Error::Network(_) | Error::ReleaseNotFound => "server",
        Error::Serialization(_)
        | Error::Semver(_)
        | Error::TargetNotFound(_)
        | Error::TargetsNotFound(_)
        | Error::Minisign(_)
        | Error::Base64(_)
        | Error::SignatureUtf8(_)
        | Error::SignedVersionMismatch { .. }
        | Error::MissingSignedVersion => "feed",
        _ => "other",
    }
}

/// The size the feed gives for the file this update downloads; older feeds have none.
/// Found by URL: the updater's `target` is only the OS, not the feed's `linux-x86_64` style key.
fn feed_size(feed: &Value, url: &str) -> Option<u64> {
    feed.get("platforms")?
        .as_object()?
        .values()
        .find(|entry| entry.get("url").and_then(Value::as_str) == Some(url))?
        .get("size")?
        .as_u64()
}

fn may_install(status: &str, version: Option<&str>, current: &str) -> bool {
    status == "available" && version.is_some_and(|v| is_newer(v, current))
}

/// Semver order: MAJOR.MINOR.PATCH, then the pre-release tag, so 3.0.20-dev.53 is newer than 3.0.20-dev.46
/// and 3.0.20 newer than both. Build metadata is ignored; unparseable versions are never newer.
pub(crate) fn is_newer(candidate: &str, current: &str) -> bool {
    match (parse_version(candidate), parse_version(current)) {
        (Some(a), Some(b)) => compare_versions(&a, &b) == std::cmp::Ordering::Greater,
        _ => false,
    }
}

type Parsed<'a> = ([u64; 3], Option<&'a str>);

fn parse_version(version: &str) -> Option<Parsed<'_>> {
    let version = version.trim().trim_start_matches('v');
    let version = version.split('+').next()?;
    let (core, pre) = match version.split_once('-') {
        Some((core, pre)) if !pre.is_empty() => (core, Some(pre)),
        Some(_) => return None,
        None => (version, None),
    };
    let mut parts = core.split('.').map(|part| part.parse::<u64>().ok());
    let parsed = [parts.next()??, parts.next()??, parts.next()??];
    parts.next().is_none().then_some((parsed, pre))
}

fn compare_versions(a: &Parsed, b: &Parsed) -> std::cmp::Ordering {
    use std::cmp::Ordering;
    a.0.cmp(&b.0).then_with(|| match (a.1, b.1) {
        (None, None) => Ordering::Equal,
        (None, Some(_)) => Ordering::Greater,
        (Some(_), None) => Ordering::Less,
        (Some(x), Some(y)) => {
            let mut xs = x.split('.');
            let mut ys = y.split('.');
            loop {
                match (xs.next(), ys.next()) {
                    (None, None) => return Ordering::Equal,
                    (None, Some(_)) => return Ordering::Less,
                    (Some(_), None) => return Ordering::Greater,
                    (Some(p), Some(q)) => {
                        let order = match (p.parse::<u64>(), q.parse::<u64>()) {
                            (Ok(m), Ok(n)) => m.cmp(&n),
                            (Ok(_), Err(_)) => Ordering::Less,
                            (Err(_), Ok(_)) => Ordering::Greater,
                            (Err(_), Err(_)) => p.cmp(q),
                        };
                        if order != Ordering::Equal {
                            return order;
                        }
                    }
                }
            }
        }
    })
}

/// Release notes with surrounding whitespace removed; blank notes are no notes.
fn notes_text(raw: Option<&str>) -> Option<String> {
    raw.map(str::trim)
        .filter(|text| !text.is_empty())
        .map(str::to_owned)
}

/// Whole-number percent, rounded, capped at 100. Unknown total reads as 0.
fn percent_of(downloaded: u64, total: Option<u64>) -> u8 {
    match total {
        Some(total) if total > 0 => {
            (downloaded.saturating_mul(100).saturating_add(total / 2) / total).min(100) as u8
        }
        _ => 0,
    }
}

#[cfg(test)]
mod tests;
