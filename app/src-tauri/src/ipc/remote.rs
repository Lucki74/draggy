//! Remote access: the app's socket to a relay, and the paired devices behind it. The handshakes and the device
//! list live in `draggy_remote::host::Host`; this module moves its frames over the socket, keeps its state on disk
//! and its key in the keystore, and passes device messages to the renderer, where each device has a chat.
//!
//! No relay is dialled until the user starts pairing or has a paired device, and a device gets in only after
//! scanning a QR code or opening a link shown here.

use std::sync::{Arc, LazyLock, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use draggy_remote::host::{Device, Event, Host, Identity};
use draggy_remote::message::{AppMessage, DeviceMessage};
use draggy_remote::pairing::{
    DEFAULT_RELAY, LIFETIME, needs_relay, page_of, qr_svg, relay_or_default,
};
use draggy_remote::policy::{self, Access};
use draggy_remote::wire::Frame;
use draggy_remote::{decode, encode};
use futures_util::{SinkExt, StreamExt};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tauri::{AppHandle, Listener, Manager};
use tauri_plugin_dialog::{DialogExt, MessageDialogButtons};
use tokio::sync::{mpsc, oneshot};
use tokio_tungstenite::tungstenite::Message;
use tokio_util::sync::CancellationToken;

use super::web::keys;
use super::{IpcError, Registry, emit};
use crate::AppState;

const STATUS: &str = "remote-status";
const MESSAGE: &str = "remote-message";
const MAX_BACKOFF: Duration = Duration::from_secs(60);
const MAX_SUBSCRIPTIONS: usize = 64;
const MAX_CONFIRMATIONS: usize = 16;
const CONFIRM_WAIT: Duration = Duration::from_secs(120);

#[derive(Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Config {
    /// The user's own relay, or empty for the default one.
    #[serde(default)]
    relay: String,
    #[serde(default)]
    enabled: Option<bool>,
    #[serde(default)]
    room: String,
    #[serde(default)]
    devices: Vec<Device>,
    /// Workspace each paired phone may use. Empty means the desktop's remote workspace setting.
    #[serde(default)]
    workspaces: std::collections::HashMap<String, String>,
}

#[derive(Default)]
struct Info {
    connected: bool,
    error: String,
    pairing: Option<(String, u64)>,
}

struct Live {
    app: AppHandle,
    host: Arc<Mutex<Host>>,
    out: mpsc::UnboundedSender<Frame>,
    cancel: CancellationToken,
    relay: String,
}

type RpcKey = (String, u32, String);

#[derive(Clone)]
struct Subscription {
    device: String,
    conn: u32,
    id: tauri::EventId,
}

static CONFIG: Mutex<Option<Config>> = Mutex::new(None);
static INFO: Mutex<Info> = Mutex::new(Info {
    connected: false,
    error: String::new(),
    pairing: None,
});
static LIVE: Mutex<Option<Live>> = Mutex::new(None);
static SUBSCRIPTIONS: LazyLock<Mutex<std::collections::HashMap<String, Vec<Subscription>>>> =
    LazyLock::new(|| Mutex::new(std::collections::HashMap::new()));
static SHELLS: LazyLock<Mutex<std::collections::HashMap<String, String>>> =
    LazyLock::new(|| Mutex::new(std::collections::HashMap::new()));
static CONFIRMATIONS: Mutex<usize> = Mutex::new(0);
static RPC_CANCEL: LazyLock<Mutex<std::collections::HashMap<RpcKey, CancellationToken>>> =
    LazyLock::new(|| Mutex::new(std::collections::HashMap::new()));

pub fn register_all(registry: &mut Registry) {
    register!(registry, "remote:status" => status);
    register!(registry, "remote:configure" => configure);
    register!(registry, "remote:pair-start" => pair_start);
    register!(registry, "remote:pair-cancel" => pair_cancel);
    register!(registry, "remote:revoke" => revoke);
    register!(registry, "remote:revoke-all" => revoke_all);
    register!(registry, "remote:send" => send);
    register!(registry, "remote:assign-workspace" => assign_workspace);
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_secs())
}

fn config_path() -> Option<std::path::PathBuf> {
    crate::paths::data_dir(std::env::var_os("APPDATA"))
        .ok()
        .map(|dir| dir.join("remote.json"))
}

