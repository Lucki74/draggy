//! The production [`Http`] seam, backed by reqwest. Errors never carry the request URL, so a query cannot reach the log.

use std::net::SocketAddr;
use std::time::Duration;

use draggy_web::policy::{is_private_hostname, is_private_ip};
use draggy_web::proxy::Clients;
use draggy_web::public_net::PublicNet;
use reqwest::ClientBuilder;
use reqwest::redirect::Policy;
use url::Url;

use crate::http::{event_end, is_event_stream};
use crate::net::{Http, MAX_ANSWER_BYTES, Method, NetError, Request, Response};

/// As many redirects as reqwest's default policy follows.
const MAX_REDIRECTS: usize = 10;

/// Which redirects a client follows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Follow {
    /// Those within the first request's origin. reqwest sees to it.
    SameOrigin,
    /// Any, but only a server on the local network may lead to a local address.
    Checked,
    /// Those to public addresses, and the first address has to be one too.
    PublicOnly,
}

/// Sends MCP and registry requests over one shared connection pool.
#[derive(Clone)]
pub struct ReqwestHttp {
    clients: Clients,
    /// Connects to public addresses only.
    guarded: reqwest::Client,
    net: PublicNet,
    follow: Follow,
}

impl ReqwestHttp {
    /// Builds the client. The only failure is the TLS backend refusing to start.
    pub fn new() -> Result<Self, String> {
        Self::build(Follow::Checked, PublicNet::system(), ClientBuilder::new)
    }

    /// A client that follows a redirect only within the first request's origin, so headers sent to one server never
    /// reach another.
    pub fn new_same_origin() -> Result<Self, String> {
        Self::build(Follow::SameOrigin, PublicNet::system(), ClientBuilder::new)
    }

    /// A client for a server on the local network, whose name stays with the local addresses it has now.
    fn pinned(net: PublicNet, host: &str, addresses: &[SocketAddr]) -> Result<Self, String> {
        Self::build(Follow::Checked, net, || {
            ClientBuilder::new().resolve_to_addrs(host, addresses)
        })
    }

    fn build(
        follow: Follow,
        net: PublicNet,
        builder: impl Fn() -> ClientBuilder,
    ) -> Result<Self, String> {
        let settings = |builder: ClientBuilder| {
            draggy_web::tls::platform_roots(builder)
                .connect_timeout(Duration::from_secs(15))
                .user_agent(concat!("Draggy/", env!("CARGO_PKG_VERSION")))
        };
        let failed = |error: reqwest::Error| error.without_url().to_string();
        let policy = || match follow {
            Follow::SameOrigin => same_origin(),
            _ => Policy::none(),
        };
        Ok(Self {
            clients: Clients::new(|| settings(builder().redirect(policy()))).map_err(failed)?,
            guarded: settings(net.guard(builder().redirect(Policy::none())))
                .build()
                .map_err(failed)?,
            net,
            follow,
        })
    }

    /// Sends a request, and again wherever a redirect leads, until an answer is not one. Its body is still unread.
    async fn open(&self, mut request: Request) -> Result<reqwest::Response, NetError> {
        let mut public = self.follow == Follow::PublicOnly;
        for _ in 0..=MAX_REDIRECTS {
            if public && self.net.leads_to_local_network(&request.url).await {
                let reason = "a public server may not lead to an address on the local network";
                return Err(NetError::Failed(reason.to_owned()));
            }
            let client = if public {
                &self.guarded
            } else {
                self.clients.for_url(&request.url)
            };
            let response = build_request(client, &request)
                .send()
                .await
                .map_err(map_error)?;
            if self.follow == Follow::SameOrigin {
                return Ok(response);
            }
            let Some((from, next)) = redirect_of(&request.url, &response) else {
                return Ok(response);
            };
            public = public || !self.is_local_server(&from, &response);
            let status = response.status().as_u16();
            // As browsers do: a 307 or 308 repeats the request, and after the others a POST becomes a GET.
            if status == 303 || (matches!(status, 301 | 302) && request.method == Method::Post) {
                request.method = Method::Get;
                request.body = None;
                let of_body = |name: &str| name.eq_ignore_ascii_case("content-type");
                request.headers.retain(|(name, _)| !of_body(name));
            }
            if !keeps_headers(&from, &next) {
                request.headers.retain(|(name, _)| {
                    let shared = ["accept", "content-type", "mcp-protocol-version"];
                    shared.contains(&name.to_ascii_lowercase().as_str())
                });
            }
            request.url = next.into();
        }
        Err(NetError::Failed("too many redirects".to_owned()))
    }

