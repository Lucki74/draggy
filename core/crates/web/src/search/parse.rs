//! Parses scraped result pages, then normalises them.

use std::collections::HashSet;

use base64::Engine as _;
use scraper::Html;
use serde_json::Value;
use url::Url;

use super::{Provider, RESULT_LIMIT, SearchResult, dom};
use crate::html;
use crate::http::HttpError;

/// Why an engine gave no results.
#[derive(Debug, thiserror::Error)]
pub enum ProviderError {
    #[error("blocked: {0}")]
    Blocked(String),
    #[error("invalid body")]
    InvalidBody,
    #[error(transparent)]
    Http(#[from] HttpError),
}

/// The results in one engine's page. `page_url` is the address that answered, which scraped links resolve against.
pub fn parse_response(
    provider: Provider,
    page_url: &str,
    status: u16,
    body: &str,
) -> Result<Vec<SearchResult>, ProviderError> {
    match provider {
        Provider::DuckDuckGo => parse_page(page_url, status, body, dom::duckduckgo_rows),
        Provider::Startpage => parse_page(page_url, status, body, dom::startpage_rows),
        Provider::DuckDuckGoLite => parse_page(page_url, status, body, dom::lite_rows),
        Provider::BraveHtml => parse_page(page_url, status, body, dom::brave_html_rows),
        Provider::Ecosia => parse_page(page_url, status, body, dom::ecosia_rows),
        Provider::Yahoo => parse_page(page_url, status, body, dom::yahoo_rows),
        Provider::Bing => parse_page(page_url, status, body, dom::bing_rows),
        Provider::Mojeek => parse_page(page_url, status, body, dom::mojeek_rows),
    }
}

/// A scraped page. Links resolve against its `<base href>`. Page scripts do not run here, so a page that fills in with JavaScript parses empty (see mod.rs).
/// An empty page answered with 202, 403 or 429 is a throttle (DuckDuckGo answers bursts with a bare 202, Mojeek a 403), so it counts as a block and not as an empty web.
fn parse_page(
    page_url: &str,
    status: u16,
    body: &str,
    extract: fn(&Html, &Url) -> Vec<Value>,
) -> Result<Vec<SearchResult>, ProviderError> {
    let page = Url::parse(page_url).map_err(|_| ProviderError::InvalidBody)?;
    let document = html::parse(body);
    let base = dom::document_base(&document, &page);
    let rows = extract(&document, &base);
    if rows.is_empty() {
        // Any status but a plain 200 range with no rows is a refusal, not an empty web (Yahoo's bot check ends in a bare 500).
        if status == 202 || !(200..300).contains(&status) {
            return Err(ProviderError::Blocked("rate-limited".to_owned()));
        }
        // Yahoo sends suspected bots through its /_bv/ verification redirect.
        if page.path().starts_with("/_bv/") {
            return Err(ProviderError::Blocked("captcha".to_owned()));
        }
        // Startpage serves an Anubis proof-of-work page with 200 and no block wording; Bing's challenge page holds a captcha frame.
        if dom::has(
            &document,
            "#anubis_challenge, #anubis_version, #b_captcha, iframe[src*='challenges.cloudflare.com']",
        ) {
            return Err(ProviderError::Blocked("captcha".to_owned()));
        }
        let (title, text) = dom::page_text(&document);
        if let Some(reason) = block_reason(&title, &text) {
            return Err(ProviderError::Blocked(reason.to_owned()));
        }
    }
    Ok(normalise_results(&Value::Array(rows)))
}

/// Names a block page from its title and text, or None. The phrases are matched case-insensitively.
pub fn block_reason(title: &str, text: &str) -> Option<&'static str> {
    const RULES: [(&str, &[&str]); 3] = [
        (
            "unusual-traffic",
            &[
                "unusual traffic",
                "bots use duckduckgo too",
                "anomaly in the request",
                "automated requests",
                "unusual activity",
                "automated queries",
            ],
        ),
        (
            "captcha",
            &[
                "captcha",
                "verify you are human",
                "verify you're human",
                "are you a robot",
                "are you human",
                "not a robot",
                "select all squares",
            ],
        ),
        (
            "consent",
            &[
                "before you continue to google",
                "consent.google",
                "before you continue",
                "cookie consent",
                "accept all cookies",
            ],
        ),
    ];
    let joined = format!("{title} {text}").to_lowercase();
    let haystack = joined.split_whitespace().collect::<Vec<_>>().join(" ");
    RULES
        .iter()
        .find(|(_, phrases)| phrases.iter().any(|phrase| haystack.contains(phrase)))
        .map(|(reason, _)| *reason)
}

static NULL: Value = Value::Null;

