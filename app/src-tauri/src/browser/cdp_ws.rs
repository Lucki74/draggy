//! The DevTools Protocol over Chrome's loopback WebSocket, for the agent's Chrome for Testing on macOS
//! and Linux. One connection carries the browser and every attached page, told apart by session id.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use tauri::Url;
use tokio::sync::{broadcast, mpsc, oneshot};
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::protocol::WebSocketConfig;

use super::cdp::{Cdp, CdpError};

/// A command the browser never answers within this long is reported as a failure.
const CALL_TIMEOUT: Duration = Duration::from_secs(30);
const EVENT_BUFFER: usize = 256;
/// A full-page screenshot comes back as one base64 message, far past the library's frame default.
const MAX_MESSAGE: usize = 64 * 1024 * 1024;
const GONE: &str = "the browser closed";

type Reply = oneshot::Sender<Result<Value, CdpError>>;
/// Events by session id, the browser's own being empty, then by method.
type Events = HashMap<(String, String), broadcast::Sender<Value>>;

pub struct WsConnection {
    outgoing: mpsc::UnboundedSender<Message>,
    pending: Arc<Mutex<HashMap<u64, Reply>>>,
    events: Arc<Mutex<Events>>,
    next_id: AtomicU64,
    alive: Arc<AtomicBool>,
}

/// Only Chrome's own loopback endpoint: `ws://127.0.0.1:<port>/...`. A remote or TLS host is never dialled.
fn checked_endpoint(ws_url: &str) -> Result<Url, CdpError> {
    let url = Url::parse(ws_url).map_err(|_| CdpError("not a DevTools address".to_owned()))?;
    let loopback = url.scheme() == "ws"
        && url.host_str() == Some("127.0.0.1")
        && url.port().is_some()
        && url.username().is_empty()
        && url.password().is_none();
    if loopback {
        Ok(url)
    } else {
        Err(CdpError(
            "the DevTools address is not on this machine's loopback".to_owned(),
        ))
    }
}

fn lock<T>(slot: &Mutex<T>) -> MutexGuard<'_, T> {
    slot.lock().unwrap_or_else(PoisonError::into_inner)
}

impl WsConnection {
    /// Dials Chrome. No Origin header is sent, so Chrome's origin check stays on without a wildcard flag.
    pub async fn connect(ws_url: &str) -> Result<Arc<Self>, CdpError> {
        let url = checked_endpoint(ws_url)?;
        let config = WebSocketConfig::default()
            .max_message_size(Some(MAX_MESSAGE))
            .max_frame_size(Some(MAX_MESSAGE));
        let (stream, _) =
            tokio_tungstenite::connect_async_with_config(url.as_str(), Some(config), true)
                .await
                .map_err(|error| CdpError(format!("could not reach the browser: {error}")))?;
        let (mut sink, mut source) = stream.split();
        let (outgoing, mut queue) = mpsc::unbounded_channel::<Message>();
        let connection = Arc::new(Self {
            outgoing,
            pending: Arc::new(Mutex::new(HashMap::new())),
            events: Arc::new(Mutex::new(HashMap::new())),
            next_id: AtomicU64::new(1),
            alive: Arc::new(AtomicBool::new(true)),
        });
        tokio::spawn(async move {
            while let Some(message) = queue.recv().await {
                if sink.send(message).await.is_err() {
                    break;
                }
            }
            let _ = sink.close().await;
        });
        let pending = connection.pending.clone();
        let events = connection.events.clone();
        let alive = connection.alive.clone();
        tokio::spawn(async move {
            while let Some(Ok(message)) = source.next().await {
                match message {
                    Message::Text(text) => dispatch(&pending, &events, text.as_str()),
                    Message::Close(_) => break,
                    _ => {}
                }
            }
            alive.store(false, Ordering::SeqCst);
            for (_, reply) in lock(&pending).drain() {
                let _ = reply.send(Err(CdpError(GONE.to_owned())));
            }
            // Dropping the senders ends every subscriber's loop.
            lock(&events).clear();
        });
        Ok(connection)
    }

    pub fn is_alive(&self) -> bool {
        self.alive.load(Ordering::SeqCst)
    }

    pub async fn call_browser(&self, method: &str, params: Value) -> Result<Value, CdpError> {
        self.send(None, method, params).await
    }

    pub async fn call_session(
        &self,
        session_id: &str,
        method: &str,
        params: Value,
    ) -> Result<Value, CdpError> {
        self.send(Some(session_id), method, params).await
    }

    pub fn subscribe_browser(&self, event: &str) -> broadcast::Receiver<Value> {
        self.listen("", event)
    }

    pub fn subscribe_session(&self, session_id: &str, event: &str) -> broadcast::Receiver<Value> {
        self.listen(session_id, event)
    }

