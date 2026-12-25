//! The request guard that keeps an agent's page off this machine and its network. Names are resolved and
//! every address they give must be public, which the literal check in `policy` cannot see. Redirect hops
//! pause again, so each one passes the same guard.

use std::collections::HashMap;
use std::net::IpAddr;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use hyper_util::client::proxy::matcher::Matcher;
use serde_json::{Value, json};
use tokio::sync::broadcast;

use super::cdp::Cdp;
#[cfg(windows)]
use super::cdp_webview2::{SESSION_KEY, WebView2Cdp};
use super::policy;

const DNS_WAIT: Duration = Duration::from_secs(5);
const DNS_KEEP: Duration = Duration::from_secs(30);
const SCOPE: &str = "browser.guard";

/// What a request paused by the guard needs before it may go on.
#[derive(Debug, PartialEq, Eq)]
enum Verdict {
    Allow,
    Block,
    Resolve(String, u16),
}

/// The part of the guard that needs no network: schemes, the URL policy and literal addresses.
fn first_look(url: &str, resource_type: &str) -> Verdict {
    if matches!(url, "about:blank" | "about:srcdoc") {
        return Verdict::Allow;
    }
    let lower = url.to_ascii_lowercase();
    if lower.starts_with("data:") || lower.starts_with("blob:") {
        return if resource_type == "Document" {
            Verdict::Block
        } else {
            Verdict::Allow
        };
    }
    let Ok(parsed) = policy::check(url) else {
        return Verdict::Block;
    };
    let Some(host) = parsed.host_str() else {
        return Verdict::Block;
    };
    let bare = host.trim_start_matches('[').trim_end_matches(']');
    if bare.parse::<IpAddr>().is_ok() {
        return Verdict::Allow;
    }
    Verdict::Resolve(
        host.to_owned(),
        parsed.port_or_known_default().unwrap_or(443),
    )
}

/// The pane's literal ranges, plus whatever the web reader's own check counts as private.
fn is_private(address: IpAddr) -> bool {
    policy::is_private_host(&address.to_string()) || draggy_web::policy::is_private_ip(address)
}

/// A name whose DNS answer includes any private address is refused. Because Chrome resolves again when dialling,
/// the guard also watches `Network.responseReceived` for a short-TTL rebinding answer that lands on a private IP.
fn all_public(addresses: &[IpAddr]) -> bool {
    !addresses.is_empty() && !addresses.iter().any(|address| is_private(*address))
}

/// Names that only a local network answers for, which a proxy on that network could still reach.
fn is_local_name(host: &str) -> bool {
    let name = host.trim_end_matches('.').to_ascii_lowercase();
    !name.contains('.')
        || [".lan", ".internal", ".intranet", ".home.arpa"]
            .iter()
            .any(|suffix| name.ends_with(suffix))
}

/// What a lookup said about a name: whether it is public, or nothing if it got no answer.
type Looked = Option<bool>;

/// Recent lookups, so a page's many requests to one host resolve once.
#[derive(Default)]
pub struct HostCheck {
    seen: Mutex<HashMap<String, (Instant, Looked)>>,
    /// The proxies to go by instead of the system's.
    proxies: Option<Matcher>,
}

impl HostCheck {
    fn seen(&self) -> std::sync::MutexGuard<'_, HashMap<String, (Instant, Looked)>> {
        self.seen.lock().unwrap_or_else(PoisonError::into_inner)
    }

    async fn look_up(&self, host: &str, port: u16) -> Looked {
        if let Some((at, looked)) = self.seen().get(host).copied()
            && at.elapsed() < DNS_KEEP
        {
            return looked;
        }
        let found = tokio::time::timeout(DNS_WAIT, tokio::net::lookup_host((host, port))).await;
        let addresses: Vec<IpAddr> = match found {
            Ok(Ok(found)) => found.map(|address| address.ip()).collect(),
            _ => Vec::new(),
        };
        let looked = (!addresses.is_empty()).then(|| all_public(&addresses));
        self.seen()
            .insert(host.to_owned(), (Instant::now(), looked));
        looked
    }

    fn goes_through_proxy(&self, url: &str) -> bool {
        let Ok(target) = url.parse() else {
            return false;
        };
        match &self.proxies {
            Some(proxies) => proxies.intercept(&target).is_some(),
            None => Matcher::from_system().intercept(&target).is_some(),
        }
    }

    /// A name with no answer here is left to the proxy that would resolve it, and refused without one.
    async fn is_reachable(&self, url: &str, host: &str, port: u16) -> bool {
        match self.look_up(host, port).await {
            Some(public) => public,
            None => !is_local_name(host) && self.goes_through_proxy(url),
        }
    }
}

/// Whether the agent's page may make this request: public http and https, page-made data and blobs.
/// Names behind a proxy that only it can resolve count as public.
async fn allow_agent_request(url: &str, resource_type: &str, hosts: &HostCheck) -> bool {
    match first_look(url, resource_type) {
        Verdict::Allow => true,
        Verdict::Block => false,
        Verdict::Resolve(host, port) => hosts.is_reachable(url, &host, port).await,
    }
}

