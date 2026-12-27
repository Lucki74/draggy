//! MCP Apps widgets: a page the renderer built around a server's markup, staged for an isolated frame. Each one is
//! served from widget://<token>/ under a no-network policy, so it can show only what it was given.

use std::borrow::Cow;
use std::sync::{Arc, Mutex, PoisonError};

use draggy_diagnostics::Diagnostics;
use serde_json::{Value, json};
use tauri::http::Response;
use tauri::{AppHandle, Manager};

use super::{IpcError, Registry};
use crate::AppState;

/// How long a finished page may be. The renderer limits what was written, and its start script, fonts and loop checks
/// come on top.
const MAX_PAGE_CHARS: usize = 1024 * 1024;
/// How many widgets stay reachable at once. Oldest goes when the room runs out.
const MAX_STAGED: usize = 32;

/// What a framed page may do. The sandbox gives each an origin of its own, which shares nothing with another page.
/// Trusted types send every string that becomes HTML through the page's start script, which lets no element load a file.
const PAGE_POLICY: &str = "sandbox allow-scripts; default-src 'none'; script-src 'unsafe-inline'; \
style-src 'unsafe-inline'; img-src data: blob:; font-src data:; media-src data: blob:; form-action 'none'; base-uri 'none'; \
webrtc 'block'; require-trusted-types-for 'script'; trusted-types default";

/// A script has to pass two policies. The nonce lets only the page's own scripts run, and the policy without a nonce
/// stops `import()`. Only the app's own pages may frame it, and in debug builds the dev server.
fn page_policy(nonce: &str) -> String {
    let mut policy = format!("{PAGE_POLICY}; frame-ancestors {}", crate::PAGE_ORIGIN);
    if cfg!(debug_assertions) {
        policy.push_str(" http://127.0.0.1:5173");
    }
    policy.push_str(&format!(", script-src 'nonce-{nonce}'"));
    policy
}

/// The address the renderer loads a widget from: WebView2 serves custom schemes as http://<scheme>.localhost.
fn widget_url(token: &str) -> String {
    if cfg!(windows) {
        format!("http://widget.localhost/{token}/")
    } else {
        format!("widget://{token}/")
    }
}

/// A page and the policy it is served under, at widget://token/.
struct StagedPage {
    token: String,
    document: String,
    policy: String,
    /// The frame it was staged for went to it.
    opened: bool,
}

/// Oldest first.
static STAGED: Mutex<Vec<StagedPage>> = Mutex::new(Vec::new());

pub struct Staged {
    pub token: String,
    pub url: String,
}

pub fn register_all(registry: &mut Registry) {
    register!(registry, "widget:stage" => stage_channel);
    register!(registry, "widget:release" => release_channel);
}

async fn stage_channel(app: AppHandle, args: Vec<Value>) -> Result<Value, IpcError> {
    let html = args.first().and_then(Value::as_str).unwrap_or_default();
    let nonce = args.get(1).and_then(Value::as_str).unwrap_or_default();
    let diag = diagnostics(&app);
    Ok(match stage(html, nonce) {
        Ok(staged) => {
            diag.info(
                "mcp.widgets",
                "widget staged",
                Some(json!({ "chars": html.chars().count() })),
            );
            json!({ "success": true, "token": staged.token, "url": staged.url })
        }
        Err(reason) => {
            diag.warn(
                "mcp.widgets",
                "widget refused",
                Some(json!({ "reason": reason })),
            );
            json!({ "success": false, "reason": reason })
        }
    })
}

async fn release_channel(app: AppHandle, args: Vec<Value>) -> Result<Value, IpcError> {
    let token = args.first().and_then(Value::as_str).unwrap_or_default();
    let removed = release(token);
    if removed {
        diagnostics(&app).info("mcp.widgets", "widget released", None);
    }
    Ok(json!({ "success": removed }))
}

fn diagnostics(app: &AppHandle) -> Arc<Diagnostics> {
    Arc::clone(&app.state::<AppState>().diag)
}

/// Puts a page where the frame can load it from. The renderer builds the whole document and picks the nonce its scripts
/// carry.
pub fn stage(html: &str, nonce: &str) -> Result<Staged, &'static str> {
    if html.trim().is_empty() {
        return Err("empty");
    }
    if html.chars().count() > MAX_PAGE_CHARS {
        return Err("too large");
    }
    // It goes into a header, so nothing but the 32 hex digits it is made of may be in it.
    if !is_hex_id(nonce) {
        return Err("bad nonce");
    }
    let token = new_token().ok_or("no randomness")?;
    let page = StagedPage {
        token: token.clone(),
        document: html.to_owned(),
        policy: page_policy(nonce),
        opened: false,
    };
    admit(
        &mut STAGED.lock().unwrap_or_else(PoisonError::into_inner),
        page,
    );
    Ok(Staged {
        url: widget_url(&token),
        token,
    })
}

