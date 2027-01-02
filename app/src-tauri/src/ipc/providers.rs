//! Handlers for the provider channels: the catalog, the added providers and their keys, model listings, the
//! connection test, the local scan and the account channels.
//! Claude and Codex accounts have runtimes.

pub(crate) mod account;
pub(crate) mod adapters;
mod scan;

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError, RwLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use draggy_diagnostics::Diagnostics;
use draggy_providers::autopin::plan_pins;
use draggy_providers::catalog::{Catalog, CatalogEntry};
use draggy_providers::discovery::{Discovery, targets};
use draggy_providers::gateway::parse_ref;
use draggy_providers::models::{ListError, ModelInfo, ModelLister};
use draggy_providers::registry::{
    AddArgs, KEY_NOT_REMOVED, Keystore, KvStore, Patch, ProviderView, Registry as Providers,
    RegistryError,
};
use draggy_providers::remote_catalog::{InstanceUse, PUBLIC_KEY, Refresh, RemoteCatalog};
use draggy_providers::routing::RoutingRules;
use serde_json::{Value, json};
use tauri::{AppHandle, Manager, WindowEvent};

use self::adapters::{AppHttp, AppKeys, AppKv};
use super::storage::blocking;
use super::web::keys;
use super::{IpcError, Registry, emit};
use crate::AppState;

const FIRST_REFRESH: Duration = Duration::from_secs(30);
const EVERY_REFRESH: Duration = Duration::from_secs(6 * 60 * 60);
const MODELS_CHANGED: &str = "providers:models-changed";
const SCAN_PROGRESS: &str = "providers:scan-progress";
/// A provider asked for its models this recently is not asked again by a round or by the window coming back.
const ROUND_GAP: Duration = Duration::from_secs(60);
/// The same for a new chat: shorter, since it is where somebody looks for the model they have just added.
const CHAT_GAP: Duration = Duration::from_secs(15);
/// The remote catalog is checked hourly; the file itself is fetched at most once a day.
const REMOTE_EVERY: Duration = Duration::from_secs(60 * 60);

type Lister = ModelLister<AppHttp>;
type Store = Providers<AppKv, AppKeys>;

/// One lister for the run, so the 6h listing cache serves every window and the refresh.
/// One lister per instance, so a slow provider never holds up another's models.
static LISTERS: OnceLock<Mutex<HashMap<String, Arc<Mutex<Lister>>>>> = OnceLock::new();
/// How long a listing may take before the last saved one answers in its place.
const LISTING_WAIT: Duration = Duration::from_secs(3);
/// The ids each instance listed last round. The first round only seeds this.
static LAST_IDS: OnceLock<Mutex<HashMap<String, String>>> = OnceLock::new();
/// The bundled catalog with the signed remote file laid over it, once one has been accepted.
static ACTIVE_CATALOG: RwLock<Option<Catalog>> = RwLock::new(None);
/// When each provider was last asked in the background, and whether it still owes the answer.
static ASKED: Mutex<BTreeMap<String, Asked>> = Mutex::new(BTreeMap::new());
/// Providers whose last listing to land had failed.
static FAILING: Mutex<BTreeSet<String>> = Mutex::new(BTreeSet::new());

pub fn register_all(registry: &mut Registry) {
    register!(registry, "providers:catalog" => catalog);
    register!(registry, "providers:list" => list);
    register!(registry, "providers:add" => add);
    register!(registry, "providers:update" => update);
    register!(registry, "providers:remove" => remove);
    register!(registry, "providers:set-key" => set_key);
    register!(registry, "providers:add-key" => add_key);
    register!(registry, "providers:remove-key" => remove_key);
    register!(registry, "providers:models" => models);
    register!(registry, "providers:refresh" => refresh);
    register!(registry, "providers:hosts" => hosts);
    register!(registry, "providers:level-picked" => level_picked);
    register!(registry, "providers:test" => test);
    register!(registry, "providers:scan" => scan);
    register!(registry, "providers:account-sign-in" => account::sign_in);
    register!(registry, "providers:account-cancel" => account::cancel);
    register!(registry, "providers:account-submit-code" => account::submit_code);
    register!(registry, "providers:account-sign-out" => account::sign_out);
    register!(registry, "providers:account-status" => account::status);
    register!(registry, "providers:account-limits" => account::limits);
}

async fn catalog(app: AppHandle, _args: Vec<Value>) -> Result<Value, IpcError> {
    let view = blocking(move || {
        let keystore = keystore_open(&app);
        let bundled = active_catalog();
        let mut view = catalog_view(bundled.entries(), keystore);
        account::fill_downloads(&mut view, bundled.entries());
        view
    })
    .await?;
    Ok(view)
}

