//! The local scan's side of the system: which ports listen on this computer, which are Draggy's own, and a client
//! that goes straight to them.

use std::net::{SocketAddr, TcpStream};
use std::sync::OnceLock;
use std::time::Duration;

use draggy_providers::discovery::REFUSED;
use draggy_providers::http::{
    ByteStream, HttpClient, HttpHead, HttpRequest, HttpResponse, TransportError, read_text,
};
use draggy_providers::listening::{Listener, sweep};
use tauri::{AppHandle, Manager};
use tracing::info;

use crate::AppState;
use crate::chat_gateway::ChatGateway;
use crate::ipc::api_server;

/// The local engine's usual port, left out even when it is not running: a model start takes it again.
const ENGINE_PORT: u16 = 11435;
/// A program on this computer accepts a connection in well under a millisecond, but Windows takes two seconds to
/// report a closed port.
const CONNECT_LIMIT: Duration = Duration::from_millis(400);
const SWEEP_CONNECT_LIMIT: Duration = Duration::from_millis(100);
/// How long trying every port may take where the system's table cannot be read.
const SWEEP_LIMIT: Duration = Duration::from_secs(10);

/// The sockets that listen on this computer. The table names them all without touching one.
pub fn listeners() -> Vec<Listener> {
    let table = read_table();
    // Every system has some service listening, so an empty table is one that could not be read.
    if !table.is_empty() {
        return table;
    }
    let swept = sweep(SWEEP_LIMIT, |host, port| {
        let address = SocketAddr::from((host, port));
        TcpStream::connect_timeout(&address, SWEEP_CONNECT_LIMIT).is_ok()
    });
    info!(target: "providers.discovery", open = swept.len(), "no table of listening ports, tried each");
    swept
}

#[cfg(target_os = "linux")]
fn read_table() -> Vec<Listener> {
    ["/proc/net/tcp", "/proc/net/tcp6"]
        .iter()
        .filter_map(|path| std::fs::read_to_string(path).ok())
        .flat_map(|text| draggy_providers::listening::from_proc_net_tcp(&text))
        .collect()
}

/// `netstat` names every user's sockets, but macOS 27 gives it nothing when an app starts it. `lsof` still names those of
/// the user's own programs then, and trying every port instead would leave the system without room for connections.
#[cfg(target_os = "macos")]
fn read_table() -> Vec<Listener> {
    use draggy_providers::listening::{from_macos_lsof, from_macos_netstat};
    let table = from_macos_netstat(&output_of("/usr/sbin/netstat", &["-anW", "-p", "tcp"]));
    if !table.is_empty() {
        return table;
    }
    let asked = ["-nP", "-iTCP", "-sTCP:LISTEN", "-F", "tn"];
    from_macos_lsof(&output_of("/usr/sbin/lsof", &asked))
}

#[cfg(windows)]
fn read_table() -> Vec<Listener> {
    let system = std::env::var_os("SystemRoot").unwrap_or_else(|| "C:\\Windows".into());
    let netstat = std::path::PathBuf::from(system)
        .join("System32")
        .join("netstat.exe");
    let text = output_of(&netstat.to_string_lossy(), &["-an"]);
    draggy_providers::listening::from_windows_netstat(&text)
}

#[cfg(any(target_os = "macos", windows))]
fn output_of(program: &str, args: &[&str]) -> String {
    let args: Vec<String> = args.iter().map(|arg| (*arg).to_owned()).collect();
    draggy_tools::spawn::output_blocking(program, &args)
        .map(|output| String::from_utf8_lossy(&output.stdout).into_owned())
        .unwrap_or_default()
}

/// The ports Draggy itself serves on now.
pub fn own_ports(app: &AppHandle) -> Vec<u16> {
    let mut ports = app.state::<AppState>().engines.ports();
    ports.push(ENGINE_PORT);
    ports.extend(api_server::running_port());
    let gateway = app.try_state::<ChatGateway>();
    ports.extend(gateway.and_then(|gateway| port_of(&gateway.info().url)));
    ports
}

fn port_of(url: &str) -> Option<u16> {
    reqwest::Url::parse(url).ok()?.port()
}

/// The scan's client. It uses no proxy, since one set for the whole system would be asked for this computer's ports,
/// and it closes each connection, since a server that takes one at a time would stay blocked by an idle one.
pub struct ScanHttp;

fn client() -> &'static reqwest::Client {
    static CLIENT: OnceLock<reqwest::Client> = OnceLock::new();
    CLIENT.get_or_init(|| {
        draggy_web::tls::platform_roots(reqwest::Client::builder())
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(CONNECT_LIMIT)
            .pool_max_idle_per_host(0)
            .build()
            .unwrap_or_default()
    })
}

impl HttpClient for ScanHttp {
    fn send(&self, request: &HttpRequest) -> Result<HttpResponse, TransportError> {
        let (head, mut body) = self.open(request)?;
        Ok(HttpResponse {
            status: head.status,
            headers: head.headers,
            body: read_text(body.as_mut())?,
        })
    }

    fn open(
        &self,
        request: &HttpRequest,
    ) -> Result<(HttpHead, Box<dyn ByteStream>), TransportError> {
        let limit_ms = request.timeout_ms.unwrap_or_default();
        let sending = client()
            .get(&request.url)
            .timeout(Duration::from_millis(limit_ms));
        // `send` starts the timer at once, which needs the runtime the scan's own threads are not part of.
        let response = tauri::async_runtime::block_on(async { sending.send().await })
            .map_err(|error| transport_error(&error, limit_ms))?;
        let headers = response.headers().iter().map(|(name, value)| {
            let value = value.to_str().unwrap_or_default().to_owned();
            (name.as_str().to_ascii_lowercase(), value)
        });
        let head = HttpHead {
            status: response.status().as_u16(),
            headers: headers.collect(),
        };
        Ok((head, Box::new(ScanBody(Some(response), limit_ms))))
    }
}

