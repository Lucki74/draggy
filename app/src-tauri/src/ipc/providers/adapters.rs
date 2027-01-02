//! The app's side of the providers crate: its kv store, keystore and network. The keystore keeps one key per
//! owner under the field `apiKey`, as the search keys do; a key never reaches a log or a reply.

use std::collections::BTreeMap;
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use draggy_diagnostics::Diagnostics;
use draggy_providers::http::{
    ByteStream, HttpClient, HttpHead, HttpRequest, HttpResponse, Method, TransportError,
};
use draggy_providers::registry::{Keystore, KvStore, Unread};
use draggy_storage::{Storage, StorageError};
use draggy_web::proxy::Clients;
use futures_util::stream::{self, StreamExt};
use reqwest::header::{HeaderMap, HeaderName, HeaderValue};
use serde_json::json;
use tauri::AppHandle;

use crate::ipc::aside::PROVIDERS;
use crate::ipc::web::keys::{forget, save_under, with_store};

const FIELD: &str = "apiKey";
/// The most requests of one batch under way together.
const AT_ONCE: usize = 8;

/// The registry's records, kept under one kv key. Without an open database nothing is known about them.
pub struct AppKv {
    pub storage: Option<Arc<Storage>>,
    pub diag: Option<Arc<Diagnostics>>,
}

impl AppKv {
    fn warn(&self, message: &str, error: &StorageError) {
        if let Some(diag) = &self.diag {
            let data = json!({ "error": error.to_string() });
            diag.warn("providers.kv", message, Some(data));
        }
    }
}

impl KvStore for AppKv {
    fn get(&self, key: &str) -> Result<Option<String>, Unread> {
        let storage = self.storage.as_ref().ok_or(Unread)?;
        let read = if key == PROVIDERS.key {
            PROVIDERS.read(storage)
        } else {
            storage.get_value(key)
        };
        read.map_err(|error| {
            self.warn("provider records not read", &error);
            Unread
        })
    }

    fn set(&mut self, key: &str, value: &str) -> bool {
        let Some(storage) = &self.storage else {
            return false;
        };
        let saved = storage.set_value(key, value);
        if let Err(error) = &saved {
            self.warn("provider records not saved", error);
        }
        saved.is_ok()
    }
}

/// The keys of the providers, one owner each, in the same keystore the search keys use.
pub struct AppKeys {
    pub app: AppHandle,
}

impl Keystore for AppKeys {
    /// Also false while the saved keys cannot be read, so a new key never takes the place of one that was not seen.
    fn available(&self) -> bool {
        with_store(&self.app, |store| store.read().is_ok()).unwrap_or(false)
    }

    fn get(&self, owner: &str) -> Option<String> {
        with_store(&self.app, |store| store.get(owner, FIELD))
            .flatten()
            .filter(|key| !key.is_empty())
    }

    fn set(&mut self, owner: &str, key: Option<&str>) -> bool {
        // An empty value removes the field, which is how the keystore forgets a key.
        save_under(&self.app, owner, |store| {
            store.set(owner, FIELD, key.unwrap_or("")).is_ok()
        })
    }

    fn remove(&mut self, owner: &str) -> bool {
        forget(&self.app, owner)
    }
}

/// Sends provider requests with reqwest. Redirects are not followed, so a key never leaves the host it was sent to.
/// Callers run it off the async runtime, since `send` blocks on the request.
pub struct AppHttp;

/// How long opening a connection may take, from the name lookup to the end of the TLS handshake.
const CONNECT_LIMIT: Duration = Duration::from_secs(30);

fn client(url: &str) -> &'static reqwest::Client {
    static CLIENTS: OnceLock<Clients> = OnceLock::new();
    let clients = CLIENTS.get_or_init(|| {
        Clients::new(|| {
            draggy_web::tls::platform_roots(reqwest::Client::builder())
                .redirect(reqwest::redirect::Policy::none())
                .connect_timeout(CONNECT_LIMIT)
        })
        .unwrap_or_default()
    });
    clients.for_url(url)
}

