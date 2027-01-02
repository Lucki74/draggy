//! Streamable HTTP to a remote MCP server: one POST per message, answered as JSON or as a short event stream. Never started
//! unless the user turns it on.

use std::future::Future;
use std::sync::Arc;
use std::time::Duration;

use serde_json::{Map, Value, json};
use tokio::runtime::Handle;
use tokio::sync::{Notify, Semaphore};
use tracing::{debug, info};

use crate::js::{stringify, text, trim, truthy, utf16_prefix};
use crate::net::{Http, Method, NetError, Request, Response};

/// The protocol version sent on every request.
pub const PROTOCOL_VERSION: &str = "2025-06-18";

/// The goodbye is best effort and gives up quickly.
const CLOSE_TIMEOUT: Duration = Duration::from_secs(5);

/// The two ways a server may answer a POST.
const BOTH_KINDS: &str = "application/json, text/event-stream";

/// What a server sends when the tools it offers are not the ones it listed before.
pub const TOOLS_CHANGED: &str = "notifications/tools/list_changed";

/// What tells a server that nobody waits for the answer to a request any more.
pub const CANCELLED: &str = "notifications/cancelled";

/// The JSON-RPC error for a request this client does not take.
const METHOD_NOT_FOUND: i64 = -32601;

/// How many answers to one server may be under way. A server that asks faster gets no answer to the rest.
const MAX_REPLIES: usize = 8;

/// How much of an error body is kept, in UTF-16 units.
const ERROR_PREFIX: usize = 200;

/// Where the token and any custom headers come from. Read on every request, so a refreshed token is picked up.
pub trait Credentials: Send + Sync {
    /// The bearer token, if one is held.
    fn token(&self) -> impl Future<Output = Option<String>> + Send;
    /// Headers the user configured, sent on every request.
    fn headers(&self) -> impl Future<Output = Option<Vec<(String, String)>>> + Send;
    /// Called once on a 401. True when a new token is now held and the request should be sent again.
    fn unauthorized(&self) -> impl Future<Output = bool> + Send;
}

/// No token and no custom headers. A 401 is an error at once.
#[derive(Debug, Clone, Copy, Default)]
pub struct NoCredentials;

impl Credentials for NoCredentials {
    fn token(&self) -> impl Future<Output = Option<String>> + Send {
        std::future::ready(None)
    }

    fn headers(&self) -> impl Future<Output = Option<Vec<(String, String)>>> + Send {
        std::future::ready(None)
    }

    fn unauthorized(&self) -> impl Future<Output = bool> + Send {
        std::future::ready(false)
    }
}

/// Why a call failed. The text is what the reference shows the user.
#[derive(Debug, thiserror::Error)]
pub enum TransportError {
    #[error(transparent)]
    Net(#[from] NetError),
    #[error("{message}")]
    Status { status: u16, message: String },
    #[error("The server gave no answer to {0}.")]
    NoAnswer(String),
    #[error("{0}")]
    Server(String),
    #[error("invalid json")]
    Json,
}

/// Tells the server when a request is given up on. To a server, a closed connection alone does not mean that.
struct CancelOnDrop<H: Http + Clone + 'static> {
    http: H,
    /// The cancellation to send. None once there is nothing left to cancel.
    notice: Option<Request>,
}

impl<H: Http + Clone + 'static> CancelOnDrop<H> {
    /// Watches over `request`, which carries `body`. A notification and `initialize` cannot be cancelled.
    fn new(http: &H, request: &Request, body: &Value) -> Self {
        let id = body
            .get("id")
            .filter(|_| body.get("method") != Some(&json!("initialize")));
        let notice = id.map(|id| Request {
            body: Some(stringify(&rpc_body(
                None,
                CANCELLED,
                Some(json!({"requestId": id})),
            ))),
            timeout: CLOSE_TIMEOUT,
            ..request.clone()
        });
        Self {
            http: http.clone(),
            notice,
        }
    }
}

impl<H: Http + Clone + 'static> Drop for CancelOnDrop<H> {
    fn drop(&mut self) {
        let (Some(notice), Ok(runtime)) = (self.notice.take(), Handle::try_current()) else {
            return;
        };
        let http = self.http.clone();
        runtime.spawn(async move {
            if let Err(error) = http.send(notice).await {
                debug!(target: "mcp", reason = %error, "a cancellation did not arrive");
            }
        });
    }
}