fn with_config<T>(change: impl FnOnce(&mut Config) -> T) -> T {
    let mut guard = lock(&CONFIG);
    let config = guard.get_or_insert_with(|| {
        config_path()
            .and_then(|path| std::fs::read_to_string(path).ok())
            .and_then(|text| serde_json::from_str(&text).ok())
            .map(migrate)
            .unwrap_or_default()
    });
    let out = change(config);
    if let (Some(path), Ok(text)) = (config_path(), serde_json::to_string_pretty(config)) {
        let _ = std::fs::write(path, text);
    }
    out
}

/// Before there was a default relay, clearing the address turned remote access off. Keep it off for someone who
/// did that and still has devices listed.
fn migrate(mut config: Config) -> Config {
    if config.enabled.is_none() {
        config.enabled = Some(!config.relay.is_empty() || config.devices.is_empty());
    }
    if config.relay == DEFAULT_RELAY {
        config.relay.clear();
    }
    config
}

fn enabled() -> bool {
    with_config(|config| config.enabled.unwrap_or(true))
}

fn wanted() -> bool {
    let paired = match host() {
        Some(host) => lock(&host).devices().len(),
        None => with_config(|config| config.devices.len()),
    };
    let expires = lock(&INFO).pairing.as_ref().map(|(_, expires)| *expires);
    needs_relay(enabled(), paired, expires, now())
}

/// Closes the relay socket once nothing needs it.
fn settle() {
    if !wanted() {
        stop_live();
    }
}

fn log(app: &AppHandle, message: &str, detail: Option<Value>) {
    if let Some(state) = app.try_state::<AppState>() {
        state.diag.info("remote", message, detail);
    }
}

/// The saved key and room, or a new pair saved now.
fn identity(app: &AppHandle) -> Identity {
    let private = decode::<32>(&keys::REMOTE.key(app));
    let room = with_config(|config| decode::<16>(&config.room));
    if let (Some(private), Some(room)) = (private, room) {
        return Identity { private, room };
    }
    let identity = Identity::new();
    save_identity(app, &identity);
    identity
}

fn save_identity(app: &AppHandle, identity: &Identity) {
    keys::REMOTE.set(app, &encode(&identity.private));
    with_config(|config| config.room = encode(&identity.room));
}

fn host() -> Option<Arc<Mutex<Host>>> {
    lock(&LIVE).as_ref().map(|live| Arc::clone(&live.host))
}

fn assigned_workspaces() -> std::collections::HashMap<String, String> {
    with_config(|config| config.workspaces.clone())
}

fn default_workspace(app: &AppHandle) -> Option<String> {
    let storage = app.state::<AppState>().storage.handle()?;
    storage
        .get_value("draggy_settings")
        .ok()
        .flatten()
        .and_then(|text| {
            serde_json::from_str::<Value>(&text)
                .ok()?
                .get("remoteWorkspaceId")?
                .as_str()
                .map(str::to_owned)
        })
        .filter(|workspace| !workspace.is_empty())
}

fn assigned_workspace(app: &AppHandle, device: &str) -> Option<String> {
    let workspace = assigned_workspaces()
        .get(device)
        .cloned()
        .or_else(|| default_workspace(app))?;
    let storage = app.state::<AppState>().storage.handle()?;
    let found = storage.get_workspace(&workspace).ok().flatten()?;
    (found.kind == draggy_storage::WorkspaceKind::Project
        && found
            .root_path
            .as_deref()
            .is_some_and(|root| !root.is_empty()))
    .then_some(workspace)
}

fn remote_workspace(app: &AppHandle, workspace: &str) -> Option<Value> {
    let storage = app.state::<AppState>().storage.handle()?;
    storage.get_workspace(workspace).ok().flatten().map(|workspace| {
        json!({ "id": workspace.id, "name": workspace.name, "project": workspace.kind == draggy_storage::WorkspaceKind::Project && workspace.root_path.is_some() })
    })
}