/// An answer's body and the time limit its request had. Dropping the response closes the connection.
struct ScanBody(Option<reqwest::Response>, u64);

impl ByteStream for ScanBody {
    fn next_chunk(&mut self) -> Result<Option<Vec<u8>>, TransportError> {
        let Some(response) = self.0.as_mut() else {
            return Ok(None);
        };
        tauri::async_runtime::block_on(response.chunk())
            .map(|chunk| chunk.map(|bytes| bytes.to_vec()))
            .map_err(|error| transport_error(&error, self.1))
    }

    fn cancel(&mut self) {
        self.0 = None;
    }
}

fn transport_error(error: &reqwest::Error, limit_ms: u64) -> TransportError {
    if error.is_timeout() && !error.is_connect() {
        return TransportError::silent(limit_ms);
    }
    // A failed TLS handshake is a connection error too, so only one that never opened counts as refused.
    let refused = error.is_connect() && (error.is_timeout() || is_refusal(error));
    TransportError {
        message: "The port gave no HTTP answer.".to_owned(),
        cause_message: None,
        code: refused.then(|| REFUSED.to_owned()),
    }
}

/// Whether the system itself turned the connection away, somewhere down the chain of causes.
fn is_refusal(error: &reqwest::Error) -> bool {
    use std::error::Error;
    use std::io::ErrorKind;
    let mut cause = error.source();
    while let Some(error) = cause {
        let kind = error.downcast_ref::<std::io::Error>().map(|io| io.kind());
        if matches!(
            kind,
            Some(
                ErrorKind::ConnectionRefused
                    | ErrorKind::HostUnreachable
                    | ErrorKind::NetworkUnreachable
                    | ErrorKind::AddrNotAvailable
            )
        ) {
            return true;
        }
        cause = error.source();
    }
    false
}

#[cfg(test)]
mod tests {
    use std::io::{Read, Write};
    use std::net::{Ipv4Addr, Shutdown, TcpListener};

    use draggy_providers::http::Method;

    use super::*;

    fn get(url: &str) -> HttpRequest {
        HttpRequest {
            method: Method::Get,
            url: url.to_owned(),
            headers: Default::default(),
            body: None,
            timeout_ms: Some(500),
            silence_ms: None,
        }
    }

    /// Answers one request with `answer`, or holds the connection open without a word when there is none.
    fn serve(answer: Option<&'static str>) -> (String, std::thread::JoinHandle<()>) {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
        let url = format!("http://{}/v1/models", listener.local_addr().expect("addr"));
        let server = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().expect("accept");
            let _ = stream.read(&mut [0u8; 4096]);
            if let Some(answer) = answer {
                stream.write_all(answer.as_bytes()).expect("write");
                stream.shutdown(Shutdown::Write).expect("shutdown");
            }
            // The rest of a request that came in pieces: closing with bytes unread could lose the answer.
            let _ = stream.read_to_end(&mut Vec::new());
        });
        (url, server)
    }

    #[test]
    fn this_computer_s_table_names_a_port_that_was_just_opened() {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
        let port = listener.local_addr().expect("addr").port();
        assert!(read_table().contains(&Listener {
            address: Ipv4Addr::LOCALHOST.into(),
            port,
        }));
    }

    #[test]
    fn a_silent_port_a_closed_one_and_one_that_is_not_http_are_told_apart() {
        let (silent, server) = serve(None);
        let error = ScanHttp.send(&get(&silent)).expect_err("silent");
        assert!(error.is_silent());
        server.join().expect("server");

        let error = ScanHttp.send(&get(&silent)).expect_err("closed");
        assert_eq!(error.code.as_deref(), Some(REFUSED));

        let (other, server) = serve(Some("SSH-2.0-OpenSSH_10.0\r\n"));
        let error = ScanHttp.send(&get(&other)).expect_err("not HTTP");
        assert!(!error.is_silent() && error.code.is_none());
        server.join().expect("server");

        // The TLS client gets words where a certificate should come.
        let (plain, server) = serve(Some("HTTP/1.1 400 Bad Request\r\n\r\n"));
        let error = ScanHttp
            .send(&get(&plain.replace("http:", "https:")))
            .expect_err("no TLS");
        assert!(!error.is_silent() && error.code.is_none());
        server.join().expect("server");
    }

    #[test]
    fn answers_with_its_status_and_headers_and_is_reached_without_the_proxy() {
        // Set for the whole test binary's child, since the client reads its proxy once.
        if std::env::var_os("DRAGGY_SCAN_CHILD").is_none() {
            let output = std::process::Command::new(std::env::current_exe().expect("test binary"))
                .arg("answers_with_its_status_and_headers_and_is_reached_without_the_proxy")
                .env("DRAGGY_SCAN_CHILD", "1")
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
            return;
        }
        let (url, server) = serve(Some(
            "HTTP/1.1 401 Unauthorized\r\nWWW-Authenticate: Bearer\r\ncontent-length: 2\r\n\r\n{}",
        ));
        let answer = ScanHttp.send(&get(&url)).expect("an answer");
        assert_eq!((answer.status, answer.body.as_str()), (401, "{}"));
        assert_eq!(answer.header("www-authenticate"), Some("Bearer"));
        server.join().expect("server");
    }
}
