//! Whose rooms are counted together.

use std::net::{IpAddr, Ipv6Addr, SocketAddr};

use axum::http::HeaderMap;

const FORWARDED: &str = "x-forwarded-for";

/// The network a request came from, or `None` when that cannot be told apart from others.
///
/// Each of the relay's own `proxies` adds the address it was called from to the end of `X-Forwarded-For`. Anything
/// before those is the client's own claim. Without proxies the header is ignored, and a local peer is most likely a
/// proxy that nobody told the relay about, so it stands for everyone behind it.
pub(crate) fn network(peer: Option<IpAddr>, headers: &HeaderMap, proxies: usize) -> Option<IpAddr> {
    let named = proxies
        .checked_sub(1)
        .and_then(|hop| forwarded(headers, hop));
    named
        .or_else(|| peer.filter(|peer| !is_local(peer.to_canonical())))
        .map(prefix)
}

fn entries(headers: &HeaderMap) -> Vec<&[u8]> {
    headers
        .get_all(FORWARDED)
        .iter()
        .flat_map(|value| value.as_bytes().split(|byte| *byte == b','))
        .collect()
}

/// How many addresses a request names in `X-Forwarded-For`. From a client that claims none, that is the number of
/// proxies in front of the relay.
pub(crate) fn hops(headers: &HeaderMap) -> usize {
    entries(headers).len()
}

/// The address `hop` places from the end of `X-Forwarded-For`. Each entry is read on its own, since a client can claim
/// bytes that are no text and its proxy adds to the same value.
fn forwarded(headers: &HeaderMap, hop: usize) -> Option<IpAddr> {
    let entries = entries(headers);
    let entry = std::str::from_utf8(entries.iter().rev().nth(hop)?)
        .ok()?
        .trim();
    let with_port = || entry.parse::<SocketAddr>().map(|address| address.ip());
    entry.parse().or_else(|_| with_port()).ok()
}

/// One IPv4 address, or the /64 that an IPv6 provider gives a single customer.
fn prefix(address: IpAddr) -> IpAddr {
    match address.to_canonical() {
        IpAddr::V6(address) => {
            let [a, b, c, d, ..] = address.segments();
            Ipv6Addr::new(a, b, c, d, 0, 0, 0, 0).into()
        }
        address => address,
    }
}

fn is_local(address: IpAddr) -> bool {
    match address {
        IpAddr::V4(address) => {
            let [first, second, ..] = address.octets();
            // 100.64.0.0/10 is what hosts and VPNs use between their own machines.
            let shared = first == 100 && (64..128).contains(&second);
            address.is_loopback() || address.is_private() || address.is_link_local() || shared
        }
        IpAddr::V6(address) => {
            address.is_loopback() || address.is_unique_local() || address.is_unicast_link_local()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::{HeaderName, HeaderValue};

    fn from(peer: &str, forwarded: &[&str], proxies: usize) -> Option<String> {
        let mut headers = HeaderMap::new();
        for value in forwarded {
            headers.append(FORWARDED, value.parse().unwrap());
        }
        let peer = peer.parse().unwrap();
        network(Some(peer), &headers, proxies).map(|address| address.to_string())
    }

    #[test]
    fn a_forwarded_address_is_ignored_unless_the_relay_has_proxies() {
        let claimed = ["198.51.100.7"];
        assert_eq!(
            from("203.0.113.9", &claimed, 0).as_deref(),
            Some("203.0.113.9")
        );
        assert_eq!(from("127.0.0.1", &claimed, 0), None);
        assert_eq!(
            from("127.0.0.1", &claimed, 1).as_deref(),
            Some("198.51.100.7")
        );
    }

    #[test]
    fn only_what_the_relays_own_proxies_added_counts() {
        let header = ["192.0.2.1, 198.51.100.7", "203.0.113.9:4711"];
        assert_eq!(from("10.0.0.2", &header, 1).as_deref(), Some("203.0.113.9"));
        assert_eq!(
            from("10.0.0.2", &header, 2).as_deref(),
            Some("198.51.100.7")
        );
        let mut headers = HeaderMap::new();
        assert_eq!(hops(&headers), 0);
        for value in header {
            headers.append(FORWARDED, value.parse().unwrap());
        }
        assert_eq!(hops(&headers), 3);
        // Too few entries, or one that is no address, leaves the peer itself.
        assert_eq!(from("10.0.0.2", &header, 4), None);
        assert_eq!(
            from("203.0.113.1", &["unknown"], 1).as_deref(),
            Some("203.0.113.1")
        );
    }

    #[test]
    fn a_claim_that_is_no_text_does_not_hide_the_proxys_entry() {
        let value = HeaderValue::from_bytes(b"\xff, 203.0.113.9").unwrap();
        let headers = HeaderMap::from_iter([(HeaderName::from_static(FORWARDED), value)]);
        let proxy = "10.0.0.2".parse().ok();
        assert_eq!(network(proxy, &headers, 1), "203.0.113.9".parse().ok());
        assert_eq!(network(proxy, &headers, 2), None);
    }

    #[test]
    fn an_ipv6_customer_is_one_network() {
        let first = from("2001:db8:1:2:aaaa::1", &[], 0);
        assert_eq!(first.as_deref(), Some("2001:db8:1:2::"));
        assert_eq!(first, from("2001:db8:1:2:bbbb::2", &[], 0));
        assert_ne!(first, from("2001:db8:1:3::1", &[], 0));
        assert_eq!(
            from("::ffff:203.0.113.9", &[], 0).as_deref(),
            Some("203.0.113.9")
        );
    }

    #[test]
    fn a_local_peer_is_nobody_in_particular() {
        for peer in [
            "::1",
            "10.1.2.3",
            "172.17.0.1",
            "192.168.1.4",
            "100.64.0.1",
            "fd00::1",
            "fe80::1",
            "::ffff:10.1.2.3",
        ] {
            assert_eq!(from(peer, &[], 0), None, "{peer}");
        }
        assert!(from("100.128.0.1", &[], 0).is_some());
    }
}