/// Answers what a remote server asks of its client while a stream of it is read.
pub struct Replies<H> {
    http: H,
    /// The request that carries an answer, but for its body.
    request: Request,
    free: Arc<Semaphore>,
}

impl<H: Http + Clone + 'static> Replies<H> {
    /// Answers `message` if it is a request, without waiting for the answer to arrive. Needs a running tokio runtime.
    pub fn answer(&self, message: &Value) {
        let Some(reply) = reply_to(message) else {
            return;
        };
        let Ok(place) = Arc::clone(&self.free).try_acquire_owned() else {
            debug!(target: "mcp", "a server asks faster than it is answered");
            return;
        };
        let request = Request {
            body: Some(stringify(&reply)),
            ..self.request.clone()
        };
        let http = self.http.clone();
        tokio::spawn(async move {
            if let Err(error) = http.send(request).await {
                debug!(target: "mcp", reason = %error, "an answer to a server did not arrive");
            }
            drop(place);
        });
    }
}

/// One MCP connection over HTTP: the session it holds and the next request id.
pub struct Transport<H, C> {
    http: H,
    credentials: C,
    url: String,
    session: Option<String>,
    next_id: u64,
    /// The `initialize` parameters, kept to open a new session once the server has ended this one.
    hello: Option<Value>,
    expired: bool,
    tools_changed: Arc<Notify>,
    free_replies: Arc<Semaphore>,
}