async fn list(app: AppHandle, _args: Vec<Value>) -> Result<Value, IpcError> {
    let listed = blocking(move || store(&app).list()).await?;
    listed
        .map(|views| json!(views))
        .map_err(|error| IpcError::Failed(error.0))
}

async fn add(app: AppHandle, args: Vec<Value>) -> Result<Value, IpcError> {
    let input = arg(&args, 0);
    blocking(move || {
        // A missing type is refused by the registry, as the reference does.
        let add: AddArgs = serde_json::from_value(input).unwrap_or_default();
        let result = store(&app).add(add);
        outcome(&app, result, |view| json!({ "instance": view }))
    })
    .await
}

async fn update(app: AppHandle, args: Vec<Value>) -> Result<Value, IpcError> {
    let id = text(&args, 0);
    let patch = arg(&args, 1);
    blocking(move || {
        let moves_address = patch
            .as_object()
            .is_some_and(|map| map.contains_key("baseUrl") || map.contains_key("headers"));
        let patch: Patch = serde_json::from_value(patch).unwrap_or_default();
        let result = store(&app).update(&id, patch);
        if result.is_ok() && moves_address {
            forget(&id);
        }
        outcome(&app, result, |view| json!({ "instance": view }))
    })
    .await
}

async fn remove(app: AppHandle, args: Vec<Value>) -> Result<Value, IpcError> {
    let id = text(&args, 0);
    let anyway = args.get(1).and_then(Value::as_bool).unwrap_or(false);
    blocking(move || {
        let mut store = store(&app);
        if !anyway && store.may_have_key(&id) {
            keys::open_for_removal(&app);
        }
        let result = store.remove(&id, |owner| anyway && keys::forget_later(&app, owner));
        forget(&id);
        removal(&app, result, |()| json!({}))
    })
    .await
}

async fn set_key(app: AppHandle, args: Vec<Value>) -> Result<Value, IpcError> {
    let id = text(&args, 0);
    let key = text(&args, 1);
    blocking(move || {
        if key.trim().is_empty() {
            keys::open_for_removal(&app);
        }
        let result = store(&app).set_key(&id, &key);
        forget(&id);
        removal(&app, result, |view| json!({ "instance": view }))
    })
    .await
}

async fn add_key(app: AppHandle, args: Vec<Value>) -> Result<Value, IpcError> {
    let (id, label, key) = (text(&args, 0), text(&args, 1), text(&args, 2));
    blocking(move || {
        let result = store(&app).add_key(&id, &label, &key);
        forget(&id);
        outcome(&app, result, |view| json!({ "instance": view }))
    })
    .await
}

async fn remove_key(app: AppHandle, args: Vec<Value>) -> Result<Value, IpcError> {
    let (id, slot) = (text(&args, 0), text(&args, 1));
    blocking(move || {
        keys::open_for_removal(&app);
        let result = store(&app).remove_key(&id, &slot);
        forget(&id);
        removal(&app, result, |view| json!({ "instance": view }))
    })
    .await
}

/// Tells every open screen that an instance's models are to be asked about again.
pub fn models_changed(app: &AppHandle, id: &str) {
    emit(app, MODELS_CHANGED, json!({ "id": id, "added": [] }));
}

async fn models(app: AppHandle, args: Vec<Value>) -> Result<Value, IpcError> {
    let id = text(&args, 0);
    let refresh = arg(&args, 1)
        .get("refresh")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    blocking(move || {
        let saved_key = saved_key(&id);
        let (sender, answer) = std::sync::mpsc::channel();
        let (worker, worker_id, worker_key) = (app.clone(), id.clone(), saved_key.clone());
        std::thread::spawn(move || {
            let before = kv(&worker).get(&worker_key).ok().flatten();
            let result = with_lister(&worker_id, |lister| {
                lister.list(&mut store(&worker), &worker_id, refresh, now_ms())
            });
            if land(
                &mut kv(&worker),
                &worker_key,
                &FAILING,
                before.as_deref(),
                result,
                &sender,
            ) {
                models_changed(&worker, &worker_id);
            }
        });
        let result = match answer.recv_timeout(LISTING_WAIT) {
            Ok(result) => result,
            Err(_) => {
                let saved = (!refresh)
                    .then(|| kv(&app).get(&saved_key).ok().flatten())
                    .flatten()
                    .and_then(|text| serde_json::from_str::<Value>(&text).ok());
                if let Some(models) = saved {
                    return json!({ "success": true, "models": models, "stale": true });
                }
                match answer.recv() {
                    Ok(result) => result,
                    Err(_) => return json!({ "success": false, "error": "The listing stopped." }),
                }
            }
        };
        match result {
            Ok(infos) => json!({ "success": true, "models": infos }),
            Err(error) => failed(&app, &error),
        }
    })
    .await
}

type Listing = Result<Vec<ModelInfo>, ListError>;

