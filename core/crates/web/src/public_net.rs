//! Keeps requests to addresses that a model, a page or a public name gave on the public internet. The URL policy reads
//! an address as written; this module checks where its name leads.
//!
//! A fetch needs both halves. [`leads_to_local_network`] asks before the request, which also covers a request that a proxy
//! resolves. [`PublicNet::guard`] holds the connection itself to public addresses, so a name that answers differently
//! the second time gets nowhere. A proxy looks names up itself, so there only the first half applies.

use std::net::{IpAddr, SocketAddr};
use std::sync::Arc;
use std::time::Duration;

use hyper_util::client::proxy::matcher::Matcher;
use url::{Host, Url};

use crate::policy::{is_private_hostname, is_private_ip};

/// How long the check before a request waits for a name. A network where only the proxy knows public names may never
/// answer.
const LOOKUP_WAIT: Duration = Duration::from_secs(3);

/// Whether an address leads to this machine or its local network, as written or by any address its name has now.
/// A name nobody here can look up is not refused: without a proxy the request fails, and with one the proxy decides.
pub async fn leads_to_local_network(url: &str) -> bool {
    let Ok(url) = Url::parse(url) else {
        return false;
    };
    if url.host_str().is_some_and(is_private_hostname) {
        return true;
    }
    let Some(Host::Domain(name)) = url.host() else {
        return false;
    };
    match tokio::time::timeout(LOOKUP_WAIT, tokio::net::lookup_host((name, 0))).await {
        Ok(Ok(found)) => any_local(found.map(|address| address.ip())),
        _ => false,
    }
}

fn any_local(addresses: impl IntoIterator<Item = IpAddr>) -> bool {
    addresses.into_iter().any(is_private_ip)
}

/// Resolves names for a client and drops local addresses. The user's own proxy is the exception: it is often on this
/// machine or its network, and without it nothing can be fetched.
#[derive(Debug, Clone, Default)]
pub struct PublicNet {
    proxies: Arc<[String]>,
}

impl PublicNet {
    /// Knows the proxies reqwest takes from the environment and the system settings.
    pub fn system() -> Self {
        Self::behind(&Matcher::from_system())
    }

    fn behind(proxies: &Matcher) -> Self {
        // One address per scheme, since each scheme can have its own proxy.
        let hosts = ["http://any.invalid/", "https://any.invalid/"]
            .into_iter()
            .filter_map(|target| proxies.intercept(&target.parse().ok()?))
            .filter_map(|proxy| Some(proxy.uri().host()?.to_ascii_lowercase()));
        Self {
            proxies: hosts.collect(),
        }
    }

    /// Puts the check on every connection a client opens to a name. Addresses written as numbers never reach a
    /// resolver, so the caller holds each hop to the URL policy.
    pub fn guard(&self, builder: reqwest::ClientBuilder) -> reqwest::ClientBuilder {
        builder.dns_resolver(Arc::new(self.clone()))
    }
}

impl reqwest::dns::Resolve for PublicNet {
    fn resolve(&self, name: reqwest::dns::Name) -> reqwest::dns::Resolving {
        let host = name.as_str().to_ascii_lowercase();
        let is_proxy = self.proxies.contains(&host);
        Box::pin(async move {
            let found = tokio::net::lookup_host((host.as_str(), 0)).await?;
            let usable: Vec<SocketAddr> = if is_proxy {
                found.collect()
            } else {
                public_addresses(found)
            };
            if usable.is_empty() {
                return Err(format!("{host} resolves only to local addresses").into());
            }
            let addrs: reqwest::dns::Addrs = Box::new(usable.into_iter());
            Ok(addrs)
        })
    }
}

/// The resolved addresses a request may connect to.
fn public_addresses(found: impl IntoIterator<Item = SocketAddr>) -> Vec<SocketAddr> {
    found
        .into_iter()
        .filter(|address| !is_private_ip(address.ip()))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn resolves(net: &PublicNet, name: &str) -> bool {
        reqwest::dns::Resolve::resolve(net, name.parse().unwrap())
            .await
            .is_ok()
    }

    #[test]
    fn resolved_local_addresses_are_dropped() {
        let found: Vec<SocketAddr> = [
            "127.0.0.1:0",
            "10.0.0.5:0",
            "192.168.1.1:0",
            "169.254.169.254:0",
            "[::1]:0",
            "[fd00::1]:0",
            "[fe80::1]:0",
            "[::ffff:127.0.0.1]:0",
            "[64:ff9b::192.168.1.1]:0",
            "93.184.216.34:0",
            "[2606:2800:220:1::1]:0",
            "[64:ff9b::93.184.216.34]:0",
        ]
        .iter()
        .map(|text| text.parse().unwrap())
        .collect();
        let kept: Vec<String> = public_addresses(found)
            .iter()
            .map(|address| address.ip().to_string())
            .collect();
        assert_eq!(
            kept,
            ["93.184.216.34", "2606:2800:220:1::1", "64:ff9b::5db8:d822"]
        );
    }

    #[tokio::test]
    async fn a_name_that_resolves_to_loopback_is_refused() {
        assert!(!resolves(&PublicNet::default(), "localhost").await);
    }

    #[tokio::test]
    async fn the_users_own_proxy_may_be_local_and_no_other_name() {
        let proxies = Matcher::builder().https("http://LocalHost:8080").build();
        assert!(resolves(&PublicNet::behind(&proxies), "localhost").await);

        let elsewhere = Matcher::builder().all("http://proxy.example:8080").build();
        assert!(!resolves(&PublicNet::behind(&elsewhere), "localhost").await);
    }

    #[tokio::test]
    async fn local_addresses_are_told_from_public_ones() {
        assert!(leads_to_local_network("http://localhost:3000/").await);
        assert!(leads_to_local_network("http://192.168.1.1/").await);
        assert!(leads_to_local_network("http://[64:ff9b::7f00:1]/").await);
        assert!(!leads_to_local_network("http://93.184.216.34/").await);
        assert!(!leads_to_local_network("https://nobody.invalid/").await);
    }

    #[test]
    fn one_local_answer_among_public_ones_leads_to_local_network() {
        let answers = |texts: [&str; 2]| texts.map(|text| text.parse::<IpAddr>().unwrap());
        assert!(any_local(answers(["93.184.216.34", "10.0.0.5"])));
        assert!(!any_local(answers(["93.184.216.34", "2606:2800:220:1::1"])));
    }
}