    /// Ends every subscription of a session that is gone, so the loops reading them stop.
    pub fn forget_session(&self, session_id: &str) {
        lock(&self.events).retain(|(session, _), _| session != session_id);
    }

    fn listen(&self, session_id: &str, event: &str) -> broadcast::Receiver<Value> {
        let mut events = lock(&self.events);
        if !self.is_alive() {
            return broadcast::channel(1).1;
        }
        events
            .entry((session_id.to_owned(), event.to_owned()))
            .or_insert_with(|| broadcast::channel(EVENT_BUFFER).0)
            .subscribe()
    }

    async fn send(
        &self,
        session_id: Option<&str>,
        method: &str,
        params: Value,
    ) -> Result<Value, CdpError> {
        if !self.is_alive() {
            return Err(CdpError(GONE.to_owned()));
        }
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let mut command = json!({ "id": id, "method": method, "params": params });
        if let Some(session_id) = session_id {
            command["sessionId"] = json!(session_id);
        }
        let (reply, answer) = oneshot::channel();
        lock(&self.pending).insert(id, reply);
        if self
            .outgoing
            .send(Message::text(command.to_string()))
            .is_err()
        {
            lock(&self.pending).remove(&id);
            return Err(CdpError(GONE.to_owned()));
        }
        match tokio::time::timeout(CALL_TIMEOUT, answer).await {
            Ok(Ok(result)) => result,
            Ok(Err(_)) => Err(CdpError(GONE.to_owned())),
            Err(_) => {
                lock(&self.pending).remove(&id);
                Err(CdpError("the browser did not answer in time".to_owned()))
            }
        }
    }
}

/// Routes one message: a reply to the call waiting on its id, an event to its session's subscribers.
fn dispatch(pending: &Mutex<HashMap<u64, Reply>>, events: &Mutex<Events>, text: &str) {
    let Ok(message) = serde_json::from_str::<Value>(text) else {
        return;
    };
    if let Some(id) = message.get("id").and_then(Value::as_u64) {
        let Some(reply) = lock(pending).remove(&id) else {
            return;
        };
        let answer = match message.get("error") {
            Some(error) => Err(CdpError(
                error
                    .get("message")
                    .and_then(Value::as_str)
                    .unwrap_or("the browser refused the call")
                    .to_owned(),
            )),
            None => Ok(message.get("result").cloned().unwrap_or(Value::Null)),
        };
        let _ = reply.send(answer);
        return;
    }
    let Some(method) = message.get("method").and_then(Value::as_str) else {
        return;
    };
    let session = message
        .get("sessionId")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let sender = lock(events)
        .get(&(session.to_owned(), method.to_owned()))
        .cloned();
    if let Some(sender) = sender {
        let _ = sender.send(message.get("params").cloned().unwrap_or(Value::Null));
    }
}

/// One attached page of the connection, driven by the same steps as the WebView2 pane.
#[derive(Clone)]
pub struct WsSession {
    pub conn: Arc<WsConnection>,
    pub session_id: String,
}

impl Cdp for WsSession {
    async fn call(&self, method: &str, params: Value) -> Result<Value, CdpError> {
        self.conn
            .call_session(&self.session_id, method, params)
            .await
    }

    fn subscribe(&self, event: &str) -> broadcast::Receiver<Value> {
        self.conn.subscribe_session(&self.session_id, event)
    }
}

#[cfg(test)]
mod tests {
    use tokio::net::TcpListener;
    use tokio_tungstenite::tungstenite::handshake::server::{Request, Response};

    use super::*;

