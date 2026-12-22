//! Which URLs a knowledge stack may talk to. The web URL policy refuses this machine and the local network; a vector
//! store or an embedder the user runs locally is the one exception, and only for a loopback address typed in full.

use std::net::IpAddr;

use draggy_web::policy::is_private_hostname;
use url::Url;

/// The URL to use for a store or embedder the user typed, or why it is refused. Loopback (`localhost`, `127.x.x.x`,
/// `::1`) passes because the user named it; every other private address (the local network, link-local, cloud
/// metadata) is refused as the web policy refuses it.
pub fn check_endpoint(raw: &str) -> Result<Url, String> {
    let raw = raw.trim();
    if raw.is_empty() {
        return Err("Type the server's address.".to_owned());
    }
    if raw.chars().any(|ch| ch.is_control()) {
        return Err("That address has a control character in it.".to_owned());
    }
    let url = Url::parse(raw).map_err(|_| format!("\"{raw}\" is not a web address."))?;
    if !matches!(url.scheme(), "http" | "https") {
        return Err(format!(
            "Only http and https addresses work here, not {}.",
            url.scheme()
        ));
    }
    if !url.username().is_empty() || url.password().is_some() {
        return Err("Put the API key in its own field, not in the address.".to_owned());
    }
    let host = url.host_str().unwrap_or_default();
    if host.is_empty() {
        return Err("That address has no host.".to_owned());
    }
    if is_loopback(host) {
        return Ok(url);
    }
    if is_private_hostname(host) {
        return Err(format!(
            "{host} is on your local network, which Draggy does not reach. A server on this computer works at localhost or 127.0.0.1."
        ));
    }
    Ok(url)
}

/// `localhost` or a loopback literal, as typed.
fn is_loopback(host: &str) -> bool {
    let host = host.trim_end_matches('.').to_ascii_lowercase();
    if host == "localhost" {
        return true;
    }
    let bare = host.trim_start_matches('[').trim_end_matches(']');
    bare.parse::<IpAddr>()
        .is_ok_and(|address| address.is_loopback())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn loopback_the_user_typed_passes() {
        for url in [
            "http://localhost:6333",
            "http://127.0.0.1:8000/",
            "http://[::1]:6333",
            "https://qdrant.example.com",
        ] {
            assert!(check_endpoint(url).is_ok(), "{url}");
        }
    }

    #[test]
    fn other_private_addresses_are_refused() {
        for url in [
            "http://192.168.1.20:6333",
            "http://10.0.0.5:8000",
            "http://169.254.169.254/latest",
            "http://printer.local:6333",
            "http://[fd00::1]:6333",
            "file:///etc/passwd",
            "http://user:pw@localhost:6333",
            "",
        ] {
            assert!(check_endpoint(url).is_err(), "{url}");
        }
    }
}