/// Saves a listing that has landed and hands it to the call waiting for it. True when the renderer has to be told:
/// that call already answered with the saved list, and this is news. Every announcement makes every menu ask again,
/// and a slow answer to that ask lands here too, so the same list or a repeated failure would go round without end.
fn land(
    kv: &mut impl KvStore,
    key: &str,
    failing: &Mutex<BTreeSet<String>>,
    before: Option<&str>,
    result: Listing,
    waiting: &Sender<Listing>,
) -> bool {
    let mut failing = failing.lock().unwrap_or_else(PoisonError::into_inner);
    let news = match &result {
        Err(_) => failing.insert(key.to_owned()),
        Ok(infos) => {
            // Menus that heard of a failure have to hear that it is over, even when the list is the saved one.
            let recovered = failing.remove(key);
            match serde_json::to_string(infos) {
                Ok(text) => {
                    let changed = before != Some(text.as_str());
                    kv.set(key, &text);
                    recovered || changed
                }
                Err(_) => true,
            }
        }
    };
    waiting.send(result).is_err() && news
}

/// A thinking level the user picked for a model is tried again, though the model refused it lately.
async fn level_picked(app: AppHandle, args: Vec<Value>) -> Result<Value, IpcError> {
    let (model, level) = (text(&args, 0), text(&args, 1));
    blocking(move || {
        let mut store = store(&app);
        if let Some((id, model_id)) = parse_ref(&model)
            && let Some(connection) = store.connection_for(id)
        {
            store.level_picked(&connection.base_url, model_id, &level);
        }
        json!({ "success": true })
    })
    .await
}

/// The hosts behind an OpenRouter account, for the host rules in its settings.
async fn hosts(app: AppHandle, args: Vec<Value>) -> Result<Value, IpcError> {
    let id = text(&args, 0);
    blocking(
        move || match with_lister(&id, |lister| lister.hosts(&store(&app), &id, now_ms())) {
            Ok(hosts) => json!({ "success": true, "hosts": hosts }),
            Err(error) => failed(&app, &error),
        },
    )
    .await
}

/// A fresh listing is the test: it proves the address, the key and the network in one request.
async fn test(app: AppHandle, args: Vec<Value>) -> Result<Value, IpcError> {
    let id = text(&args, 0);
    blocking(move || {
        match with_lister(&id, |lister| {
            lister.list(&mut store(&app), &id, true, now_ms())
        }) {
            Ok(infos) => {
                diag(&app).info(
                    "providers.ipc",
                    "provider test passed",
                    Some(json!({ "count": infos.len() })),
                );
                json!({ "success": true, "count": infos.len() })
            }
            Err(error) => failed(&app, &error),
        }
    })
    .await
}

async fn scan(app: AppHandle, _args: Vec<Value>) -> Result<Value, IpcError> {
    blocking(move || {
        let catalog = active_catalog();
        let listeners = scan::listeners();
        let own = scan::own_ports(&app);
        let asked = targets(&catalog, &listeners, &own, cfg!(debug_assertions));
        let found = Discovery::new(scan::ScanHttp).scan(&catalog, &asked, |progress| {
            emit(&app, SCAN_PROGRESS, json!(progress));
        });
        diag(&app).info(
            "providers.ipc",
            "scan done",
            Some(json!({ "servers": found.servers.len(), "asked": asked.len(), "open": found.open, "silent": found.silent.len() })),
        );
        json!({ "success": true, "servers": found.servers, "checked": found.open, "silent": found.silent })
    })
    .await
}

/// Keeps every enabled provider's model list current with no setting: shortly after launch, then every six hours.
/// A new model is pinned into the menu and the page is told; the first round only seeds the list.
pub(crate) fn start_auto_refresh(app: &AppHandle) {
    load_remote_catalog(app);
    let remote_app = app.clone();
    tauri::async_runtime::spawn(async move {
        loop {
            let round_app = remote_app.clone();
            let _ =
                tauri::async_runtime::spawn_blocking(move || refresh_remote_catalog(&round_app))
                    .await;
            tokio::time::sleep(REMOTE_EVERY).await;
        }
    });
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(FIRST_REFRESH).await;
        loop {
            let round_app = app.clone();
            let _ = tauri::async_runtime::spawn_blocking(move || {
                account::update_runtimes(&round_app);
                refresh_round(&round_app, |_| Some(ROUND_GAP));
            })
            .await;
            tokio::time::sleep(EVERY_REFRESH).await;
        }
    });
}

/// Asks the servers when the main window gains focus, from launch on.
pub(crate) fn attach_focus_refresh(app: &AppHandle) {
    if let Some(window) = app.get_webview_window("main") {
        let focus_app = app.clone();
        window.on_window_event(move |event| {
            if matches!(event, WindowEvent::Focused(true)) {
                refresh_round(&focus_app, |view| is_server(view).then_some(ROUND_GAP));
            }
        });
    }
}