    /// Whether an answer came from this machine or its local network, by the address it was read from. With a proxy that
    /// is the proxy's own address, so only a server whose address is written as a local one counts.
    fn is_local_server(&self, url: &Url, answer: &reqwest::Response) -> bool {
        if self.net.is_proxied(url) {
            return url.host_str().is_some_and(is_private_hostname);
        }
        let peer = answer.remote_addr();
        peer.is_some_and(|peer| is_private_ip(peer.ip()))
    }
}

fn same_origin() -> Policy {
    Policy::custom(|attempt| {
        let same = attempt
            .previous()
            .first()
            .is_some_and(|first| first.origin() == attempt.url().origin());
        if same && attempt.previous().len() < MAX_REDIRECTS {
            attempt.follow()
        } else {
            attempt.stop()
        }
    })
}

fn build_request(client: &reqwest::Client, request: &Request) -> reqwest::RequestBuilder {
    let method = match request.method {
        Method::Get => reqwest::Method::GET,
        Method::Post => reqwest::Method::POST,
        Method::Delete => reqwest::Method::DELETE,
    };
    let mut builder = client.request(method, &request.url);
    for (name, value) in &request.headers {
        builder = builder.header(name.as_str(), value.as_str());
    }
    match &request.body {
        Some(body) => builder.body(body.clone()),
        None => builder,
    }
}

/// Where a redirect comes from and leads to, or `None` when the answer is not one.
fn redirect_of(from: &str, answer: &reqwest::Response) -> Option<(Url, Url)> {
    if !matches!(answer.status().as_u16(), 301 | 302 | 303 | 307 | 308) {
        return None;
    }
    let location = answer.headers().get(reqwest::header::LOCATION)?;
    let from = Url::parse(from).ok()?;
    let next = from.join(location.to_str().ok()?).ok()?;
    Some((from, next))
}

/// Whether a redirect may take the token, the keys and the session along: within one origin, or from `http` to the
/// `https` of the same host.
fn keeps_headers(from: &Url, next: &Url) -> bool {
    let upgraded = from.scheme() == "http" && from.port().is_none() && next.scheme() == "https";
    from.origin() == next.origin()
        || (upgraded && next.port().is_none() && from.host() == next.host())
}

impl Http for ReqwestHttp {
    async fn send(&self, request: Request) -> Result<Response, NetError> {
        self.send_heard(request, &|_| false).await
    }

    async fn send_heard(
        &self,
        request: Request,
        heard: &(dyn Fn(&str) -> bool + Send + Sync),
    ) -> Result<Response, NetError> {
        let limit = request.timeout;
        let answer = async {
            let response = self.open(request).await?;
            let mut answer = head_of(&response);
            let is_stream = answer.ok() && is_event_stream(answer.header("content-type"));
            answer.body = body_of(response, is_stream.then_some(heard)).await?;
            Ok(answer)
        };
        tokio::time::timeout(limit, answer)
            .await
            .map_err(|_| NetError::Timeout)?
    }

    /// A server on the local network may name local addresses. That is decided once, and the server's name then stays
    /// with the local addresses it had, so answering differently later gains a public server nothing.
    async fn for_sign_in(&self, server: &str) -> Result<Option<Self>, String> {
        let url = Url::parse(server).map_err(|error| error.to_string())?;
        let host = url.host_str().unwrap_or_default();
        if is_private_hostname(host) {
            return Ok(None);
        }
        // Read again, because the new client takes the proxies that are set now.
        let net = PublicNet::system();
        let local = net.direct_local_addresses(&url).await;
        if local.is_empty() {
            return Self::build(Follow::PublicOnly, net, ClientBuilder::new).map(Some);
        }
        Self::pinned(net, host, &local).map(Some)
    }

