//! Remote access: the app's socket to a relay, and the paired devices behind it. The handshakes and the device
//! list live in `draggy_remote::host::Host`; this module moves its frames over the socket, keeps its state on disk
//! and its key in the keystore, sends the interface to a device that asks for it, and passes the device's calls to the
//! window. `app/src/remote/host.ts` decides there what a call may do.
//!
//! No relay is dialled until the user starts pairing or has a paired device, and a device gets in only after
//! scanning a QR code or opening a link shown here.

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use draggy_remote::host::{Device, Event, Host, Identity};
use draggy_remote::message::{AppMessage, Content, DeviceMessage};
use draggy_remote::pairing::{
    DEFAULT_RELAY, LIFETIME, needs_relay, page_of, qr_svg, relay_or_default,
};
use draggy_remote::wire::Frame;
use draggy_remote::{decode, encode};
use draggy_storage::held::Disk;
use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tauri::{AppHandle, Manager};
use tokio::sync::mpsc;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::handshake::client::Request;
use tokio_util::sync::CancellationToken;

use self::saved::{Config, Saved, UNREAD, UNSAVED, Unread};
use super::again::{self, Changes, Start};
use super::web::keys;
use super::{IpcError, Registry, emit};
use crate::AppState;

mod saved;

const STATUS: &str = "remote-status";
const CALL: &str = "remote-call";
/// The interface devices load. `npm run build:remote` writes it and the app embeds it with the rest of the page.
const INTERFACE: &str = "remote-ui.js.gz";
const MAX_BACKOFF: Duration = Duration::from_secs(60);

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

static CONFIG: Mutex<Saved> = Mutex::new(Saved::new(&Disk));
static CHANGES: Changes = Changes::new();
/// Held while remote access starts, so two starts never overlap.
static TURN: Mutex<()> = Mutex::new(());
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
    register!(registry, "remote:reply" => reply);
    register!(registry, "remote:push" => push);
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

/// Reads or changes the settings, and saves them when they changed. Nothing changes when they could not be read.
fn with_config<T>(change: impl FnOnce(&mut Config) -> T) -> Result<T, Unread> {
    let path = config_path().ok_or(Unread)?;
    lock(&CONFIG).with(&path, change)
}

fn enabled() -> Result<bool, Unread> {
    with_config(|config| config.is_on())
}

fn wanted() -> Result<bool, Unread> {
    let paired = match host() {
        Some(host) => lock(&host).devices().len(),
        None => with_config(|config| config.devices.len())?,
    };
    let expires = lock(&INFO).pairing.as_ref().map(|(_, expires)| *expires);
    Ok(needs_relay(enabled()?, paired, expires, now()))
}

/// Closes the relay socket once nothing needs it.
fn settle() {
    if wanted() == Ok(false) {
        stop_live();
    }
}

impl From<Unread> for IpcError {
    fn from(_: Unread) -> Self {
        Self::Failed(UNREAD.to_owned())
    }
}

fn log(app: &AppHandle, message: &str, detail: Option<Value>) {
    if let Some(state) = app.try_state::<AppState>() {
        state.diag.info("remote", message, detail);
    }
}

/// The saved key, or a new one saved now. After a failed read there is neither, as every device knows the saved one.
fn identity(
    saved: Result<String, String>,
    save: impl FnOnce(&Identity),
) -> Result<Identity, String> {
    if let Some(private) = decode::<32>(&saved?) {
        return Ok(Identity::from_private(private));
    }
    let identity = Identity::new();
    save(&identity);
    Ok(identity)
}

fn save_identity(app: &AppHandle, identity: &Identity) {
    keys::REMOTE.set(app, &encode(&identity.private));
}

fn host() -> Option<Arc<Mutex<Host>>> {
    lock(&LIVE).as_ref().map(|live| Arc::clone(&live.host))
}