/// Forgets a widget, so a reply scrolled out of sight stops being reachable. False when it was not staged.
pub fn release(token: &str) -> bool {
    let mut staged = STAGED.lock().unwrap_or_else(PoisonError::into_inner);
    forget_token(&mut staged, token)
}

/// Serves a staged widget at its address, and nothing else: there is no path to traverse.
pub fn serve(uri: &str) -> Response<Cow<'static, [u8]>> {
    let staged = STAGED.lock().unwrap_or_else(PoisonError::into_inner);
    respond(&staged, uri)
}

/// Whether an address belongs to the widgets, in either form. No browser has anything to show there.
pub fn is_widget_address(url: &tauri::Url) -> bool {
    url.scheme() == "widget" || url.host_str() == Some("widget.localhost")
}

/// Whether the main window's navigation handler lets this address through. WebKit asks it about frames as well as about
/// the page, and says nothing of which it is. So an address opens once, for the frame that is made as soon as the page
/// is staged, and the window itself can never follow. WebView2 asks about the window only, so there the answer is no.
pub fn open_once(uri: &str) -> bool {
    let mut staged = STAGED.lock().unwrap_or_else(PoisonError::into_inner);
    !cfg!(windows) && first_opening(&mut staged, uri)
}

fn first_opening(staged: &mut [StagedPage], uri: &str) -> bool {
    let Some(token) = token_from_uri(uri) else {
        return false;
    };
    staged
        .iter_mut()
        .find(|page| page.token == token)
        .is_some_and(|page| !std::mem::replace(&mut page.opened, true))
}

/// Adds a page, evicting the oldest while more than MAX_STAGED are kept.
fn admit(staged: &mut Vec<StagedPage>, page: StagedPage) {
    staged.push(page);
    while staged.len() > MAX_STAGED {
        staged.remove(0);
    }
}

fn forget_token(staged: &mut Vec<StagedPage>, token: &str) -> bool {
    let before = staged.len();
    staged.retain(|page| page.token != token);
    staged.len() != before
}

fn respond(staged: &[StagedPage], uri: &str) -> Response<Cow<'static, [u8]>> {
    let page = token_from_uri(uri).and_then(|token| staged.iter().find(|page| page.token == token));
    match page {
        Some(page) => Response::builder()
            .status(200)
            .header("Content-Type", "text/html; charset=utf-8")
            .header("Content-Security-Policy", page.policy.as_str())
            .header("Access-Control-Allow-Origin", "*")
            .header("Access-Control-Allow-Methods", "GET, HEAD, OPTIONS")
            .header("Access-Control-Allow-Headers", "*")
            .header("Cross-Origin-Resource-Policy", "cross-origin")
            .header("Cross-Origin-Embedder-Policy", "credentialless")
            .header("X-Content-Type-Options", "nosniff")
            // A link's host is looked up before anyone clicks it unless this says not to.
            .header("X-DNS-Prefetch-Control", "off")
            .header("Referrer-Policy", "no-referrer")
            .header("Cache-Control", "no-store")
            .body(Cow::Owned(page.document.clone().into_bytes()))
            .unwrap_or_else(|_| Response::new(Cow::Borrowed(&[][..]))),
        None => Response::builder()
            .status(404)
            .header("Content-Type", "text/plain; charset=utf-8")
            .body(Cow::Borrowed(b"No such widget".as_slice()))
            .unwrap_or_else(|_| Response::new(Cow::Borrowed(&[][..]))),
    }
}

/// The token a widget address names: its host under widget://, or its first path part under the http form the
/// webview uses on Windows. Anything that is not 32 hex digits is no token at all.
fn token_from_uri(uri: &str) -> Option<String> {
    let rest = uri.split_once("://")?.1;
    let rest = rest.split(['?', '#']).next()?;
    let (host, path) = rest.split_once('/').unwrap_or((rest, ""));
    let token = if host.eq_ignore_ascii_case("widget.localhost") {
        path.split('/').next()?
    } else {
        host
    };
    is_hex_id(token).then(|| token.to_ascii_lowercase())
}

fn is_hex_id(text: &str) -> bool {
    text.len() == 32 && text.bytes().all(|byte| byte.is_ascii_hexdigit())
}

