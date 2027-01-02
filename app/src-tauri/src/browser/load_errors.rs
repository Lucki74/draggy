//! Tells when a page could not be loaded in WebKitGTK, which wry does not pass on.

use std::cell::RefCell;
use std::rc::Rc;

use tauri::Webview;
use webkit2gtk::{LoadEvent, NetworkError, PolicyError, WebViewExt};

use super::page_load::{Fault, LoadStep};

/// Calls `on_step` for each page of this view that failed before any of it arrived. WebKit's own error page is not
/// drawn, because the pane says it in the user's language and the page before stays where it was.
pub fn watch(webview: &Webview, on_step: impl Fn(LoadStep) + Send + 'static) -> tauri::Result<()> {
    webview.with_webview(move |platform| {
        let view = platform.inner();
        let on_step = Rc::new(on_step);
        let report = Rc::clone(&on_step);
        view.connect_load_failed(move |_, event, url, error| {
            let arrived = matches!(event, LoadEvent::Committed | LoadEvent::Finished);
            if let Some(fault) = fault_of(error).filter(|_| !arrived) {
                report(failed(url, fault));
            }
            true
        });
        let asked = RefCell::new(String::new());
        view.connect_load_changed(move |view, event| {
            let url = view.uri().map(String::from).unwrap_or_default();
            match event {
                LoadEvent::Started => *asked.borrow_mut() = url,
                LoadEvent::Committed if is_refused(&asked.borrow(), &url) => {
                    on_step(failed(&asked.borrow(), Fault::Other));
                }
                _ => {}
            }
        });
    })
}

fn failed(url: &str, fault: Fault) -> LoadStep {
    LoadStep::Failed {
        request: None,
        url: url.to_owned(),
        fault,
    }
}

/// WebKit answers an address it never opens, as one with a mail server's port, with an empty page and no error.
fn is_refused(asked: &str, shown: &str) -> bool {
    asked.starts_with("http") && shown == "about:blank"
}

/// None for a load that ended without a fault: it was stopped, replaced, or became a download.
fn fault_of(error: &gtk::glib::Error) -> Option<Fault> {
    use gtk::gio::{IOErrorEnum, ResolverError, TlsError};

    if error.matches(NetworkError::Cancelled)
        || error.matches(IOErrorEnum::Cancelled)
        || error.matches(PolicyError::FrameLoadInterruptedByPolicyChange)
    {
        return None;
    }
    if error.is::<TlsError>() {
        return Some(Fault::Certificate);
    }
    if let Some(resolver) = error.kind::<ResolverError>() {
        return Some(match resolver {
            ResolverError::TemporaryFailure => Fault::Offline,
            _ => Fault::NotFound,
        });
    }
    Some(match error.kind::<IOErrorEnum>() {
        Some(IOErrorEnum::ConnectionRefused) => Fault::Refused,
        Some(IOErrorEnum::NetworkUnreachable | IOErrorEnum::HostUnreachable) => Fault::Offline,
        Some(IOErrorEnum::TimedOut) => Fault::TimedOut,
        _ => Fault::Other,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use gtk::gio::{IOErrorEnum, ResolverError, TlsError};
    use gtk::glib::Error;

    #[test]
    fn an_empty_page_in_place_of_a_web_address_is_a_refusal() {
        assert!(is_refused("http://127.0.0.1:25/", "about:blank"));
        assert!(!is_refused("about:blank", "about:blank"));
        assert!(!is_refused("http://a.test/", "http://a.test/"));
    }

    #[test]
    fn each_error_of_the_network_says_what_happened() {
        for (error, expected) in [
            (
                Error::new(ResolverError::NotFound, ""),
                Some(Fault::NotFound),
            ),
            (
                Error::new(ResolverError::TemporaryFailure, ""),
                Some(Fault::Offline),
            ),
            (
                Error::new(IOErrorEnum::ConnectionRefused, ""),
                Some(Fault::Refused),
            ),
            (
                Error::new(IOErrorEnum::NetworkUnreachable, ""),
                Some(Fault::Offline),
            ),
            (Error::new(IOErrorEnum::TimedOut, ""), Some(Fault::TimedOut)),
            (
                Error::new(TlsError::BadCertificate, ""),
                Some(Fault::Certificate),
            ),
            (Error::new(NetworkError::Failed, ""), Some(Fault::Other)),
            (Error::new(NetworkError::Cancelled, ""), None),
            (
                Error::new(PolicyError::FrameLoadInterruptedByPolicyChange, ""),
                None,
            ),
        ] {
            assert_eq!(fault_of(&error), expected, "{error:?}");
        }
    }
}
