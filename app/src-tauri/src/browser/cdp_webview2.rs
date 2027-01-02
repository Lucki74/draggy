//! The pane page's DevTools Protocol through WebView2's own COM calls. No remote debugging port: the
//! calls run on the UI thread, where the controller lives, and their replies come back over a channel.

use std::cell::RefCell;
use std::collections::HashMap;
use std::future::Future;
use std::sync::{Mutex, PoisonError};
use std::time::Duration;

use serde_json::Value;
use tauri::webview::PlatformWebview;
use tauri::{Manager, Webview};
use tokio::sync::{broadcast, oneshot};
use webview2_com::Microsoft::Web::WebView2::Win32::{
    ICoreWebView2, ICoreWebView2_11, ICoreWebView2DevToolsProtocolEventReceivedEventArgs,
    ICoreWebView2DevToolsProtocolEventReceivedEventArgs2,
    ICoreWebView2DevToolsProtocolEventReceiver,
};
use webview2_com::{
    CallDevToolsProtocolMethodCompletedHandler, DevToolsProtocolEventReceivedEventHandler,
    take_pwstr,
};
use windows::core::{HSTRING, Interface, PWSTR};

use super::cdp::{Cdp, CdpError};

/// A command the page never answers within this long is reported as a failure.
const CALL_TIMEOUT: Duration = Duration::from_secs(30);
/// Room for a burst of paused requests: a dropped one would never be answered.
const EVENT_BUFFER: usize = 1024;
/// Where an event from a frame's own session carries that session's id.
pub const SESSION_KEY: &str = "cdpSessionId";

thread_local! {
    /// WebView2 delivers events to a receiver only while it is alive, and it must live on the UI thread.
    static RECEIVERS: RefCell<Vec<Registered>> = const { RefCell::new(Vec::new()) };
}

/// One event of one page, from its first subscriber until `forget`. It holds the only sender, so whoever still listens
/// hears then that the page is gone.
struct Registered {
    page: String,
    /// `None` when WebView2 refused, which leaves the event silent.
    receiver: Option<ICoreWebView2DevToolsProtocolEventReceiver>,
    token: i64,
    _sender: broadcast::Sender<Value>,
}

/// Lets go of a closed page's receivers, which ends the tasks that listen to it. To be called after `close`.
pub fn forget(webview: &Webview) {
    let page = webview.label().to_owned();
    let _ = webview.app_handle().run_on_main_thread(move || {
        let gone: Vec<Registered> = RECEIVERS.with(|keep| {
            keep.borrow_mut()
                .extract_if(.., |one| one.page == page)
                .collect()
        });
        for one in &gone {
            if let Some(receiver) = &one.receiver {
                let _ = unsafe { receiver.remove_DevToolsProtocolEventReceived(one.token) };
            }
        }
    });
}

pub struct WebView2Cdp {
    webview: Webview,
    /// Weak, so that a task holding this page does not keep its own events open.
    events: Mutex<HashMap<String, broadcast::WeakSender<Value>>>,
    /// Set for an out-of-process frame, whose calls go to its own session.
    session: Option<String>,
}

impl WebView2Cdp {
    pub fn new(webview: Webview) -> Self {
        Self {
            webview,
            events: Mutex::new(HashMap::new()),
            session: None,
        }
    }

    /// The same page, speaking to one of its frame sessions.
    pub fn session(&self, id: &str) -> Self {
        Self {
            session: Some(id.to_owned()),
            ..Self::new(self.webview.clone())
        }
    }
}

/// Runs `work` on the UI thread with the page's core webview. Nothing runs if the webview is gone.
fn on_ui_thread(
    webview: &Webview,
    work: impl FnOnce(ICoreWebView2) + Send + 'static,
) -> Result<(), CdpError> {
    webview
        .with_webview(move |platform: PlatformWebview| {
            let controller = platform.controller();
            if let Ok(core) = unsafe { controller.CoreWebView2() } {
                work(core);
            }
        })
        .map_err(|error| CdpError(error.to_string()))
}

fn parse_reply(json: &str) -> Result<Value, CdpError> {
    if json.trim().is_empty() {
        return Ok(Value::Null);
    }
    serde_json::from_str(json).map_err(|error| CdpError(format!("bad protocol reply: {error}")))
}