impl<H: Http + Clone + 'static, C: Credentials> Transport<H, C> {
    pub fn new(http: H, url: impl Into<String>, credentials: C) -> Self {
        Self {
            http,
            credentials,
            url: url.into(),
            session: None,
            next_id: 1,
            hello: None,
            expired: false,
            tools_changed: Arc::new(Notify::new()),
            free_replies: Arc::new(Semaphore::new(MAX_REPLIES)),
        }
    }

    /// The session the server opened, if it opened one.
    pub fn session_id(&self) -> Option<&str> {
        self.session.as_deref()
    }

    /// Told when the listed tools may be out of date: the server said so, or a new session replaced an ended one.
    pub fn tools_changed(&self) -> Arc<Notify> {
        Arc::clone(&self.tools_changed)
    }

    /// Sends a request and waits for its answer. Only a 404 to a held session is sent again, once and in a new session:
    /// the server refused it unread. After any other failure the request may have run.
    pub async fn send(
        &mut self,
        method: &str,
        params: Option<Value>,
        limit: Duration,
    ) -> Result<Value, TransportError> {
        if method == "initialize" {
            self.hello.clone_from(&params);
        }
        let renewed = self.expired;
        if renewed {
            self.renew(limit).await?;
        }
        match self.exchange(method, params.clone(), limit).await {
            Err(TransportError::Status { status: 404, .. }) if self.expired && !renewed => {
                self.renew(limit).await?;
                self.exchange(method, params, limit).await
            }
            answer => answer,
        }
    }

    /// Opens a new session the way the first one was opened. Until it succeeds, the next request tries again.
    async fn renew(&mut self, limit: Duration) -> Result<(), TransportError> {
        info!(target: "mcp", transport = "http", "session ended by the server, opening a new one");
        self.session = None;
        self.exchange("initialize", self.hello.clone(), limit)
            .await?;
        self.notify("notifications/initialized", Some(json!({})), limit)
            .await?;
        self.expired = false;
        // The new session may offer other tools than the old one did.
        self.tools_changed.notify_one();
        Ok(())
    }

    /// One request and its answer. An error answer becomes an error, and a missing answer is one too.
    async fn exchange(
        &mut self,
        method: &str,
        params: Option<Value>,
        limit: Duration,
    ) -> Result<Value, TransportError> {
        let id = self.next_id;
        self.next_id += 1;

        let answer = match self.post(rpc_body(Some(id), method, params), limit).await? {
            Some(answer) if truthy(Some(&answer)) => answer,
            _ => return Err(TransportError::NoAnswer(method.to_owned())),
        };

        if let Some(error) = answer.get("error").filter(|error| truthy(Some(*error))) {
            let message = match error
                .get("message")
                .filter(|message| truthy(Some(*message)))
            {
                Some(message) => text(Some(message)),
                None => "The server reported an error.".to_owned(),
            };
            return Err(TransportError::Server(message));
        }

        Ok(answer.get("result").cloned().unwrap_or(Value::Null))
    }

    /// Sends a notification. Nothing comes back, so nothing is waited for.
    pub async fn notify(
        &mut self,
        method: &str,
        params: Option<Value>,
        limit: Duration,
    ) -> Result<(), TransportError> {
        self.post(rpc_body(None, method, params), limit).await?;
        Ok(())
    }

    /// The request that opens the stream on which a server may speak without being asked.
    pub async fn listen_request(&self, limit: Duration) -> Request {
        let token = self.credentials.token().await;
        let custom = self.credentials.headers().await.unwrap_or_default();
        let mut headers = post_headers(token.as_deref(), self.session.as_deref(), &custom);
        headers.retain(|(name, _)| !name.eq_ignore_ascii_case("content-type"));
        set_header(&mut headers, "Accept", "text/event-stream");
        Request {
            method: Method::Get,
            url: self.url.clone(),
            headers,
            body: None,
            timeout: limit,
        }
    }

    /// Answers for the server behind `stream`, sent with the same token and session as that request.
    pub fn replies(&self, stream: &Request) -> Replies<H> {
        let mut headers = stream.headers.clone();
        set_header(&mut headers, "Content-Type", "application/json");
        set_header(&mut headers, "Accept", BOTH_KINDS);
        Replies {
            http: self.http.clone(),
            request: Request {
                method: Method::Post,
                url: stream.url.clone(),
                headers,
                body: None,
                timeout: CLOSE_TIMEOUT,
            },
            free: Arc::clone(&self.free_replies),
        }
    }

    /// Says goodbye when a session is held, so the server can free it. A failed goodbye still ends the session here.
    pub async fn close(&mut self) {
        let Some(session) = self.session.clone() else {
            return;
        };

        info!(target: "mcp", transport = "http", "session reset");

        let custom = self.credentials.headers().await.unwrap_or_default();
        let request = Request {
            method: Method::Delete,
            url: self.url.clone(),
            headers: delete_headers(&session, &custom),
            body: None,
            timeout: CLOSE_TIMEOUT,
        };

        if let Err(error) = self.http.send(request).await {
            debug!(target: "mcp", reason = %error, "nothing to do about a goodbye that did not arrive");
        }
        self.session = None;
    }

    async fn post(
        &mut self,
        body: Value,
        limit: Duration,
    ) -> Result<Option<Value>, TransportError> {
        let encoded = stringify(&body);
        let mut attempt = 1;

        loop {
            let token = self.credentials.token().await;
            let custom = self.credentials.headers().await.unwrap_or_default();
            let request = Request {
                method: Method::Post,
                url: self.url.clone(),
                headers: post_headers(token.as_deref(), self.session.as_deref(), &custom),
                body: Some(encoded.clone()),
                timeout: limit,
            };

            let mut cancel = CancelOnDrop::new(&self.http, &request, &body);
            let replies = self.replies(&request);
            let tools_changed = self.tools_changed();
            // Everything before the answer is taken care of at once, as a server may wait for its own answer first.
            let hear = |events: &str| {
                let mut is_answered = false;
                for message in parse_event_stream(events) {
                    if announces_tools(&message) {
                        tools_changed.notify_one();
                    }
                    replies.answer(&message);
                    is_answered |= is_answer_to(&message, &body);
                }
                is_answered
            };
            let outcome = self.http.send_heard(request, &hear).await;
            if !matches!(outcome, Err(NetError::Timeout)) {
                cancel.notice = None;
            }
            let response = outcome?;
            debug!(
                target: "mcp",
                transport = "http",
                status = response.status,
                has_session = self.session.is_some(),
                attempt,
                "http answered"
            );

            // The token expired. One refresh and one retry, and then it is an error like any other rather than a loop.
            if response.status == 401 && attempt == 1 && self.credentials.unauthorized().await {
                info!(target: "mcp", transport = "http", attempt = 2, status = response.status, "reconnect attempt");
                attempt = 2;
                continue;
            }

            return self.read_answer(&body, &response);
        }
    }

    fn read_answer(
        &mut self,
        body: &Value,
        response: &Response,
    ) -> Result<Option<Value>, TransportError> {
        if !response.ok() {
            // With a session, a 404 says the session is over. Without one, the address is wrong.
            if response.status == 404 && self.session.is_some() {
                self.expired = true;
            }
            return Err(TransportError::Status {
                status: response.status,
                message: status_error(response.status, &response.body),
            });
        }

        if let Some(session) = session_from_headers(&response.headers) {
            if self.session.as_deref().is_some_and(|held| held != session) {
                info!(target: "mcp", transport = "http", "session re-initialised");
            }
            self.session = Some(session);
        }

        if response.status == 202 {
            return Ok(None);
        }

        if is_event_stream(response.header("content-type")) {
            return Ok(parse_event_stream(&response.body)
                .into_iter()
                .find(|message| is_answer_to(message, body)));
        }

        if trim(&response.body).is_empty() {
            return Ok(None);
        }

        serde_json::from_str(&response.body)
            .map(Some)
            .map_err(|_| TransportError::Json)
    }
}