fn status_value(app: &AppHandle) -> Value {
    let (devices, online) = match host() {
        Some(host) => {
            let host = lock(&host);
            (host.devices().to_vec(), host.connected())
        }
        None => (with_config(|config| config.devices.clone()), Vec::new()),
    };
    let info = lock(&INFO);
    // An expired code is still reported, so the page can offer a new one.
    let pairing = info
        .pairing
        .as_ref()
        .map(|(url, expires)| {
            json!({ "url": url, "qrSvg": qr_svg(url).unwrap_or_default(), "expiresAt": expires * 1000 })
        });
    json!({
        "relay": with_config(|config| config.relay.clone()),
        "defaultRelay": DEFAULT_RELAY,
        "enabled": enabled(),
        "running": lock(&LIVE).is_some(),
        "connected": info.connected,
        "error": info.error,
        "pairing": pairing,
        "devices": devices.iter().map(|device| json!({
            "id": device.id,
            "name": device.name,
            "pairedAt": device.paired_at * 1000,
            "lastSeen": device.last_seen.map(|seen| seen * 1000),
            "online": online.contains(&device.id),
            "workspaceId": assigned_workspace(app, &device.id),
        })).collect::<Vec<_>>(),
    })
}

fn report(app: &AppHandle) {
    emit(app, STATUS, status_value(app));
}

/// Acts on what the host returned: frames to the relay, the rest to disk and the renderer.
fn apply(app: &AppHandle, out: &mpsc::UnboundedSender<Frame>, events: Vec<Event>) {
    let mut changed = false;
    for event in events {
        match event {
            Event::Send(frame) => {
                let _ = out.send(frame);
            }
            Event::Paired(device) => {
                log(app, "device paired", Some(json!({ "device": device.id })));
                lock(&INFO).pairing = None;
                changed = true;
            }
            Event::Connected { device, conn, .. } => {
                replace_device(app, &device, conn);
                changed = true;
            }
            Event::Disconnected { device, conn } => {
                disconnect_device(app, &device, Some(conn));
                changed = true;
            }
            Event::Message {
                device,
                conn,
                message,
            } => {
                let app = app.clone();
                tauri::async_runtime::spawn(async move {
                    if remote_message(&app, device, conn, message).await.is_err() {
                        log(&app, "device request failed", None);
                    }
                });
            }
            Event::Refused { conn, reason } => {
                log(
                    app,
                    "connection refused",
                    Some(json!({ "conn": conn, "reason": reason })),
                );
            }
        }
    }
    if changed {
        if let Some(host) = host() {
            let devices = lock(&host).devices().to_vec();
            with_config(|config| config.devices = devices);
        }
        report(app);
    }
}

async fn remote_message(
    app: &AppHandle,
    device: String,
    conn: u32,
    message: DeviceMessage,
) -> Result<(), String> {
    if !socket_active(&device, conn) {
        return Ok(());
    }
    match message {
        DeviceMessage::Rpc { id, channel, args } => {
            run_rpc(app, device, conn, id, channel, args).await;
        }
        DeviceMessage::Listen { channel } => subscribe(app, device, conn, channel),
        DeviceMessage::Unlisten { channel } => unsubscribe(app, device, conn, channel),
        other => {
            emit(
                app,
                MESSAGE,
                json!({ "deviceId": device, "message": other }),
            );
        }
    }
    Ok(())
}

async fn run_rpc(
    app: &AppHandle,
    device: String,
    conn: u32,
    id: String,
    channel: String,
    args: Vec<Value>,
) {
    let key = (device.clone(), conn, id.clone());
    let cancel = CancellationToken::new();
    if !socket_active(&device, conn) {
        return;
    }
    {
        let mut requests = lock(&RPC_CANCEL);
        if let Some(previous) = requests.insert(key.clone(), cancel.clone()) {
            previous.cancel();
        }
    }
    if !socket_active(&device, conn) {
        let mut requests = lock(&RPC_CANCEL);
        if requests.get(&key).is_some_and(|current| current == &cancel) {
            requests.remove(&key);
        }
        return;
    }
    let operation = async {
        if !policy::arguments_allowed(&channel, &args) {
            return Err("requestFailed".to_owned());
        }
        match policy::command_access(&channel) {
            Access::Deny => return Err("commandDenied".to_owned()),
            Access::Read => {}
            Access::Write => {
                if !confirm(app, device.clone(), channel.clone()).await? {
                    return Err("The desktop declined this action.".to_owned());
                }
            }
        }
        authorize_workspace(app, device.as_str(), &channel, &args).await?;
        check_rpc_arguments(device.as_str(), &channel, &args).await?;
        if !socket_active(&device, conn) {
            return Err("requestFailed".to_owned());
        }
        let result = if channel == "workspace:list" {
            let assigned = assigned_workspace(app, &device);
            let workspaces = assigned
                .and_then(|workspace| remote_workspace(app, &workspace))
                .map(|workspace| json!([workspace]))
                .unwrap_or_else(|| json!([]));
            json!({ "success": true, "workspaces": workspaces })
        } else {
            let result = dispatch_rpc(app, channel.clone(), args.clone()).await?;
            super::remote_rpc::project(app, &channel, &args, result).await?
        };
        if channel == "shell:open"
            && result.get("success") == Some(&Value::Bool(true))
            && let Some(id) = result.get("id").and_then(Value::as_str)
        {
            lock(&SHELLS).insert(id.to_owned(), device.clone());
        }
        if channel == "shell:close"
            && result.get("success") == Some(&Value::Bool(true))
            && let Some(id) = args.first().and_then(Value::as_str)
        {
            lock(&SHELLS).remove(id);
        }
        Ok(result)
    };
    let result = tokio::select! {
        () = cancel.cancelled() => Err("requestFailed".to_owned()),
        result = operation => result,
    };
    let mut requests = lock(&RPC_CANCEL);
    if requests.get(&key).is_some_and(|current| current == &cancel) {
        requests.remove(&key);
    }
    drop(requests);
    if cancel.is_cancelled() || !socket_active(&device, conn) {
        return;
    }
    let result = result.map_err(|_| "requestFailed".to_owned());
    for message in AppMessage::rpc_result(&id, result) {
        send_to(app, &device, conn, message);
    }
}