/// The app or a new chat has opened. Answers at once; what the servers say reaches the menus as an event.
async fn refresh(app: AppHandle, _args: Vec<Value>) -> Result<Value, IpcError> {
    refresh_round(&app, |view| is_server(view).then_some(CHAT_GAP));
    Ok(Value::Null)
}

/// A server the user runs. A service, which a Custom one with a key behind https is too, waits for the next round:
/// it has no need to hear when a chat is opened. So do accounts, since asking one starts its own program.
fn is_server(view: &ProviderView) -> bool {
    let is_custom_service = view.has_key && view.base_url.starts_with("https://");
    view.kind != "account" && !view.needs_key && !is_custom_service
}

/// Asks the providers that are switched on, all at the same time, so one that is slow or off holds up no other. `gap`
/// says how long ago each was last asked at least, or None to leave it out.
fn refresh_round(app: &AppHandle, gap: fn(&ProviderView) -> Option<Duration>) {
    let app = app.clone();
    tauri::async_runtime::spawn_blocking(move || {
        for view in store(&app).list().unwrap_or_default() {
            if !view.enabled || !gap(&view).is_some_and(|gap| claim(&view.id, gap)) {
                continue;
            }
            let (worker, id) = (app.clone(), view.id.clone());
            let asking = tauri::async_runtime::spawn_blocking(move || refresh_one(&worker, &id));
            tauri::async_runtime::spawn(async move {
                let _ = asking.await;
                if let Some(asked) = lock(&ASKED).get_mut(&view.id) {
                    asked.waiting = false;
                }
            });
        }
    });
}

#[derive(Clone, Copy)]
struct Asked {
    at: Instant,
    waiting: bool,
}

/// Whether a provider may be asked now; if so, it counts as asked.
fn claim(id: &str, gap: Duration) -> bool {
    let mut asked = lock(&ASKED);
    let now = Instant::now();
    let is_due = due(asked.get(id), gap, now);
    if is_due {
        asked.insert(
            id.to_owned(),
            Asked {
                at: now,
                waiting: true,
            },
        );
    }
    is_due
}