    async fn listen(
        &self,
        request: Request,
        heard: &(dyn Fn(&str) + Send + Sync),
    ) -> Result<Response, NetError> {
        let limit = request.timeout;
        let mut response = tokio::time::timeout(limit, self.open(request))
            .await
            .map_err(|_| NetError::Timeout)??;
        let answer = head_of(&response);
        if answer.ok() && is_event_stream(answer.header("content-type")) {
            while let Some(chunk) = response.chunk().await.map_err(map_error)? {
                heard(&String::from_utf8_lossy(&chunk));
            }
        }
        Ok(answer)
    }
}

/// The status and headers of a response, with no body yet.
fn head_of(response: &reqwest::Response) -> Response {
    Response {
        status: response.status().as_u16(),
        headers: response
            .headers()
            .iter()
            .filter_map(|(name, value)| {
                Some((name.as_str().to_owned(), value.to_str().ok()?.to_owned()))
            })
            .collect(),
        body: String::new(),
    }
}

/// The body as text. Reading stops as soon as it is larger than an answer may be, or `heard` has what it waited for in
/// an event stream.
async fn body_of(
    mut response: reqwest::Response,
    heard: Option<&(dyn Fn(&str) -> bool + Send + Sync)>,
) -> Result<String, NetError> {
    let announced = response.content_length().unwrap_or(0);
    if announced > MAX_ANSWER_BYTES as u64 {
        return Err(NetError::TooLarge);
    }
    let mut body = Vec::new();
    // Where the event that is still arriving begins, and up to where its end was looked for.
    let (mut event, mut searched) = (0, 0);
    'reading: while let Some(chunk) = response.chunk().await.map_err(map_error)? {
        if body.len() + chunk.len() > MAX_ANSWER_BYTES {
            return Err(NetError::TooLarge);
        }
        body.extend_from_slice(&chunk);
        let Some(heard) = heard else { continue };
        while let Some(end) = event_end(&body, searched) {
            let is_done = heard(&String::from_utf8_lossy(&body[event..end]));
            (event, searched) = (end, end);
            if is_done {
                body.truncate(end);
                break 'reading;
            }
        }
        // The blank line that ends an event may be split between two chunks.
        searched = event.max(body.len().saturating_sub(3));
    }
    // Some servers put a byte order mark first, and JSON does not allow one.
    if body.starts_with("\u{feff}".as_bytes()) {
        body.drain(..3);
    }
    Ok(String::from_utf8(body)
        .unwrap_or_else(|error| String::from_utf8_lossy(error.as_bytes()).into_owned()))
}

fn map_error(error: reqwest::Error) -> NetError {
    if error.is_timeout() {
        NetError::Timeout
    } else if error.is_connect() {
        no_connection(&error)
    } else {
        NetError::Failed(error.without_url().to_string())
    }
}

/// Why there was no connection. Only the texts of the causes tell a wrong name and a bad certificate apart.
fn no_connection(error: &reqwest::Error) -> NetError {
    let causes = std::iter::successors(std::error::Error::source(error), |cause| cause.source());
    for cause in causes {
        let refused = cause
            .downcast_ref::<std::io::Error>()
            .is_some_and(|error| error.kind() == std::io::ErrorKind::ConnectionRefused);
        let text = cause.to_string();
        if refused {
            return NetError::Refused;
        } else if text.starts_with("dns error") {
            return NetError::NotFound;
        } else if text.contains("invalid peer certificate") {
            return NetError::Certificate;
        }
    }
    NetError::Unreachable
}

#[cfg(test)]
mod tests {
    use super::*;
    use hyper_util::client::proxy::matcher::Matcher;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::{TcpListener, TcpStream};