/// Whether a response's content type is an event stream.
pub fn is_event_stream(content_type: Option<&str>) -> bool {
    content_type
        .unwrap_or_default()
        .contains("text/event-stream")
}

/// Whether a message from the server says its tools changed.
pub fn announces_tools(message: &Value) -> bool {
    message.get("method").and_then(Value::as_str) == Some(TOOLS_CHANGED)
}

/// Whether `message` answers `request`. The server counts its own requests, so one of those can have the same id.
fn is_answer_to(message: &Value, request: &Value) -> bool {
    let id = request.get("id");
    id.is_some() && message.get("id") == id && message.get("method").is_none()
}

/// The reply to a message from the server when it is a request: a `ping` is answered, and anything else is refused, as
/// this client offers nothing. A notification or an answer gets no reply.
pub fn reply_to(message: &Value) -> Option<Value> {
    let method = message.get("method")?;
    let id = message.get("id").filter(|id| !id.is_null())?;
    let mut reply = json!({"jsonrpc": "2.0", "id": id});
    if method == "ping" {
        reply["result"] = json!({});
    } else {
        reply["error"] = json!({"code": METHOD_NOT_FOUND, "message": "Method not found"});
    }
    Some(reply)
}

/// The JSON-RPC messages in a complete event stream. Lines that are not `data:` lines, and data that is not JSON, are
/// skipped. A final event with no blank line after it is dropped, as the reference drops it.
// TS quirk: readEventStream discards whatever is left in its buffer at the end of the stream.
pub fn parse_event_stream(body: &str) -> Vec<Value> {
    // Some servers put a byte order mark first.
    let events = split_events(body.trim_start_matches('\u{feff}'));
    let complete = &events[..events.len().saturating_sub(1)];

    let mut messages = Vec::new();
    for event in complete {
        for line in event.split('\n') {
            messages.extend(message_of_line(line));
        }
    }
    messages
}

/// The JSON-RPC message one line of an event stream carries, if it is a `data:` line that holds one.
pub fn message_of_line(line: &str) -> Option<Value> {
    serde_json::from_str(trim(line.strip_prefix("data:")?)).ok()
}

/// The session id a response carries: `Mcp-Session-Id`, else `Session-Id`. An empty value is no id.
pub fn session_from_headers(headers: &[(String, String)]) -> Option<String> {
    ["mcp-session-id", "session-id"]
        .into_iter()
        .find_map(|name| {
            headers
                .iter()
                .find(|(key, _)| key.eq_ignore_ascii_case(name))
                .map(|(_, value)| value.clone())
                .filter(|value| !value.is_empty())
        })
}