fn new_token() -> Option<String> {
    let mut bytes = [0u8; 16];
    getrandom::fill(&mut bytes).ok()?;
    Some(bytes.iter().map(|byte| format!("{byte:02x}")).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    const TOKEN: &str = "0123456789abcdef0123456789abcdef";

    fn page(token: &str) -> StagedPage {
        StagedPage {
            token: token.to_owned(),
            document: "<p>hi</p>".to_owned(),
            policy: page_policy(TOKEN),
            opened: false,
        }
    }

    #[test]
    fn refuses_empty_and_oversized_markup() {
        assert_eq!(stage("   ", TOKEN).err(), Some("empty"));
        let big = "x".repeat(MAX_PAGE_CHARS + 1);
        assert_eq!(stage(&big, TOKEN).err(), Some("too large"));
        // The largest widget with everything the renderer adds to it.
        assert!(stage(&"x".repeat(900 * 1024), TOKEN).is_ok());
    }

    #[test]
    fn a_nonce_can_add_nothing_to_the_policy() {
        for nonce in [
            "",
            "abc",
            "0123456789abcdef0123456789abcde'",
            "x; img-src *",
        ] {
            assert_eq!(stage("<p>x</p>", nonce).err(), Some("bad nonce"));
        }
    }

    #[test]
    fn a_page_opens_once_and_no_other_address_does() {
        let mut staged = vec![page(TOKEN)];
        let uri = format!("widget://{TOKEN}/");
        assert!(first_opening(&mut staged, &uri));
        assert!(!first_opening(&mut staged, &uri));
        for uri in [
            "https://example.com/",
            "widget://ffffffffffffffffffffffffffffffff/",
            "widget://localhost/",
        ] {
            assert!(!first_opening(&mut staged, uri), "{uri}");
        }
        assert_eq!(
            respond(&staged, &format!("widget://{TOKEN}/")).status(),
            200
        );
    }

    #[test]
    fn the_addresses_of_widgets_are_known_in_both_forms_and_no_others() {
        let is_widgets =
            |address: &str| is_widget_address(&tauri::Url::parse(address).expect("url"));
        for address in [
            "widget://0123456789abcdef0123456789abcdef/",
            "widget://x/",
            "http://widget.localhost/x",
            "http://WIDGET.localhost:80/?a=b",
        ] {
            assert!(is_widgets(address), "{address}");
        }
        for address in [
            "https://example.com/widget.localhost",
            "http://localhost/",
            "http://tauri.localhost/",
        ] {
            assert!(!is_widgets(address), "{address}");
        }
    }

    #[test]
    fn a_script_has_to_pass_two_policies() {
        let policy = page_policy(TOKEN);
        let (rules, scripts) = policy.split_once(", ").expect("two policies");
        assert_eq!(scripts, format!("script-src 'nonce-{TOKEN}'"));
        for rule in [
            "sandbox allow-scripts",
            "default-src 'none'",
            "form-action 'none'",
            "base-uri 'none'",
            "require-trusted-types-for 'script'",
        ] {
            assert!(rules.split("; ").any(|part| part == rule), "{rule}");
        }
        assert!(!rules.contains("nonce"));
        assert!(!policy.contains("eval"));
        assert!(rules.contains(&format!("frame-ancestors {}", crate::PAGE_ORIGIN)));
    }

    #[test]
    fn oldest_widget_goes_when_the_room_runs_out() {
        let mut staged = Vec::new();
        for index in 0..=MAX_STAGED {
            admit(&mut staged, page(&format!("t{index}")));
        }
        assert_eq!(staged.len(), MAX_STAGED);
        assert_eq!(staged[0].token, "t1");
    }

    #[test]
    fn release_reports_whether_it_removed_anything() {
        let mut staged = vec![page(TOKEN)];
        assert!(!forget_token(&mut staged, "missing"));
        assert!(forget_token(&mut staged, TOKEN));
        assert!(staged.is_empty());
    }

    #[test]
    fn addresses_name_their_token_in_both_forms() {
        assert_eq!(
            token_from_uri(&format!("widget://{TOKEN}/")).as_deref(),
            Some(TOKEN)
        );
        assert_eq!(
            token_from_uri(&format!("http://widget.localhost/{TOKEN}/?x=1")).as_deref(),
            Some(TOKEN)
        );
        assert_eq!(token_from_uri("widget://../etc/passwd"), None);
        assert_eq!(token_from_uri(&format!("widget://{TOKEN}x/")), None);
    }

    #[test]
    fn unknown_widgets_are_not_found_and_known_ones_are_served_under_policy() {
        let staged = vec![page(TOKEN)];
        let missing = respond(&staged, "widget://ffffffffffffffffffffffffffffffff/");
        assert_eq!(missing.status(), 404);
        assert_eq!(missing.body().as_ref(), b"No such widget");

        let found = respond(&staged, &format!("widget://{TOKEN}/"));
        assert_eq!(found.status(), 200);
        assert_eq!(
            found
                .headers()
                .get("Content-Security-Policy")
                .and_then(|v| v.to_str().ok()),
            Some(page_policy(TOKEN).as_str())
        );
        assert_eq!(found.body().as_ref(), b"<p>hi</p>");
    }
}