async fn authorize_workspace(
    app: &AppHandle,
    device: &str,
    channel: &str,
    args: &[Value],
) -> Result<(), String> {
    if !needs_workspace(channel) {
        return Ok(());
    }
    let assigned = assigned_workspaces()
        .get(device)
        .cloned()
        .or_else(|| default_workspace(app));
    let Some(assigned) = assigned else {
        return Err("Choose a project on the desktop and try again.".to_owned());
    };
    let requested = args.first().and_then(Value::as_str).unwrap_or(&assigned);
    if requested != assigned || !project_workspace(app, requested).await {
        return Err("Choose a project on the desktop and try again.".to_owned());
    }
    Ok(())
}

async fn project_workspace(app: &AppHandle, workspace: &str) -> bool {
    let db = Arc::clone(&app.state::<AppState>().storage);
    let Some(storage) = db.handle() else {
        return false;
    };
    let workspace = workspace.to_owned();
    super::storage::blocking(move || {
        storage
            .get_workspace(&workspace)
            .ok()
            .flatten()
            .is_some_and(|found| {
                found.kind == draggy_storage::WorkspaceKind::Project && found.root_path.is_some()
            })
    })
    .await
    .unwrap_or(false)
}

async fn check_rpc_arguments(device: &str, channel: &str, args: &[Value]) -> Result<(), String> {
    if matches!(channel, "shell:write" | "shell:resize" | "shell:close") {
        let id = args.first().and_then(Value::as_str).unwrap_or_default();
        if !lock(&SHELLS).get(id).is_some_and(|owner| owner == device) {
            return Err("This terminal belongs to another device.".to_owned());
        }
    }
    Ok(())
}

fn needs_workspace(channel: &str) -> bool {
    channel.starts_with("fs:")
        || channel.starts_with("git:")
        || channel == "shell:open"
        || channel == "skills:list"
        || channel == "skills:read"
}

async fn dispatch_rpc(app: &AppHandle, channel: String, args: Vec<Value>) -> Result<Value, String> {
    let state = app.state::<AppState>();
    state
        .registry
        .dispatch_unlogged(app.clone(), &channel, args)
        .await
        .map_err(|error| error.to_string())
}

async fn confirm(app: &AppHandle, device: String, channel: String) -> Result<bool, String> {
    {
        let mut waiting = lock(&CONFIRMATIONS);
        if *waiting >= MAX_CONFIRMATIONS {
            return Err("Too many actions are waiting for confirmation.".to_owned());
        }
        *waiting += 1;
    }
    struct Counted;
    impl Drop for Counted {
        fn drop(&mut self) {
            let mut count = lock(&CONFIRMATIONS);
            *count = count.saturating_sub(1);
        }
    }
    let _counted = Counted;
    let (sender, answer) = oneshot::channel();
    app.dialog()
        .message(format!("Allow {channel} from {device}?"))
        .title("Draggy remote")
        .buttons(MessageDialogButtons::YesNo)
        .show(move |allowed| {
            let _ = sender.send(allowed);
        });
    tokio::time::timeout(CONFIRM_WAIT, answer)
        .await
        .map_err(|_| "Confirmation timed out.".to_owned())?
        .map_err(|_| "The confirmation dialog closed.".to_owned())
}