    /// A one-client DevTools stand-in: answers each call with `answer`, then runs `after` on the socket.
    async fn fake_browser<F>(answer: F) -> (String, oneshot::Receiver<bool>)
    where
        F: Fn(&Value) -> Vec<Value> + Send + 'static,
    {
        let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let (origin_seen, origin) = oneshot::channel();
        tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            let mut had_origin = false;
            let check = |request: &Request, response: Response| {
                had_origin = request.headers().contains_key("origin");
                Ok(response)
            };
            let mut socket = tokio_tungstenite::accept_hdr_async(stream, check)
                .await
                .unwrap();
            let _ = origin_seen.send(had_origin);
            while let Some(Ok(Message::Text(text))) = socket.next().await {
                let command: Value = serde_json::from_str(text.as_str()).unwrap();
                if command["method"] == "Test.hangUp" {
                    break;
                }
                for message in answer(&command) {
                    socket
                        .send(Message::text(message.to_string()))
                        .await
                        .unwrap();
                }
            }
        });
        (format!("ws://127.0.0.1:{port}/devtools/browser/x"), origin)
    }

    #[test]
    fn only_a_loopback_ws_address_is_dialled() {
        assert!(checked_endpoint("ws://127.0.0.1:9222/devtools/browser/abc").is_ok());
        for url in [
            "wss://127.0.0.1:9222/devtools/browser/abc",
            "ws://localhost:9222/devtools/browser/abc",
            "ws://10.0.0.2:9222/devtools/browser/abc",
            "ws://example.com:9222/devtools/browser/abc",
            "ws://user@127.0.0.1:9222/devtools/browser/abc",
            "http://127.0.0.1:9222/json",
            "ws://127.0.0.1/devtools/browser/abc",
        ] {
            assert!(checked_endpoint(url).is_err(), "{url}");
        }
    }

    #[tokio::test]
    async fn calls_reach_their_session_and_send_no_origin() {
        let (url, origin) = fake_browser(|command| {
            vec![json!({
                "id": command["id"],
                "result": { "method": command["method"], "session": command["sessionId"] },
            })]
        })
        .await;
        let conn = WsConnection::connect(&url).await.unwrap();
        assert!(!origin.await.unwrap(), "Chrome must see no Origin header");
        let browser = conn.call_browser("Browser.getVersion", json!({})).await;
        assert_eq!(
            browser.unwrap(),
            json!({ "method": "Browser.getVersion", "session": null })
        );
        let page = WsSession {
            conn: conn.clone(),
            session_id: "S1".to_owned(),
        };
        let reply = page.call("Page.enable", json!({})).await.unwrap();
        assert_eq!(reply, json!({ "method": "Page.enable", "session": "S1" }));
    }

    #[tokio::test]
    async fn a_protocol_error_is_a_failed_call() {
        let (url, _) = fake_browser(|command| {
            vec![
                json!({ "id": command["id"], "error": { "code": -32000, "message": "No target" } }),
            ]
        })
        .await;
        let conn = WsConnection::connect(&url).await.unwrap();
        let reply = conn.call_browser("Target.closeTarget", json!({})).await;
        assert_eq!(reply, Err(CdpError("No target".to_owned())));
    }

    #[tokio::test]
    async fn events_go_only_to_their_own_session() {
        let (url, _) = fake_browser(|command| {
            vec![
                json!({ "method": "Page.loadEventFired", "sessionId": "S2", "params": { "from": 2 } }),
                json!({ "method": "Page.loadEventFired", "sessionId": "S1", "params": { "from": 1 } }),
                json!({ "id": command["id"], "result": {} }),
            ]
        })
        .await;
        let conn = WsConnection::connect(&url).await.unwrap();
        let page = WsSession {
            conn: conn.clone(),
            session_id: "S1".to_owned(),
        };
        let mut loads = page.subscribe("Page.loadEventFired");
        page.call("Page.reload", json!({})).await.unwrap();
        assert_eq!(loads.recv().await.unwrap(), json!({ "from": 1 }));
        assert!(loads.try_recv().is_err());
    }

    #[tokio::test]
    async fn a_closed_browser_fails_waiting_calls_and_ends_subscriptions() {
        let (url, _) = fake_browser(|_| Vec::new()).await;
        let conn = WsConnection::connect(&url).await.unwrap();
        let mut events = conn.subscribe_session("S1", "Page.loadEventFired");
        let waiting = {
            let conn = conn.clone();
            tokio::spawn(async move { conn.call_browser("Browser.getVersion", json!({})).await })
        };
        tokio::time::sleep(Duration::from_millis(50)).await;
        let _ = conn.call_browser("Test.hangUp", json!({})).await;
        assert_eq!(waiting.await.unwrap(), Err(CdpError(GONE.to_owned())));
        assert!(matches!(
            events.recv().await,
            Err(broadcast::error::RecvError::Closed)
        ));
        assert!(!conn.is_alive());
        assert!(
            conn.call_browser("Browser.getVersion", json!({}))
                .await
                .is_err()
        );
    }

    #[tokio::test]
    async fn a_forgotten_session_ends_its_subscriptions() {
        let (url, _) = fake_browser(|_| Vec::new()).await;
        let conn = WsConnection::connect(&url).await.unwrap();
        let mut gone = conn.subscribe_session("S1", "Page.loadEventFired");
        let mut kept = conn.subscribe_session("S2", "Page.loadEventFired");
        conn.forget_session("S1");
        assert!(matches!(
            gone.recv().await,
            Err(broadcast::error::RecvError::Closed)
        ));
        assert!(matches!(
            kept.try_recv(),
            Err(broadcast::error::TryRecvError::Empty)
        ));
    }

    #[tokio::test]
    async fn a_screenshot_larger_than_the_default_frame_limit_arrives() {
        let big = "A".repeat(20 * 1024 * 1024);
        let (url, _) = fake_browser(move |command| {
            vec![json!({ "id": command["id"], "result": { "data": big } })]
        })
        .await;
        let conn = WsConnection::connect(&url).await.unwrap();
        let shot = conn
            .call_browser("Page.captureScreenshot", json!({}))
            .await
            .unwrap();
        assert_eq!(shot["data"].as_str().map(str::len), Some(20 * 1024 * 1024));
    }
}
