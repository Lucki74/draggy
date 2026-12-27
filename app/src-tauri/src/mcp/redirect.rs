//! The loopback address a browser sign-in is sent back to. Port of mcpOauth.cjs `listenForCode`.

use std::sync::{Mutex, PoisonError};
use std::time::Duration;

use base64::Engine;
use draggy_mcp::ports::BoxFuture;
use draggy_mcp::signin::{Callback, Redirect};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::oneshot;
use tokio::task::JoinHandle;

/// How long a sign-in may wait for the browser to come back.
pub const SIGN_IN_TIMEOUT: Duration = Duration::from_secs(5 * 60);

/// How long one connection may take to send its request, and how many bytes of it are read.
const REQUEST_TIMEOUT: Duration = Duration::from_secs(5);
const MAX_REQUEST_BYTES: usize = 64 * 1024;

type Answer = Result<Callback, String>;

/// Serves one redirect on 127.0.0.1 and hands back its code. Closing it stops the listener.
#[derive(Default)]
pub struct LoopbackRedirect {
    answer: Mutex<Option<oneshot::Receiver<Answer>>>,
    task: Mutex<Option<JoinHandle<()>>>,
}

impl Redirect for LoopbackRedirect {
    fn listen(&self) -> BoxFuture<'_, Result<String, String>> {
        Box::pin(async move {
            let listener = TcpListener::bind("127.0.0.1:0")
                .await
                .map_err(|error| error.to_string())?;
            let port = listener
                .local_addr()
                .map_err(|error| error.to_string())?
                .port();
            let (sender, receiver) = oneshot::channel();
            let task = tokio::spawn(serve(listener, sender));
            *self.answer.lock().unwrap_or_else(PoisonError::into_inner) = Some(receiver);
            *self.task.lock().unwrap_or_else(PoisonError::into_inner) = Some(task);
            Ok(format!("http://127.0.0.1:{port}/callback"))
        })
    }

    fn callback(&self) -> BoxFuture<'_, Answer> {
        Box::pin(async move {
            let receiver = self
                .answer
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .take()
                .ok_or_else(|| "Sign-in was not started.".to_owned())?;
            match tokio::time::timeout(SIGN_IN_TIMEOUT, receiver).await {
                Ok(Ok(answer)) => answer,
                Ok(Err(_)) => Err("Sign-in was refused.".to_owned()),
                Err(_) => Err("Sign-in was not finished in time.".to_owned()),
            }
        })
    }

    fn close(&self) {
        if let Some(task) = self
            .task
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take()
        {
            task.abort();
        }
    }
}

/// Takes the first request for the callback, answers it, and reports what it carried. Any other connection is passed
/// over: a port scan, Draggy's own included, must not end a sign-in.
async fn serve(listener: TcpListener, sender: oneshot::Sender<Answer>) {
    let answer = loop {
        match listener.accept().await {
            Ok((stream, _)) => {
                if let Some(answer) = respond(stream).await {
                    break answer;
                }
            }
            Err(error) => break Err(error.to_string()),
        }
    };
    let _ = sender.send(answer);
}

/// Reads a request to the end of its headers, or as much as the limits allow. Closing a connection with bytes unread
/// resets it, and the browser can then lose the page.
async fn read_request(stream: &mut TcpStream) -> Vec<u8> {
    let mut request = Vec::with_capacity(4096);
    let read = async {
        let ended = |request: &[u8]| request.windows(4).any(|end| end == b"\r\n\r\n");
        while request.len() < MAX_REQUEST_BYTES && !ended(&request) {
            if !matches!(stream.read_buf(&mut request).await, Ok(1..)) {
                break;
            }
        }
    };
    let _ = tokio::time::timeout(REQUEST_TIMEOUT, read).await;
    request
}

async fn respond(mut stream: TcpStream) -> Option<Answer> {
    let request = String::from_utf8_lossy(&read_request(&mut stream).await).into_owned();
    let (line, _) = request.split_once('\n')?;
    if !is_callback(line) {
        let refusal = b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
        let _ = stream.write_all(refusal).await;
        let _ = stream.shutdown().await;
        return None;
    }
    let answer = parse_request_line(line);
    let body = match &answer {
        Ok(_) => "Signed in. You can close this tab and go back to Draggy.",
        Err(_) => "Draggy did not receive a sign-in code. You can close this tab.",
    };
    let head = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: text/plain; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    let _ = stream.write_all(head.as_bytes()).await;
    let _ = stream.shutdown().await;
    Some(answer)
}

/// Whether a request line asks for the address the sign-in was told to come back to.
fn is_callback(line: &str) -> bool {
    let target = line.split_whitespace().nth(1).unwrap_or("");
    target.split('?').next() == Some("/callback")
}

/// Reads `code`, `state` and `error` from a request line such as `GET /callback?code=x HTTP/1.1`.
pub fn parse_request_line(line: &str) -> Answer {
    let target = line.split_whitespace().nth(1).unwrap_or("");
    let query = target.split_once('?').map_or("", |(_, query)| query);
    let params = parse_query(query);
    let get = |key: &str| {
        params
            .iter()
            .find(|(name, _)| name == key)
            .map(|(_, value)| value.clone())
            .filter(|value| !value.is_empty())
    };
    match get("code") {
        Some(code) => Ok(Callback {
            code,
            state: get("state"),
        }),
        None => Err(match get("error") {
            Some(error) => format!("Sign-in failed: {error}"),
            None => "Sign-in was refused.".to_owned(),
        }),
    }
}

