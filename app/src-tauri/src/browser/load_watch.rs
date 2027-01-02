//! Tells when a page starts to load in a WKWebView, and when it fails. WebKit reports both to the view's navigation
//! delegate, but wry's delegate has no methods for them, so this adds them to its class.

use std::cell::{Cell, RefCell};
use std::ffi::{CStr, c_void};
use std::ptr;
use std::sync::OnceLock;
use std::time::Duration;

use objc2::ffi::{
    OBJC_ASSOCIATION_RETAIN_NONATOMIC, class_addMethod, objc_getAssociatedObject,
    objc_setAssociatedObject,
};
use objc2::rc::Retained;
use objc2::runtime::{AnyClass, AnyObject, Imp, NSObject, Sel};
use objc2::{AnyThread, DefinedClass, Message, define_class, msg_send, sel};
use objc2_foundation::{NSError, NSString, NSURL, NSURLRequest, ns_string};
use objc2_web_kit::{WKNavigation, WKWebView};
use tauri::{Url, Webview};

use super::page_load::{self, Fault, LoadStep};

/// What a watched view has attached to it. Only used on the main thread, as the view itself.
struct Watched {
    report: Box<dyn Fn(LoadStep)>,
    /// WebKit's own object for the load asked for last, if it took the address, and the number of that request.
    asked: RefCell<Option<(Option<Retained<WKNavigation>>, u64)>>,
    /// The load that began last, whoever asked for it, unless it was given up.
    begun: RefCell<Option<Retained<WKNavigation>>>,
    /// The request that WebKit seemed to be doing nothing for when last looked at.
    idle: Cell<Option<u64>>,
}

define_class!(
    /// Lives as long as the view it is attached to.
    // SAFETY: NSObject has no subclassing rules, and this type has no `Drop`.
    #[unsafe(super(NSObject))]
    #[ivars = Watched]
    struct Watcher;
);

/// How often to look whether a request was dropped.
const DROPPED_POLL: Duration = Duration::from_secs(1);

/// Its address is the name the watcher is attached under.
static WATCHER: u8 = 0;

fn watcher_name() -> *const c_void {
    ptr::from_ref(&WATCHER).cast()
}

/// The app's own windows have the same delegate class and no watcher.
fn watcher_of(view: &WKWebView) -> Option<Retained<Watcher>> {
    // SAFETY: only `watch` attaches something under this name, and it is a `Watcher` that the view keeps alive.
    let watcher = unsafe {
        objc_getAssociatedObject(ptr::from_ref(view).cast(), watcher_name())
            .cast::<Watcher>()
            .as_ref()
    };
    // Kept, because a report may close the tab.
    watcher.map(Message::retain)
}

fn is_same(one: Option<&WKNavigation>, other: Option<&WKNavigation>) -> bool {
    one.map(ptr::from_ref) == other.map(ptr::from_ref)
}

/// Reports what `step` makes of the request that this load answers, if it answers one.
fn report(
    view: &WKWebView,
    navigation: Option<&WKNavigation>,
    step: impl FnOnce(Option<u64>) -> LoadStep,
) {
    let Some(watcher) = watcher_of(view) else {
        return;
    };
    let watched = watcher.ivars();
    let request = watched
        .asked
        .borrow()
        .as_ref()
        .filter(|(asked, _)| asked.is_some() && is_same(asked.as_deref(), navigation))
        .map(|(_, request)| *request);
    (watched.report)(step(request));
}

extern "C-unwind" fn started(
    _: &AnyObject,
    _: Sel,
    view: &WKWebView,
    navigation: Option<&WKNavigation>,
) {
    if let Some(watcher) = watcher_of(view) {
        let begun = navigation.map(Message::retain);
        watcher.ivars().begun.replace(begun);
    }
    report(view, navigation, |request| LoadStep::Started {
        request,
        left: page_on_screen(view),
    });
}

/// The address of the page on screen, or during a step in the history already the one it goes to. The view's own
/// address is that of any page still to come.
fn page_on_screen(view: &WKWebView) -> String {
    // SAFETY: read-only properties.
    let address = unsafe {
        view.backForwardList()
            .currentItem()
            .and_then(|item| item.URL().absoluteString())
    };
    address.map(|url| url.to_string()).unwrap_or_default()
}

/// Before anything of the page arrived.
extern "C-unwind" fn failed(
    _: &AnyObject,
    _: Sel,
    view: &WKWebView,
    navigation: Option<&WKNavigation>,
    error: &NSError,
) {
    let ended_without_fault = matches!(
        (error.domain().to_string().as_str(), error.code()),
        // Cancelled, stopped by a policy or turned into a download, and handled by a plug-in.
        ("NSURLErrorDomain", -999) | ("WebKitErrorDomain", 102 | 204)
    );
    if ended_without_fault {
        ended(view, navigation);
        return;
    }
    let url = error
        .userInfo()
        .objectForKey(ns_string!("NSErrorFailingURLKey"))
        .and_then(|url| url.downcast::<NSURL>().ok()?.absoluteString())
        .map(|url| url.to_string())
        .unwrap_or_default();
    let fault = match error.domain().to_string().as_str() {
        "NSURLErrorDomain" => Fault::of_url_error(error.code()),
        _ => Fault::Other,
    };
    report(view, navigation, |request| LoadStep::Failed {
        request,
        url,
        fault,
    });
}