/// Answers every request the target pauses until the target goes away.
#[cfg(not(windows))]
pub fn guard_requests<C: Cdp + 'static>(page: Arc<C>, hosts: Arc<HostCheck>) {
    let mut paused = page.subscribe("Fetch.requestPaused");
    tokio::spawn(async move {
        loop {
            match paused.recv().await {
                Ok(params) => {
                    let page = page.clone();
                    let hosts = hosts.clone();
                    tokio::spawn(async move { answer_request(&*page, &params, &hosts).await });
                }
                Err(broadcast::error::RecvError::Lagged(skipped)) => {
                    tracing::warn!(target: SCOPE, skipped, "fetch request events lagged");
                }
                Err(broadcast::error::RecvError::Closed) => break,
            }
        }
    });
}

async fn answer_request<C: Cdp>(page: &C, params: &Value, hosts: &HostCheck) {
    let Some(request_id) = params["requestId"].as_str() else {
        return;
    };
    let url = params["request"]["url"].as_str().unwrap_or_default();
    let resource_type = params["resourceType"].as_str().unwrap_or_default();
    if allow_agent_request(url, resource_type, hosts).await {
        let _ = page
            .call("Fetch.continueRequest", json!({ "requestId": request_id }))
            .await;
    } else {
        tracing::info!(target: SCOPE, resource_type, "request blocked");
        let _ = page
            .call(
                "Fetch.failRequest",
                json!({ "requestId": request_id, "errorReason": "BlockedByClient" }),
            )
            .await;
    }
}

/// Whether a response came straight from a private address: a name that answered differently when the
/// browser dialled it. A local proxy answers on its own port, so a peer port other than the URL's is not one.
pub(super) fn landed_private(params: &Value) -> bool {
    let response = &params["response"];
    let remote = response["remoteIPAddress"].as_str().unwrap_or_default();
    let Ok(address) = remote.trim_matches(['[', ']']).parse::<IpAddr>() else {
        return false;
    };
    let dialled = response["url"]
        .as_str()
        .and_then(|url| tauri::Url::parse(url).ok())
        .and_then(|url| url.port_or_known_default());
    is_private(address) && response["remotePort"].as_u64() == dialled.map(u64::from)
}

/// Turns the guard on for the pane's page or one of its out-of-process frames. Calling it again is
/// harmless. False means the target is not proven guarded and must not be driven.
#[cfg(any(windows, test))]
pub async fn arm<C: Cdp>(page: &C) -> bool {
    let fetch = page.call(
        "Fetch.enable",
        json!({ "patterns": [{ "urlPattern": "*", "requestStage": "Request" }] }),
    );
    // Frames only: a worker's requests pause on its page, and a paused worker could not be guarded.
    let frames = page.call(
        "Target.setAutoAttach",
        json!({
            "autoAttach": true,
            "waitForDebuggerOnStart": true,
            "flatten": true,
            "filter": [{ "type": "iframe" }],
        }),
    );
    let (fetch, frames) = (fetch.await, frames.await);
    let _ = page.call("Network.enable", json!({})).await;
    // A service worker's requests would not pause here.
    let _ = page
        .call("Network.setBypassServiceWorker", json!({ "bypass": true }))
        .await;
    fetch.is_ok() && frames.is_ok()
}

