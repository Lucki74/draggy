//! Which addresses the browser pane may open. Only public http and https pages; the refusal text is
//! worded for the model, as the Electron `urlPolicy` was.

use draggy_web::policy::is_private_hostname;
use tauri::Url;

/// The URL to load, or the sentence to tell the model why it was refused.
pub fn check(raw: &str) -> Result<Url, &'static str> {
    check_with(raw, false)
}

/// A web address typed in the bar, where the user may open their own local dev server.
pub fn check_typed(raw: &str) -> Result<Url, &'static str> {
    check_with(raw, true)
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
}