impl HttpClient for AppHttp {
    fn send(&self, request: &HttpRequest) -> Result<HttpResponse, TransportError> {
        tauri::async_runtime::block_on(send_async(request.clone()))
    }

    fn send_all(&self, requests: Vec<HttpRequest>) -> Vec<Result<HttpResponse, TransportError>> {
        let answers = stream::iter(requests).map(send_async).buffered(AT_ONCE);
        tauri::async_runtime::block_on(answers.collect())
    }

    /// Returns once the head is in; the body is read chunk by chunk as it arrives.
    fn open(
        &self,
        request: &HttpRequest,
    ) -> Result<(HttpHead, Box<dyn ByteStream>), TransportError> {
        GatewayHttp(Arc::new(|| false)).open(request)
    }
}

/// Whether the reader of a reply has gone, so the request can stop.
pub type Gone = Arc<dyn Fn() -> bool + Send + Sync>;

/// How often a request waiting on the network checks for a reader that has gone.
const GONE_POLL: Duration = Duration::from_millis(200);

/// `AppHttp` for the chat gateway. Once the reader has gone the response is dropped, which closes the socket, so a
/// local engine stops a prefill nobody will read instead of holding its one slot.
pub struct GatewayHttp(pub Gone);

impl HttpClient for GatewayHttp {
    fn send(&self, request: &HttpRequest) -> Result<HttpResponse, TransportError> {
        tauri::async_runtime::block_on(until_gone(&self.0, send_async(request.clone())))
    }

    fn open(
        &self,
        request: &HttpRequest,
    ) -> Result<(HttpHead, Box<dyn ByteStream>), TransportError> {
        let start = unless_silent(request.silence_ms, start_async(request.clone()));
        let response = tauri::async_runtime::block_on(until_gone(&self.0, start))?;
        let head = HttpHead {
            status: response.status().as_u16(),
            headers: response_headers(response.headers()),
        };
        let body = Streamed {
            response: Some(response),
            gone: Arc::clone(&self.0),
            silence_ms: request.silence_ms,
        };
        Ok((head, Box::new(body)))
    }
}

/// Runs `work` until it ends or the reader has gone.
async fn until_gone<T>(
    gone: &Gone,
    work: impl std::future::Future<Output = Result<T, TransportError>>,
) -> Result<T, TransportError> {
    let watch = async {
        while !gone() {
            tokio::time::sleep(GONE_POLL).await;
        }
    };
    tokio::select! {
        result = work => result,
        () = watch => Err(refused("The reader has gone.")),
    }
}

/// Runs `work`, one wait for the server, and gives up once the server has sent nothing for `limit_ms`.
async fn unless_silent<T>(
    limit_ms: Option<u64>,
    work: impl std::future::Future<Output = Result<T, TransportError>>,
) -> Result<T, TransportError> {
    let Some(limit_ms) = limit_ms else {
        return work.await;
    };
    tokio::time::timeout(Duration::from_millis(limit_ms), work)
        .await
        .unwrap_or_else(|_| Err(TransportError::silent(limit_ms)))
}

/// A streamed body. Cancelling, or a reader that has gone, drops the response, which closes the upstream connection.
struct Streamed {
    response: Option<reqwest::Response>,
    gone: Gone,
    silence_ms: Option<u64>,
}

impl ByteStream for Streamed {
    fn next_chunk(&mut self) -> Result<Option<Vec<u8>>, TransportError> {
        let Some(response) = self.response.as_mut() else {
            return Ok(None);
        };
        let chunk = async { response.chunk().await.map_err(transport_error) };
        let chunk = unless_silent(self.silence_ms, chunk);
        let next = tauri::async_runtime::block_on(until_gone(&self.gone, chunk));
        if !matches!(next, Ok(Some(_))) {
            self.response = None;
        }
        next.map(|bytes| bytes.map(|bytes| bytes.to_vec()))
    }

    fn cancel(&mut self) {
        self.response = None;
    }
}

async fn send_async(request: HttpRequest) -> Result<HttpResponse, TransportError> {
    let response = start_async(request).await?;
    let status = response.status().as_u16();
    let headers = response_headers(response.headers());
    let body = response.text().await.map_err(transport_error)?;
    Ok(HttpResponse {
        status,
        headers,
        body,
    })
}

