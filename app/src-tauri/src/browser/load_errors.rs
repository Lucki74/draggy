//! Tells when a page starts to load in WebKitGTK and when it fails, which wry does not pass on.

use std::cell::RefCell;
use std::rc::Rc;

use gtk::glib::object::Cast;
use tauri::Webview;
use webkit2gtk::{
    LoadEvent, NetworkError, PolicyError, ResponsePolicyDecision, ResponsePolicyDecisionExt,
    URIResponseExt, WebViewExt,
};

use super::page_load::{Fault, LoadStep};

/// Calls `on_step` for each load of this view that starts, or fails before any of the page arrived. WebKit's own error
/// page is not drawn, because the pane says it in the user's language and the page before stays where it was.
pub fn watch(webview: &Webview, on_step: impl Fn(LoadStep) + Send + 'static) -> tauri::Result<()> {
    webview.with_webview(move |platform| {
        let view = platform.inner();
        let on_step = Rc::new(on_step);
        let refused = Rc::new(RefCell::new(String::new()));
        let answered = Rc::clone(&refused);
        view.connect_decide_policy(move |_, decision, _| {
            let response = decision
                .downcast_ref::<ResponsePolicyDecision>()
                .and_then(|decision| decision.response())
                .filter(|response| response.status_code() >= 400);
            if let Some(url) = response.and_then(|response| response.uri()) {
                *answered.borrow_mut() = url.into();
            }
            // WebKit decides.
            false
        });
        let report = Rc::clone(&on_step);
        view.connect_load_failed(move |_, event, url, error| {
            let arrived = matches!(event, LoadEvent::Committed | LoadEvent::Finished);
            let fault = fault_of(error, *refused.borrow() == url);
            if let Some(fault) = fault.filter(|_| !arrived) {
                report(LoadStep::Failed {
                    request: None,
                    url: url.to_owned(),
                    fault,
                });
            }
            true
        });
        view.connect_load_changed(move |view, event| {
            if event == LoadEvent::Started {
                on_step(LoadStep::Started {
                    request: None,
                    left: view.uri().map(String::from).unwrap_or_default(),
                });
            }
        });
    })
}

/// None for a load that ended without a fault: it was stopped, replaced, or became a download. A proxy's no to a secure
/// address also counts as one that became something else, and only the `refused` answer before it tells them apart.
fn fault_of(error: &gtk::glib::Error, refused: bool) -> Option<Fault> {
    use gtk::gio::{IOErrorEnum, ResolverError, TlsError};

    if error.matches(NetworkError::Cancelled) || error.matches(IOErrorEnum::Cancelled) {
        return None;
    }
    if error.matches(PolicyError::FrameLoadInterruptedByPolicyChange) {
        return refused.then_some(Fault::Other);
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
        // No way to the host is a device that is off or elsewhere, while the rest of the network may be fine.
        Some(IOErrorEnum::ConnectionRefused | IOErrorEnum::HostUnreachable) => Fault::Refused,
        Some(IOErrorEnum::NetworkUnreachable) => Fault::Offline,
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
    fn a_proxy_that_says_no_is_a_fault_and_a_download_is_none() {
        let interrupted = Error::new(PolicyError::FrameLoadInterruptedByPolicyChange, "");
        assert_eq!(fault_of(&interrupted, true), Some(Fault::Other));
        assert_eq!(fault_of(&interrupted, false), None);
        let stopped = Error::new(NetworkError::Cancelled, "");
        assert_eq!(fault_of(&stopped, true), None);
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
                Error::new(IOErrorEnum::HostUnreachable, ""),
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
            assert_eq!(fault_of(&error, false), expected, "{error:?}");
        }
    }
}
