//! Which addresses the browser pane may open. Only public http and https pages; the refusal text is
//! worded for the model, as the Electron `urlPolicy` was.

use std::net::{Ipv4Addr, Ipv6Addr};

use draggy_web::policy::is_private_hostname;
use regex::Regex;
use tauri::Url;

/// The URL to load, or the sentence to tell the model why it was refused.
pub fn check(raw: &str) -> Result<Url, &'static str> {
    check_with(raw, false)
}

/// A web address typed in the bar, where the user may open their own local dev server.
pub fn check_typed(raw: &str) -> Result<Url, &'static str> {
    check_with(raw, true)
}

/// What the user typed in the address bar: an address, with or without its scheme, or else a search.
pub fn typed_url(raw: &str) -> Option<Url> {
    let value = raw.trim();
    if value.is_empty() {
        return None;
    }
    let has_scheme = Regex::new(r"(?i)^[a-z][a-z0-9+.-]*://").is_ok_and(|re| re.is_match(value));
    if has_scheme {
        return check_typed(value).ok();
    }
    if let Some(scheme) = scheme_for(value) {
        return check_typed(&format!("{scheme}://{value}")).ok();
    }
    check_typed(&format!(
        "https://duckduckgo.com/?q={}",
        encode_query(value)
    ))
    .ok()
}

/// The scheme for text that names a host outright: `localhost`, an IP address, `name:port` or a name with a dot.
/// This machine and its network get http, as a dev server or router rarely has a certificate.
fn scheme_for(value: &str) -> Option<&'static str> {
    let place = value.split(['/', '?', '#']).next().unwrap_or_default();
    if place.contains(char::is_whitespace) {
        return None;
    }
    let (host, port) = match place.rsplit_once(':') {
        Some((host, port)) if !place.ends_with(']') => (host, Some(port)),
        _ => (place, None),
    };
    let private = is_private_host(host);
    // Digits alone are a ratio, a time or a number to search for, though a URL parser reads them as an address.
    let named = host.chars().any(char::is_alphabetic)
        && host
            .chars()
            .all(|c| c.is_alphanumeric() || matches!(c, '-' | '_' | '.'));
    let port_fits = port.is_none_or(|port| port.parse::<u16>().is_ok_and(|port| port > 0));
    let bracketed = host
        .strip_prefix('[')
        .and_then(|rest| rest.strip_suffix(']'));
    let ip = host.parse::<Ipv4Addr>().is_ok()
        || bracketed.is_some_and(|inside| inside.parse::<Ipv6Addr>().is_ok());
    let outright = port_fits && (ip || named && (private || port.is_some()));
    let dotted = place
        .split_once('.')
        .is_some_and(|(name, rest)| !name.is_empty() && rest.chars().count() >= 2);
    // Only the local network knows a name without a dot.
    let local = private || named && !host.contains('.');
    (outright || dotted).then_some(if local { "http" } else { "https" })
}

/// `encodeURIComponent`, for the search fallback.
fn encode_query(text: &str) -> String {
    text.bytes()
        .map(|b| match b {
            b'A'..=b'Z'
            | b'a'..=b'z'
            | b'0'..=b'9'
            | b'-'
            | b'_'
            | b'.'
            | b'!'
            | b'~'
            | b'*'
            | b'\''
            | b'('
            | b')' => (b as char).to_string(),
            _ => format!("%{b:02X}"),
        })
        .collect()
}

fn check_with(raw: &str, allow_private: bool) -> Result<Url, &'static str> {
    let trimmed = raw.trim();
    if trimmed.chars().any(|c| c.is_ascii_control()) {
        return Err(INVALID);
    }
    let url = Url::parse(trimmed).map_err(|_| INVALID)?;
    if !matches!(url.scheme(), "http" | "https") {
        return Err(PROTOCOL);
    }
    let Some(host) = url.host_str().filter(|h| !h.is_empty()) else {
        return Err(NO_HOST);
    };
    if !allow_private && is_private_host(host) {
        return Err(PRIVATE);
    }
    Ok(url)
}

pub const INVALID: &str =
    "That is not a valid web address. Only http:// and https:// pages can be read.";
pub const PROTOCOL: &str = "Refused: that address scheme cannot be opened. Only http:// and https:// pages can be read, so local files and app-internal addresses are out of reach. Tell the user this rather than trying another way in.";
pub const NO_HOST: &str = "That address has no host, so there is nothing to fetch.";
pub const PRIVATE: &str = "Refused: that address is on this machine or its local network, which is not reachable from here. Only public web pages can be read.";