async fn start_async(request: HttpRequest) -> Result<reqwest::Response, TransportError> {
    let method = match request.method {
        Method::Get => reqwest::Method::GET,
        Method::Post => reqwest::Method::POST,
    };
    let mut builder = client(&request.url)
        .request(method, &request.url)
        .headers(header_map(&request.headers)?);
    if let Some(body) = request.body {
        builder = builder.body(body);
    }
    if let Some(ms) = request.timeout_ms {
        builder = builder.timeout(Duration::from_millis(ms));
    }
    builder.send().await.map_err(transport_error)
}

/// Turns the request's headers into a map. A bad name or value is refused without echoing it.
fn header_map(headers: &BTreeMap<String, String>) -> Result<HeaderMap, TransportError> {
    let mut map = HeaderMap::new();
    for (name, value) in headers {
        let name =
            HeaderName::from_bytes(name.as_bytes()).map_err(|_| refused("invalid header name"))?;
        let value = HeaderValue::from_str(value).map_err(|_| refused("invalid header value"))?;
        map.insert(name, value);
    }
    Ok(map)
}

fn response_headers(headers: &reqwest::header::HeaderMap) -> BTreeMap<String, String> {
    headers
        .iter()
        .map(|(name, value)| {
            (
                name.as_str().to_ascii_lowercase(),
                value.to_str().unwrap_or_default().to_owned(),
            )
        })
        .collect()
}

/// A failure's text names the kind of failure only; the URL is left out since a provider may carry a key in it.
fn transport_error(error: reqwest::Error) -> TransportError {
    let message = if error.is_timeout() {
        "The request timed out."
    } else if error.is_connect() {
        "Could not connect to the provider."
    } else {
        "The request failed."
    };
    TransportError {
        message: message.to_owned(),
        cause_message: None,
        code: None,
    }
}