/// `value[key]`, which is undefined (null here) for anything that is not an object.
fn field<'a>(value: &'a Value, key: &str) -> &'a Value {
    value
        .as_object()
        .and_then(|map| map.get(key))
        .unwrap_or(&NULL)
}

/// Keeps entries with a title and an http(s) url, unwraps redirector links, drops repeated urls and caps the list.
pub fn normalise_results(raw: &Value) -> Vec<SearchResult> {
    let Some(entries) = raw.as_array() else {
        return Vec::new();
    };
    let mut seen = HashSet::new();
    let mut results = Vec::new();
    for entry in entries {
        let raw_url = draggy_js::text_or_empty(field(entry, "url"));
        let url = unwrap_redirect(draggy_js::trim(&raw_url));
        let title = draggy_js::trim(&draggy_js::text_or_empty(field(entry, "title"))).to_owned();
        if title.is_empty() || !is_http_url(&url) || !seen.insert(canonical_url(&url)) {
            continue;
        }
        let snippet = draggy_js::utf16_prefix(
            draggy_js::trim(&draggy_js::text_or_empty(field(entry, "snippet"))),
            500,
        );
        results.push(SearchResult {
            title,
            url,
            snippet,
        });
        if results.len() >= RESULT_LIMIT {
            break;
        }
    }
    results
}

/// DuckDuckGo, Yahoo and Bing links go through a redirector. The real destination is what the model should see.
pub fn unwrap_redirect(url: &str) -> String {
    let Ok(parsed) = Url::parse(url) else {
        return url.to_owned();
    };
    let host = parsed.host_str().unwrap_or_default();
    // Bing keeps the destination in `u`, as `a1` and then URL-safe base64.
    if (host == "www.bing.com" || host == "bing.com") && parsed.path() == "/ck/a" {
        let decoded = parsed
            .query_pairs()
            .find(|(key, _)| key.as_ref() == "u")
            .and_then(|(_, value)| {
                let encoded = value.strip_prefix("a1")?.trim_end_matches('=').to_owned();
                let bytes = base64::engine::general_purpose::URL_SAFE_NO_PAD
                    .decode(encoded)
                    .ok()?;
                String::from_utf8(bytes).ok()
            });
        return match decoded {
            Some(target) if is_http_url(&target) => target,
            _ => url.to_owned(),
        };
    }
    // Yahoo keeps the destination percent-encoded in a `/RU=.../` path segment.
    if host == "r.search.yahoo.com" {
        let target = parsed
            .path()
            .split('/')
            .find_map(|segment| segment.strip_prefix("RU="));
        let decoded = target.and_then(|t| {
            let pair = format!("u={t}");
            url::form_urlencoded::parse(pair.as_bytes())
                .next()
                .map(|(_, v)| v.into_owned())
        });
        return match decoded {
            Some(target) if is_http_url(&target) => target,
            _ => url.to_owned(),
        };
    }
    if host != "duckduckgo.com" && !host.ends_with(".duckduckgo.com") {
        return url.to_owned();
    }
    match parsed.query_pairs().find(|(key, _)| key.as_ref() == "uddg") {
        Some((_, target)) if is_http_url(&target) => target.into_owned(),
        _ => url.to_owned(),
    }
}

/// `/^https?:\/\//i`
fn is_http_url(url: &str) -> bool {
    let lower = url.to_ascii_lowercase();
    lower.starts_with("http://") || lower.starts_with("https://")
}

/// One key for a page however it was linked: tracking parameters, AMP markers, the fragment and a trailing slash go.
/// The host is only lowercased, because a www host and its bare twin can serve different pages.
pub fn canonical_url(url: &str) -> String {
    let Ok(parsed) = Url::parse(url) else {
        return url.to_owned();
    };
    let mut path = parsed
        .path()
        .split('/')
        .filter(|segment| !segment.eq_ignore_ascii_case("amp"))
        .collect::<Vec<_>>()
        .join("/");
    if !path.starts_with('/') {
        path.insert(0, '/');
    }
    if path.len() > 1 && path.ends_with('/') {
        path.pop();
    }
    let kept: Vec<&str> = parsed
        .query()
        .unwrap_or_default()
        .split('&')
        .filter(|pair| !pair.is_empty() && !is_dropped_param(pair))
        .collect();
    let host = parsed.host_str().unwrap_or_default();
    let port = parsed
        .port()
        .map_or(String::new(), |port| format!(":{port}"));
    let query = if kept.is_empty() {
        String::new()
    } else {
        format!("?{}", kept.join("&"))
    };
    format!("{}://{host}{port}{path}{query}", parsed.scheme())
}

