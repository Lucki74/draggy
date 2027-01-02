//! The network half of the engine installer: text and file fetches over reqwest. Core has the trait and the install
//! flow but no concrete downloader, so this is the one the Windows shell supplies.

use std::io::Write;
use std::path::Path;
use std::time::Duration;

use draggy_engine::binary_manager::{BinaryError, Downloader};

const USER_AGENT: &str = concat!("Draggy/", env!("CARGO_PKG_VERSION"));

pub struct NetDownloader {
    client: reqwest::Client,
}

impl NetDownloader {
    pub fn new() -> Result<Self, reqwest::Error> {
        let client = draggy_web::tls::platform_roots(reqwest::Client::builder())
            .user_agent(USER_AGENT)
            .connect_timeout(Duration::from_secs(30))
            // A stalled download would otherwise hold the engine check for the whole session.
            .read_timeout(Duration::from_secs(60))
            .build()?;
        Ok(Self { client })
    }
}

/// A client for the servers Draggy starts itself. They listen on this computer only, so no proxy is asked.
pub fn local_client(builder: reqwest::ClientBuilder) -> reqwest::Client {
    builder.no_proxy().build().unwrap_or_default()
}

fn transfer(error: impl std::fmt::Display) -> BinaryError {
    BinaryError::Transfer(error.to_string())
}

/// An answer that is not the file. GitHub answers 403 with none remaining, or with a time to wait, when an address has
/// used up its requests, and other servers answer 429.
fn accepted(response: &reqwest::Response) -> Result<(), BinaryError> {
    let status = response.status();
    if status.is_success() {
        return Ok(());
    }
    let headers = response.headers();
    let used_up = headers
        .get("x-ratelimit-remaining")
        .is_some_and(|left| left.as_bytes() == b"0")
        || headers.contains_key(reqwest::header::RETRY_AFTER);
    Err(match status.as_u16() {
        429 => BinaryError::RateLimited,
        403 if used_up => BinaryError::RateLimited,
        status => BinaryError::Refused(status),
    })
}

impl Downloader for NetDownloader {
    async fn get_text(&self, url: &str, accept: Option<&str>) -> Result<String, BinaryError> {
        let mut request = self.client.get(url);
        if let Some(accept) = accept {
            request = request.header(reqwest::header::ACCEPT, accept);
        }
        let response = request.send().await.map_err(transfer)?;
        accepted(&response)?;
        response.text().await.map_err(transfer)
    }

    async fn download(
        &self,
        url: &str,
        dest: &Path,
        on_bytes: &(dyn Fn(u64) + Sync),
    ) -> Result<(), BinaryError> {
        let mut response = self.client.get(url).send().await.map_err(transfer)?;
        accepted(&response)?;
        if let Some(parent) = dest.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let mut file = std::fs::File::create(dest)?;
        while let Some(chunk) = response.chunk().await.map_err(transfer)? {
            file.write_all(&chunk)?;
            on_bytes(chunk.len() as u64);
        }
        file.flush()?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    #[tokio::test]
    async fn a_local_client_asks_no_proxy() {
        let server = tokio::net::TcpListener::bind(("127.0.0.1", 0))
            .await
            .unwrap();
        let address = server.local_addr().unwrap();
        tokio::spawn(async move {
            let (mut stream, _) = server.accept().await.unwrap();
            let _ = stream.read(&mut [0; 1024]).await;
            let answer = b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\n\r\n";
            stream.write_all(answer).await.unwrap();
        });
        // Nobody listens on port 1, so a request to this proxy fails.
        let proxy = reqwest::Proxy::all("http://127.0.0.1:1").unwrap();
        let client = local_client(reqwest::Client::builder().proxy(proxy));
        let response = client.get(format!("http://{address}/")).send().await;
        assert_eq!(response.unwrap().status(), 200);
    }

    #[tokio::test(start_paused = true)]
    async fn a_slow_but_steady_list_is_read_to_the_end() {
        // Each byte comes within the read timeout, but the whole body takes longer than a minute.
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
            .await
            .unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(async {
            loop {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        });
        let bytes = 90;
        tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut request = [0u8; 1024];
            let _ = stream.read(&mut request).await;
            let head = format!("HTTP/1.1 200 OK\r\nContent-Length: {bytes}\r\n\r\n");
            stream.write_all(head.as_bytes()).await.unwrap();
            for _ in 0..bytes {
                tokio::time::sleep(Duration::from_secs(1)).await;
                stream.write_all(b"x").await.unwrap();
            }
        });
        let url = format!("http://127.0.0.1:{port}/releases");
        let text = NetDownloader::new().unwrap().get_text(&url, None).await;
        assert_eq!(text.unwrap().len(), bytes);
    }

    /// What asking for a list gives when the server answers with `head`.
    async fn answered(head: &'static str) -> Result<String, BinaryError> {
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
            .await
            .unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let _ = stream.read(&mut [0; 1024]).await;
            let answer = format!("HTTP/1.1 {head}\r\nContent-Length: 0\r\n\r\n");
            stream.write_all(answer.as_bytes()).await.unwrap();
        });
        let url = format!("http://127.0.0.1:{port}/releases");
        NetDownloader::new().unwrap().get_text(&url, None).await
    }

    #[tokio::test]
    async fn a_refusal_and_a_used_up_request_limit_are_told_apart() {
        for head in [
            "403 Forbidden",
            "403 Forbidden\r\nx-ratelimit-remaining: 12",
            "502 Bad Gateway",
        ] {
            let answer = answered(head).await;
            assert!(matches!(answer, Err(BinaryError::Refused(_))), "{head}");
        }
        for head in [
            "403 Forbidden\r\nx-ratelimit-remaining: 0",
            "403 Forbidden\r\nRetry-After: 60",
            "429 Too Many Requests",
        ] {
            let answer = answered(head).await;
            assert!(matches!(answer, Err(BinaryError::RateLimited)), "{head}");
        }
    }

    #[tokio::test]
    async fn a_server_that_cannot_be_reached_is_no_refusal() {
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
            .await
            .unwrap();
        let port = listener.local_addr().unwrap().port();
        drop(listener);
        let url = format!("http://127.0.0.1:{port}/releases");
        let answer = NetDownloader::new().unwrap().get_text(&url, None).await;
        assert!(matches!(answer, Err(BinaryError::Transfer(_))));
    }
}