fn subscribe(app: &AppHandle, device: String, conn: u32, channel: String) {
    if !policy::event_allowed(&channel) {
        return send_messages(
            app,
            &device,
            vec![AppMessage::Notice {
                text: "This event is not available on a phone.".to_owned(),
            }],
        );
    }
    let full = {
        let mut subscriptions = lock(&SUBSCRIPTIONS);
        let entries = subscriptions.entry(channel.clone()).or_default();
        entries
            .iter()
            .any(|entry| entry.device == device && entry.conn == conn)
            || entries.len() >= MAX_SUBSCRIPTIONS
    };
    if full {
        return send_messages(
            app,
            &device,
            vec![AppMessage::Notice {
                text: "This event is already being watched or the limit was reached.".to_owned(),
            }],
        );
    }
    let mut subscriptions = lock(&SUBSCRIPTIONS);
    let entries = subscriptions.entry(channel.clone()).or_default();
    let listener_app = app.clone();
    let listener_device = device.clone();
    let listener_channel = channel.clone();
    let id = app.listen_any(channel.clone(), move |event| {
        let Ok(value) = serde_json::from_str::<Value>(event.payload()) else {
            return;
        };
        if !terminal_event_allowed(&listener_device, &listener_channel, &value)
            || !socket_active(&listener_device, conn)
        {
            return;
        }
        for message in AppMessage::event(&listener_channel, value) {
            send_to(&listener_app, &listener_device, conn, message);
        }
    });
    entries.push(Subscription {
        device: device.clone(),
        conn,
        id,
    });
    drop(subscriptions);
    if !socket_active(&device, conn) {
        app.unlisten(id);
        let mut subscriptions = lock(&SUBSCRIPTIONS);
        if let Some(entries) = subscriptions.get_mut(&channel) {
            entries.retain(|entry| entry.id != id);
        }
        if subscriptions.get(&channel).is_some_and(Vec::is_empty) {
            subscriptions.remove(&channel);
        }
    }
}

fn unsubscribe(app: &AppHandle, device: String, conn: u32, channel: String) {
    let removed = {
        let mut subscriptions = lock(&SUBSCRIPTIONS);
        let Some(entries) = subscriptions.get_mut(&channel) else {
            return;
        };
        let mut kept = Vec::new();
        let mut removed = Vec::new();
        for entry in entries.drain(..) {
            if entry.device == device && entry.conn == conn {
                removed.push(entry);
            } else {
                kept.push(entry);
            }
        }
        *entries = kept;
        removed
    };
    for entry in removed {
        app.unlisten(entry.id);
    }
    let mut subscriptions = lock(&SUBSCRIPTIONS);
    if subscriptions.get(&channel).is_some_and(Vec::is_empty) {
        subscriptions.remove(&channel);
    }
}

fn terminal_event_allowed(device: &str, channel: &str, value: &Value) -> bool {
    if !matches!(channel, "shell:data" | "shell:exit") {
        return true;
    }
    let Some(id) = value.get("id").and_then(Value::as_str) else {
        return false;
    };
    // The exit event is emitted before ownership is removed, so this remains available for the final notification.
    lock(&SHELLS).get(id).is_some_and(|owner| owner == device)
}

fn send_messages(app: &AppHandle, device: &str, messages: Vec<AppMessage>) {
    let (Some(host), Some(out)) = (host(), out()) else {
        return;
    };
    for message in messages {
        for event in lock(&host).send(device, &message) {
            if let Event::Send(frame) = event {
                let _ = out.send(frame);
            }
        }
    }
    let _ = app;
}

fn socket_active(device: &str, conn: u32) -> bool {
    let Some(host) = host() else { return false };
    let host = lock(&host);
    host.is_newest(device, conn)
}

fn send_to(app: &AppHandle, device: &str, conn: u32, message: AppMessage) {
    let (Some(host), Some(out)) = (host(), out()) else {
        return;
    };
    for event in lock(&host).send_to(device, conn, &message) {
        if let Event::Send(frame) = event {
            let _ = out.send(frame);
        }
    }
    let _ = app;
}