/// Guards the agent's pane tab on Windows for as long as its webview lives.
#[cfg(windows)]
pub fn guard_pane(page: WebView2Cdp) {
    let page = Arc::new(page);
    let hosts = Arc::new(HostCheck::default());
    let mut paused = page.subscribe("Fetch.requestPaused");
    let mut responses = page.subscribe("Network.responseReceived");
    let mut attached = page.subscribe("Target.attachedToTarget");
    tauri::async_runtime::spawn(async move {
        arm(&*page).await;
        loop {
            tokio::select! {
                event = paused.recv() => match event {
                    Ok(params) => {
                        // A frame's request is answered on the frame's own session.
                        let target = match params[SESSION_KEY].as_str() {
                            Some(id) => Arc::new(page.session(id)),
                            None => page.clone(),
                        };
                        let hosts = hosts.clone();
                        tauri::async_runtime::spawn(async move {
                            answer_request(&*target, &params, &hosts).await;
                        });
                    }
                    Err(broadcast::error::RecvError::Lagged(skipped)) => {
                        tracing::warn!(target: SCOPE, skipped, "fetch request events lagged");
                    }
                    Err(broadcast::error::RecvError::Closed) => break,
                },
                event = responses.recv() => match event {
                    Ok(params) if landed_private(&params) => {
                        tracing::warn!(target: SCOPE, "leaving the page after a response from a private IP");
                        let _ = page.call("Page.navigate", json!({ "url": "about:blank" })).await;
                    }
                    Err(broadcast::error::RecvError::Closed) => break,
                    _ => {}
                },
                event = attached.recv() => match event {
                    Ok(params) => {
                        let Some(id) = params["sessionId"].as_str() else { continue };
                        let frame = page.session(id);
                        tauri::async_runtime::spawn(async move {
                            // An unguarded frame stays paused, so it never loads.
                            if arm(&frame).await {
                                let _ = frame.call("Runtime.runIfWaitingForDebugger", json!({})).await;
                            }
                        });
                    }
                    Err(broadcast::error::RecvError::Closed) => break,
                    Err(broadcast::error::RecvError::Lagged(skipped)) => {
                        tracing::warn!(target: SCOPE, skipped, "frame attach events lagged");
                    }
                },
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::browser::cdp::fake::FakeCdp;

    #[test]
    fn the_guard_lets_public_pages_and_page_data_through_only() {
        assert_eq!(first_look("about:blank", "Document"), Verdict::Allow);
        assert_eq!(
            first_look("https://example.com/a", "Document"),
            Verdict::Resolve("example.com".to_owned(), 443)
        );
        assert_eq!(
            first_look("http://example.com:8080/", "Script"),
            Verdict::Resolve("example.com".to_owned(), 8080)
        );
        assert_eq!(
            first_look("https://93.184.216.34/", "Document"),
            Verdict::Allow
        );
        assert_eq!(
            first_look("data:image/png;base64,AA", "Image"),
            Verdict::Allow
        );
        assert_eq!(
            first_look("blob:https://example.com/1", "Image"),
            Verdict::Allow
        );
        for (url, kind) in [
            ("data:text/html,<h1>x</h1>", "Document"),
            ("blob:https://example.com/1", "Document"),
            ("file:///etc/passwd", "Document"),
            ("chrome://settings/", "Document"),
            ("devtools://devtools/bundled/inspector.html", "Document"),
            ("tauri://localhost/", "Document"),
            ("javascript:alert(1)", "Document"),
            ("http://localhost:1420/", "Document"),
            ("http://127.0.0.1:18080/v1/models", "XHR"),
            ("http://192.168.1.1/", "Document"),
            ("http://[::1]/", "Fetch"),
            ("http://169.254.169.254/latest/meta-data", "XHR"),
            ("http://printer.local/", "Image"),
        ] {
            assert_eq!(first_look(url, kind), Verdict::Block, "{url}");
        }
    }

    #[test]
    fn a_name_with_any_private_answer_is_refused() {
        let public: IpAddr = "93.184.216.34".parse().unwrap();
        let private: IpAddr = "192.168.1.5".parse().unwrap();
        let loopback: IpAddr = "::1".parse().unwrap();
        assert!(all_public(&[public]));
        assert!(!all_public(&[public, private]));
        assert!(!all_public(&[loopback]));
        assert!(!all_public(&[]));
    }

    fn behind(proxies: Matcher) -> HostCheck {
        HostCheck {
            proxies: Some(proxies),
            ..HostCheck::default()
        }
    }

    #[tokio::test]
    async fn an_unresolvable_name_is_refused() {
        let hosts = behind(Matcher::builder().build());
        assert!(!allow_agent_request("https://name.invalid/", "Document", &hosts).await);
        assert!(!allow_agent_request("http://10.0.0.1/", "Document", &hosts).await);
        assert!(allow_agent_request("about:blank", "Document", &hosts).await);
    }

    #[tokio::test]
    async fn a_proxy_is_left_the_names_only_it_can_resolve() {
        let proxies = Matcher::builder()
            .all("http://127.0.0.1:7890")
            .no("direct.invalid")
            .build();
        let hosts = behind(proxies);
        assert!(allow_agent_request("https://name.invalid/", "Document", &hosts).await);
        for url in [
            "https://direct.invalid/",
            "http://127.0.0.1:7890/",
            "http://192.168.1.1/",
            "http://localhost/",
            "http://printer.local/",
            "http://router/",
            "http://nas.lan./",
            "http://db.internal/",
        ] {
            assert!(!allow_agent_request(url, "Document", &hosts).await, "{url}");
        }
    }

    #[tokio::test]
    async fn a_paused_request_to_a_private_address_is_failed() {
        let page = FakeCdp::default();
        for url in ["http://192.168.0.1/", "https://name.invalid/"] {
            let params =
                json!({ "requestId": "1", "request": { "url": url }, "resourceType": "Document" });
            answer_request(&page, &params, &behind(Matcher::builder().build())).await;
        }
        assert_eq!(page.methods(), ["Fetch.failRequest", "Fetch.failRequest"]);
    }

    #[tokio::test]
    async fn a_tab_whose_guard_fails_is_not_proven_guarded() {
        let page = FakeCdp::default();
        assert!(arm(&page).await);
        page.fail("Fetch.enable", "gone");
        assert!(!arm(&page).await);
    }

    #[test]
    fn only_a_direct_response_from_a_private_address_counts() {
        let from = |ip: &str, port: u16| {
            landed_private(&json!({ "response": {
                "url": "https://example.com/", "remoteIPAddress": ip, "remotePort": port
            } }))
        };
        assert!(from("127.0.0.1", 443));
        assert!(from("[fd00::1]", 443));
        assert!(!from("93.184.216.34", 443));
        assert!(!from("127.0.0.1", 7890));
    }
}
