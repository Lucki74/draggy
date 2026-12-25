//! The network seam. The search and connectivity logic talk to this trait, so tests can answer with canned responses.

use std::future::Future;
use std::time::{Duration, Instant};

use encoding_rs::{Encoding, UTF_8};
use reqwest::header::{AUTHORIZATION, COOKIE, LOCATION};
use url::Url;

use crate::policy::UrlPolicy;
use crate::public_net::PublicNet;

/// Redirect hops a request may follow. Node's fetch and the hidden browser both follow 20.
const REDIRECT_LIMIT: usize = 20;
/// The most of a body kept. A page or answer past this is cut, so one huge reply cannot fill memory.
const BODY_LIMIT: usize = 16 * 1024 * 1024;

/// The verbs the port uses.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Method {
    Get,
    Head,
}

/// One outgoing request. `follow_redirects` is false for the connectivity probe, which reads a 3xx as online.
/// `page` marks a scraped page: the hidden browser window kept cookies and decoded by charset, so this request does too.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HttpRequest {
    pub method: Method,
    pub url: String,
    pub headers: Vec<(String, String)>,
    pub timeout: Duration,
    pub follow_redirects: bool,
    pub page: bool,
}

/// A status and the body text. A HEAD response has an empty body. `final_url` is the address that answered after any
/// redirects, which is where relative links on the page resolve.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HttpResponse {
    pub status: u16,
    pub body: String,
    pub final_url: String,
}

/// Why no response arrived. The text never includes the request URL, so a query cannot leak through it.
/// `Failed` shows the transport's own message, as the CJS logs the message of the error fetch threw.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum HttpError {
    #[error("request timed out")]
    Timeout,
    #[error("{0}")]
    Failed(String),
}

/// Sends one request and returns its response. Implementations must not panic.
pub trait HttpClient: Send + Sync {
    fn send(
        &self,
        request: HttpRequest,
    ) -> impl Future<Output = Result<HttpResponse, HttpError>> + Send;
}

/// The production client. API calls follow redirects and keep no cookies, as Node's fetch does. Scraped pages keep a
/// cookie jar for the life of the client, which approximates the browser session. The probe never follows a redirect.
#[derive(Debug, Clone)]
pub struct ReqwestClient {
    api: reqwest::Client,
    page: reqwest::Client,
    no_redirects: reqwest::Client,
    net: PublicNet,
}

impl ReqwestClient {
    /// Builds the clients. Fails only when the TLS backend cannot start.
    pub fn new() -> Result<Self, HttpError> {
        Self::with(PublicNet::system(), || {
            crate::tls::platform_roots(reqwest::Client::builder())
        })
    }

    fn with(
        net: PublicNet,
        builder: impl Fn() -> reqwest::ClientBuilder,
    ) -> Result<Self, HttpError> {
        // Redirects are followed in `send`, since reqwest cannot wait for a lookup between two hops.
        let plain = || builder().redirect(reqwest::redirect::Policy::none());
        Ok(Self {
            api: build(net.guard(plain()))?,
            page: build(net.guard(plain()).cookie_store(true))?,
            no_redirects: build(plain())?,
            net,
        })
    }
}

/// Where a redirect points, or None for any other answer.
fn redirect_target(response: &reqwest::Response) -> Option<Url> {
    if !matches!(response.status().as_u16(), 301 | 302 | 303 | 307 | 308) {
        return None;
    }
    let location = response.headers().get(LOCATION)?.to_str().ok()?;
    response.url().join(location).ok()
}

/// The headers that sign a request in. They stay with the host they were meant for.
fn signs_in(name: &str) -> bool {
    [AUTHORIZATION, COOKIE]
        .iter()
        .any(|header| name.eq_ignore_ascii_case(header.as_str()))
}

/// True when a hop may be followed: the hop count is under the limit and the URL policy allows the address.
pub fn redirect_allowed(url: &str, hops_so_far: usize) -> bool {
    hops_so_far < REDIRECT_LIMIT && UrlPolicy::new().is_fetchable_url(url, false)
}