fn remove_subscriptions(app: &AppHandle, device: &str, conn: Option<u32>) {
    let removed = {
        let mut subscriptions = lock(&SUBSCRIPTIONS);
        let mut removed = Vec::new();
        subscriptions.retain(|_, entries| {
            entries.retain(|entry| {
                let matches = entry.device == device && conn.is_none_or(|conn| entry.conn == conn);
                if matches {
                    removed.push(entry.id);
                }
                !matches
            });
            !entries.is_empty()
        });
        removed
    };
    for id in removed {
        app.unlisten(id);
    }
}

fn replace_device(_app: &AppHandle, _device: &str, _conn: u32) {
    // The host also reports the replaced socket's disconnect; subscriptions are removed there.
    // Terminal ownership deliberately stays with the paired device.
}

fn disconnect_device(app: &AppHandle, device: &str, conn: Option<u32>) {
    if conn.is_none() {
        release_device(app, device);
    } else {
        remove_subscriptions(app, device, conn);
    }
    let requests: Vec<_> = lock(&RPC_CANCEL)
        .keys()
        .filter(|(owner, connection, _)| {
            owner == device && conn.is_none_or(|conn| *connection == conn)
        })
        .cloned()
        .collect();
    for key in requests {
        if let Some(cancel) = lock(&RPC_CANCEL).remove(&key) {
            cancel.cancel();
        }
    }
}

fn revoke_device(app: &AppHandle, device: &str) {
    close_device_terminals(device);
    disconnect_device(app, device, None);
}

pub(super) fn terminal_exited(id: &str) {
    // The exit event is emitted first; a close RPC may already have released ownership.
    lock(&SHELLS).remove(id);
}

fn close_device_terminals(device: &str) {
    let shells: Vec<String> = lock(&SHELLS)
        .iter()
        .filter(|(_, owner)| owner.as_str() == device)
        .map(|(id, _)| id.clone())
        .collect();
    for id in shells {
        crate::terminals::TERMINALS.close(&id);
    }
    lock(&SHELLS).retain(|_, owner| owner != device);
}

fn release_device(app: &AppHandle, device: &str) {
    remove_subscriptions(app, device, None);
}

fn close_all_remote_terminals() {
    let shells: Vec<String> = lock(&SHELLS).keys().cloned().collect();
    for id in shells {
        crate::terminals::TERMINALS.close(&id);
    }
    lock(&SHELLS).clear();
}

fn disconnect_all(app: &AppHandle) {
    let subscriptions: Vec<tauri::EventId> = lock(&SUBSCRIPTIONS)
        .values()
        .flat_map(|entries| entries.iter().map(|entry| entry.id))
        .collect();
    lock(&SUBSCRIPTIONS).clear();
    for id in subscriptions {
        app.unlisten(id);
    }
    let requests: Vec<_> = lock(&RPC_CANCEL)
        .drain()
        .map(|(_, token)| token)
        .collect::<Vec<_>>();
    for token in requests {
        token.cancel();
    }
}

fn stop_live() {
    let (app, devices) = {
        let mut live = lock(&LIVE);
        let Some(session) = live.take() else {
            return;
        };
        session.cancel.cancel();
        let devices = lock(&session.host)
            .devices()
            .iter()
            .map(|device| device.id.clone())
            .collect::<Vec<_>>();
        (session.app, devices)
    };
    for device in devices {
        disconnect_device(&app, &device, None);
    }
    let mut info = lock(&INFO);
    info.connected = false;
    info.error.clear();
}

/// Stops the relay socket. Called on exit.
pub fn stop() {
    stop_live();
}

/// Starts the relay socket at launch when a device is paired.
pub fn start_saved(app: &AppHandle) {
    if wanted() {
        start(app);
    }
}

