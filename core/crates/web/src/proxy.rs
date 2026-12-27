//! Which requests go past the proxy from the user's settings.

use reqwest::{Client, ClientBuilder};
use url::{Host, Url};

/// Whether an address is written as this computer's own. Another name for it follows the proxy settings, as in a browser.
pub fn is_loopback(url: &str) -> bool {
    match Url::parse(url).ok().as_ref().and_then(Url::host) {
        Some(Host::Domain(name)) => {
            let name = name.strip_suffix('.').unwrap_or(name);
            name == "localhost" || name.ends_with(".localhost")
        }
        Some(Host::Ipv4(address)) => address.is_loopback(),
        Some(Host::Ipv6(address)) => address.is_loopback(),
        None => false,
    }
}

/// Two clients built alike. The direct one is for this computer, which a proxy may not reach or may not be meant to see.
#[derive(Debug, Clone, Default)]
pub struct Clients {
    usual: Client,
    direct: Client,
}

impl Clients {
    pub fn new(builder: impl Fn() -> ClientBuilder) -> reqwest::Result<Self> {
        Ok(Self {
            usual: builder().build()?,
            direct: builder().no_proxy().build()?,
        })
    }

    /// The client for a request to `url`.
    pub fn for_url(&self, url: &str) -> &Client {
        if is_loopback(url) {
            &self.direct
        } else {
            &self.usual
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    /// Answers every request with `body`, and says at which address.
    async fn serve(body: &'static str) -> String {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap().to_string();
        tokio::spawn(async move {
            while let Ok((mut stream, _)) = listener.accept().await {
                let _ = stream.read(&mut [0; 1024]).await;
                let length = body.len();
                let head = format!(
                    "HTTP/1.1 200 OK\r\ncontent-length: {length}\r\nconnection: close\r\n\r\n"
                );
                let _ = stream.write_all(format!("{head}{body}").as_bytes()).await;
            }
        });
        address
    }

    #[tokio::test]
    async fn only_a_request_to_this_computer_goes_past_the_proxy() {
        let proxy = format!("http://{}", serve("proxy").await);
        let server = serve("server").await;
        let clients =
            Clients::new(|| Client::builder().proxy(reqwest::Proxy::all(&proxy).expect("a proxy")))
                .unwrap();
        for (url, answer) in [
            (format!("http://{server}/"), "server"),
            (server.replace("127.0.0.1", "http://localhost"), "server"),
            ("http://server.invalid/".to_owned(), "proxy"),
        ] {
            let response = clients.for_url(&url).get(&url).send().await.unwrap();
            assert_eq!(response.text().await.unwrap(), answer, "{url}");
        }
    }

    #[test]
    fn only_this_computers_own_addresses_are_loopback() {
        for (url, own) in [
            ("http://localhost:3000/mcp", true),
            ("http://LOCALHOST/mcp", true),
            ("http://localhost./", true),
            ("http://mcp.localhost/", true),
            ("http://127.0.0.1:8080/mcp", true),
            ("http://127.1.2.3/", true),
            ("http://[::1]:8080/", true),
            ("http://192.168.1.20/mcp", false),
            ("http://nas.local/mcp", false),
            ("http://localhost.example.com/", false),
            ("http://notlocalhost/", false),
            ("not an address", false),
        ] {
            assert_eq!(is_loopback(url), own, "{url}");
        }
    }
}
