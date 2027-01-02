//! The relay that lets a paired device reach Draggy from outside the local network. It forwards bytes between the app
//! and its devices and serves the web client. Everything it forwards is Noise ciphertext, so it learns which room is
//! busy and how big the messages are, never what they say.
//!
//! - `/app/{room}`: the app, which shows the secret the room was made from. One per room; a new one replaces the old.
//! - `/device/{room}`: a device. The relay gives it a connection number and wraps its messages in a
//!   [`Frame`](draggy_remote::wire::Frame) for the app.
//! - `/`: the web client a device opens from the QR code.

mod address;

use std::collections::{BTreeSet, HashMap};
use std::net::{IpAddr, SocketAddr};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use axum::Router;
use axum::extract::ws::{CloseFrame, Message, WebSocket, WebSocketUpgrade};
use axum::extract::{ConnectInfo, Extension, Path, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use draggy_remote::noise;
use draggy_remote::wire::{Frame, Kind, MAX_FRAME};
use futures_util::{SinkExt, StreamExt};
use tokio::sync::{Notify, mpsc};

/// Devices one room holds at once.
pub const MAX_DEVICES: usize = 8;
/// Rooms the relay holds at once.
pub const MAX_ROOMS: usize = 10_000;
/// Rooms one network holds at once. An office or a mobile carrier puts many people behind one address.
pub const MAX_ROOMS_PER_NETWORK: usize = 100;
/// Messages a connection may send in a burst, refilled at [`RATE_PER_SECOND`]. A photo or the interface is dozens.
pub const RATE_BURST: f64 = 1_000.0;
pub const RATE_PER_SECOND: f64 = 200.0;
const QUEUE: usize = 64;
/// How long a device whose queue is full may hold the app back before it loses its connection.
const SLOW: Duration = Duration::from_secs(10);
const PING: Duration = Duration::from_secs(25);
/// How long an app may say nothing, not even answer a ping, before its room is given up.
const SILENCE: Duration = Duration::from_secs(75);

/// More forwarded addresses than this are a client's own claim.
const MAX_NOTED_HOPS: usize = 8;

const PAGE: &str = include_str!("../../../../shared/remote-client/index.html");
const FRAME: &str = include_str!("../../../../shared/remote-client/frame.html");
const CLIENT: &str = include_str!("../../../../shared/remote-client/client.js");
const ICON: &[u8] = include_bytes!("../../../../shared/remote-client/icon.png");
const NOISE: &str = include_str!("../../../../shared/remote-client/noise.js");
/// The outer shell never runs remote `blob:` code; the sandboxed `/frame` document does.
const CSP: &str = "default-src 'none'; script-src 'self'; style-src 'self' 'unsafe-inline'; \
                   connect-src 'self'; img-src 'self' blob: data:; media-src blob: data:; font-src blob: data:; \
                   frame-src 'self'; base-uri 'none'; form-action 'none'; frame-ancestors 'none'";

/// A message for one connection's socket, or the order to close it.
#[derive(Debug)]
enum Out {
    Bytes(Vec<u8>),
    Close(&'static str),
}

#[derive(Clone)]
struct Peer {
    tx: mpsc::Sender<Out>,
    /// Ends the connection when its queue is too full to take a close.
    drop: Arc<Notify>,
}

impl Peer {
    fn new(tx: mpsc::Sender<Out>) -> Self {
        Self {
            tx,
            drop: Arc::new(Notify::new()),
        }
    }

    fn close(&self, reason: &'static str) {
        if self.tx.try_send(Out::Close(reason)).is_err() {
            self.drop.notify_one();
        }
    }
}

struct App {
    id: u64,
    peer: Peer,
}

#[derive(Default)]
struct Room {
    app: Option<App>,
    devices: HashMap<u32, Peer>,
    next_conn: u32,
}

#[derive(Default)]
struct Rooms {
    rooms: HashMap<String, Room>,
    next_app: u64,
    /// App connections, from before their upgrade on: all of them, and those of each network.
    seated: usize,
    networks: HashMap<IpAddr, usize>,
    /// How many forwarded addresses the apps' requests came with, each number once.
    hops: BTreeSet<usize>,
}

/// An app's place on the relay, given back when its connection ends or never comes about.
struct Seat {
    relay: Relay,
    network: Option<IpAddr>,
}

impl Drop for Seat {
    fn drop(&mut self) {
        let mut rooms = self.relay.rooms();
        rooms.seated -= 1;
        if let Some(network) = self.network
            && let Some(count) = rooms.networks.get_mut(&network)
        {
            *count -= 1;
            if *count == 0 {
                rooms.networks.remove(&network);
            }
        }
    }
}

/// What a relay can be told about where it runs.
#[derive(Debug, Clone, Copy)]
pub struct Options {
    /// Reverse proxies in front of the relay, each adding to `X-Forwarded-For`.
    pub proxies: usize,
    pub rooms_per_network: usize,
    pub silence: Duration,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            proxies: 0,
            rooms_per_network: MAX_ROOMS_PER_NETWORK,
            silence: SILENCE,
        }
    }
}