fn due(last: Option<&Asked>, gap: Duration, now: Instant) -> bool {
    last.is_none_or(|last| !last.waiting && now.saturating_duration_since(last.at) >= gap)
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The stored remote file is laid over the bundled catalog at start, checked again as if just fetched.
fn load_remote_catalog(app: &AppHandle) {
    if let Some(catalog) =
        RemoteCatalog::new(kv(app), AppHttp, PUBLIC_KEY).load(&instance_uses(app))
    {
        set_active_catalog(catalog);
    }
}

/// Fetches the signed file at most once a day, and only while a cloud provider is on.
fn refresh_remote_catalog(app: &AppHandle) {
    let mut remote = RemoteCatalog::new(kv(app), AppHttp, PUBLIC_KEY);
    match remote.refresh(now_ms(), &instance_uses(app)) {
        Refresh::Updated(catalog) => {
            diag(app).info(
                "providers.remote",
                "catalog updated",
                Some(json!({ "entries": catalog.entries().len() })),
            );
            set_active_catalog(catalog);
        }
        Refresh::Failed(reason) => {
            diag(app).warn(
                "providers.remote",
                "catalog refresh failed",
                Some(json!({ "reason": reason })),
            );
        }
        Refresh::Skipped | Refresh::Fresh | Refresh::Unchanged => {}
    }
}

fn instance_uses(app: &AppHandle) -> Vec<InstanceUse> {
    store(app).uses()
}

/// The provider rows the diagnostics bundle carries: type, kind, protocol, enabled and hasKey. No keys.
pub(crate) fn bundle_entries(app: &AppHandle) -> Vec<Value> {
    store(app)
        .list()
        .unwrap_or_default()
        .into_iter()
        .map(|view| {
            json!({
                "type": view.provider_type,
                "kind": view.kind,
                "protocol": view.protocol,
                "enabled": view.enabled,
                "hasKey": view.has_key,
            })
        })
        .collect()
}

/// The catalog in use: the bundled one, or the remote file laid over it.
pub(crate) fn active_catalog() -> Catalog {
    ACTIVE_CATALOG
        .read()
        .unwrap_or_else(PoisonError::into_inner)
        .clone()
        .unwrap_or_else(Catalog::bundled)
}

fn set_active_catalog(catalog: Catalog) {
    *ACTIVE_CATALOG
        .write()
        .unwrap_or_else(PoisonError::into_inner) = Some(catalog);
}

/// Asks one provider and keeps its answer. One that gives none changes nothing: its known models stay as they are.
fn refresh_one(app: &AppHandle, id: &str) -> Option<()> {
    let mut providers = store(app);
    let asked = providers.connection_for(id)?;
    // With a lister of its own, so a chat that needs the list meanwhile has the last one without waiting.
    let mut lister = new_lister();
    let listed = lister.list(&mut providers, id, true, now_ms()).ok()?;
    let ids: Vec<String> = listed.into_iter().map(|model| model.id).collect();
    let conn = providers.connection_for(id)?;
    if (&conn.base_url, &conn.api_key) != (&asked.base_url, &asked.api_key) {
        return None;
    }
    with_lister(id, |shared| shared.take_over(lister));
    let mut added = Vec::new();
    // Planned from the list as it is saved now: the person may have ticked a model while the provider answered.
    let _ = providers.update_with(id, |stored| {
        let plan = plan_pins(
            conn.entry.as_ref(),
            &ids,
            &stored.pinned_models,
            stored.seen_models.as_deref(),
            conn.is_server(),
        );
        let pins_changed = plan.pinned_models != stored.pinned_models;
        let seen_changed = stored
            .seen_models
            .as_ref()
            .is_none_or(|seen| seen.len() != plan.seen_models.len());
        added = plan.added;
        (pins_changed || seen_changed).then(|| Patch {
            pinned_models: pins_changed.then_some(plan.pinned_models),
            seen_models: Some(plan.seen_models),
            ..Patch::default()
        })
    });
    let joined = ids.join("\n");
    let before = last_ids()
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .insert(id.to_owned(), joined.clone());
    if !added.is_empty() || before.is_some_and(|before| before != joined) {
        diag(app).info(
            "providers.autorefresh",
            "models changed",
            Some(json!({ "added": added.len(), "listed": ids.len() })),
        );
        emit(app, MODELS_CHANGED, json!({ "id": id, "added": added }));
    }
    Some(())
}

fn catalog_view(entries: &[CatalogEntry], keystore: bool) -> Value {
    Value::Array(
        entries
            .iter()
            .map(|entry| {
                let keyless = entry.auth == "none" || entry.key_optional.unwrap_or(false);
                json!({
                    "id": entry.id,
                    "name": entry.name,
                    "kind": entry.kind,
                    "protocol": entry.protocol,
                    "vendor": entry.vendor,
                    "keyUrl": entry.key_url,
                    "needsKey": !keyless,
                    // Without a keystore a key could only be kept in the clear, so such a provider cannot be switched on.
                    "available": keyless || keystore,
                    "baseUrl": non_empty(&entry.base_url),
                    "editableBaseUrl": entry.kind == "local" || entry.id == "custom",
                    "remote": entry.remote.unwrap_or(false),
                    "download": Value::Null,
                })
            })
            .collect(),
    )
}

fn non_empty(text: &str) -> Value {
    if text.is_empty() {
        Value::Null
    } else {
        json!(text)
    }
}

/// `outcome` for a change that removes a key. One that is still stored is said with what to do about it.
fn removal<T>(
    app: &AppHandle,
    result: Result<T, RegistryError>,
    wrap: impl FnOnce(T) -> Value,
) -> Value {
    let key_stays = matches!(&result, Err(error) if error.0 == KEY_NOT_REMOVED);
    let mut body = outcome(app, result, wrap);
    if key_stays {
        body["error"]["message"] = json!(keys::not_removed(app));
        body["error"]["keyStays"] = json!(true);
    }
    body
}

/// A success carries the registry's view; a refusal carries the reference's message as the user reads it.
fn outcome<T>(
    app: &AppHandle,
    result: Result<T, RegistryError>,
    wrap: impl FnOnce(T) -> Value,
) -> Value {
    match result {
        Ok(value) => {
            let mut body = wrap(value);
            body["success"] = json!(true);
            body
        }
        Err(error) => {
            log_failure(app, "provider-unknown-error");
            json!({ "success": false, "error": { "kind": "provider-unknown-error", "message": error.0 } })
        }
    }
}

fn failed(app: &AppHandle, error: &ListError) -> Value {
    match error {
        ListError::Failure(failure) => {
            let kind = serde_json::to_value(failure.kind).ok();
            let kind = kind
                .as_ref()
                .and_then(Value::as_str)
                .unwrap_or("provider-unknown-error");
            log_failure(app, kind);
            json!({ "success": false, "error": failure })
        }
        ListError::Other(message) => {
            log_failure(app, "provider-unknown-error");
            json!({ "success": false, "error": { "kind": "provider-unknown-error", "message": message } })
        }
    }
}

fn log_failure(app: &AppHandle, kind: &str) {
    diag(app).warn(
        "providers.ipc",
        "provider call failed",
        Some(json!({ "kind": kind })),
    );
}

fn new_lister() -> Lister {
    ModelLister::new(AppHttp)
        .with_account("claude", Box::new(account::Claude))
        .with_account("codex", Box::new(account::Codex))
}

fn with_lister<T>(id: &str, work: impl FnOnce(&mut Lister) -> T) -> T {
    let lister = {
        let mut all = LISTERS
            .get_or_init(Default::default)
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        Arc::clone(
            all.entry(id.to_owned())
                .or_insert_with(|| Arc::new(Mutex::new(new_lister()))),
        )
    };
    let mut guard = lister.lock().unwrap_or_else(PoisonError::into_inner);
    work(&mut guard)
}

/// One provider reduced to what decides whether the API lists its models.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct CloudSource {
    pub id: String,
    pub provider_type: String,
    pub enabled: bool,
    pub kind: String,
    pub connected: bool,
    pub pinned: Vec<String>,
}