    /// Reads one request to the end of its body and gives it back in lower case. Closing a connection with bytes unread
    /// resets it, and the client can then lose the answer.
    async fn read_request(socket: &mut TcpStream) -> String {
        let mut request = Vec::new();
        loop {
            let read = socket.read_buf(&mut request).await.expect("a request");
            let text = String::from_utf8_lossy(&request).to_ascii_lowercase();
            let (head, body) = text.split_once("\r\n\r\n").unwrap_or_default();
            let mut headers = head.lines();
            let length = headers.find_map(|line| line.strip_prefix("content-length:"));
            let length = length.map_or(0, |length| length.trim().parse().expect("a length"));
            if read == 0 || (!head.is_empty() && body.len() >= length) {
                return text;
            }
        }
    }

    /// Serves one canned response on a loopback port and returns the port.
    async fn serve_once(reply: &'static str) -> u16 {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let port = listener.local_addr().expect("addr").port();
        tokio::spawn(async move {
            if let Ok((mut socket, _)) = listener.accept().await {
                read_request(&mut socket).await;
                let _ = socket.write_all(reply.as_bytes()).await;
            }
        });
        port
    }

    fn get(url: String) -> Request {
        Request {
            method: Method::Get,
            url,
            headers: vec![("accept".to_owned(), "text/plain".to_owned())],
            body: None,
            timeout: Duration::from_secs(5),
        }
    }

    #[tokio::test]
    async fn returns_status_headers_and_body() {
        let port = serve_once("HTTP/1.1 201 Created\r\nX-Probe: yes\r\nContent-Length: 5\r\nConnection: close\r\n\r\n\u{feff}ok")
            .await;
        let http = ReqwestHttp::new().expect("client");
        let response = http
            .send(get(format!("http://127.0.0.1:{port}/x")))
            .await
            .expect("response");
        assert_eq!(response.status, 201);
        assert!(response.ok());
        assert_eq!(response.header("x-probe"), Some("yes"));
        assert_eq!(response.body, "ok");
    }

    #[tokio::test]
    async fn says_why_there_was_no_connection() {
        let free = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let port = free.local_addr().expect("addr").port();
        drop(free);
        let http = ReqwestHttp::new().expect("client");
        for (url, expected) in [
            (format!("http://127.0.0.1:{port}/x"), NetError::Refused),
            ("http://tools.invalid/x".to_owned(), NetError::NotFound),
        ] {
            assert_eq!(http.send(get(url)).await, Err(expected));
        }
    }

