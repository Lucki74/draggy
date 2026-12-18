//! Remote access: the app's socket to a relay, and the paired devices behind it. The handshakes and the device
//! list live in `draggy_remote::host::Host`; this module moves its frames over the socket, keeps its state on disk
//! and its key in the keystore, and passes device messages to the renderer, where each device has a chat.
//!
//! It stays off until the user sets a relay address, and a device gets in only after scanning a QR code shown here.

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use draggy_remote::host::{Device, Event, Host, Identity};
use draggy_remote::message::AppMessage;
use draggy_remote::pairing::{page_of, qr_svg};
use draggy_remote::wire::Frame;
use draggy_remote::{decode, encode};
use futures_util::{SinkExt, StreamExt};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tauri::{AppHandle, Manager};
use tokio::sync::mpsc;
use tokio_tungstenite::tungstenite::Message;
use tokio_util::sync::CancellationToken;

use super::web::keys;
use super::{IpcError, Registry, emit};
use crate::AppState;

const STATUS: &str = "remote-status";
const MESSAGE: &str = "remote-message";
const MAX_BACKOFF: Duration = Duration::from_secs(60);

#[derive(Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Config {
    #[serde(default)]
    relay: String,
    #[serde(default)]
    room: String,
    #[serde(default)]
    devices: Vec<Device>,
}

#[derive(Default)]
struct Info {
    connected: bool,
    error: String,
    pairing: Option<(String, u64)>,
}

struct Live {
    host: Arc<Mutex<Host>>,
    out: mpsc::UnboundedSender<Frame>,
    cancel: CancellationToken,
    relay: String,
}

static CONFIG: Mutex<Option<Config>> = Mutex::new(None);
static INFO: Mutex<Info> = Mutex::new(Info {
    connected: false,
    error: String::new(),
    pairing: None,
});
static LIVE: Mutex<Option<Live>> = Mutex::new(None);

pub fn register_all(registry: &mut Registry) {
    register!(registry, "remote:status" => status);
    register!(registry, "remote:configure" => configure);
    register!(registry, "remote:pair-start" => pair_start);
    register!(registry, "remote:pair-cancel" => pair_cancel);
    register!(registry, "remote:revoke" => revoke);
    register!(registry, "remote:revoke-all" => revoke_all);
    register!(registry, "remote:send" => send);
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
            .unwrap_or_default()
    });
    let out = change(config);
    if let (Some(path), Ok(text)) = (config_path(), serde_json::to_string_pretty(config)) {
        let _ = std::fs::write(path, text);
    }
    out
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

fn status_value() -> Value {
    let (devices, online) = match host() {
        Some(host) => {
            let host = lock(&host);
            (host.devices().to_vec(), host.connected())
        }
        None => (with_config(|config| config.devices.clone()), Vec::new()),
    };
    let info = lock(&INFO);
    let pairing = info
        .pairing
        .as_ref()
        .filter(|(_, expires)| *expires > now())
        .map(|(url, expires)| {
            json!({ "url": url, "qrSvg": qr_svg(url).unwrap_or_default(), "expiresAt": expires * 1000 })
        });
    json!({
        "relay": with_config(|config| config.relay.clone()),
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
        })).collect::<Vec<_>>(),
    })
}

fn report(app: &AppHandle) {
    emit(app, STATUS, status_value());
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
            Event::Connected { .. } | Event::Disconnected { .. } => changed = true,
            Event::Message { device, message } => {
                emit(
                    app,
                    MESSAGE,
                    json!({ "deviceId": device, "message": message }),
                );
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

fn stop_live() {
    if let Some(live) = lock(&LIVE).take() {
        live.cancel.cancel();
    }
    let mut info = lock(&INFO);
    info.connected = false;
    info.pairing = None;
}

/// Stops the relay socket. Called on exit.
pub fn stop() {
    stop_live();
}

/// Starts the relay socket at launch when a relay is set.
pub fn start_saved(app: &AppHandle) {
    start(app);
}

fn start(app: &AppHandle) {
    stop_live();
    lock(&INFO).error.clear();
    let relay = with_config(|config| config.relay.clone());
    if relay.is_empty() {
        return;
    }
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
                    while frames.try_recv().is_ok() {}
                    let (mut sink, mut stream) = socket.split();
                    loop {
                        tokio::select! {
                            () = cancel.cancelled() => {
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

async fn status(_app: AppHandle, _args: Vec<Value>) -> Result<Value, IpcError> {
    Ok(status_value())
}

/// Sets the relay address. An empty one turns remote access off.
async fn configure(app: AppHandle, args: Vec<Value>) -> Result<Value, IpcError> {
    let relay = text_of(&first(&args), "relay")
        .trim()
        .trim_end_matches('/')
        .to_owned();
    if !relay.is_empty() {
        page_of(&relay).map_err(IpcError::Failed)?;
    }
    with_config(|config| config.relay = relay);
    start(&app);
    Ok(status_value())
}

async fn pair_start(_app: AppHandle, _args: Vec<Value>) -> Result<Value, IpcError> {
    let (host, relay) = {
        let live = lock(&LIVE);
        let live = live
            .as_ref()
            .ok_or_else(|| IpcError::Failed("Set a relay address first.".to_owned()))?;
        (Arc::clone(&live.host), live.relay.clone())
    };
    let now = now();
    let offer = lock(&host)
        .start_pairing(&relay, now)
        .map_err(IpcError::Failed)?;
    let url = offer.url().map_err(IpcError::Failed)?;
    lock(&INFO).pairing = Some((url, now + draggy_remote::pairing::LIFETIME));
    Ok(status_value())
}

async fn pair_cancel(_app: AppHandle, _args: Vec<Value>) -> Result<Value, IpcError> {
    if let Some(host) = host() {
        lock(&host).cancel_pairing();
    }
    lock(&INFO).pairing = None;
    Ok(status_value())
}

fn out() -> Option<mpsc::UnboundedSender<Frame>> {
    lock(&LIVE).as_ref().map(|live| live.out.clone())
}

async fn revoke(app: AppHandle, args: Vec<Value>) -> Result<Value, IpcError> {
    let id = first(&args).as_str().unwrap_or_default().to_owned();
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
    Ok(status_value())
}

/// Forgets every device and makes a new key and room, so no old QR code or device key works again.
async fn revoke_all(app: AppHandle, _args: Vec<Value>) -> Result<Value, IpcError> {
    stop_live();
    let identity = Identity::new();
    save_identity(&app, &identity);
    with_config(|config| config.devices.clear());
    log(&app, "every device revoked", None);
    start(&app);
    Ok(status_value())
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
