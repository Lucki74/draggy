//! The local scan against real sockets on this computer: one small server for each way a scan can miss one, and a
//! computer with three hundred listening ports.

use std::collections::BTreeMap;
use std::io::{ErrorKind, Read, Write};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, TcpListener, TcpStream};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use draggy_providers::catalog::Catalog;
use draggy_providers::discovery::{Discovery, REFUSED, Scan, Target};
use draggy_providers::http::{HttpClient, HttpRequest, HttpResponse, TransportError};
use draggy_providers::listening::{Listener, sweep};

const LISTING: &str = r#"{"object":"list","data":[{"id":"qwen","object":"model"}]}"#;

/// A plain HTTP/1.0 client over a socket of its own, with the request's time limit on the whole exchange.
struct Sockets;

impl HttpClient for Sockets {
    fn send(&self, request: &HttpRequest) -> Result<HttpResponse, TransportError> {
        let url = url::Url::parse(&request.url).expect("a probe URL parses");
        let address = url.socket_addrs(|| None).expect("an address")[0];
        let limit_ms = request.timeout_ms.expect("every probe has a limit");
        let until = Instant::now() + Duration::from_millis(limit_ms);
        let failed = |error: std::io::Error| match error.kind() {
            ErrorKind::WouldBlock | ErrorKind::TimedOut => TransportError::silent(limit_ms),
            kind => TransportError {
                message: error.to_string(),
                cause_message: None,
                code: (kind == ErrorKind::ConnectionRefused).then(|| REFUSED.to_owned()),
            },
        };
        let mut stream = TcpStream::connect(address).map_err(failed)?;
        let question = format!("GET {} HTTP/1.0\r\nhost: localhost\r\n\r\n", url.path());
        stream.write_all(question.as_bytes()).map_err(failed)?;
        let mut answer = Vec::new();
        let mut chunk = [0u8; 4096];
        loop {
            let left = until.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Err(TransportError::silent(limit_ms));
            }
            stream.set_read_timeout(Some(left)).map_err(failed)?;
            match stream.read(&mut chunk).map_err(failed)? {
                0 => break,
                read => answer.extend_from_slice(&chunk[..read]),
            }
        }
        let text = String::from_utf8_lossy(&answer);
        let broken = || failed(ErrorKind::InvalidData.into());
        let (head, body) = text.split_once("\r\n\r\n").ok_or_else(broken)?;
        let status = head.split(' ').nth(1).and_then(|word| word.parse().ok());
        Ok(HttpResponse {
            status: status.ok_or_else(broken)?,
            headers: BTreeMap::new(),
            body: body.to_owned(),
        })
    }
}

/// What a test server does with a request for a path: answer after a wait, or close without a word.
enum Reply {
    After(Duration, u16, &'static str),
    HangUp,
}

fn now(status: u16, body: &'static str) -> Reply {
    Reply::After(Duration::ZERO, status, body)
}

/// Serves on a free port of 127.0.0.1 until the test ends. `one_at_a_time` answers no request before the last is done.
fn serve(one_at_a_time: bool, reply: fn(&str) -> Reply) -> u16 {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).expect("a free port");
    let port = listener.local_addr().expect("an address").port();
    thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            if one_at_a_time {
                answer(stream, reply);
            } else {
                thread::spawn(move || answer(stream, reply));
            }
        }
    });
    port
}

/// Reads a request to its blank line, however many pieces it arrives in. None when it ends before that.
fn read_request(stream: &mut TcpStream) -> Option<String> {
    let mut request = Vec::new();
    let mut chunk = [0u8; 2048];
    while !request.ends_with(b"\r\n\r\n") {
        match stream.read(&mut chunk) {
            Ok(read @ 1..) => request.extend_from_slice(&chunk[..read]),
            _ => return None,
        }
    }
    String::from_utf8(request).ok()
}

fn answer(mut stream: TcpStream, reply: fn(&str) -> Reply) {
    let Some(text) = read_request(&mut stream) else {
        return;
    };
    if let Reply::After(wait, status, body) = reply(text.split(' ').nth(1).unwrap_or_default()) {
        thread::sleep(wait);
        let _ = write!(stream, "HTTP/1.0 {status} x\r\n\r\n{body}");
    }
}

fn target(port: u16, usual: bool) -> Target {
    Target {
        port,
        hosts: vec![IpAddr::V4(Ipv4Addr::LOCALHOST)],
        usual,
    }
}

/// The bundled catalog with vLLM's usual port moved to `port`, so its signatures are asked there too.
fn catalog_with_vllm_at(port: u16) -> Catalog {
    let mut entries = Catalog::bundled().entries().to_vec();
    for entry in &mut entries {
        if let Some(usual) = entry.discovery.as_mut().filter(|_| entry.id == "vllm") {
            usual.port = port;
        }
    }
    Catalog::from_entries(entries)
}