/// True for names and literals on this machine or its network. Checked literally, by the rule the page reader uses;
/// `draggy_web::public_net` checks where a name leads.
pub fn is_private_host(host: &str) -> bool {
    is_private_hostname(host)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn public_web_addresses_pass() {
        assert!(check("https://example.com/a?b=1").is_ok());
        assert!(check("http://93.184.216.34/").is_ok());
    }

    #[test]
    fn other_schemes_are_refused_with_the_protocol_sentence() {
        assert_eq!(check("file:///C:/Users/x/.aws/credentials"), Err(PROTOCOL));
        assert_eq!(check("tauri://localhost/"), Err(PROTOCOL));
    }

    #[test]
    fn private_and_local_hosts_are_refused() {
        for raw in [
            "http://localhost:8080/",
            "http://127.0.0.1/",
            "http://10.1.2.3/",
            "http://192.168.0.1/",
            "http://172.20.0.1/",
            "http://169.254.169.254/latest",
            "http://100.64.0.1/",
            "http://[::1]/",
            "http://[fd00::1]/",
            "http://[::ffff:127.0.0.1]/",
            "http://[64:ff9b::7f00:1]/",
            "http://[2002:c0a8:1::]/",
            "http://printer.local/",
            "http://app.localhost/",
            "http://localhost./",
        ] {
            assert_eq!(check(raw), Err(PRIVATE), "{raw}");
        }
    }

    #[test]
    fn malformed_and_control_character_addresses_are_invalid() {
        assert_eq!(check(""), Err(INVALID));
        assert_eq!(check("not a url"), Err(INVALID));
        assert_eq!(check("https://exa\nmple.com/"), Err(INVALID));
    }

    #[test]
    fn public_ranges_next_to_private_ones_pass() {
        assert!(!is_private_host("172.32.0.1"));
        assert!(!is_private_host("100.128.0.1"));
        assert!(!is_private_host("[2001:db8::1]"));
    }

    fn opens(raw: &str) -> String {
        typed_url(raw).map_or_else(String::new, |url| url.to_string())
    }

    #[test]
    fn a_typed_address_on_this_machine_or_network_opens_over_http() {
        for (typed, opened) in [
            ("localhost:3000", "http://localhost:3000/"),
            ("localhost", "http://localhost/"),
            (
                "LocalHost:5173/app?a=1#top",
                "http://localhost:5173/app?a=1#top",
            ),
            ("localhost:3000#top", "http://localhost:3000/#top"),
            ("app.localhost:8080", "http://app.localhost:8080/"),
            ("127.0.0.1:3000", "http://127.0.0.1:3000/"),
            ("192.168.1.1", "http://192.168.1.1/"),
            ("10.0.0.7/admin", "http://10.0.0.7/admin"),
            ("[::1]:8080", "http://[::1]:8080/"),
            ("printer.local", "http://printer.local/"),
            ("nas:5000", "http://nas:5000/"),
            ("my-pc:8080/files", "http://my-pc:8080/files"),
        ] {
            assert_eq!(opens(typed), opened, "{typed}");
        }
    }

    #[test]
    fn a_typed_public_address_opens_over_https() {
        for (typed, opened) in [
            ("example.com/a", "https://example.com/a"),
            ("example.com:8443", "https://example.com:8443/"),
            ("93.184.216.34", "https://93.184.216.34/"),
            ("[2606:4700::1111]", "https://[2606:4700::1111]/"),
            ("http://localhost:3000/", "http://localhost:3000/"),
        ] {
            assert_eq!(opens(typed), opened, "{typed}");
        }
    }

    #[test]
    fn other_typed_text_is_a_search() {
        assert_eq!(
            opens("how tall is everest"),
            "https://duckduckgo.com/?q=how%20tall%20is%20everest"
        );
        for words in [
            "everest",
            "localhost not working",
            "localhost:3000 refused to connect",
            "16:9",
            "12:30",
            "std::vec",
            "c#.net",
            "[note]",
            "10",
            "note:",
            "todo:buy",
            "nas:99999",
            "define:entropy",
        ] {
            assert!(
                opens(words).starts_with("https://duckduckgo.com/?q="),
                "{words}"
            );
        }
        assert!(typed_url("file:///etc/passwd").is_none());
        assert!(typed_url(" ").is_none());
    }

    #[test]
    fn a_typed_local_address_stays_refused_for_the_model() {
        for typed in [
            "localhost:3000",
            "127.0.0.1:3000",
            "[::1]:8080",
            "printer.local",
        ] {
            assert_eq!(check(&opens(typed)), Err(PRIVATE), "{typed}");
        }
    }
}