/// Every byte the relay forwards, for the tests that check it never sees plaintext.
pub type Tap = Arc<Mutex<Vec<Vec<u8>>>>;

#[derive(Clone, Default)]
pub struct Relay {
    rooms: Arc<Mutex<Rooms>>,
    tap: Option<Tap>,
    options: Options,
}

impl Relay {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_options(options: Options) -> Self {
        Self {
            options,
            ..Self::default()
        }
    }

    pub fn tapped(tap: Tap) -> Self {
        Self {
            tap: Some(tap),
            ..Self::default()
        }
    }

    fn record(&self, bytes: &[u8]) {
        if let Some(tap) = &self.tap {
            tap.lock().expect("the tap").push(bytes.to_vec());
        }
    }

    /// A place for an app, or the status to refuse it with. An app that comes back to its room always gets one, since
    /// the relay may not have noticed yet that its old connection is gone.
    fn seat(&self, room: &str, network: Option<IpAddr>) -> Result<Seat, StatusCode> {
        let mut rooms = self.rooms();
        let held = network.map_or(0, |network| {
            rooms.networks.get(&network).copied().unwrap_or(0)
        });
        if !rooms.rooms.contains_key(room) {
            if rooms.seated >= MAX_ROOMS {
                return Err(StatusCode::SERVICE_UNAVAILABLE);
            }
            if held >= self.options.rooms_per_network {
                return Err(StatusCode::TOO_MANY_REQUESTS);
            }
        }
        rooms.seated += 1;
        if let Some(network) = network {
            rooms.networks.insert(network, held + 1);
        }
        Ok(Seat {
            relay: self.clone(),
            network,
        })
    }