fn scan_usual(port: u16) -> Scan {
    Discovery::new(Sockets).scan(&catalog_with_vllm_at(port), &[target(port, true)], |_| {})
}

#[test]
fn a_server_that_needs_a_second_and_a_half_to_list_its_models_is_found() {
    let port = serve(false, |path| match path {
        "/v1/models" => Reply::After(Duration::from_millis(1_500), 200, LISTING),
        _ => now(404, ""),
    });
    let scan = scan_usual(port);
    assert_eq!(scan.servers.len(), 1);
    assert!(scan.servers[0].guessed && !scan.servers[0].needs_key);
}

#[test]
fn a_server_busy_with_a_reply_is_found_once_it_is_done() {
    let port = serve(true, |path| match path {
        "/busy" => Reply::After(Duration::from_secs(2), 200, "done"),
        "/v1/models" => now(200, LISTING),
        _ => now(404, ""),
    });
    let mut busy = TcpStream::connect((Ipv4Addr::LOCALHOST, port)).expect("connects");
    busy.write_all(b"GET /busy HTTP/1.0\r\n\r\n")
        .expect("writes");
    thread::sleep(Duration::from_millis(100));
    assert_eq!(scan_usual(port).servers.len(), 1);
}

#[test]
fn one_question_that_hangs_does_not_hide_the_server() {
    let port = serve(false, |path| match path {
        "/v1/models" => now(200, LISTING),
        "/api/version" => Reply::After(Duration::from_secs(30), 200, ""),
        _ => now(404, ""),
    });
    assert_eq!(scan_usual(port).servers.len(), 1);
}

#[test]
fn a_server_that_hangs_up_on_unknown_paths_is_found() {
    let port = serve(false, |path| match path {
        "/v1/models" => now(200, LISTING),
        _ => Reply::HangUp,
    });
    assert_eq!(scan_usual(port).servers.len(), 1);
}

#[test]
fn a_server_with_a_key_is_found_and_says_it_needs_one() {
    let port = serve(false, |_| {
        now(401, r#"{"error":{"message":"API key required"}}"#)
    });
    let scan = scan_usual(port);
    assert_eq!(scan.servers.len(), 1);
    assert!(scan.servers[0].needs_key && scan.servers[0].guessed);
}

#[test]
fn trying_every_port_finds_the_open_ones_and_stops_in_time() {
    let (local_v4, local_v6) = (
        IpAddr::V4(Ipv4Addr::LOCALHOST),
        IpAddr::V6(Ipv6Addr::LOCALHOST),
    );
    let open = [
        (local_v4, 8001),
        (local_v6, 8002),
        (local_v4, 8003),
        (local_v6, 8003),
    ];
    let started = Instant::now();
    let asked = Mutex::new(0usize);
    let found = sweep(Duration::from_secs(20), |host, port| {
        *asked.lock().unwrap() += 1;
        open.contains(&(host, port))
    });
    // A port open at both addresses is listed once, at the one every server answers.
    let listed = open[..3]
        .iter()
        .map(|&(address, port)| Listener { address, port });
    assert_eq!(found, listed.collect::<Vec<_>>());
    assert!(*asked.lock().unwrap() > 60_000);
    // Each closed port takes 100 ms here, as on Windows, so the limit ends it long before the last one.
    sweep(Duration::from_millis(500), |_, _| {
        thread::sleep(Duration::from_millis(100));
        false
    });
    assert!(started.elapsed() < Duration::from_secs(20));
}

/// Three hundred listening ports, one in ten of them silent as programs that do not speak HTTP are.
#[test]
fn three_hundred_listening_ports_are_scanned_in_seconds() {
    let model_server = serve(false, |path| match path {
        "/v1/models" => now(200, LISTING),
        _ => now(404, ""),
    });
    let mut targets = vec![target(model_server, false)];
    let held = Arc::new(Mutex::new(Vec::new()));
    for index in 1..300 {
        let port = if index % 10 == 0 {
            let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).expect("a free port");
            let address: SocketAddr = listener.local_addr().expect("an address");
            held.lock().unwrap().push(listener);
            address.port()
        } else {
            serve(false, |_| now(404, "<html></html>"))
        };
        targets.push(target(port, false));
    }
    let started = Instant::now();
    let scan = Discovery::new(Sockets).scan(&Catalog::bundled(), &targets, |_| {});
    let took = started.elapsed();
    println!("300 ports took {took:?}");
    assert_eq!(scan.open, 300);
    assert_eq!(scan.servers.len(), 1);
    assert_eq!(scan.servers[0].port, model_server);
    // Silent ports wait side by side: one wait, not twenty-nine.
    assert!(took < Duration::from_secs(8), "{took:?}");
}