fn start(app: &AppHandle) {
    stop_live();
    lock(&INFO).error.clear();
    let relay = with_config(|config| relay_or_default(&config.relay).to_owned());
    if let Err(message) = page_of(&relay) {
        lock(&INFO).error = message;
        return;
    }
    let identity = identity(app);
    let room = encode(&identity.room);
    let devices = with_config(|config| config.devices.clone());
    let host = Arc::new(Mutex::new(Host::new(identity, devices)));
    let (out, mut frames) = mpsc::unbounded_channel::<Frame>();
    let cancel = CancellationToken::new();
    *lock(&LIVE) = Some(Live {
        app: app.clone(),
        host: Arc::clone(&host),
        out: out.clone(),
        cancel: cancel.clone(),
        relay: relay.clone(),
    });
    let app = app.clone();
    let url = format!("{}/app/{room}", relay.trim_end_matches('/'));
    tauri::async_runtime::spawn(async move {
        let mut backoff = Duration::from_secs(1);
        while !cancel.is_cancelled() {
            let connected = tokio::select! {
                () = cancel.cancelled() => break,
                connected = tokio_tungstenite::connect_async(url.as_str()) => connected,
            };
            match connected {
                Ok((socket, _)) => {
                    backoff = Duration::from_secs(1);
                    {
                        let mut info = lock(&INFO);
                        info.connected = true;
                        info.error.clear();
                    }
                    log(&app, "relay connected", None);
                    report(&app);
                    let (mut sink, mut stream) = socket.split();
                    loop {
                        tokio::select! {
                            () = cancel.cancelled() => {
                                // What is already queued, such as a revoke, still goes out.
                                while let Ok(frame) = frames.try_recv() {
                                    if sink.send(Message::Binary(frame.encode().into())).await.is_err() {
                                        break;
                                    }
                                }
                                let _ = sink.close().await;
                                break;
                            }
                            frame = frames.recv() => {
                                let Some(frame) = frame else { break };
                                if sink.send(Message::Binary(frame.encode().into())).await.is_err() {
                                    break;
                                }
                            }
                            message = stream.next() => match message {
                                Some(Ok(Message::Binary(bytes))) => {
                                    let Some(frame) = Frame::decode(&bytes) else { continue };
                                    let seconds = SystemTime::now()
                                        .duration_since(UNIX_EPOCH)
                                        .map_or(0.0, |elapsed| elapsed.as_secs_f64());
                                    let events = lock(&host).handle(frame, seconds);
                                    apply(&app, &out, events);
                                }
                                Some(Ok(Message::Close(_)) | Err(_)) | None => break,
                                Some(Ok(_)) => {}
                            },
                        }
                    }
                    let events = lock(&host).relay_lost();
                    lock(&INFO).connected = false;
                    apply(&app, &out, events);
                    report(&app);
                }
                Err(error) => {
                    lock(&INFO).error = format!("The relay is unreachable: {error}");
                    report(&app);
                }
            }
            tokio::select! {
                () = cancel.cancelled() => break,
                () = tokio::time::sleep(backoff) => {}
            }
            backoff = (backoff * 2).min(MAX_BACKOFF);
        }
    });
}

fn first(args: &[Value]) -> Value {
    args.first().cloned().unwrap_or(Value::Null)
}

fn text_of(value: &Value, key: &str) -> String {
    value
        .get(key)
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned()
}

async fn status(app: AppHandle, _args: Vec<Value>) -> Result<Value, IpcError> {
    Ok(status_value(&app))
}

/// Turns remote access on or off, or names another relay. An empty relay means the default one.
async fn configure(app: AppHandle, args: Vec<Value>) -> Result<Value, IpcError> {
    let input = first(&args);
    let relay = input.get("relay").and_then(Value::as_str).map(|relay| {
        let relay = relay.trim().trim_end_matches('/');
        if relay == DEFAULT_RELAY {
            String::new()
        } else {
            relay.to_owned()
        }
    });
    if let Some(relay) = relay.as_deref().filter(|relay| !relay.is_empty()) {
        page_of(relay).map_err(IpcError::Failed)?;
    }
    let on = input.get("enabled").and_then(Value::as_bool);
    with_config(|config| {
        if let Some(relay) = relay {
            config.relay = relay;
        }
        if let Some(on) = on {
            config.enabled = Some(on);
        }
    });
    stop_live();
    lock(&INFO).pairing = None;
    if wanted() {
        start(&app);
    }
    Ok(status_value(&app))
}

async fn pair_start(app: AppHandle, _args: Vec<Value>) -> Result<Value, IpcError> {
    if !enabled() {
        return Err(IpcError::Failed("Remote access is off.".to_owned()));
    }
    // Two clicks at once must not leave the screen showing a code the host has already replaced.
    static PAIRING: Mutex<()> = Mutex::new(());
    let _one_at_a_time = lock(&PAIRING);
    if lock(&LIVE).is_none() {
        start(&app);
    }
    let (host, relay) = {
        let live = lock(&LIVE);
        let live = live.as_ref().ok_or_else(|| {
            IpcError::Failed("The relay address must start with wss://.".to_owned())
        })?;
        (Arc::clone(&live.host), live.relay.clone())
    };
    let now = now();
    let offer = lock(&host)
        .start_pairing(&relay, now)
        .map_err(IpcError::Failed)?;
    let url = offer.url().map_err(IpcError::Failed)?;
    let expires = now + LIFETIME;
    lock(&INFO).pairing = Some((url, expires));
    let watcher = app.clone();
    tauri::async_runtime::spawn(async move {
        // Short sleeps against the wall clock: one long sleep does not count time the computer was asleep.
        while self::now() <= expires {
            tokio::time::sleep(Duration::from_secs(5)).await;
        }
        settle();
        report(&watcher);
    });
    Ok(status_value(&app))
}