/// The headers of a message POST: the defaults, then the user's, then the token and session, which always win.
pub fn post_headers(
    token: Option<&str>,
    session: Option<&str>,
    custom: &[(String, String)],
) -> Vec<(String, String)> {
    let mut headers = vec![
        ("Content-Type".to_owned(), "application/json".to_owned()),
        ("Accept".to_owned(), BOTH_KINDS.to_owned()),
        (
            "MCP-Protocol-Version".to_owned(),
            PROTOCOL_VERSION.to_owned(),
        ),
    ];
    for (key, value) in custom {
        set_header(&mut headers, key, value);
    }
    if let Some(token) = token.filter(|token| !token.is_empty()) {
        set_header(&mut headers, "Authorization", &format!("Bearer {token}"));
    }
    if let Some(session) = session.filter(|session| !session.is_empty()) {
        set_header(&mut headers, "Mcp-Session-Id", session);
    }
    headers
}

/// The headers of the goodbye: the session, the protocol version and the user's own. No token is sent.
pub fn delete_headers(session: &str, custom: &[(String, String)]) -> Vec<(String, String)> {
    let mut headers = vec![
        ("Mcp-Session-Id".to_owned(), session.to_owned()),
        (
            "MCP-Protocol-Version".to_owned(),
            PROTOCOL_VERSION.to_owned(),
        ),
    ];
    for (key, value) in custom {
        set_header(&mut headers, key, value);
    }
    headers
}

/// The message for an unhappy status, with the start of the body when there is one.
pub fn status_error(status: u16, detail: &str) -> String {
    if detail.is_empty() {
        format!("The server answered {status}.")
    } else {
        format!(
            "The server answered {status}: {}.",
            utf16_prefix(detail, ERROR_PREFIX)
        )
    }
}

/// A failure message as the log may keep it: the status stays, the start of the body does not. A body can echo a
/// token or a code that no scrubber knows the shape of.
pub fn loggable(message: &str) -> String {
    match message.find("answered ").map(|at| at + "answered ".len()) {
        Some(from) => match message[from..].find(':') {
            Some(colon) => format!("{}.", &message[..from + colon]),
            None => message.to_owned(),
        },
        None => message.to_owned(),
    }
}

/// The JSON-RPC message for a call (with an id) or a notification (without one).
fn rpc_body(id: Option<u64>, method: &str, params: Option<Value>) -> Value {
    let mut body = Map::new();
    body.insert("jsonrpc".to_owned(), json!("2.0"));
    if let Some(id) = id {
        body.insert("id".to_owned(), json!(id));
    }
    body.insert("method".to_owned(), json!(method));
    if let Some(params) = params {
        body.insert("params".to_owned(), params);
    }
    Value::Object(body)
}

/// Sets a header by its exact name, replacing a value already there, as assigning a key on the reference's object does.
fn set_header(headers: &mut Vec<(String, String)>, key: &str, value: &str) {
    match headers.iter_mut().find(|(existing, _)| existing == key) {
        Some(slot) => slot.1 = value.to_owned(),
        None => headers.push((key.to_owned(), value.to_owned())),
    }
}

/// Where the first event that ends at or after `from` is over: behind the blank line, in LF or CRLF.
pub fn event_end(stream: &[u8], from: usize) -> Option<usize> {
    let newlines = (from..stream.len()).filter(|index| stream[*index] == b'\n');
    newlines.into_iter().find_map(|index| {
        let rest = &stream[index + 1..];
        if rest.starts_with(b"\n") {
            Some(index + 2)
        } else {
            rest.starts_with(b"\r\n").then_some(index + 3)
        }
    })
}

/// Splits an event stream the way `split(/\r?\n\r?\n/)` does: a blank line ends an event, in LF or CRLF.
fn split_events(body: &str) -> Vec<&str> {
    let bytes = body.as_bytes();
    let mut events = Vec::new();
    let mut start = 0;
    let mut index = 0;

    while index < bytes.len() {
        if bytes[index] == b'\n' || (bytes[index] == b'\r' && bytes.get(index + 1) == Some(&b'\n'))
        {
            let newline = if bytes[index] == b'\r' {
                index + 1
            } else {
                index
            };
            let after = newline + 1;
            let end = if bytes.get(after) == Some(&b'\r') && bytes.get(after + 1) == Some(&b'\n') {
                Some(after + 2)
            } else if bytes.get(after) == Some(&b'\n') {
                Some(after + 1)
            } else {
                None
            };
            if let Some(end) = end {
                events.push(&body[start..index]);
                start = end;
                index = end;
                continue;
            }
        }
        index += 1;
    }

    events.push(&body[start..]);
    events
}