fn build(builder: reqwest::ClientBuilder) -> Result<reqwest::Client, HttpError> {
    builder
        .build()
        .map_err(|error| HttpError::Failed(error.without_url().to_string()))
}

impl HttpClient for ReqwestClient {
    async fn send(&self, request: HttpRequest) -> Result<HttpResponse, HttpError> {
        let client = if !request.follow_redirects {
            &self.no_redirects
        } else if request.page {
            &self.page
        } else {
            &self.api
        };
        let method = match request.method {
            Method::Get => reqwest::Method::GET,
            Method::Head => reqwest::Method::HEAD,
        };
        let deadline = Instant::now() + request.timeout;
        let mut headers = request.headers;
        let mut url = request.url;
        let mut hops = 0;
        let response = loop {
            let mut builder = client
                .request(method.clone(), &url)
                .timeout(deadline.saturating_duration_since(Instant::now()));
            for (name, value) in &headers {
                builder = builder.header(name.as_str(), value.as_str());
            }
            let response = builder.send().await.map_err(map_error)?;
            let Some(next) = redirect_target(&response).filter(|_| request.follow_redirects) else {
                break response;
            };
            hops += 1;
            if !redirect_allowed(next.as_str(), hops)
                || self.net.leads_to_local_network(next.as_str()).await
            {
                return Err(HttpError::Failed(
                    "redirect refused by the URL policy".to_owned(),
                ));
            }
            if next.origin() != response.url().origin() {
                headers.retain(|(name, _)| !signs_in(name));
            }
            url = next.into();
        };
        let status = response.status().as_u16();
        let final_url = response.url().to_string();
        let content_type = response
            .headers()
            .get(reqwest::header::CONTENT_TYPE)
            .and_then(|value| value.to_str().ok())
            .map(str::to_owned);
        let mut response = response;
        let mut bytes = Vec::new();
        while let Some(chunk) = response.chunk().await.map_err(map_error)? {
            let room = BODY_LIMIT - bytes.len();
            bytes.extend_from_slice(&chunk[..chunk.len().min(room)]);
            if bytes.len() >= BODY_LIMIT {
                break;
            }
        }
        let body = if request.page {
            decode_page(&bytes, content_type.as_deref())
        } else {
            String::from_utf8_lossy(&bytes).into_owned()
        };
        Ok(HttpResponse {
            status,
            body,
            final_url,
        })
    }
}

/// The body as the browser shows it: the charset the Content-Type names, or UTF-8 when it names none or one it does not
/// know. A byte order mark overrides both, as it does in the browser. `<meta charset>` is not read; see the report.
pub fn decode_page(bytes: &[u8], content_type: Option<&str>) -> String {
    let encoding = content_type
        .and_then(charset_of)
        .and_then(|label| Encoding::for_label(label.as_bytes()))
        .unwrap_or(UTF_8);
    let (text, _, _) = encoding.decode(bytes);
    text.into_owned()
}

/// The `charset` parameter of a Content-Type value, without its quotes.
fn charset_of(content_type: &str) -> Option<&str> {
    content_type.split(';').skip(1).find_map(|param| {
        let (name, value) = param.split_once('=')?;
        name.trim()
            .eq_ignore_ascii_case("charset")
            .then(|| value.trim().trim_matches('"'))
    })
}