fn refused(message: &str) -> TransportError {
    TransportError {
        message: message.to_owned(),
        cause_message: None,
        code: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use draggy_providers::catalog::Catalog;
    use draggy_providers::registry::{AddArgs, LIST_UNREAD, Registry};

    #[test]
    fn accepts_plain_headers_and_refuses_bad_names() {
        let mut ok = BTreeMap::new();
        ok.insert("Authorization".to_owned(), "Bearer abc".to_owned());
        assert!(header_map(&ok).is_ok());

        let mut bad = BTreeMap::new();
        bad.insert("bad name".to_owned(), "x".to_owned());
        let error = header_map(&bad).expect_err("refused");
        assert_eq!(error.message, "invalid header name");
        assert!(!error.message.contains("bad name"));
    }

    #[test]
    fn refuses_a_value_with_a_line_break() {
        let mut bad = BTreeMap::new();
        bad.insert("x-key".to_owned(), "a\nb".to_owned());
        assert_eq!(
            header_map(&bad).expect_err("refused").message,
            "invalid header value"
        );
    }

    #[test]
    fn kv_round_trips_and_is_not_empty_without_a_database() {
        let dir = tempfile::tempdir().expect("tempdir");
        let storage = Storage::open(dir.path()).expect("open");
        let mut kv = AppKv {
            storage: Some(Arc::new(storage)),
            diag: None,
        };
        assert_eq!(kv.get("providers"), Ok(None));
        assert!(kv.set("providers", "{}"));
        assert_eq!(kv.get("providers"), Ok(Some("{}".to_owned())));

        let mut closed = AppKv {
            storage: None,
            diag: None,
        };
        assert_eq!(closed.get("providers"), Err(Unread));
        assert!(!closed.set("providers", "{}"));
    }

    /// The registry on a real database, with a second connection that can make the saved list unreadable.
    fn on_disk() -> (tempfile::TempDir, Arc<Storage>, rusqlite::Connection) {
        let dir = tempfile::tempdir().expect("tempdir");
        let db = Arc::new(Storage::open(dir.path()).expect("open"));
        let other = rusqlite::Connection::open(dir.path().join("draggy.db")).expect("other");
        (dir, db, other)
    }

    struct NoKeys;

    impl Keystore for NoKeys {
        fn available(&self) -> bool {
            true
        }
        fn get(&self, _owner: &str) -> Option<String> {
            None
        }
        fn set(&mut self, _owner: &str, _key: Option<&str>) -> bool {
            true
        }
        fn remove(&mut self, _owner: &str) -> bool {
            true
        }
    }

    fn registry(db: &Arc<Storage>) -> Registry<AppKv, NoKeys> {
        let kv = AppKv {
            storage: Some(Arc::clone(db)),
            diag: None,
        };
        Registry::new(kv, NoKeys, Catalog::bundled())
    }

    fn adding(provider_type: &str) -> AddArgs {
        AddArgs {
            provider_type: provider_type.to_owned(),
            ..AddArgs::default()
        }
    }

    #[test]
    fn a_provider_list_that_could_not_be_read_once_keeps_its_providers() {
        let (_dir, db, other) = on_disk();
        registry(&db).add(adding("openai")).expect("added");
        // As bytes the value cannot be read as text, while a save would still go through.
        let keep_as = |kind: &str| {
            let change = format!("UPDATE kv SET value = CAST(value AS {kind})");
            other.execute_batch(&change).expect("changed");
        };

        keep_as("BLOB");
        let refused = registry(&db).add(adding("ollama"));
        assert_eq!(refused.expect_err("refused").0, LIST_UNREAD);
        assert!(registry(&db).list().is_err());
        keep_as("TEXT");

        registry(&db).add(adding("ollama")).expect("added");
        for id in ["openai", "ollama"] {
            assert!(registry(&db).get(id).is_some(), "{id} is gone");
        }
    }

    #[test]
    fn a_damaged_provider_list_is_kept_and_a_new_one_is_started() {
        let (dir, db, _other) = on_disk();
        db.set_value(PROVIDERS.key, "{\"instances\":[{")
            .expect("damaged");

        registry(&db).add(adding("ollama")).expect("added");

        let kept = PROVIDERS.kept(dir.path()).expect("kept");
        let text = std::fs::read_to_string(kept).expect("file");
        assert_eq!(text, "{\"instances\":[{");
        assert_eq!(registry(&db).list().expect("read").len(), 1);
    }

    /// Reads the request head, then writes a chunked response's head and first chunk.
    fn serve_first_chunk(listener: &std::net::TcpListener) -> std::net::TcpStream {
        use std::io::{Read, Write};
        let (mut stream, _) = listener.accept().expect("accept");
        stream
            .set_read_timeout(Some(std::time::Duration::from_secs(5)))
            .expect("timeout");
        let mut seen = Vec::new();
        let mut buf = [0u8; 512];
        while !seen.windows(4).any(|w| w == b"\r\n\r\n") {
            let n = stream.read(&mut buf).expect("request");
            assert!(n > 0, "client closed before the request ended");
            seen.extend_from_slice(&buf[..n]);
        }
        stream
            .write_all(
                b"HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\ntransfer-encoding: chunked\r\n\r\n5\r\nhello\r\n",
            )
            .expect("write");
        stream.flush().expect("flush");
        stream
    }

    fn get(url: String) -> HttpRequest {
        HttpRequest {
            method: Method::Get,
            url,
            headers: BTreeMap::new(),
            body: None,
            timeout_ms: None,
            silence_ms: None,
        }
    }

    #[test]
    fn a_batch_goes_out_side_by_side_and_comes_back_in_order() {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind");
        let address = listener.local_addr().expect("addr");
        // Answers nobody until all three have asked, so one request at a time would run out of time.
        let server = std::thread::spawn(move || {
            let mut waiting = Vec::new();
            while waiting.len() < 3 {
                let (mut stream, _) = listener.accept().expect("accept");
                let mut buf = [0u8; 1024];
                let n = stream.read(&mut buf).expect("request");
                let head = String::from_utf8_lossy(&buf[..n]).into_owned();
                let path = head.split(' ').nth(1).expect("path").to_owned();
                waiting.push((stream, path));
            }
            for (mut stream, path) in waiting.into_iter().rev() {
                let length = path.len();
                write!(
                    stream,
                    "HTTP/1.1 200 OK\r\ncontent-length: {length}\r\nconnection: close\r\n\r\n{path}"
                )
                .expect("write");
            }
        });
        let requests = ["a", "b", "c"].map(|name| HttpRequest {
            timeout_ms: Some(3000),
            ..get(format!("http://{address}/{name}"))
        });
        let bodies: Vec<String> = AppHttp
            .send_all(requests.to_vec())
            .into_iter()
            .map(|answer| answer.expect("answered").body)
            .collect();
        assert_eq!(bodies, ["/a", "/b", "/c"]);
        server.join().expect("server");
    }

    #[test]
    fn streams_the_first_chunk_before_the_upstream_finishes() {
        use std::io::Write;
        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind");
        let url = format!("http://{}/", listener.local_addr().expect("addr"));
        let (release, wait) = std::sync::mpsc::channel::<()>();
        let server = std::thread::spawn(move || {
            let mut stream = serve_first_chunk(&listener);
            wait.recv_timeout(std::time::Duration::from_secs(5))
                .expect("released");
            stream
                .write_all(b"5\r\nworld\r\n0\r\n\r\n")
                .expect("finish");
        });

        let (head, mut body) = AppHttp.open(&get(url)).expect("open");
        assert_eq!(head.status, 200);
        assert_eq!(
            body.next_chunk().expect("first").as_deref(),
            Some(&b"hello"[..])
        );
        release.send(()).expect("release");
        assert_eq!(
            body.next_chunk().expect("second").as_deref(),
            Some(&b"world"[..])
        );
        assert_eq!(body.next_chunk().expect("end"), None);
        server.join().expect("server");
    }

    #[test]
    fn a_provider_on_this_computer_is_reached_without_the_proxy() {
        // Nobody listens on port 1, so a request to this proxy fails.
        let output = std::process::Command::new(std::env::current_exe().expect("test binary"))
            .arg("streams_the_first_chunk_before_the_upstream_finishes")
            .env("HTTP_PROXY", "http://127.0.0.1:1")
            .env("http_proxy", "http://127.0.0.1:1")
            .env_remove("NO_PROXY")
            .env_remove("no_proxy")
            .output()
            .expect("the child runs");
        let said = String::from_utf8_lossy(&output.stdout);
        assert!(
            output.status.success() && said.contains("1 passed"),
            "{said}"
        );
    }

    /// Answers with a head, or not even that, and then stays silent, as a local engine does during a long prefill.
    /// Reports on `closed` once the client closes the connection.
    fn silent_after_head(
        listener: std::net::TcpListener,
        head: bool,
        closed: std::sync::mpsc::Sender<()>,
    ) -> std::thread::JoinHandle<()> {
        use std::io::{Read, Write};
        std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().expect("accept");
            stream
                .set_read_timeout(Some(std::time::Duration::from_secs(10)))
                .expect("timeout");
            let mut buf = [0u8; 4096];
            let _ = stream.read(&mut buf).expect("request");
            if head {
                stream
                    .write_all(b"HTTP/1.1 200 OK\r\ntransfer-encoding: chunked\r\n\r\n")
                    .expect("head");
            }
            // Zero bytes means the client closed its side; a timeout means it never did.
            if matches!(stream.read(&mut buf), Ok(0)) {
                let _ = closed.send(());
            }
        })
    }

    #[test]
    fn a_server_that_stays_silent_is_given_up() {
        for head in [false, true] {
            let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind");
            let url = format!("http://{}/", listener.local_addr().expect("addr"));
            let (closed_tx, closed) = std::sync::mpsc::channel();
            let server = silent_after_head(listener, head, closed_tx);
            let request = HttpRequest {
                silence_ms: Some(300),
                ..get(url)
            };
            let failure = AppHttp
                .open(&request)
                .and_then(|(_, mut body)| body.next_chunk())
                .expect_err("silent");
            assert!(failure.is_silent(), "{failure}");
            closed
                .recv_timeout(std::time::Duration::from_secs(3))
                .expect("the upstream socket stayed open after the request was given up");
            server.join().expect("server");
        }
    }

    #[test]
    fn keep_alive_lines_hold_a_slow_answer_open() {
        use std::io::Write;
        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind");
        let url = format!("http://{}/", listener.local_addr().expect("addr"));
        let server = std::thread::spawn(move || {
            let mut stream = serve_first_chunk(&listener);
            for _ in 0..6 {
                std::thread::sleep(std::time::Duration::from_millis(400));
                stream.write_all(b"3\r\n:\n\n\r\n").expect("keep-alive");
            }
            stream.write_all(b"0\r\n\r\n").expect("finish");
        });
        // The whole answer takes longer than the limit; no single wait does.
        let request = HttpRequest {
            silence_ms: Some(2_000),
            ..get(url)
        };
        let (_, mut body) = AppHttp.open(&request).expect("open");
        let mut text = Vec::new();
        while let Some(chunk) = body.next_chunk().expect("kept open") {
            text.extend_from_slice(&chunk);
        }
        assert_eq!(text, b"hello:\n\n:\n\n:\n\n:\n\n:\n\n:\n\n");
        server.join().expect("server");
    }

    #[test]
    fn a_reader_that_went_away_closes_a_silent_stream() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind");
        let url = format!("http://{}/", listener.local_addr().expect("addr"));
        let (closed_tx, closed) = std::sync::mpsc::channel();
        let server = silent_after_head(listener, true, closed_tx);
        let flag = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let seen = Arc::clone(&flag);
        let reading = std::thread::spawn(move || {
            let http = GatewayHttp(Arc::new(move || {
                seen.load(std::sync::atomic::Ordering::SeqCst)
            }));
            let (head, mut body) = http.open(&get(url)).expect("open");
            assert_eq!(head.status, 200);
            body.next_chunk().is_err()
        });
        std::thread::sleep(std::time::Duration::from_millis(300));
        flag.store(true, std::sync::atomic::Ordering::SeqCst);

        closed
            .recv_timeout(std::time::Duration::from_secs(3))
            .expect("the upstream socket stayed open after the reader went away");
        assert!(reading.join().expect("reader"));
        server.join().expect("server");
    }

    #[test]
    fn a_reader_that_went_away_before_the_head_stops_the_request() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind");
        let url = format!("http://{}/", listener.local_addr().expect("addr"));
        let (closed_tx, closed) = std::sync::mpsc::channel();
        let server = silent_after_head(listener, false, closed_tx);
        let flag = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let seen = Arc::clone(&flag);
        let opening = std::thread::spawn(move || {
            let http = GatewayHttp(Arc::new(move || {
                seen.load(std::sync::atomic::Ordering::SeqCst)
            }));
            http.open(&get(url)).is_err()
        });
        std::thread::sleep(std::time::Duration::from_millis(300));
        flag.store(true, std::sync::atomic::Ordering::SeqCst);

        closed
            .recv_timeout(std::time::Duration::from_secs(3))
            .expect("the request kept waiting after the reader went away");
        assert!(opening.join().expect("opener"));
        server.join().expect("server");
    }

    #[test]
    fn cancel_closes_the_upstream_connection() {
        use std::io::Read;
        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind");
        let url = format!("http://{}/", listener.local_addr().expect("addr"));
        let (closed_tx, closed) = std::sync::mpsc::channel::<usize>();
        let server = std::thread::spawn(move || {
            let mut stream = serve_first_chunk(&listener);
            let mut buf = [0u8; 64];
            // Zero bytes means the client closed its side.
            let n = stream.read(&mut buf).expect("read after cancel");
            closed_tx.send(n).expect("report");
        });

        let (_, mut body) = AppHttp.open(&get(url)).expect("open");
        assert_eq!(
            body.next_chunk().expect("first").as_deref(),
            Some(&b"hello"[..])
        );
        body.cancel();
        assert_eq!(body.next_chunk().expect("after cancel"), None);
        let n = closed
            .recv_timeout(std::time::Duration::from_secs(5))
            .expect("upstream saw the close");
        assert_eq!(n, 0);
        server.join().expect("server");
    }
}
