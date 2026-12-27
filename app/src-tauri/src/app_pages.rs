//! Which pages the app's own windows may load. The asset host answers any unknown path with index.html typed by
//! the path's extension, so a link to `plane.svg` would replace the app with a page the web view cannot read.

use crate::ipc::widgets;
use tauri::Url;

/// The query that opens the main window on first-run setup.
pub(crate) const SETUP_QUERY: &str = "onboarding=true";

/// Where an address the main window was sent to belongs.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Destination {
    /// The app's own page, or an empty about page: it loads in the window.
    Window,
    /// The app's own host but not its page, or a widget: nothing is there to show, in any browser.
    Nowhere,
    /// Everything else: the Browser pane, which decides what it opens.
    BrowserPane,
}

pub(crate) fn destination(url: &Url) -> Destination {
    if is_main_page(url) || url.scheme() == "about" {
        Destination::Window
    } else if is_dev_host(url) || is_asset_host(url) || widgets::is_widget_address(url) {
        Destination::Nowhere
    } else {
        Destination::BrowserPane
    }
}

/// Where an address goes that the main window is about to load. WebKit asks about the frame of a widget here as well,
/// so that comes first: its address loads once, and goes nowhere after that.
pub(crate) fn load_target(url: &Url) -> Destination {
    if widgets::open_once(url.as_str()) {
        Destination::Window
    } else {
        destination(url)
    }
}

/// index.html, by name or as the root, with first-run setup's query or none. The dev server's queries are free,
/// for the gallery.
pub(crate) fn is_main_page(url: &Url) -> bool {
    let known_query = matches!(url.query(), None | Some("" | SETUP_QUERY));
    // The asset host's address without a file has an empty path on macOS and Linux.
    matches!(url.path(), "" | "/" | "/index.html")
        && (is_dev_host(url) || (is_asset_host(url) && known_query))
}

pub(crate) fn is_splash_page(url: &Url) -> bool {
    url.path() == "/splash.html" && (is_dev_host(url) || is_asset_host(url))
}

fn is_dev_host(url: &Url) -> bool {
    cfg!(debug_assertions) && url.host_str() == Some("127.0.0.1") && url.port() == Some(5173)
}

/// WebView2 serves the assets as http://tauri.localhost, WKWebView and WebKitGTK as tauri://localhost.
fn is_asset_host(url: &Url) -> bool {
    url.host_str() == Some("tauri.localhost")
        || (url.scheme() == "tauri" && url.host_str() == Some("localhost"))
}

#[cfg(test)]
mod tests {
    use super::*;

    const HOSTS: [&str; 3] = [
        "tauri://localhost",
        "http://tauri.localhost",
        "http://127.0.0.1:5173",
    ];

    fn url(address: &str) -> Url {
        Url::parse(address).expect("an address")
    }

    #[test]
    fn the_main_window_loads_its_own_page() {
        for host in HOSTS {
            for page in [
                "",
                "/",
                "/index.html",
                "/?onboarding=true",
                "/index.html?onboarding=true",
                "/index.html#footnote",
            ] {
                let address = format!("{host}{page}");
                assert_eq!(
                    destination(&url(&address)),
                    Destination::Window,
                    "{address}"
                );
            }
        }
        assert_eq!(destination(&url("about:blank")), Destination::Window);
        let gallery = url("http://127.0.0.1:5173/?gallery=true&stats=week");
        assert_eq!(destination(&gallery), Destination::Window);
    }

    #[test]
    fn no_other_path_on_the_apps_host_loads_or_reaches_a_browser() {
        for host in HOSTS {
            for path in [
                "/plane.svg",
                "/plane.png",
                "/report.html",
                "/docs/index.html",
                "/home/me/plane.svg",
                "/splash.html",
                "/index.html/plane.svg",
                "/plane.svg?onboarding=true",
            ] {
                let address = format!("{host}{path}");
                assert_eq!(
                    destination(&url(&address)),
                    Destination::Nowhere,
                    "{address}"
                );
            }
        }
        for query in ["?plane.svg", "?browserbar=true", "?onboarding=true&more"] {
            let address = format!("tauri://localhost/index.html{query}");
            assert_eq!(
                destination(&url(&address)),
                Destination::Nowhere,
                "{address}"
            );
        }
    }

    #[test]
    fn a_widget_loads_once_in_its_frame_and_never_reaches_a_browser() {
        let staged = widgets::stage("<p>One</p>", &"0".repeat(32)).expect("a widget");
        let address = url(&staged.url);
        assert_eq!(destination(&address), Destination::Nowhere);
        let first = if cfg!(windows) {
            Destination::Nowhere
        } else {
            Destination::Window
        };
        assert_eq!(load_target(&address), first);
        assert_eq!(load_target(&address), Destination::Nowhere);
        widgets::release(&staged.token);
        assert_eq!(load_target(&address), Destination::Nowhere);
        assert_eq!(load_target(&url("tauri://localhost/")), Destination::Window);
        for unknown in ["widget://x/", "http://widget.localhost/x"] {
            assert_eq!(
                load_target(&url(unknown)),
                Destination::Nowhere,
                "{unknown}"
            );
        }
        let web = url("https://example.com/");
        assert_eq!(load_target(&web), Destination::BrowserPane);
    }

    #[test]
    fn web_pages_still_go_to_the_browser_pane() {
        for address in [
            "https://example.com/index.html?onboarding=true",
            "http://localhost/index.html",
            "http://127.0.0.1:8000/",
            "file:///home/me/plane.svg",
        ] {
            assert_eq!(
                destination(&url(address)),
                Destination::BrowserPane,
                "{address}"
            );
        }
    }

    #[test]
    fn the_splash_loads_only_its_own_page() {
        for host in HOSTS {
            assert!(is_splash_page(&url(&format!("{host}/splash.html"))));
            assert!(!is_splash_page(&url(&format!("{host}/index.html"))));
            assert!(!is_splash_page(&url(&format!("{host}/plane.svg"))));
        }
        assert!(!is_splash_page(&url("https://example.com/splash.html")));
    }
}