/// After part of the page arrived. That part stays on screen, so this is no failure to cover it with.
extern "C-unwind" fn broke_off(
    _: &AnyObject,
    _: Sel,
    view: &WKWebView,
    navigation: Option<&WKNavigation>,
    _: &NSError,
) {
    ended(view, navigation);
}

/// Another load that began since may go on. The view's own `isLoading` cannot tell alone, because a request that will
/// load nothing counts too.
fn ended(view: &WKWebView, navigation: Option<&WKNavigation>) {
    let loading = watcher_of(view).is_some_and(|watcher| {
        let mut begun = watcher.ivars().begun.borrow_mut();
        if is_same(begun.as_deref(), navigation) {
            *begun = None;
        }
        // SAFETY: a read-only property.
        begun.is_some() && unsafe { view.isLoading() }
    });
    report(view, navigation, |request| LoadStep::Stopped {
        request,
        loading,
    });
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

/// Calls `on_step` on the main thread for each load that starts, stops or fails in this view, or `on_refused` once if
/// this WebKit or wry does not let it.
pub fn watch(
    webview: &Webview,
    on_step: impl Fn(LoadStep) + Send + 'static,
    on_refused: impl FnOnce() + Send + 'static,
) -> tauri::Result<()> {
    webview.with_webview(move |platform| {
        // SAFETY: on macOS the platform webview is a live WKWebView, used on the main thread.
        let view = unsafe { &*platform.inner().cast::<WKWebView>() };
        // SAFETY: plain property reads and writes on the main thread.
        unsafe {
            let delegate = view.navigationDelegate().filter(|delegate| {
                let object: &AnyObject = (**delegate).as_ref();
                add_methods(object.class())
            });
            let Some(delegate) = delegate else {
                on_refused();
                return;
            };
            let watcher = Watcher::alloc().set_ivars(Watched {
                report: Box::new(on_step),
                asked: RefCell::default(),
                begun: RefCell::default(),
                idle: Cell::default(),
            });
            let watcher: Retained<Watcher> = msg_send![super(watcher), init];
            objc_setAssociatedObject(
                ptr::from_ref(view).cast_mut().cast(),
                watcher_name(),
                Retained::as_ptr(&watcher).cast_mut().cast(),
                OBJC_ASSOCIATION_RETAIN_NONATOMIC,
            );
            // WebKit asks a delegate only once which methods it has, when it is set.
            view.setNavigationDelegate(None);
            view.setNavigationDelegate(Some(&delegate));
        }
    })
}

/// Loads `url`, so that in a watched view the steps of this load name `request`.
pub fn load(webview: &Webview, url: &Url, request: u64) -> tauri::Result<()> {
    let address = url.to_string();
    webview.with_webview(move |platform| {
        // SAFETY: on macOS the platform webview is a live WKWebView, used on the main thread.
        let view = unsafe { &*platform.inner().cast::<WKWebView>() };
        let watcher = watcher_of(view);
        let last = watcher.as_ref().and_then(|watcher| {
            let asked = watcher.ivars().asked.borrow();
            asked.as_ref().map(|(_, last)| *last)
        });
        // Two requests made at once may get here in the other order.
        if last > Some(request) {
            return;
        }
        let is_part = page_load::is_part_of(&address, &page_on_screen(view));
        // SAFETY: a plain call with an owned argument.
        let navigation = NSURL::URLWithString(&NSString::from_str(&address))
            .and_then(|url| unsafe { view.loadRequest(&NSURLRequest::requestWithURL(&url)) });
        let Some(watcher) = watcher else {
            return;
        };
        let watched = watcher.ivars();
        let is_taken = navigation.is_some();
        watched.asked.replace(Some((navigation, request)));
        if is_part {
            (watched.report)(LoadStep::Moved { request });
        } else if !is_taken {
            (watched.report)(LoadStep::Stopped {
                request: Some(request),
                // SAFETY: a read-only property.
                loading: unsafe { view.isLoading() },
            });
        }
    })
}

/// WebKit says nothing either about a request it drops before the load begins, because the page sent itself elsewhere
/// at that moment. A view can be idle just before a load begins, so only one found idle twice has dropped it.
pub async fn end_dropped(webview: &Webview, request: u64, awaits: impl Fn() -> bool) {
    loop {
        tokio::time::sleep(DROPPED_POLL).await;
        if !awaits() {
            return;
        }
        let checked = webview.with_webview(move |platform| {
            // SAFETY: on macOS the platform webview is a live WKWebView, used on the main thread.
            let view = unsafe { &*platform.inner().cast::<WKWebView>() };
            let Some(watcher) = watcher_of(view) else {
                return;
            };
            let watched = watcher.ivars();
            // SAFETY: a read-only property.
            let idle = (!unsafe { view.isLoading() }).then_some(request);
            if watched.idle.replace(idle) == Some(request) && idle.is_some() {
                (watched.report)(LoadStep::Stopped {
                    request: idle,
                    loading: false,
                });
            }
        });
        if checked.is_err() {
            return;
        }
    }
}

/// Stops the load itself. The page's own `window.stop()` stops only what the page on screen is loading.
pub fn stop(webview: &Webview) -> tauri::Result<()> {
    webview.with_webview(|platform| {
        // SAFETY: on macOS the platform webview is a live WKWebView, used on the main thread.
        unsafe { (*platform.inner().cast::<WKWebView>()).stopLoading() };
    })
}