/// A cloud model the chat gateway can route, named as it expects: `@instance/model`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct CloudModel {
    pub id: String,
    pub owned_by: String,
    pub context_length: Option<u64>,
    pub capabilities: Vec<String>,
}

/// The pinned models of each enabled, connected, non-local provider. `known` supplies the window and capabilities
/// where a listing has them.
pub(crate) fn routable_cloud_models(
    sources: &[CloudSource],
    mut known: impl FnMut(&str) -> Vec<draggy_providers::models::ModelInfo>,
) -> Vec<CloudModel> {
    let mut out = Vec::new();
    for source in sources {
        if !source.enabled
            || !source.connected
            || source.kind == "local"
            || source.pinned.is_empty()
        {
            continue;
        }
        let infos = known(&source.id);
        for model in &source.pinned {
            let info = infos.iter().find(|info| info.id == *model);
            out.push(CloudModel {
                id: format!("@{}/{model}", source.id),
                owned_by: source.provider_type.clone(),
                context_length: info.and_then(|info| info.context_length),
                capabilities: info
                    .map(|info| info.capabilities.clone())
                    .unwrap_or_default(),
            });
        }
    }
    out
}

/// The cloud models `/v1/models` lists. A provider whose listing fails still lists its pinned names.
pub(crate) fn cloud_models(app: &AppHandle) -> Vec<CloudModel> {
    let mut providers = store(app);
    let sources: Vec<CloudSource> = providers
        .list()
        .unwrap_or_default()
        .into_iter()
        .map(|view| CloudSource {
            connected: view.kind == "account" || !view.needs_key || view.has_key,
            id: view.id,
            provider_type: view.provider_type,
            enabled: view.enabled,
            kind: view.kind,
            pinned: view.pinned_models,
        })
        .collect();
    routable_cloud_models(&sources, |id| {
        with_lister(id, |lister| {
            lister.list(&mut providers, id, false, now_ms())
        })
        .unwrap_or_default()
    })
}

fn saved_key(id: &str) -> String {
    format!("providers.models.{id}")
}

fn forget(id: &str) {
    FAILING
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .remove(&saved_key(id));
    with_lister(id, |lister| lister.forget(Some(id)));
}

fn last_ids() -> &'static Mutex<HashMap<String, String>> {
    LAST_IDS.get_or_init(|| Mutex::new(HashMap::new()))
}

/// The configured providers as the budget and pricing read them, as `providers:list` serves them to the window.
pub(crate) fn provider_instances(app: &AppHandle) -> Vec<draggy_agent::budget::ProviderInstance> {
    instances_of(store(app).list().unwrap_or_default())
}

/// The fields the budget and pricing read of each view: its id, type, kind and label.
fn instances_of(
    views: Vec<draggy_providers::registry::ProviderView>,
) -> Vec<draggy_agent::budget::ProviderInstance> {
    views
        .into_iter()
        .filter_map(|view| serde_json::to_value(view).ok())
        .filter_map(|view| serde_json::from_value(view).ok())
        .collect()
}

/// The host rules saved for a connected provider.
pub(super) fn routing_of(app: &AppHandle, id: &str) -> Option<RoutingRules> {
    Some(store(app).get(id)?.routing?.in_force())
}

fn store(app: &AppHandle) -> Store {
    Providers::new(kv(app), AppKeys { app: app.clone() }, active_catalog())
}

fn kv(app: &AppHandle) -> AppKv {
    let state = app.state::<AppState>();
    AppKv {
        storage: state.storage.handle(),
        diag: Some(Arc::clone(&state.diag)),
    }
}

fn keystore_open(app: &AppHandle) -> bool {
    AppKeys { app: app.clone() }.available()
}

fn diag(app: &AppHandle) -> Arc<Diagnostics> {
    Arc::clone(&app.state::<AppState>().diag)
}

fn arg(args: &[Value], index: usize) -> Value {
    args.get(index).cloned().unwrap_or(Value::Null)
}