fn status_value(app: &AppHandle) -> Value {
    let saved =
        with_config(|config| (config.relay.clone(), config.is_on(), config.devices.clone()));
    let list_unsaved = lock(&CONFIG).is_unsaved();
    let unsaved = list_unsaved || keys::REMOTE.is_unsaved(app);
    let problem = match &saved {
        Err(Unread) => UNREAD,
        Ok(_) if unsaved => UNSAVED,
        Ok(_) => "",
    };
    // While the settings are unread, the page shows remote access as on, with the error beside it.
    let (relay, on, listed) = saved.unwrap_or_else(|_| (String::new(), true, Vec::new()));
    let (devices, online) = match host() {
        Some(host) => {
            let host = lock(&host);
            (host.devices().to_vec(), host.connected())
        }
        None => (listed, Vec::new()),
    };
    let running = lock(&LIVE).is_some();
    let info = lock(&INFO);
    // An expired code is still reported, so the page can offer a new one.
    let pairing = info
        .pairing
        .as_ref()
        .map(|(url, expires)| {
            json!({ "url": url, "qrSvg": qr_svg(url).unwrap_or_default(), "expiresAt": expires * 1000 })
        });
    json!({
        "relay": relay,
        "defaultRelay": DEFAULT_RELAY,
        "enabled": on,
        "running": running,
        "connected": info.connected,
        "error": if info.error.is_empty() { problem } else { info.error.as_str() },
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

fn report(app: &AppHandle) -> Value {
    let status = status_value(app);
    emit(app, STATUS, status.clone());
    status
}

/// The interface's bytes and their hash.
type Interface = Arc<(Vec<u8>, String)>;

/// A development build reads them each time, so a rebuild needs no restart.
fn interface(app: &AppHandle) -> Option<Interface> {
    static CACHE: Mutex<Option<Interface>> = Mutex::new(None);
    let mut cache = lock(&CACHE);
    if cfg!(debug_assertions) || cache.is_none() {
        *cache = app.asset_resolver().get(INTERFACE.to_owned()).map(|asset| {
            let hash = format!("{:x}", Sha256::digest(&asset.bytes));
            Arc::new((asset.bytes, hash))
        });
    }
    cache.clone()
}

/// Seals messages for a device and queues them. The host stays locked, because a device opens frames in the order
/// they were sealed.
fn deliver(
    host: &Mutex<Host>,
    out: &mpsc::UnboundedSender<Frame>,
    device: &str,
    contents: &[Content],
) -> bool {
    let mut sent = false;
    let mut host = lock(host);
    for content in contents {
        for event in host.send(device, content) {
            if let Event::Send(frame) = event {
                sent |= out.send(frame).is_ok();
            }
        }
    }
    sent
}

fn send_interface(
    app: &AppHandle,
    host: &Mutex<Host>,
    out: &mpsc::UnboundedSender<Frame>,
    device: &str,
    have: &str,
) {
    let Some(found) = interface(app) else {
        log(app, "the interface is missing from this build", None);
        return;
    };
    let (bytes, hash) = &*found;
    let same = have == hash;
    let mut contents = vec![Content::json(&AppMessage::Ui {
        hash: hash.clone(),
        size: bytes.len(),
        same,
    })];
    if !same {
        contents.push(Content::Binary(bytes.clone()));
    }
    deliver(host, out, device, &contents);
}

/// Hands a frame to the host and queues its answers, under one lock for the same reason as `deliver`.
fn receive(
    host: &Mutex<Host>,
    out: &mpsc::UnboundedSender<Frame>,
    frame: Frame,
    seconds: f64,
) -> Vec<Event> {
    let mut host = lock(host);
    let mut rest = Vec::new();
    for event in host.handle(frame, seconds) {
        match event {
            Event::Send(frame) => {
                let _ = out.send(frame);
            }
            other => rest.push(other),
        }
    }
    rest
}

/// Acts on what the host returned: frames to the relay, the rest to disk and the window.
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
            Event::Message {
                device,
                message: DeviceMessage::Ui { have },
            } => {
                if let Some(host) = host() {
                    send_interface(app, &host, out, &device, &have);
                }
            }
            Event::Message {
                device,
                message: DeviceMessage::Call { id, name, args },
            } => {
                emit(
                    app,
                    CALL,
                    json!({ "deviceId": device, "id": id, "name": name, "args": args }),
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
            keep(lock(&host).devices().to_vec());
        }
        report(app);
    }
}

/// Keeps the list of the running host. Running means that the saved one was read.
fn keep(devices: Vec<Device>) {
    let _ = with_config(|config| config.devices = devices);
}

fn stop_live() {
    if let Some(live) = lock(&LIVE).take() {
        live.cancel.cancel();
    }
    let mut info = lock(&INFO);
    info.connected = false;
    info.error.clear();
}

/// Stops the relay socket. Called on exit.
pub fn stop() {
    CHANGES.note();
    stop_live();
}

/// Starts the relay socket at launch when a device is paired.
pub fn start_saved(app: &AppHandle) {
    bring_up(app, start_wanted);
}

/// Starts with `first`. When the settings or the key could not be read, it tries again by itself for a while.
fn bring_up(app: &AppHandle, first: fn(&AppHandle) -> Start) {
    let _turn = lock(&TURN);
    let change = CHANGES.note();
    if first(app) == Start::Settled {
        return;
    }
    log(app, "the settings or the key could not be read", None);
    let app = app.clone();
    again::later(&CHANGES, change, move || {
        let _turn = lock(&TURN);
        if !CHANGES.is_latest(change) {
            return Start::Settled;
        }
        let ended = start_wanted(&app);
        report(&app);
        ended
    });
}

/// Starts the relay socket if something needs it, and stops it otherwise.
fn start_wanted(app: &AppHandle) -> Start {
    match wanted() {
        Ok(true) => start(app),
        Ok(false) => {
            stop_live();
            Start::Settled
        }
        Err(Unread) => Start::Unread,
    }
}

/// The request for the app's place in its room, with the secret only the holder of its key can show.
fn room_request(relay: &str, identity: &Identity) -> Result<Request, String> {
    let url = format!(
        "{}/app/{}",
        relay.trim_end_matches('/'),
        encode(&identity.room)
    );
    let mut request = url
        .into_client_request()
        .map_err(|error| error.to_string())?;
    let secret = format!("Bearer {}", encode(&identity.room_secret()))
        .parse()
        .map_err(|_| "The relay key is not valid.".to_owned())?;
    request.headers_mut().insert("authorization", secret);
    Ok(request)
}

fn start(app: &AppHandle) -> Start {
    stop_live();
    let failed = |message: String, start: Start| {
        lock(&INFO).error = message;
        start
    };
    let saved = with_config(|config| {
        let relay = relay_or_default(&config.relay).to_owned();
        (relay, config.devices.clone())
    });
    let Ok((relay, devices)) = saved else {
        return failed(UNREAD.to_owned(), Start::Unread);
    };
    if let Err(message) = page_of(&relay) {
        return failed(message, Start::Settled);
    }
    let identity = match identity(keys::REMOTE.saved(app), |new| save_identity(app, new)) {
        Ok(identity) => identity,
        Err(message) => return failed(message, Start::Unread),
    };
    let request = match room_request(&relay, &identity) {
        Ok(request) => request,
        Err(message) => return failed(message, Start::Settled),
    };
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
    tauri::async_runtime::spawn(async move {
        let mut backoff = Duration::from_secs(1);
        while !cancel.is_cancelled() {
            let connected = tokio::select! {
                () = cancel.cancelled() => break,
                connected = tokio_tungstenite::connect_async(request.clone()) => connected,
            };
            match connected {
                Ok((socket, _)) => {
                    backoff = Duration::from_secs(1);
                    {
                        let mut info = lock(&INFO);
                        // `stop_live` cancels before it takes this lock, so a stopped socket never writes here.
                        if cancel.is_cancelled() {
                            break;
                        }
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
                                    let events = receive(&host, &out, frame, seconds);
                                    apply(&app, &out, events);
                                }
                                Some(Ok(Message::Close(_)) | Err(_)) | None => break,
                                Some(Ok(_)) => {}
                            },
                        }
                    }
                    let events = lock(&host).relay_lost();
                    {
                        let mut info = lock(&INFO);
                        if !cancel.is_cancelled() {
                            info.connected = false;
                        }
                    }
                    apply(&app, &out, events);
                    report(&app);
                }
                Err(error) => {
                    {
                        let mut info = lock(&INFO);
                        if cancel.is_cancelled() {
                            break;
                        }
                        info.error = format!("The relay is unreachable: {error}");
                    }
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
    Start::Settled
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
    })?;
    stop_live();
    lock(&INFO).pairing = None;
    bring_up(&app, start_wanted);
    Ok(report(&app))
}

async fn pair_start(app: AppHandle, _args: Vec<Value>) -> Result<Value, IpcError> {
    if !enabled()? {
        return Err(IpcError::Failed("Remote access is off.".to_owned()));
    }
    // Two clicks at once must not leave the screen showing a code the host has already replaced.
    static PAIRING: Mutex<()> = Mutex::new(());
    let _one_at_a_time = lock(&PAIRING);
    if lock(&LIVE).is_none() {
        bring_up(&app, start);
    }
    let reason = lock(&INFO).error.clone();
    let (host, relay) = {
        let live = lock(&LIVE);
        let live = live.as_ref().ok_or(IpcError::Failed(reason))?;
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
    Ok(report(&app))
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
            keep(lock(&host).devices().to_vec());
        }
        _ => with_config(|config| config.devices.retain(|device| device.id != id))?,
    }
    log(&app, "device revoked", Some(json!({ "device": id })));
    settle();
    Ok(report(&app))
}

/// Forgets every device and makes a new key and room, so no old QR code or device key works again.
async fn revoke_all(app: AppHandle, _args: Vec<Value>) -> Result<Value, IpcError> {
    let _turn = lock(&TURN);
    // Nothing is given up while the list cannot be read.
    with_config(|_| ())?;
    CHANGES.note();
    // The host stops first, or it could put its own list back.
    stop_live();
    with_config(|config| config.devices.clear())?;
    save_identity(&app, &Identity::new());
    lock(&INFO).pairing = None;
    log(&app, "every device revoked", None);
    Ok(report(&app))
}

/// Sends messages to one device, or to every connected one when `device` is empty.
fn tell(device: &str, message: &AppMessage) -> Result<Value, IpcError> {
    let (Some(host), Some(out)) = (host(), out()) else {
        return Err(IpcError::Failed("Remote access is off.".to_owned()));
    };
    let devices = if device.is_empty() {
        lock(&host).connected()
    } else {
        vec![device.to_owned()]
    };
    let content = [Content::json(message)];
    let mut sent = false;
    for device in &devices {
        sent |= deliver(&host, &out, device, &content);
    }
    Ok(json!({ "success": sent }))
}

/// Answers a device's call with a value or an error.
async fn reply(_app: AppHandle, args: Vec<Value>) -> Result<Value, IpcError> {
    let input = first(&args);
    let id = input.get("id").and_then(Value::as_u64).unwrap_or_default();
    let error = text_of(&input, "error");
    let message = if error.is_empty() {
        AppMessage::Result {
            id,
            value: input.get("value").cloned().unwrap_or(Value::Null),
            error: None,
        }
    } else {
        AppMessage::failed(id, &error)
    };
    tell(&text_of(&input, "deviceId"), &message)
}

/// Tells a device, or every device when none is named, that something changed.
async fn push(_app: AppHandle, args: Vec<Value>) -> Result<Value, IpcError> {
    let input = first(&args);
    let message = AppMessage::Event {
        name: text_of(&input, "name"),
        value: input.get("value").cloned().unwrap_or(Value::Null),
    };
    tell(&text_of(&input, "deviceId"), &message)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_saved_key_that_could_not_be_read_is_never_replaced() {
        let answer = identity(Err("held".to_owned()), |_| panic!("a new key was saved"));

        assert_eq!(answer.err().as_deref(), Some("held"));
    }

    #[test]
    fn a_key_is_made_and_saved_only_when_none_is_saved() {
        let mut saved = String::new();
        let made = identity(Ok(String::new()), |new| saved = encode(&new.private)).expect("a key");
        assert_eq!(encode(&made.private), saved);

        let again = identity(Ok(saved), |_| panic!("a new key was saved")).expect("the key");
        assert_eq!(again.private, made.private);
        assert_eq!(again.room, made.room);
    }
}
