//! Keeps requests to addresses that a model, a page or a public name gave on the public internet. The URL policy reads
//! an address as written; this module checks where its name leads.
//!
//! A fetch needs both halves, for its first address and for each redirect. [`PublicNet::leads_to_local_network`] asks
//! before the request, which also covers a request that a proxy resolves. [`PublicNet::guard`] holds the connection
//! itself to public addresses, so a name that answers differently the second time gets nowhere. A proxy looks names up
//! itself, so there only the first half applies.

use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use hyper_util::client::proxy::matcher::Matcher;
use url::{Host, Url};

use crate::policy::{is_private_hostname, is_private_ip};

/// How long the check before a request waits for a name. A network where only the proxy knows public names may never
/// answer.
const LOOKUP_WAIT: Duration = Duration::from_secs(3);

fn local_among(found: impl IntoIterator<Item = SocketAddr>) -> Vec<SocketAddr> {
    found
        .into_iter()
        .filter(|address| is_private_ip(address.ip()))
        .collect()
}

/// Resolves names for a client and drops local addresses. The user's own proxy is the exception: it is often on this
/// machine or its network, and without it nothing can be fetched.
#[derive(Debug, Clone, Default)]
pub struct PublicNet {
    proxies: Arc<[String]>,
    /// Tells which requests a proxy carries. `None` stands for no proxy.
    rules: Option<Arc<Matcher>>,
    /// Names a test gives an address, since no public name leads to a local one everywhere.
    #[cfg(test)]
    names: Arc<[(&'static str, std::net::IpAddr)]>,
}

impl PublicNet {
    /// Knows the proxies reqwest takes from the environment and the system settings.
    pub fn system() -> Self {
        Self::behind(Matcher::from_system())
    }

    /// Knows these proxies instead of the system's.
    pub fn behind(proxies: Matcher) -> Self {
        // One address per scheme, since each scheme can have its own proxy.
        let hosts = ["http://any.invalid/", "https://any.invalid/"]
            .into_iter()
            .filter_map(|target| proxies.intercept(&target.parse().ok()?))
            .filter_map(|proxy| Some(proxy.uri().host()?.to_ascii_lowercase()));
        Self {
            proxies: hosts.collect(),
            rules: Some(Arc::new(proxies)),
            #[cfg(test)]
            names: Arc::default(),
        }
    }

    #[cfg(test)]
    pub(crate) fn with_names(names: &[(&'static str, &str)]) -> Self {
        Self {
            names: names
                .iter()
                .map(|(name, address)| (*name, address.parse().unwrap()))
                .collect(),
            ..Self::default()
        }
    }

    /// Whether an address leads to this machine or its local network, as written or by any address its name has now.
    ///
    /// A name that cannot be looked up here is not refused. On a network where only the proxy knows public names, every
    /// lookup fails or never ends, and refusing them would leave nothing to read. Without a proxy the request itself
    /// fails. The proxy's own name is refused then, because [`Self::guard`] lets it through on any port.
    pub async fn leads_to_local_network(&self, url: &str) -> bool {
        let Ok(url) = Url::parse(url) else {
            return false;
        };
        if url.host_str().is_some_and(is_private_hostname) {
            return true;
        }
        let Some(Host::Domain(name)) = url.host() else {
            return false;
        };
        match self.local_addresses(name).await {
            Some(local) => !local.is_empty(),
            None => self.proxies.iter().any(|proxy| proxy == name),
        }
    }

    /// The local addresses that a server's name has now, to connect to and nowhere else. Empty when there are none, and
    /// when a proxy carries the request, because the proxy may find another server under the same name.
    pub async fn direct_local_addresses(&self, url: &Url) -> Vec<SocketAddr> {
        match url.host() {
            Some(Host::Domain(name)) if !self.is_proxied(url) => {
                self.local_addresses(name).await.unwrap_or_default()
            }
            _ => Vec::new(),
        }
    }

    /// Whether a proxy carries a request to this address.
    pub fn is_proxied(&self, url: &Url) -> bool {
        let target = url.as_str().parse();
        let carries = |rules: &Arc<Matcher>| target.is_ok_and(|to| rules.intercept(&to).is_some());
        self.rules.as_ref().is_some_and(carries)
    }

    /// The local addresses among those a name has now, or `None` when it cannot be looked up. Their port is 0, which a
    /// client replaces with the port of the address it opens.
    async fn local_addresses(&self, name: &str) -> Option<Vec<SocketAddr>> {
        let look_up = tokio::time::timeout(LOOKUP_WAIT, self.look_up(name));
        Some(local_among(look_up.await.ok()?.ok()?))
    }

    async fn look_up(&self, name: &str) -> std::io::Result<Vec<SocketAddr>> {
        #[cfg(test)]
        if let Some((_, address)) = self.names.iter().find(|(known, _)| *known == name) {
            return Ok(vec![SocketAddr::new(*address, 0)]);
        }
        Ok(tokio::net::lookup_host((name, 0)).await?.collect())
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
        let net = self.clone();
        Box::pin(async move {
            let found = net.look_up(&host).await?;
            // Only the name is known here, not the port.
            let usable = if net.proxies.contains(&host) {
                found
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
            "224.0.0.251:0",
            "255.255.255.255:0",
            "[ff02::fb]:0",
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
        assert!(resolves(&PublicNet::behind(proxies), "localhost").await);

        let elsewhere = Matcher::builder().all("http://proxy.example:8080").build();
        assert!(!resolves(&PublicNet::behind(elsewhere), "localhost").await);
    }

    #[tokio::test]
    async fn local_addresses_are_told_from_public_ones() {
        let net = PublicNet::with_names(&[("router.example", "192.168.1.1")]);
        assert!(net.leads_to_local_network("http://localhost:3000/").await);
        assert!(net.leads_to_local_network("http://192.168.1.1/").await);
        assert!(
            net.leads_to_local_network("http://[64:ff9b::7f00:1]/")
                .await
        );
        assert!(net.leads_to_local_network("http://Router.example/").await);
        assert!(!net.leads_to_local_network("http://93.184.216.34/").await);
        assert!(!net.leads_to_local_network("https://nobody.invalid/").await);
    }

    #[tokio::test]
    async fn the_proxys_own_name_is_no_page_even_when_it_cannot_be_looked_up() {
        let proxies = Matcher::builder().all("http://proxy.invalid:8080").build();
        let net = PublicNet::behind(proxies);
        assert!(
            net.leads_to_local_network("http://proxy.invalid:9000/")
                .await
        );
        assert!(
            !net.leads_to_local_network("http://only-the-proxy.invalid/")
                .await
        );
    }

    #[tokio::test]
    async fn a_name_tells_where_a_server_is_only_without_a_proxy() {
        let proxies = Matcher::builder()
            .all("http://proxy.example:8080")
            .no("direct.example")
            .build();
        let names = [
            ("direct.example", "192.168.1.20"),
            ("proxied.example", "192.168.1.20"),
            ("public.example", "93.184.216.34"),
        ];
        let net = PublicNet {
            names: PublicNet::with_names(&names).names,
            ..PublicNet::behind(proxies)
        };
        let local = async |url: &str| net.direct_local_addresses(&Url::parse(url).unwrap()).await;
        assert_eq!(
            local("https://direct.example:8443/mcp").await,
            ["192.168.1.20:0".parse().unwrap()]
        );
        assert!(local("https://proxied.example/mcp").await.is_empty());
        assert!(local("https://public.example/mcp").await.is_empty());
        assert!(net.leads_to_local_network("https://proxied.example/").await);
    }

    #[test]
    fn one_local_answer_among_public_ones_leads_to_local_network() {
        let answers = |texts: [&str; 2]| texts.map(|text| text.parse::<SocketAddr>().unwrap());
        let mixed = local_among(answers(["93.184.216.34:0", "10.0.0.5:0"]));
        assert_eq!(mixed, ["10.0.0.5:0".parse().unwrap()]);
        assert!(local_among(answers(["93.184.216.34:0", "[2606:2800:220:1::1]:0"])).is_empty());
    }
}
