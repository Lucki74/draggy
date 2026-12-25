//! Tells when a page starts to load in a WKWebView, and when it fails. WebKit reports both to the view's navigation
//! delegate, but wry's delegate has no methods for them, so this adds them to its class.

use std::ffi::{CStr, c_void};
use std::ptr;
use std::sync::OnceLock;

use objc2::ffi::{
    OBJC_ASSOCIATION_RETAIN_NONATOMIC, class_addMethod, objc_getAssociatedObject,
    objc_setAssociatedObject,
};
use objc2::rc::Retained;
use objc2::runtime::{AnyClass, AnyObject, Imp, NSObject, Sel};
use objc2::{AnyThread, DefinedClass, Message, define_class, msg_send, sel};
use objc2_foundation::{NSError, NSURL, ns_string};
use objc2_web_kit::{WKNavigation, WKWebView};
use tauri::Webview;

use super::page_load::LoadStep;

type Report = Box<dyn Fn(LoadStep)>;

define_class!(
    /// Lives as long as the view it is attached to, and holds what to call.
    // SAFETY: NSObject has no subclassing rules, and this type has no `Drop`.
    #[unsafe(super(NSObject))]
    #[ivars = Report]
    struct Watcher;
);

/// Its address is the name the watcher is attached under.
static WATCHER: u8 = 0;

fn watcher_name() -> *const c_void {
    ptr::from_ref(&WATCHER).cast()
}

fn report(view: &WKWebView, step: LoadStep) {
    // SAFETY: only `watch` attaches something under this name, and it is a `Watcher` that the view keeps alive.
    let watcher = unsafe {
        objc_getAssociatedObject(ptr::from_ref(view).cast(), watcher_name())
            .cast::<Watcher>()
            .as_ref()
    };
    // The app's own windows have the same delegate class and no watcher.
    if let Some(watcher) = watcher {
        // Kept, because the report may close the tab.
        let watcher = watcher.retain();
        (watcher.ivars())(step);
    }
}

extern "C-unwind" fn started(_: &AnyObject, _: Sel, view: &WKWebView, _: Option<&WKNavigation>) {
    report(view, LoadStep::Started);
}

/// Before anything of the page arrived.
extern "C-unwind" fn failed(
    _: &AnyObject,
    _: Sel,
    view: &WKWebView,
    _: Option<&WKNavigation>,
    error: &NSError,
) {
    let ended_without_fault = matches!(
        (error.domain().to_string().as_str(), error.code()),
        // Cancelled, stopped by a policy or turned into a download, and handled by a plug-in.
        ("NSURLErrorDomain", -999) | ("WebKitErrorDomain", 102 | 204)
    );
    if ended_without_fault {
        ended(view);
        return;
    }
    let url = error
        .userInfo()
        .objectForKey(ns_string!("NSErrorFailingURLKey"))
        .and_then(|url| url.downcast::<NSURL>().ok()?.absoluteString())
        .map(|url| url.to_string())
        .unwrap_or_default();
    let reason = error.localizedDescription().to_string();
    report(view, LoadStep::Failed { url, reason });
}

/// After part of the page arrived. That part stays on screen, so this is no failure to cover it with.
extern "C-unwind" fn broke_off(
    _: &AnyObject,
    _: Sel,
    view: &WKWebView,
    _: Option<&WKNavigation>,
    _: &NSError,
) {
    ended(view);
}

fn ended(view: &WKWebView) {
    // A new load cancels the old one, which reports its end while the new one is already under way.
    // SAFETY: a read-only property.
    if !unsafe { view.isLoading() } {
        report(view, LoadStep::Stopped);
    }
}

/// Adds the three methods to the delegate's class, once. False if one is there already, as a later wry may have it.
fn add_methods(class: &AnyClass) -> bool {
    static ADDED: OnceLock<bool> = OnceLock::new();
    let add = |name: Sel, method: *const c_void, types: &CStr| {
        // SAFETY: a function of any signature may be kept as an `Imp`, and the types say what this one takes: itself,
        // the selector, and two or three objects.
        unsafe {
            let method = std::mem::transmute::<*const c_void, Imp>(method);
            let class = ptr::from_ref(class).cast_mut();
            class_addMethod(class, name, method, types.as_ptr())
        }
        .as_bool()
    };
    *ADDED.get_or_init(|| {
        add(
            sel!(webView:didStartProvisionalNavigation:),
            started as *const c_void,
            c"v@:@@",
        ) && add(
            sel!(webView:didFailProvisionalNavigation:withError:),
            failed as *const c_void,
            c"v@:@@@",
        ) && add(
            sel!(webView:didFailNavigation:withError:),
            broke_off as *const c_void,
            c"v@:@@@",
        )
    })
}

/// Calls `on_step` on the main thread for each load that starts, stops or fails in this view.
pub fn watch(webview: &Webview, on_step: impl Fn(LoadStep) + Send + 'static) -> tauri::Result<()> {
    webview.with_webview(move |platform| {
        // SAFETY: on macOS the platform webview is a live WKWebView, used on the main thread.
        let view = unsafe { &*platform.inner().cast::<WKWebView>() };
        // SAFETY: plain property reads and writes on the main thread.
        unsafe {
            let delegate = view.navigationDelegate();
            let Some(delegate) = delegate.as_deref() else {
                return;
            };
            let object: &AnyObject = delegate.as_ref();
            if !add_methods(object.class()) {
                tracing::warn!(target: "window.browser.pane", "failed page loads are not reported");
                return;
            }
            let watcher = Watcher::alloc().set_ivars(Box::new(on_step) as Report);
            let watcher: Retained<Watcher> = msg_send![super(watcher), init];
            objc_setAssociatedObject(
                ptr::from_ref(view).cast_mut().cast(),
                watcher_name(),
                Retained::as_ptr(&watcher).cast_mut().cast(),
                OBJC_ASSOCIATION_RETAIN_NONATOMIC,
            );
            // WebKit asks a delegate only once which methods it has, when it is set.
            view.setNavigationDelegate(None);
            view.setNavigationDelegate(Some(delegate));
        }
    })
}

/// Stops the load itself. The page's own `window.stop()` stops only what the page on screen is loading.
pub fn stop(webview: &Webview) -> tauri::Result<()> {
    webview.with_webview(|platform| {
        // SAFETY: on macOS the platform webview is a live WKWebView, used on the main thread.
        unsafe { (*platform.inner().cast::<WKWebView>()).stopLoading() };
    })
}