fn map_error(error: reqwest::Error) -> HttpError {
    if error.is_timeout() {
        HttpError::Timeout
    } else {
        HttpError::Failed(error.without_url().to_string())
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    use super::*;

    /// A proxy that sends `http://start.example/<host>` on to that host and answers every other address with "hi".
    /// It keeps what it was asked.
    async fn redirecting_proxy() -> (ReqwestClient, Arc<Mutex<Vec<String>>>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let proxy = format!("http://{}", listener.local_addr().unwrap());
        let asked = Arc::new(Mutex::new(Vec::new()));
        let log = asked.clone();
        tokio::spawn(async move {
            while let Ok((mut socket, _)) = listener.accept().await {
                let mut bytes = [0_u8; 4096];
                let read = socket.read(&mut bytes).await.unwrap_or(0);
                let text = String::from_utf8_lossy(&bytes[..read]).into_owned();
                let answer = match text.strip_prefix("GET http://start.example/") {
                    Some(rest) => format!(
                        "HTTP/1.1 302 Found\r\nLocation: http://{}/\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                        rest.split(' ').next().unwrap_or_default()
                    ),
                    None => "HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nhi"
                        .to_owned(),
                };
                log.lock().unwrap().push(text);
                let _ = socket.write_all(answer.as_bytes()).await;
            }
        });
        let net = PublicNet::with_names(&[
            ("start.example", "93.184.216.34"),
            ("public.example", "93.184.216.34"),
            ("router.example", "192.168.1.1"),
        ]);
        let client = ReqwestClient::with(net, || {
            reqwest::Client::builder().proxy(reqwest::Proxy::all(&proxy).unwrap())
        });
        (client.unwrap(), asked)
    }

    fn get(url: &str, page: bool) -> HttpRequest {
        HttpRequest {
            method: Method::Get,
            url: url.to_owned(),
            headers: vec![
                ("Authorization".to_owned(), "Bearer key".to_owned()),
                ("Accept".to_owned(), "text/plain".to_owned()),
            ],
            timeout: Duration::from_secs(5),
            follow_redirects: true,
            page,
        }
    }

    #[tokio::test]
    async fn a_proxy_is_not_asked_for_a_redirect_that_leads_to_the_local_network() {
        for page in [false, true] {
            let (client, asked) = redirecting_proxy().await;
            let answer = client
                .send(get("http://start.example/router.example", page))
                .await;
            assert!(matches!(answer, Err(HttpError::Failed(_))), "{answer:?}");
            assert_eq!(asked.lock().unwrap().len(), 1);
        }
    }

    #[tokio::test]
    async fn a_redirect_to_a_public_address_is_followed_without_the_key() {
        let (client, asked) = redirecting_proxy().await;
        let answer = client
            .send(get("http://start.example/public.example", false))
            .await
            .unwrap();
        assert_eq!(answer.status, 200);
        assert_eq!(answer.body, "hi");
        assert_eq!(answer.final_url, "http://public.example/");
        let asked = asked.lock().unwrap();
        let has = |at: usize, name: &str| asked[at].to_ascii_lowercase().contains(name);
        assert!(has(0, "authorization:") && has(0, "accept: text/plain"));
        assert!(!has(1, "authorization:") && has(1, "accept: text/plain"));
    }

    #[tokio::test]
    async fn the_connectivity_probe_reads_a_redirect_as_the_answer() {
        let (client, asked) = redirecting_proxy().await;
        let request = HttpRequest {
            follow_redirects: false,
            ..get("http://start.example/public.example", false)
        };
        assert_eq!(client.send(request).await.unwrap().status, 302);
        assert_eq!(asked.lock().unwrap().len(), 1);
    }

    #[test]
    fn public_hops_are_followed_and_private_hops_refused() {
        assert!(redirect_allowed("https://example.com/next", 1));
        assert!(!redirect_allowed("http://127.0.0.1/admin", 1));
        assert!(!redirect_allowed("http://192.168.1.10/", 1));
        assert!(!redirect_allowed("http://localhost/", 1));
    }

    #[test]
    fn hop_limit_stops_a_long_chain() {
        assert!(redirect_allowed("https://example.com/", REDIRECT_LIMIT - 1));
        assert!(!redirect_allowed("https://example.com/", REDIRECT_LIMIT));
    }

    #[test]
    fn page_decodes_by_charset_and_defaults_to_utf8() {
        assert_eq!(decode_page("café".as_bytes(), None), "café");
        assert_eq!(
            decode_page(
                &[0x63, 0x61, 0x66, 0xE9],
                Some("text/html; charset=ISO-8859-1")
            ),
            "café"
        );
    }
}