impl Cdp for WebView2Cdp {
    fn call(
        &self,
        method: &str,
        params: Value,
    ) -> impl Future<Output = Result<Value, CdpError>> + Send {
        let (tx, rx) = oneshot::channel();
        let method = method.to_owned();
        let params = params.to_string();
        let session = self.session.clone();
        let dispatched = on_ui_thread(&self.webview, move |core| {
            let handler = CallDevToolsProtocolMethodCompletedHandler::create(Box::new(
                move |result: windows::core::Result<()>, json: String| {
                    let answer = match result {
                        Ok(()) => parse_reply(&json),
                        Err(error) => Err(CdpError(error.to_string())),
                    };
                    let _ = tx.send(answer);
                    Ok(())
                },
            ));
            // A refused call drops the handler, which drops the sender, so the caller sees the failure.
            let (method, params) = (HSTRING::from(method), HSTRING::from(params));
            let _ = match session {
                None => unsafe { core.CallDevToolsProtocolMethod(&method, &params, &handler) },
                Some(id) => core.cast::<ICoreWebView2_11>().and_then(|core| unsafe {
                    core.CallDevToolsProtocolMethodForSession(
                        &HSTRING::from(id),
                        &method,
                        &params,
                        &handler,
                    )
                }),
            };
        });
        async move {
            dispatched?;
            match tokio::time::timeout(CALL_TIMEOUT, rx).await {
                Ok(Ok(answer)) => answer,
                Ok(Err(_)) => Err(CdpError("the page did not answer".to_owned())),
                Err(_) => Err(CdpError("the page did not answer in time".to_owned())),
            }
        }
    }

    fn subscribe(&self, event: &str) -> broadcast::Receiver<Value> {
        let mut events = self.events.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(sender) = events.get(event).and_then(broadcast::WeakSender::upgrade) {
            return sender.subscribe();
        }
        let (sender, receiver) = broadcast::channel(EVENT_BUFFER);
        events.insert(event.to_owned(), sender.downgrade());
        let (page, name) = (self.webview.label().to_owned(), event.to_owned());
        // A failed registration leaves the event silent; the page itself is unaffected.
        let _ = on_ui_thread(&self.webview, move |core| {
            register_event(&core, page, &name, sender)
        });
        receiver
    }
}

/// The frame session an event came from. `None` for the page itself.
fn event_session(args: &ICoreWebView2DevToolsProtocolEventReceivedEventArgs) -> Option<String> {
    let args = args
        .cast::<ICoreWebView2DevToolsProtocolEventReceivedEventArgs2>()
        .ok()?;
    let mut raw = PWSTR::null();
    unsafe { args.SessionId(&mut raw) }.ok()?;
    Some(take_pwstr(raw)).filter(|id| !id.is_empty())
}

fn register_event(
    core: &ICoreWebView2,
    page: String,
    name: &str,
    sender: broadcast::Sender<Value>,
) {
    let events = sender.clone();
    let handler = DevToolsProtocolEventReceivedEventHandler::create(Box::new(
        move |_source: Option<ICoreWebView2>,
              args: Option<ICoreWebView2DevToolsProtocolEventReceivedEventArgs>| {
            if let Some(args) = args {
                let mut raw = PWSTR::null();
                if unsafe { args.ParameterObjectAsJson(&mut raw) }.is_ok()
                    && let Ok(mut value) = parse_reply(&take_pwstr(raw))
                {
                    if let (Some(id), Some(map)) = (event_session(&args), value.as_object_mut()) {
                        map.insert(SESSION_KEY.to_owned(), id.into());
                    }
                    let _ = events.send(value);
                }
            }
            Ok(())
        },
    ));
    let mut token = 0i64;
    let receiver = unsafe { core.GetDevToolsProtocolEventReceiver(&HSTRING::from(name)) }
        .and_then(|receiver| {
            unsafe { receiver.add_DevToolsProtocolEventReceived(&handler, &mut token) }?;
            Ok(receiver)
        })
        .ok();
    RECEIVERS.with(|keep| {
        keep.borrow_mut().push(Registered {
            page,
            receiver,
            token,
            _sender: sender,
        });
    });
}