    /// Writes each new number of forwarded addresses to the log, without the addresses. Whoever runs the relay can read
    /// from it what `--proxies` has to be.
    fn note_hops(&self, hops: usize) {
        if hops <= MAX_NOTED_HOPS && self.rooms().hops.insert(hops) {
            let proxies = self.options.proxies;
            eprintln!(
                "draggy-relay: a computer came with {hops} forwarded addresses, --proxies is {proxies}"
            );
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
        .route("/frame", get(frame))
        .route("/client.js", get(|| script(CLIENT)))
        .route("/noise.js", get(|| script(NOISE)))
        .route(
            "/icon.png",
            get(|| async { ([(header::CONTENT_TYPE, "image/png")], ICON) }),
        )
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

async fn page() -> Response {
    secure(([(header::CONTENT_TYPE, "text/html; charset=utf-8")], PAGE).into_response())
}

/// Serves the opaque-origin frame that runs the app-sent interface away from stored keys.
async fn frame() -> Response {
    let nonce = draggy_remote::encode(&draggy_remote::random::<16>());
    let policy = format!(
        "sandbox allow-scripts allow-forms allow-popups allow-popups-to-escape-sandbox; \
         default-src 'none'; script-src blob: 'nonce-{nonce}'; \
         style-src 'unsafe-inline'; img-src blob: data:; media-src blob: data:; \
         font-src blob: data:; connect-src 'none'; base-uri 'none'; form-action 'none'; frame-ancestors 'self'"
    );
    let mut response = (
        [(header::CONTENT_TYPE, "text/html; charset=utf-8")],
        FRAME.replace("__NONCE__", &nonce),
    )
        .into_response();
    let headers = response.headers_mut();
    if let Ok(value) = HeaderValue::from_str(&policy) {
        headers.insert(header::CONTENT_SECURITY_POLICY, value);
    }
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

/// Whether the request carries the secret that `room` was made from. Paired devices know the room, not the secret.
fn opens(headers: &HeaderMap, room: &str) -> bool {
    headers
        .get(header::AUTHORIZATION)
        .and_then(|value| value.to_str().ok()?.strip_prefix("Bearer "))
        .and_then(draggy_remote::decode::<32>)
        .is_some_and(|secret| draggy_remote::encode(&noise::room_of(&secret)) == room)
}

async fn app(
    socket: WebSocketUpgrade,
    Path(room): Path<String>,
    State(relay): State<Relay>,
    peer: Option<Extension<ConnectInfo<SocketAddr>>>,
    headers: HeaderMap,
) -> Response {
    if !valid_room(&room) {
        return StatusCode::NOT_FOUND.into_response();
    }
    if !opens(&headers, &room) {
        return StatusCode::FORBIDDEN.into_response();
    }
    relay.note_hops(address::hops(&headers));
    let peer = peer.map(|Extension(ConnectInfo(address))| address.ip());
    let network = address::network(peer, &headers, relay.options.proxies);
    let seat = match relay.seat(&room, network) {
        Ok(seat) => seat,
        Err(status) => return status.into_response(),
    };
    socket
        .max_message_size(MAX_FRAME)
        .max_frame_size(MAX_FRAME)
        .on_upgrade(move |socket| run_app(socket, room, seat))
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

    fn take(&mut self) -> bool {
        let now = Instant::now();
        self.tokens = (self.tokens + now.duration_since(self.at).as_secs_f64() * RATE_PER_SECOND)
            .min(RATE_BURST);
        self.at = now;
        if self.tokens >= 1.0 {
            self.tokens -= 1.0;
            true
        } else {
            false
        }
    }

    /// Holds a sender back to the rate instead of cutting it off.
    async fn wait(&mut self) {
        while !self.take() {
            tokio::time::sleep(Duration::from_millis(10)).await;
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

async fn run_app(socket: WebSocket, room: String, seat: Seat) {
    let relay = &seat.relay;
    let (sink, mut stream) = socket.split();
    let (tx, rx) = mpsc::channel(QUEUE);
    let peer = Peer::new(tx);
    let id = {
        let mut rooms = relay.rooms();
        rooms.next_app += 1;
        let id = rooms.next_app;
        let entry = rooms.rooms.entry(room.clone()).or_default();
        let app = App {
            id,
            peer: peer.clone(),
        };
        if let Some(old) = entry.app.replace(app) {
            old.peer.close("replaced");
        }
        // A new app has no sessions: devices dial again.
        for (_, device) in entry.devices.drain() {
            device.close("offline");
        }
        id
    };
    let mut writing = tokio::spawn(writer(sink, rx));
    let mut rate = Rate::new();
    loop {
        let message = tokio::select! {
            message = stream.next() => message,
            _ = peer.drop.notified() => {
                writing.abort();
                break;
            }
            _ = &mut writing => break,
            // A computer that lost its network never closes its connection.
            () = tokio::time::sleep(relay.options.silence) => {
                writing.abort();
                break;
            }
        };
        let Some(Ok(message)) = message else { break };
        let Message::Binary(bytes) = message else {
            if matches!(message, Message::Close(_)) {
                break;
            }
            continue;
        };
        rate.wait().await;
        let Some(frame) = Frame::decode(&bytes) else {
            continue;
        };
        relay.record(&frame.payload);
        let target = relay
            .rooms()
            .rooms
            .get(&room)
            .filter(|room| room.app.as_ref().is_some_and(|app| app.id == id))
            .and_then(|room| room.devices.get(&frame.conn).cloned());
        let Some(target) = target else {
            continue;
        };
        match frame.kind {
            Kind::Data => {
                let sent = target
                    .tx
                    .send_timeout(Out::Bytes(frame.payload), SLOW)
                    .await;
                if sent.is_err() {
                    target.drop.notify_one();
                }
            }
            Kind::Close => {
                target.close("closed");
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
                device.close("offline");
            }
            rooms.rooms.remove(&room);
        }
    }
    drop(peer);
    if !writing.is_finished() {
        let _ = writing.await;
    }
}

async fn run_device(socket: WebSocket, room: String, relay: Relay) {
    let (sink, mut stream) = socket.split();
    let (tx, rx) = mpsc::channel(QUEUE);
    let peer = Peer::new(tx);
    let joined = {
        let mut rooms = relay.rooms();
        match rooms.rooms.get_mut(&room) {
            Some(entry) if entry.app.is_some() && entry.devices.len() < MAX_DEVICES => {
                entry.next_conn = entry.next_conn.wrapping_add(1);
                while entry.devices.contains_key(&entry.next_conn) {
                    entry.next_conn = entry.next_conn.wrapping_add(1);
                }
                let conn = entry.next_conn;
                entry.devices.insert(conn, peer.clone());
                let app = entry.app.as_ref().map(|app| app.peer.tx.clone());
                Ok((conn, app))
            }
            Some(entry) if entry.app.is_some() => Err("full"),
            _ => Err("offline"),
        }
    };
    let mut writing = tokio::spawn(writer(sink, rx));
    let (conn, app) = match joined {
        Ok((conn, Some(app))) => (conn, app),
        Ok(_) => return,
        Err(reason) => {
            peer.close(reason);
            drop(peer);
            let _ = writing.await;
            return;
        }
    };
    let _ = app.send(Out::Bytes(Frame::open(conn).encode())).await;
    let mut rate = Rate::new();
    loop {
        let message = tokio::select! {
            message = stream.next() => message,
            _ = peer.drop.notified() => {
                writing.abort();
                break;
            }
            _ = &mut writing => break,
        };
        let Some(Ok(message)) = message else { break };
        let Message::Binary(bytes) = message else {
            if matches!(message, Message::Close(_)) {
                break;
            }
            continue;
        };
        if !rate.take() {
            peer.close("too fast");
            break;
        }
        relay.record(&bytes);
        let current = relay
            .rooms()
            .rooms
            .get(&room)
            .and_then(|room| room.app.as_ref().map(|app| app.peer.tx.clone()));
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
            room.app.as_ref().map(|app| app.peer.tx.clone())
        })
    };
    if let Some(app) = app {
        let _ = app.send(Out::Bytes(Frame::close(conn).encode())).await;
    }
    drop(peer);
    if !writing.is_finished() {
        let _ = writing.await;
    }
}

/// Serves until Ctrl+C.
pub async fn serve(listener: tokio::net::TcpListener, relay: Relay) -> std::io::Result<()> {
    let app = router(relay).into_make_service_with_connect_info::<SocketAddr>();
    axum::serve(listener, app)
        .with_graceful_shutdown(async {
            let _ = tokio::signal::ctrl_c().await;
        })
        .await
}