/// A tracking parameter or an AMP switch, given as a raw `name=value` pair.
fn is_dropped_param(pair: &str) -> bool {
    let (name, value) = pair.split_once('=').unwrap_or((pair, ""));
    let name = name.to_ascii_lowercase();
    let value = value.to_ascii_lowercase();
    const TRACKING: [&str; 9] = [
        "gclid", "fbclid", "mc_cid", "mc_eid", "ref", "ref_src", "igshid", "yclid", "msclkid",
    ];
    name.starts_with("utm_")
        || TRACKING.contains(&name.as_str())
        || (name == "amp" && value == "1")
        || (name == "outputtype" && value == "amp")
}

/// The host without a leading `www.`, or an empty string when the url does not parse.
pub fn domain_of(url: &str) -> String {
    let host = Url::parse(url)
        .ok()
        .and_then(|parsed| parsed.host_str().map(str::to_lowercase))
        .unwrap_or_default();
    host.strip_prefix("www.")
        .map_or(host.clone(), str::to_owned)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_throttled_page_is_a_block() {
        let url = "https://html.duckduckgo.com/html/?q=x";
        let blocked = parse_response(Provider::DuckDuckGo, url, 202, "<html><body></body></html>");
        assert!(matches!(blocked, Err(ProviderError::Blocked(reason)) if reason == "rate-limited"));
        let empty = parse_response(Provider::DuckDuckGo, url, 200, "<html><body></body></html>");
        assert!(matches!(empty, Ok(rows) if rows.is_empty()));
    }

    #[test]
    fn yahoo_bot_check_is_a_block() {
        let failed = parse_response(
            Provider::Yahoo,
            "https://search.yahoo.com/search?p=x",
            500,
            "",
        );
        assert!(matches!(failed, Err(ProviderError::Blocked(reason)) if reason == "rate-limited"));
        let check = parse_response(
            Provider::Yahoo,
            "https://search.yahoo.com/_bv/v.gif?orig=%2Fsearch",
            200,
            "<html><body></body></html>",
        );
        assert!(matches!(check, Err(ProviderError::Blocked(reason)) if reason == "captcha"));
    }

    #[test]
    fn anubis_challenge_is_a_block() {
        let body = r#"<html><head><script id="anubis_challenge" type="application/json">{}</script></head>
            <body>Verifying your request... Loading...</body></html>"#;
        let blocked = parse_response(
            Provider::Startpage,
            "https://www.startpage.com/sp/search?query=q",
            200,
            body,
        );
        assert!(matches!(blocked, Err(ProviderError::Blocked(reason)) if reason == "captcha"));
    }

    #[test]
    fn ecosia_reads_organic_results_and_skips_ads() {
        let body = r#"<html><head><title>q - Ecosia</title></head><body>
            <div data-test-id="mainline-result-ad"><a data-test-id="result-link" href="https://ads.example/x">Ad</a></div>
            <article data-test-id="organic-result"><div class="result__title"><a data-test-id="result-link" href="https://en.wikipedia.org/wiki/Large_language_model">Large language model - Wikipedia</a></div>
            <p data-test-id="result-description">A large language model is a language model trained on text.</p></article>
            </body></html>"#;
        let rows = parse_response(
            Provider::Ecosia,
            "https://www.ecosia.org/search?q=q",
            200,
            body,
        )
        .unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(
            rows[0].url,
            "https://en.wikipedia.org/wiki/Large_language_model"
        );
        assert_eq!(rows[0].title, "Large language model - Wikipedia");
        assert!(rows[0].snippet.starts_with("A large language model"));
    }

    #[test]
    fn yahoo_reads_organic_results_and_unwraps_its_redirect() {
        let body = r#"<html><head><title>q - Yahoo Search Results</title></head><body><ol>
            <li><div class="dd SysNews"><div class="compTitle"><a href="https://news.example/x"><h3>News</h3></a></div></div></li>
            <li><div class="dd fst algo algo-sr relsrch Sr"><div class="compTitle options-toggle"><a href="https://r.search.yahoo.com/_ylt=A2/RV=2/RE=1/RO=10/RU=https%3a%2f%2fwww.freecodecamp.org%2fnews%2ftrain-your-own-llm%2f/RK=2/RS=x-"><div>freecodecamp.org</div><h3 class="title"><span>Train Your Own LLM</span></h3></a></div>
            <div class="compText"><p>A hands-on tutorial.</p></div></div></li>
            </ol></body></html>"#;
        let rows = parse_response(
            Provider::Yahoo,
            "https://search.yahoo.com/search?p=q",
            200,
            body,
        )
        .unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(
            rows[0].url,
            "https://www.freecodecamp.org/news/train-your-own-llm/"
        );
        assert_eq!(rows[0].title, "Train Your Own LLM");
        assert_eq!(rows[0].snippet, "A hands-on tutorial.");
    }
}