    /// Asks a server that sends `size` bytes, with or without saying how many beforehand.
    async fn ask_for(size: usize, announced: bool) -> Result<Response, NetError> {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let port = listener.local_addr().expect("addr").port();
        tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.expect("a client");
            let mut buffer = [0_u8; 4096];
            let _ = socket.read(&mut buffer).await;
            let length = if announced {
                format!("Content-Length: {size}\r\n")
            } else {
                String::new()
            };
            let head = format!("HTTP/1.1 200 OK\r\n{length}Connection: close\r\n\r\n");
            let _ = socket.write_all(head.as_bytes()).await;
            let _ = socket.write_all(&vec![b'a'; size]).await;
        });
        let http = ReqwestHttp::new().expect("client");
        http.send(get(format!("http://127.0.0.1:{port}/"))).await
    }

    #[tokio::test]
    async fn an_answer_is_read_up_to_the_limit_and_no_further() {
        for announced in [true, false] {
            let full = ask_for(MAX_ANSWER_BYTES, announced).await.expect("read");
            assert_eq!(full.body.len(), MAX_ANSWER_BYTES);
            let over = ask_for(MAX_ANSWER_BYTES + 1, announced).await;
            assert_eq!(over, Err(NetError::TooLarge));
        }
    }

    #[tokio::test]
    async fn a_stream_is_heard_as_it_comes_and_other_answers_are_not() {
        let http = ReqwestHttp::new().expect("client");
        let heard = std::sync::Mutex::new(String::new());
        let hear = |text: &str| heard.lock().expect("lock").push_str(text);

        let port = serve_once("HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\ndata: {}\n\n")
            .await;
        let request = get(format!("http://127.0.0.1:{port}/mcp"));
        let answer = http.listen(request, &hear).await.expect("stream");
        assert_eq!(answer.status, 200);
        assert_eq!(*heard.lock().expect("lock"), "data: {}\n\n");

        let port = serve_once("HTTP/1.1 405 Method Not Allowed\r\nContent-Type: text/event-stream\r\nContent-Length: 2\r\nConnection: close\r\n\r\nno")
            .await;
        let request = get(format!("http://127.0.0.1:{port}/mcp"));
        let answer = http.listen(request, &hear).await.expect("answer");
        assert_eq!(answer.status, 405);
        assert_eq!(*heard.lock().expect("lock"), "data: {}\n\n");
    }

    const STREAM_HEAD: &str = "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\n\r\n";

    /// Answers a call on a stream that stays open, and before that asks its client something with the id of the call. The
    /// answer is sent once the client's reply has arrived, in two pieces that split the blank line.
    async fn asking_server(listener: TcpListener) -> String {
        let (mut call, _) = listener.accept().await.expect("a call");
        read_request(&mut call).await;
        let changed = r#"data: {"jsonrpc":"2.0","method":"notifications/tools/list_changed"}"#;
        let ping = r#"data: {"jsonrpc":"2.0","id":1,"method":"ping"}"#;
        let before = format!("{STREAM_HEAD}: hello\n\n{changed}\r\n\r\n{ping}\n\n");
        call.write_all(before.as_bytes()).await.expect("sent");

        let (mut reply, _) = listener.accept().await.expect("a reply");
        let replied = read_request(&mut reply).await;
        let accepted = b"HTTP/1.1 202 Accepted\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
        reply.write_all(accepted).await.expect("sent");

        let answer = "data: {\"jsonrpc\":\"2.0\",\"id\":1,\"result\":{\"caf\u{e9}\":true}}\r\n";
        call.write_all(answer.as_bytes()).await.expect("sent");
        tokio::time::sleep(Duration::from_millis(50)).await;
        call.write_all(b"\r\n").await.expect("sent");
        // Held open until the client lets go.
        let _ = call.read(&mut [0_u8; 16]).await;
        replied
    }

    #[tokio::test]
    async fn a_call_ends_with_its_answer_though_the_stream_stays_open() {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let port = listener.local_addr().expect("addr").port();
        let server = tokio::spawn(asking_server(listener));
        let http = ReqwestHttp::new().expect("client");
        let url = format!("http://127.0.0.1:{port}/mcp");
        let mut transport = crate::http::Transport::new(http, url, crate::http::NoCredentials);

        let answer = transport
            .send("tools/call", None, Duration::from_secs(10))
            .await
            .expect("an answer");

        assert_eq!(answer, serde_json::json!({"caf\u{e9}": true}));
        let replied = server.await.expect("the server");
        assert!(
            replied.ends_with(r#"{"jsonrpc":"2.0","id":1,"result":{}}"#),
            "{replied}"
        );
        assert!(
            replied.contains("content-type: application/json"),
            "{replied}"
        );
        let heard = transport.tools_changed();
        let heard = tokio::time::timeout(Duration::from_secs(1), heard.notified()).await;
        assert!(heard.is_ok(), "the notification before the answer was lost");
    }

    #[tokio::test]
    async fn a_stream_without_the_answer_is_read_up_to_the_limit() {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let port = listener.local_addr().expect("addr").port();
        tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.expect("a client");
            read_request(&mut socket).await;
            let _ = socket.write_all(STREAM_HEAD.as_bytes()).await;
            let event = format!("data: \"{}\"\n\n", "a".repeat(1024 * 1024));
            while socket.write_all(event.as_bytes()).await.is_ok() {}
        });
        let http = ReqwestHttp::new().expect("client");
        let heard = std::sync::atomic::AtomicUsize::new(0);
        let hear = |events: &str| {
            heard.fetch_add(events.len(), std::sync::atomic::Ordering::Relaxed);
            false
        };
        let request = Request {
            timeout: Duration::from_secs(30),
            ..get(format!("http://127.0.0.1:{port}/mcp"))
        };
        let answer = http.send_heard(request, &hear).await;
        assert_eq!(answer, Err(NetError::TooLarge));
        let heard = heard.into_inner();
        assert!(heard > MAX_ANSWER_BYTES - 2 * 1024 * 1024 && heard <= MAX_ANSWER_BYTES);
    }

    #[tokio::test]
    async fn a_same_origin_client_stops_at_a_redirect_to_another_origin() {
        let elsewhere = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let other = elsewhere.local_addr().expect("addr").port();
        let reached = tokio::spawn(async move { elsewhere.accept().await.is_ok() });
        let reply: &'static str = Box::leak(
            format!("HTTP/1.1 302 Found\r\nLocation: http://127.0.0.1:{other}/mcp\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
                .into_boxed_str(),
        );
        let port = serve_once(reply).await;

        let http = ReqwestHttp::new_same_origin().expect("client");
        let response = http
            .send(get(format!("http://127.0.0.1:{port}/mcp")))
            .await
            .expect("response");

        assert_eq!(response.status, 302);
        tokio::time::sleep(Duration::from_millis(200)).await;
        assert!(!reached.is_finished(), "the other origin was contacted");
        reached.abort();
    }

    #[tokio::test]
    async fn a_broken_connection_is_a_failure_without_the_url() {
        let port = serve_once("").await;
        let http = ReqwestHttp::new().expect("client");
        let error = http
            .send(get(format!("http://127.0.0.1:{port}/secret-token")))
            .await
            .expect_err("no answer");
        match error {
            NetError::Failed(text) => assert!(!text.contains("secret-token")),
            other => panic!("expected a failure, not {other}"),
        }
    }

    /// A listener that must stay unreached, and a check that it did.
    async fn untouched() -> (u16, tokio::task::JoinHandle<bool>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let port = listener.local_addr().expect("addr").port();
        (
            port,
            tokio::spawn(async move { listener.accept().await.is_ok() }),
        )
    }

    /// The sign-in client for a public server. The server's name leads to a loopback port here, which only a test can set.
    fn public_server(port: u16) -> ReqwestHttp {
        let address = SocketAddr::from(([127, 0, 0, 1], port));
        ReqwestHttp::build(Follow::PublicOnly, PublicNet::default(), || {
            ClientBuilder::new().resolve("server.invalid", address)
        })
        .expect("client")
    }

    fn json_answer(body: &str) -> &'static str {
        let length = body.len();
        format!("HTTP/1.1 200 OK\r\nContent-Length: {length}\r\nConnection: close\r\n\r\n{body}")
            .leak()
    }

    #[tokio::test]
    async fn a_public_server_cannot_send_a_sign_in_to_the_local_network() {
        let (local, reached) = untouched().await;
        let named = format!(r#"{{"authorization_servers":["http://127.0.0.1:{local}"]}}"#);
        let port = serve_once(json_answer(&named)).await;

        let found = crate::oauth::discover(
            &public_server(port),
            &format!("http://server.invalid:{port}/mcp"),
        )
        .await
        .expect("metadata");

        assert_eq!(found.issuer, format!("http://127.0.0.1:{local}"));
        tokio::time::sleep(Duration::from_millis(200)).await;
        assert!(!reached.is_finished(), "the local address was contacted");
        reached.abort();
    }

    #[tokio::test]
    async fn a_public_server_cannot_redirect_a_sign_in_to_the_local_network() {
        let (local, reached) = untouched().await;
        let reply = format!(
            "HTTP/1.1 307 Temporary Redirect\r\nLocation: http://127.0.0.1:{local}/\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
        );
        let port = serve_once(reply.leak()).await;

        let answer = public_server(port)
            .send(get(format!("http://server.invalid:{port}/token")))
            .await;

        assert!(matches!(answer, Err(NetError::Failed(_))), "{answer:?}");
        assert!(!reached.is_finished(), "the local address was contacted");
        reached.abort();
    }

    #[tokio::test]
    async fn a_sign_in_follows_a_redirect_within_a_public_server() {
        let last = serve_once(json_answer("{}")).await;
        let reply = format!(
            "HTTP/1.1 302 Found\r\nLocation: http://server.invalid:{last}/here\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
        );
        let first = serve_once(reply.leak()).await;

        let answer = public_server(first)
            .send(get(format!("http://server.invalid:{first}/there")))
            .await
            .expect("answer");

        assert_eq!((answer.status, answer.body.as_str()), (200, "{}"));
    }

    #[tokio::test]
    async fn a_local_server_may_name_a_local_sign_in() {
        let metadata =
            serve_once(json_answer(r#"{"token_endpoint":"http://127.0.0.1/here"}"#)).await;
        let named = format!(r#"{{"authorization_servers":["http://127.0.0.1:{metadata}"]}}"#);
        let port = serve_once(json_answer(&named)).await;
        let address = SocketAddr::from(([127, 0, 0, 1], 0));
        let http =
            ReqwestHttp::pinned(PublicNet::default(), "mcp.invalid", &[address]).expect("client");

        let found = crate::oauth::discover(&http, &format!("http://mcp.invalid:{port}/mcp"))
            .await
            .expect("metadata");

        assert_eq!(found.token_endpoint, "http://127.0.0.1/here");
    }

    #[tokio::test]
    async fn only_a_server_on_the_local_network_may_name_local_addresses() {
        let http = ReqwestHttp::new().expect("client");
        for server in ["http://localhost:3000/mcp", "http://192.168.1.20/mcp"] {
            assert!(http.for_sign_in(server).await.expect("client").is_none());
        }
        for server in ["https://server.invalid/mcp", "https://93.184.216.34/mcp"] {
            let chosen = http.for_sign_in(server).await.expect("client");
            assert!(
                chosen.is_some_and(|http| http.follow == Follow::PublicOnly),
                "{server}"
            );
        }
    }

    /// Serves one canned response, and gives back the request it got.
    async fn serve_and_hear(reply: &'static str) -> (u16, tokio::task::JoinHandle<String>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let port = listener.local_addr().expect("addr").port();
        let heard = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.expect("a request");
            let request = read_request(&mut socket).await;
            let _ = socket.write_all(reply.as_bytes()).await;
            request
        });
        (port, heard)
    }

    fn redirect_to(url: &str) -> &'static str {
        format!("HTTP/1.1 307 Temporary Redirect\r\nLocation: {url}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").leak()
    }

    fn tool_call(url: String) -> Request {
        let secret = |name: &str| (name.to_owned(), "secret".to_owned());
        Request {
            method: Method::Post,
            url,
            headers: vec![
                ("Accept".to_owned(), "application/json".to_owned()),
                secret("Authorization"),
                secret("x-api-key"),
                secret("X-Own"),
                secret("Mcp-Session-Id"),
            ],
            body: Some("the-call".to_owned()),
            timeout: Duration::from_secs(5),
        }
    }

    #[tokio::test]
    async fn a_public_server_cannot_redirect_a_call_or_a_stream_to_the_local_network() {
        for streams in [false, true] {
            let (local, reached) = untouched().await;
            let port = serve_once(redirect_to(&format!("http://127.0.0.1:{local}/"))).await;
            // The answer comes from this machine, but only because the user's proxy runs here.
            let proxy = format!("http://127.0.0.1:{port}");
            let net = PublicNet::behind(Matcher::builder().http(proxy.as_str()).build());
            let http = ReqwestHttp::build(Follow::Checked, net, || {
                let direct = reqwest::NoProxy::from_string("127.0.0.1");
                let proxy = reqwest::Proxy::http(&proxy).expect("a proxy");
                ClientBuilder::new().proxy(proxy.no_proxy(direct))
            })
            .expect("client");
            let request = tool_call("http://server.invalid/mcp".to_owned());

            let answer = if streams {
                http.listen(request, &|_| {}).await
            } else {
                http.send(request).await
            };

            assert!(matches!(answer, Err(NetError::Failed(_))), "{answer:?}");
            tokio::time::sleep(Duration::from_millis(100)).await;
            assert!(!reached.is_finished(), "the local address was contacted");
            reached.abort();
        }
    }

    #[tokio::test]
    async fn a_server_on_this_computer_is_reached_without_the_proxy_and_a_named_one_through_it() {
        let (proxy, heard) = serve_and_hear(json_answer("{}")).await;
        let proxy = format!("http://127.0.0.1:{proxy}");
        for follow in [Follow::Checked, Follow::SameOrigin] {
            let http = ReqwestHttp::build(follow, PublicNet::default(), || {
                ClientBuilder::new().proxy(reqwest::Proxy::all(&proxy).expect("a proxy"))
            })
            .expect("client");
            for host in ["127.0.0.1", "localhost"] {
                let port = serve_once(json_answer("direct")).await;
                let request = get(format!("http://{host}:{port}/mcp"));
                assert_eq!(http.send(request).await.expect("answer").body, "direct");
            }
            if follow == Follow::SameOrigin {
                let named = get("http://server.invalid/mcp".to_owned());
                assert_eq!(http.send(named).await.expect("answer").body, "{}");
            }
        }
        let heard = heard.await.expect("a request");
        assert!(
            heard.starts_with("get http://server.invalid/mcp"),
            "{heard}"
        );
    }

    #[tokio::test]
    async fn a_local_server_may_redirect_a_call_locally_and_only_its_own_origin_gets_the_keys() {
        let (other, heard) = serve_and_hear(json_answer("{}")).await;
        let port = serve_once(redirect_to(&format!("http://127.0.0.1:{other}/mcp"))).await;
        let http = ReqwestHttp::new().expect("client");

        let answer = http
            .send(tool_call(format!("http://127.0.0.1:{port}/mcp")))
            .await
            .expect("answer");

        assert_eq!((answer.status, answer.body.as_str()), (200, "{}"));
        let heard = heard.await.expect("a request");
        assert!(heard.starts_with("post /mcp"), "{heard}");
        assert!(heard.contains("the-call") && heard.contains("accept: application/json"));
        assert!(!heard.contains("secret"), "{heard}");
    }

    #[tokio::test]
    async fn a_post_that_a_redirect_turns_into_a_get_leaves_its_body_behind() {
        let (last, heard) = serve_and_hear(json_answer("{}")).await;
        let reply = redirect_to(&format!("http://127.0.0.1:{last}/mcp"));
        let port = serve_once(reply.replace("307 Temporary Redirect", "302 Found").leak()).await;
        let mut request = tool_call(format!("http://127.0.0.1:{port}/mcp"));
        let kind = ("Content-Type".to_owned(), "application/json".to_owned());
        request.headers.push(kind);

        let http = ReqwestHttp::new().expect("client");
        http.send(request).await.expect("answer");

        let heard = heard.await.expect("a request");
        assert!(heard.starts_with("get /mcp"), "{heard}");
        assert!(!heard.contains("content-type") && !heard.contains("the-call"));
        assert!(heard.contains("accept: application/json"), "{heard}");
    }

    #[test]
    fn keys_stay_with_the_origin_and_its_https() {
        for (from, next, kept) in [
            ("http://a.example/mcp", "http://a.example/mcp/", true),
            ("http://a.example/mcp", "https://a.example/mcp", true),
            ("https://a.example/mcp", "http://a.example/mcp", false),
            ("https://a.example/mcp", "https://b.example/mcp", false),
            ("http://a.example:8080/", "https://a.example/", false),
            ("https://a.example/", "https://a.example:8443/", false),
        ] {
            let url = |text: &str| Url::parse(text).expect("a URL");
            assert_eq!(keeps_headers(&url(from), &url(next)), kept, "{from} {next}");
        }
    }
}