fn text(args: &[Value], index: usize) -> String {
    args.get(index)
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned()
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_millis() as u64)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use draggy_providers::registry::Unread;

    fn listing(id: &str) -> Listing {
        Ok(vec![ModelInfo {
            id: id.to_owned(),
            reference: format!("@p/{id}"),
            name: None,
            context_length: None,
            max_output_tokens: None,
            capabilities: Vec::new(),
            unknown: Vec::new(),
            efforts: None,
            default_effort: None,
            tools_stop_auto: false,
            thinks_unasked: false,
            tools_refused_at: None,
            cloud: false,
            pinned: false,
            noise: false,
            tools_stop_thinking: false,
            answers_at_once: false,
            override_flags: None,
        }])
    }

    #[test]
    fn a_late_listing_is_announced_only_when_it_differs() {
        let mut saved = MemoryKv::default();
        // The call gave up waiting and answered with the saved list.
        let (gave_up, _) = std::sync::mpsc::channel();
        let failing = Mutex::new(BTreeSet::new());
        let mut lands = |result| {
            let before = saved.get("models").expect("read");
            land(
                &mut saved,
                "models",
                &failing,
                before.as_deref(),
                result,
                &gave_up,
            )
        };

        assert!(lands(listing("a")));
        assert!(!lands(listing("a")), "nothing to ask again for");
        assert!(lands(listing("b")));
        assert!(lands(Err(ListError::Other("down".to_owned()))));
        assert!(
            !lands(Err(ListError::Other("down".to_owned()))),
            "a failure is announced once"
        );
        assert!(
            lands(listing("b")),
            "menus that saw the failure hear it is over"
        );
        assert!(!lands(listing("b")));

        let (waiting, answer) = std::sync::mpsc::channel();
        assert!(!land(
            &mut saved,
            "models",
            &failing,
            None,
            listing("c"),
            &waiting
        ));
        assert_eq!(answer.recv(), Ok(listing("c")));
    }

    #[derive(Default)]
    struct MemoryKv(HashMap<String, String>);

    impl KvStore for MemoryKv {
        fn get(&self, key: &str) -> Result<Option<String>, Unread> {
            Ok(self.0.get(key).cloned())
        }
        fn set(&mut self, key: &str, value: &str) -> bool {
            self.0.insert(key.to_owned(), value.to_owned());
            true
        }
    }

    #[derive(Default)]
    struct MemoryKeys(HashMap<String, String>);

    impl Keystore for MemoryKeys {
        fn available(&self) -> bool {
            true
        }
        fn get(&self, owner: &str) -> Option<String> {
            self.0.get(owner).cloned()
        }
        fn set(&mut self, owner: &str, key: Option<&str>) -> bool {
            match key {
                Some(key) => self.0.insert(owner.to_owned(), key.to_owned()),
                None => self.0.remove(owner),
            };
            true
        }
        fn remove(&mut self, owner: &str) -> bool {
            self.0.remove(owner);
            true
        }
    }

    #[test]
    fn the_budget_reads_each_provider_s_kind_from_the_list_the_window_gets() {
        let mut registry = Providers::new(
            MemoryKv::default(),
            MemoryKeys::default(),
            Catalog::bundled(),
        );
        for provider_type in ["openai", "chatgpt", "ollama"] {
            let add = AddArgs {
                provider_type: provider_type.to_owned(),
                ..AddArgs::default()
            };
            registry.add(add).expect("added");
        }
        let read: Vec<(Option<String>, Option<String>)> =
            instances_of(registry.list().expect("read"))
                .into_iter()
                .map(|instance| (instance.r#type, instance.kind))
                .collect();
        let expected = [
            ("openai", "cloud"),
            ("chatgpt", "account"),
            ("ollama", "local"),
        ]
        .map(|(kind_of, kind)| (Some(kind_of.to_owned()), Some(kind.to_owned())));
        assert_eq!(read, expected);
    }

    #[test]
    fn a_new_chat_asks_the_user_s_own_servers_and_no_service() {
        let asked = |provider_type: &str, base_url: Option<&str>, key: &str| {
            let mut registry = Providers::new(
                MemoryKv::default(),
                MemoryKeys::default(),
                Catalog::bundled(),
            );
            let add = AddArgs {
                provider_type: provider_type.to_owned(),
                base_url: base_url.map(str::to_owned),
                ..AddArgs::default()
            };
            let added = registry.add(add).expect("added");
            is_server(&registry.set_key(&added.id, key).unwrap_or(added))
        };
        assert!(asked("ollama", None, ""));
        assert!(asked("custom", Some("http://gpu.lan:8000/v1"), "key"));
        assert!(asked("custom", Some("https://gpu.lan/v1"), ""));
        assert!(!asked("custom", Some("https://api.example.com/v1"), "key"));
        assert!(!asked("openai", None, "key"));
        assert!(!asked("chatgpt", None, ""));
    }

    fn source(
        id: &str,
        kind: &str,
        enabled: bool,
        connected: bool,
        pinned: &[&str],
    ) -> CloudSource {
        CloudSource {
            id: id.to_owned(),
            provider_type: format!("{id}-type"),
            enabled,
            kind: kind.to_owned(),
            connected,
            pinned: pinned.iter().map(|m| (*m).to_owned()).collect(),
        }
    }

    #[test]
    fn cloud_models_come_from_enabled_connected_providers() {
        let sources = [
            source("a", "cloud", true, true, &["m1", "m2"]),
            source("off", "cloud", false, true, &["x"]),
            source("nokey", "cloud", true, false, &["x"]),
            source("lan", "local", true, true, &["x"]),
            source("empty", "cloud", true, true, &[]),
        ];
        let listed = routable_cloud_models(&sources, |_| Vec::new());
        let ids: Vec<&str> = listed.iter().map(|m| m.id.as_str()).collect();
        assert_eq!(ids, ["@a/m1", "@a/m2"]);
        assert_eq!(listed[0].owned_by, "a-type");
    }

    #[test]
    fn cloud_models_carry_the_window_when_known() {
        let sources = [source("a", "account", true, true, &["m1", "m2"])];
        let listed = routable_cloud_models(&sources, |_| {
            vec![draggy_providers::models::ModelInfo {
                id: "m1".to_owned(),
                reference: "@a/m1".to_owned(),
                name: None,
                context_length: Some(2000),
                max_output_tokens: None,
                capabilities: vec!["vision".to_owned()],
                unknown: Vec::new(),
                efforts: None,
                default_effort: None,
                tools_stop_auto: false,
                thinks_unasked: false,
                tools_refused_at: None,
                cloud: true,
                pinned: true,
                noise: false,
                tools_stop_thinking: false,
                override_flags: None,
                answers_at_once: false,
            }]
        });
        assert_eq!(listed[0].context_length, Some(2000));
        assert_eq!(listed[0].capabilities, ["vision"]);
        assert_eq!(listed[1].context_length, None);
    }

    fn entry(id: &str, auth: &str, key_optional: Option<bool>) -> CatalogEntry {
        CatalogEntry {
            id: id.to_owned(),
            name: id.to_owned(),
            kind: "cloud".to_owned(),
            protocol: "openai".to_owned(),
            vendor: None,
            base_url: String::new(),
            key_url: None,
            auth: auth.to_owned(),
            sign_in_hosts: None,
            capability_patterns: None,
            noise_patterns: None,
            default_models: Vec::new(),
            quirks: None,
            discovery: None,
            key_optional,
            remote: None,
            image: None,
            speech: None,
        }
    }

    #[test]
    fn catalog_needs_a_key_unless_keyless_and_needs_a_keystore_for_keys() {
        let entries = [
            entry("a", "key", None),
            entry("b", "none", None),
            entry("c", "key", Some(true)),
        ];
        let without = catalog_view(&entries, false);
        assert_eq!(without[0]["needsKey"], json!(true));
        assert_eq!(without[0]["available"], json!(false));
        assert_eq!(without[1]["available"], json!(true));
        assert_eq!(without[2]["needsKey"], json!(false));
        assert_eq!(without[2]["available"], json!(true));
        assert_eq!(catalog_view(&entries, true)[0]["available"], json!(true));
        assert_eq!(without[0]["baseUrl"], Value::Null);
    }

    #[test]
    fn list_failure_keeps_the_provider_kind() {
        let failure = draggy_providers::types::ProviderError {
            kind: draggy_providers::types::ErrorKind::InvalidKey,
            status: Some(401),
            message: Some("bad key".to_owned()),
            provider_message: None,
            retry_after: None,
        };
        let kind = serde_json::to_value(failure.kind).expect("kind");
        assert_eq!(kind, json!("provider-invalid-key"));
    }

    #[test]
    fn a_provider_is_asked_again_only_after_its_answer_and_the_gap() {
        let at = Instant::now();
        let (answered, waiting) = (Asked { at, waiting: false }, Asked { at, waiting: true });
        assert!(due(None, CHAT_GAP, at));
        assert!(!due(
            Some(&answered),
            CHAT_GAP,
            at + Duration::from_secs(14)
        ));
        assert!(due(Some(&answered), CHAT_GAP, at + CHAT_GAP));
        assert!(!due(Some(&waiting), CHAT_GAP, at + CHAT_GAP * 9));
    }

    #[test]
    fn arguments_default_when_missing() {
        assert_eq!(text(&[], 0), "");
        assert_eq!(text(&[json!(3)], 0), "");
        assert_eq!(text(&[json!("id")], 0), "id");
        assert_eq!(arg(&[], 2), Value::Null);
    }
}