async fn pair_cancel(app: AppHandle, _args: Vec<Value>) -> Result<Value, IpcError> {
    if let Some(host) = host() {
        lock(&host).cancel_pairing();
    }
    lock(&INFO).pairing = None;
    settle();
    Ok(status_value(&app))
}

fn out() -> Option<mpsc::UnboundedSender<Frame>> {
    lock(&LIVE).as_ref().map(|live| live.out.clone())
}

async fn assign_workspace(app: AppHandle, args: Vec<Value>) -> Result<Value, IpcError> {
    let input = first(&args);
    let device = input
        .get("deviceId")
        .and_then(Value::as_str)
        .unwrap_or_default();
    if device.is_empty() {
        return Err(IpcError::Failed("A paired device is required.".to_owned()));
    }
    match input.get("workspaceId").and_then(Value::as_str) {
        Some(workspace) if !workspace.is_empty() => {
            if !project_workspace(&app, workspace).await {
                return Err(IpcError::Failed("The project is unavailable.".to_owned()));
            }
            with_config(|config| {
                config
                    .workspaces
                    .insert(device.to_owned(), workspace.to_owned());
            });
        }
        _ => {
            with_config(|config| {
                config.workspaces.remove(device);
            });
        }
    }
    report(&app);
    Ok(status_value(&app))
}

async fn revoke(app: AppHandle, args: Vec<Value>) -> Result<Value, IpcError> {
    let id = first(&args).as_str().unwrap_or_default().to_owned();
    revoke_device(&app, &id);
    with_config(|config| {
        config.workspaces.remove(&id);
    });
    match (host(), out()) {
        (Some(host), Some(out)) => {
            let events = lock(&host).revoke(&id);
            apply(&app, &out, events);
            let devices = lock(&host).devices().to_vec();
            with_config(|config| config.devices = devices);
        }
        _ => with_config(|config| config.devices.retain(|device| device.id != id)),
    }
    log(&app, "device revoked", Some(json!({ "device": id })));
    settle();
    Ok(status_value(&app))
}

/// Forgets every device and makes a new key and room, so no old QR code or device key works again.
async fn revoke_all(app: AppHandle, _args: Vec<Value>) -> Result<Value, IpcError> {
    let devices = with_config(|config| {
        config
            .devices
            .iter()
            .map(|device| device.id.clone())
            .collect::<Vec<_>>()
    });
    for device in devices {
        revoke_device(&app, &device);
    }
    close_all_remote_terminals();
    disconnect_all(&app);
    stop_live();
    with_config(|config| config.workspaces.clear());
    let identity = Identity::new();
    save_identity(&app, &identity);
    with_config(|config| config.devices.clear());
    lock(&INFO).pairing = None;
    log(&app, "every device revoked", None);
    Ok(status_value(&app))
}

/// Sends one message to a paired device. A long reply goes in several pieces.
async fn send(_app: AppHandle, args: Vec<Value>) -> Result<Value, IpcError> {
    let input = first(&args);
    let device = text_of(&input, "deviceId");
    let message: AppMessage =
        serde_json::from_value(input.get("message").cloned().unwrap_or(Value::Null))
            .map_err(|error| IpcError::Failed(error.to_string()))?;
    let (Some(host), Some(out)) = (host(), out()) else {
        return Err(IpcError::Failed("Remote access is off.".to_owned()));
    };
    let messages = match message {
        AppMessage::Reply { text, .. } => AppMessage::reply(&text),
        AppMessage::ReplySnapshot { text, reset, .. } => AppMessage::reply_snapshot(&text, reset),
        other => vec![other],
    };
    let mut sent = false;
    for message in &messages {
        for event in lock(&host).send(&device, message) {
            if let Event::Send(frame) = event {
                sent |= out.send(frame).is_ok();
            }
        }
    }
    Ok(json!({ "success": sent }))
}
