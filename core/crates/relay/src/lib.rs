//! The relay that lets a paired device reach Draggy from outside the local network. It forwards bytes between the app
//! and its devices and serves the web client. Everything it forwards is Noise ciphertext, so it learns which room is
//! busy and how big the messages are, never what they say.
//!
//! - `/app/{room}`: the app. One per room; a new one replaces the old.
//! - `/device/{room}`: a device. The relay gives it a connection number and wraps its messages in a
//!   [`Frame`](draggy_remote::wire::Frame) for the app.
//! - `/`: the web client a device opens from the QR code.

use std::collections::HashMap;
use std::path::{Path as FsPath, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use axum::Router;
use axum::extract::ws::{CloseFrame, Message, WebSocket, WebSocketUpgrade};
use axum::extract::{Path, State};
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use draggy_remote::wire::{Frame, Kind, MAX_FRAME};
use futures_util::{SinkExt, StreamExt};
use tokio::sync::mpsc;

/// Devices one room holds at once.
pub const MAX_DEVICES: usize = 8;
/// Rooms the relay holds at once.
pub const MAX_ROOMS: usize = 10_000;
/// Messages a connection may send in a burst, refilled at [`RATE_PER_SECOND`].
pub const RATE_BURST: f64 = 60.0;
pub const RATE_PER_SECOND: f64 = 10.0;
const QUEUE: usize = 64;
const PING: Duration = Duration::from_secs(25);

const FALLBACK_PAGE: &str = include_str!("../../../../shared/remote-client/index.html");
const FALLBACK_CLIENT: &str = include_str!("../../../../shared/remote-client/client.js");
const FALLBACK_NOISE: &str = include_str!("../../../../shared/remote-client/noise.js");
const CSP: &str = "default-src 'none'; script-src 'self'; style-src 'self' 'unsafe-inline'; connect-src 'self'; \
                   img-src 'self' data:; font-src 'self'; media-src 'self'; base-uri 'none'; form-action 'none'; frame-ancestors 'none'";

fn dist_dir() -> PathBuf {
    std::env::var_os("DRAGGY_REMOTE_DIST")
        .map(PathBuf::from)
        .unwrap_or_else(|| FsPath::new(env!("CARGO_MANIFEST_DIR")).join("../../../app/dist-remote"))
}

/// A message for one connection's socket, or the order to close it.
#[derive(Debug)]
enum Out {
    Bytes(Vec<u8>),
    Close(&'static str),
}

struct App {
    id: u64,
    tx: mpsc::Sender<Out>,
}

#[derive(Default)]
struct Room {
    app: Option<App>,
    devices: HashMap<u32, mpsc::Sender<Out>>,
    next_conn: u32,
}

#[derive(Default)]
struct Rooms {
    rooms: HashMap<String, Room>,
    next_app: u64,
}

/// Every byte the relay forwards, for the tests that check it never sees plaintext.
pub type Tap = Arc<Mutex<Vec<Vec<u8>>>>;

#[derive(Clone, Default)]
pub struct Relay {
    rooms: Arc<Mutex<Rooms>>,
    tap: Option<Tap>,
    dist: Option<PathBuf>,
}

impl Relay {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn tapped(tap: Tap) -> Self {
        Self {
            tap: Some(tap),
            ..Self::default()
        }
    }

    pub fn with_dist(dist: PathBuf) -> Self {
        Self {
            dist: Some(dist),
            ..Self::default()
        }
    }

    pub fn with_tap_and_dist(tap: Tap, dist: PathBuf) -> Self {
        Self {
            tap: Some(tap),
            dist: Some(dist),
            ..Self::default()
        }
    }

    fn dist(&self) -> PathBuf {
        self.dist.clone().unwrap_or_else(dist_dir)
    }

    fn record(&self, bytes: &[u8]) {
        if let Some(tap) = &self.tap {
            tap.lock().expect("the tap").push(bytes.to_vec());
        }
    }

    fn rooms(&self) -> std::sync::MutexGuard<'_, Rooms> {
        self.rooms
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }
}

pub fn router(relay: Relay) -> Router {
    Router::new()
        .route("/", get(page))
        .route("/client.js", get(|| script(FALLBACK_CLIENT)))
        .route("/noise.js", get(|| script(FALLBACK_NOISE)))
        .route("/assets/{*path}", get(asset))
        .route("/sounds/{*path}", get(sound))
        .route("/remote.js", get(entry_script))
        .route("/app/{room}", get(app))
        .route("/device/{room}", get(device))
        .with_state(relay)
}

fn secure(mut response: Response) -> Response {
    let headers = response.headers_mut();
    headers.insert(
        header::CONTENT_SECURITY_POLICY,
        HeaderValue::from_static(CSP),
    );
    headers.insert(
        header::REFERRER_POLICY,
        HeaderValue::from_static("no-referrer"),
    );
    headers.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-cache"));
    response
}

async fn page(State(relay): State<Relay>) -> Response {
    match std::fs::read_to_string(relay.dist().join("remote.html")) {
        Ok(page) => {
            secure(([(header::CONTENT_TYPE, "text/html; charset=utf-8")], page).into_response())
        }
        Err(_) => secure(
            (
                [(header::CONTENT_TYPE, "text/html; charset=utf-8")],
                FALLBACK_PAGE,
            )
                .into_response(),
        ),
    }
}

async fn entry_script(State(relay): State<Relay>) -> Response {
    let Ok(body) = std::fs::read(relay.dist().join("remote.js")) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    secure(
        (
            [(header::CONTENT_TYPE, "text/javascript; charset=utf-8")],
            body,
        )
            .into_response(),
    )
}

async fn asset(Path(path): Path<String>, State(relay): State<Relay>) -> Response {
    serve_asset("assets", &path, &relay.dist())
}

async fn sound(Path(path): Path<String>, State(relay): State<Relay>) -> Response {
    serve_asset("sounds", &path, &relay.dist())
}

fn serve_asset(directory: &str, relative: &str, dist: &FsPath) -> Response {
    if relative.is_empty()
        || relative
            .split('/')
            .any(|part| part.is_empty() || part == "." || part == "..")
        || relative.contains(['\\', '\0', ':'])
        || relative.starts_with('/')
    {
        return StatusCode::NOT_FOUND.into_response();
    }
    let root = dist.join(directory);
    let Ok(root) = root.canonicalize() else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let Ok(file) = root.join(relative).canonicalize() else {
        return StatusCode::NOT_FOUND.into_response();
    };
    if !file.starts_with(&root) {
        return StatusCode::NOT_FOUND.into_response();
    }
    let Ok(body) = std::fs::read(file) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let content_type = match relative.rsplit('.').next() {
        Some("js") => "text/javascript; charset=utf-8",
        Some("css") => "text/css; charset=utf-8",
        Some("html") => "text/html; charset=utf-8",
        Some("svg") => "image/svg+xml",
        Some("png") => "image/png",
        Some("jpg") | Some("jpeg") => "image/jpeg",
        Some("gif") => "image/gif",
        Some("webp") => "image/webp",
        Some("ico") => "image/x-icon",
        Some("woff") => "font/woff",
        Some("woff2") => "font/woff2",
        Some("ttf") => "font/ttf",
        Some("wav") => "audio/wav",
        Some("mp3") => "audio/mpeg",
        Some("ogg") => "audio/ogg",
        Some("m4a") => "audio/mp4",
        Some("wasm") => "application/wasm",
        _ => "application/octet-stream",
    };
    secure(([(header::CONTENT_TYPE, content_type)], body).into_response())
}

async fn script(body: &'static str) -> Response {
    secure(
        (
            [(header::CONTENT_TYPE, "text/javascript; charset=utf-8")],
            body,
        )
            .into_response(),
    )
}

/// A room is 16 random bytes in URL-safe base64.
fn valid_room(room: &str) -> bool {
    draggy_remote::decode::<16>(room).is_some() && room.len() == 22
}

async fn app(
    socket: WebSocketUpgrade,
    Path(room): Path<String>,
    State(relay): State<Relay>,
) -> Response {
    if !valid_room(&room) {
        return StatusCode::NOT_FOUND.into_response();
    }
    {
        let rooms = relay.rooms();
        if !rooms.rooms.contains_key(&room) && rooms.rooms.len() >= MAX_ROOMS {
            return StatusCode::SERVICE_UNAVAILABLE.into_response();
        }
    }
    socket
        .max_message_size(MAX_FRAME)
        .max_frame_size(MAX_FRAME)
        .on_upgrade(move |socket| run_app(socket, room, relay))
}

async fn device(
    socket: WebSocketUpgrade,
    Path(room): Path<String>,
    State(relay): State<Relay>,
) -> Response {
    if !valid_room(&room) {
        return StatusCode::NOT_FOUND.into_response();
    }
    let max = MAX_FRAME - draggy_remote::wire::HEADER;
    socket
        .max_message_size(max)
        .max_frame_size(max)
        .on_upgrade(move |socket| run_device(socket, room, relay))
}

struct Rate {
    tokens: f64,
    at: Instant,
}

impl Rate {
    fn new() -> Self {
        Self {
            tokens: RATE_BURST,
            at: Instant::now(),
        }
    }

    async fn take(&mut self) {
        loop {
            let now = Instant::now();
            self.tokens = (self.tokens
                + now.duration_since(self.at).as_secs_f64() * RATE_PER_SECOND)
                .min(RATE_BURST);
            self.at = now;
            if self.tokens >= 1.0 {
                self.tokens -= 1.0;
                return;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    }
}

/// Writes whatever the queue holds to the socket, with a ping now and then so proxies keep it open.
async fn writer(
    mut sink: futures_util::stream::SplitSink<WebSocket, Message>,
    mut rx: mpsc::Receiver<Out>,
) {
    let mut ping = tokio::time::interval(PING);
    ping.tick().await;
    loop {
        tokio::select! {
            out = rx.recv() => match out {
                Some(Out::Bytes(bytes)) => {
                    if sink.send(Message::Binary(bytes.into())).await.is_err() {
                        break;
                    }
                }
                Some(Out::Close(reason)) => {
                    let _ = sink.send(Message::Close(Some(CloseFrame { code: 4000, reason: reason.into() }))).await;
                    break;
                }
                None => {
                    let _ = sink.send(Message::Close(None)).await;
                    break;
                }
            },
            _ = ping.tick() => {
                if sink.send(Message::Ping(Vec::new().into())).await.is_err() {
                    break;
                }
            }
        }
    }
}

async fn run_app(socket: WebSocket, room: String, relay: Relay) {
    let (sink, mut stream) = socket.split();
    let (tx, rx) = mpsc::channel(QUEUE);
    let id = {
        let mut rooms = relay.rooms();
        rooms.next_app += 1;
        let id = rooms.next_app;
        let entry = rooms.rooms.entry(room.clone()).or_default();
        if let Some(old) = entry.app.replace(App { id, tx: tx.clone() }) {
            let _ = old.tx.try_send(Out::Close("replaced"));
        }
        // A new app has no sessions: devices dial again.
        for (_, device) in entry.devices.drain() {
            let _ = device.try_send(Out::Close("offline"));
        }
        id
    };
    let writing = tokio::spawn(writer(sink, rx));
    let mut rate = Rate::new();
    while let Some(Ok(message)) = stream.next().await {
        let Message::Binary(bytes) = message else {
            if matches!(message, Message::Close(_)) {
                break;
            }
            continue;
        };
        let Some(frame) = Frame::decode(&bytes) else {
            continue;
        };
        rate.take().await;
        relay.record(&frame.payload);
        let target = relay
            .rooms()
            .rooms
            .get(&room)
            .and_then(|room| room.devices.get(&frame.conn).cloned());
        let Some(target) = target else {
            continue;
        };
        match frame.kind {
            Kind::Data => {
                // The bounded queue applies backpressure without dropping frames or closing a slow phone.
                if target.send(Out::Bytes(frame.payload)).await.is_err() {
                    let app = {
                        let mut rooms = relay.rooms();
                        rooms.rooms.get_mut(&room).and_then(|entry| {
                            entry.devices.remove(&frame.conn)?;
                            entry.app.as_ref().map(|app| app.tx.clone())
                        })
                    };
                    if let Some(app) = app {
                        let _ = app
                            .send(Out::Bytes(Frame::close(frame.conn).encode()))
                            .await;
                    }
                }
            }
            Kind::Close => {
                let _ = target.send(Out::Close("closed")).await;
                if let Some(room) = relay.rooms().rooms.get_mut(&room) {
                    room.devices.remove(&frame.conn);
                }
            }
            Kind::Open => {}
        }
    }
    {
        let mut rooms = relay.rooms();
        if let Some(entry) = rooms.rooms.get_mut(&room)
            && entry.app.as_ref().is_some_and(|app| app.id == id)
        {
            entry.app = None;
            for (_, device) in entry.devices.drain() {
                let _ = device.try_send(Out::Close("offline"));
            }
            rooms.rooms.remove(&room);
        }
    }
    drop(tx);
    let _ = writing.await;
}

async fn run_device(socket: WebSocket, room: String, relay: Relay) {
    let (sink, mut stream) = socket.split();
    let (tx, rx) = mpsc::channel(QUEUE);
    let joined = {
        let mut rooms = relay.rooms();
        match rooms.rooms.get_mut(&room) {
            Some(entry) if entry.app.is_some() && entry.devices.len() < MAX_DEVICES => {
                entry.next_conn = entry.next_conn.wrapping_add(1);
                while entry.devices.contains_key(&entry.next_conn) {
                    entry.next_conn = entry.next_conn.wrapping_add(1);
                }
                let conn = entry.next_conn;
                entry.devices.insert(conn, tx.clone());
                let app = entry.app.as_ref().map(|app| app.tx.clone());
                Ok((conn, app))
            }
            Some(entry) if entry.app.is_some() => Err("full"),
            _ => Err("offline"),
        }
    };
    let writing = tokio::spawn(writer(sink, rx));
    let (conn, app) = match joined {
        Ok((conn, Some(app))) => (conn, app),
        Ok(_) => return,
        Err(reason) => {
            let _ = tx.send(Out::Close(reason)).await;
            drop(tx);
            let _ = writing.await;
            return;
        }
    };
    let _ = app.send(Out::Bytes(Frame::open(conn).encode())).await;
    let mut rate = Rate::new();
    while let Some(Ok(message)) = stream.next().await {
        let Message::Binary(bytes) = message else {
            if matches!(message, Message::Close(_)) {
                break;
            }
            continue;
        };
        rate.take().await;
        relay.record(&bytes);
        let current = relay
            .rooms()
            .rooms
            .get(&room)
            .and_then(|room| room.app.as_ref().map(|app| app.tx.clone()));
        match current {
            Some(app)
                if app
                    .send(Out::Bytes(Frame::data(conn, bytes.to_vec()).encode()))
                    .await
                    .is_ok() => {}
            _ => break,
        }
    }
    let app = {
        let mut rooms = relay.rooms();
        rooms.rooms.get_mut(&room).and_then(|room| {
            room.devices.remove(&conn)?;
            room.app.as_ref().map(|app| app.tx.clone())
        })
    };
    if let Some(app) = app {
        let _ = app.send(Out::Bytes(Frame::close(conn).encode())).await;
    }
    drop(tx);
    let _ = writing.await;
}

/// Serves until Ctrl+C.
pub async fn serve(listener: tokio::net::TcpListener, relay: Relay) -> std::io::Result<()> {
    axum::serve(listener, router(relay))
        .with_graceful_shutdown(async {
            let _ = tokio::signal::ctrl_c().await;
        })
        .await
}