/// Splits a query string into decoded name and value pairs.
pub fn parse_query(query: &str) -> Vec<(String, String)> {
    query
        .split('&')
        .filter(|pair| !pair.is_empty())
        .map(|pair| {
            let (name, value) = pair.split_once('=').unwrap_or((pair, ""));
            (percent_decode(name), percent_decode(value))
        })
        .collect()
}

/// Decodes `%XX` escapes and `+` as a space. Malformed escapes are kept as written.
fn percent_decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        match bytes[index] {
            b'+' => out.push(b' '),
            b'%' if index + 2 < bytes.len() => {
                let hex = std::str::from_utf8(&bytes[index + 1..index + 3]).ok();
                match hex.and_then(|digits| u8::from_str_radix(digits, 16).ok()) {
                    Some(byte) => {
                        out.push(byte);
                        index += 2;
                    }
                    None => out.push(b'%'),
                }
            }
            other => out.push(other),
        }
        index += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// A random token for the sign-in state and PKCE, URL-safe with no padding.
pub fn random_token(bytes: usize) -> Result<String, String> {
    let mut buffer = vec![0u8; bytes];
    getrandom::fill(&mut buffer).map_err(|_| "no randomness for the sign-in".to_owned())?;
    Ok(base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(buffer))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A sign-in waiting for its browser, and a way to connect to it.
    async fn waiting() -> (LoopbackRedirect, impl AsyncFn() -> TcpStream) {
        // Lets the paused clock advance in small steps only, so it never runs ahead of the sockets.
        tokio::spawn(async {
            loop {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        });
        let redirect = LoopbackRedirect::default();
        let address = redirect.listen().await.unwrap();
        let host = address.split('/').nth(2).unwrap().to_owned();
        (redirect, async move || {
            TcpStream::connect(&host).await.unwrap()
        })
    }

    const REQUEST: &[u8] = b"GET /callback?code=abc HTTP/1.1\r\nHost: 127.0.0.1\r\n";

    #[tokio::test(start_paused = true)]
    async fn a_browser_with_large_headers_is_answered_after_the_last_one() {
        let (redirect, connect) = waiting().await;
        let mut browser = connect().await;
        browser.write_all(REQUEST).await.unwrap();
        let cookie = format!("Cookie: {}", "c".repeat(20_000));
        browser.write_all(cookie.as_bytes()).await.unwrap();

        let mut page = String::new();
        let early = tokio::time::timeout(Duration::from_secs(1), browser.read_to_string(&mut page));
        assert!(early.await.is_err(), "answered with headers still to come");
        browser.write_all(b"\r\n\r\n").await.unwrap();
        browser.read_to_string(&mut page).await.unwrap();

        assert!(page.contains("Signed in."), "{page}");
        assert_eq!(redirect.callback().await.unwrap().code, "abc");
    }

    #[tokio::test(start_paused = true)]
    async fn a_connection_that_sends_no_request_is_passed_over() {
        let (redirect, connect) = waiting().await;
        drop(connect().await);
        let _silent = connect().await;
        let mut browser = connect().await;
        browser.write_all(REQUEST).await.unwrap();
        browser.write_all(b"\r\n").await.unwrap();

        assert_eq!(redirect.callback().await.unwrap().code, "abc");
    }

    #[tokio::test(start_paused = true)]
    async fn a_request_for_another_path_does_not_end_the_sign_in() {
        let (redirect, connect) = waiting().await;
        for path in ["/", "/v1/models", "/callbacks?code=stray"] {
            let mut stray = connect().await;
            let request = format!("GET {path} HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n");
            stray.write_all(request.as_bytes()).await.unwrap();
            let mut page = String::new();
            stray.read_to_string(&mut page).await.unwrap();
            assert!(page.starts_with("HTTP/1.1 404 "), "{path}: {page}");
        }
        let mut browser = connect().await;
        browser.write_all(REQUEST).await.unwrap();
        browser.write_all(b"\r\n").await.unwrap();

        assert_eq!(redirect.callback().await.unwrap().code, "abc");
    }

    #[tokio::test(start_paused = true)]
    async fn headers_without_an_end_are_read_only_up_to_the_limit() {
        let (redirect, connect) = waiting().await;
        let started = tokio::time::Instant::now();
        let mut browser = connect().await;
        browser.write_all(REQUEST).await.unwrap();
        browser.write_all(&[b'c'; MAX_REQUEST_BYTES]).await.unwrap();

        assert_eq!(redirect.callback().await.unwrap().code, "abc");
        assert!(started.elapsed() < REQUEST_TIMEOUT);
    }

    #[test]
    fn a_code_and_state_come_back_decoded() {
        let answer = parse_request_line("GET /callback?code=a%2Bb&state=s+1 HTTP/1.1").unwrap();
        assert_eq!(answer.code, "a+b");
        assert_eq!(answer.state.as_deref(), Some("s 1"));
    }

    #[test]
    fn an_error_without_a_code_is_the_refusal() {
        let error = parse_request_line("GET /callback?error=denied HTTP/1.1").unwrap_err();
        assert_eq!(error, "Sign-in failed: denied");
        let error = parse_request_line("GET /callback HTTP/1.1").unwrap_err();
        assert_eq!(error, "Sign-in was refused.");
    }

    #[test]
    fn a_bad_escape_is_kept_as_written() {
        assert_eq!(percent_decode("100%zz"), "100%zz");
        assert_eq!(percent_decode("%41"), "A");
    }

    #[test]
    fn random_tokens_are_url_safe() {
        let token = random_token(32).unwrap();
        assert!(token.len() >= 42);
        assert!(!token.contains(['+', '/', '=']));
    }
}
