//! Hide rules for single sites, in the macOS and Linux pane. WebKit takes the sites of such a rule as a condition, and
//! an article on a Mac lost its text to two rules meant for other sites. So WebKit gets none of these rules: every
//! page asks the app for the selectors of its own host and hides them itself.

use std::collections::{BTreeSet, HashSet};

use adblock::Engine;
use adblock::lists::{FilterSet, ParseOptions, RuleTypes};

/// Whether a filter line hides something on sites that it names, or shows it there again.
fn names_sites(line: &str) -> bool {
    !line.starts_with('!')
        && line.split_once('#').is_some_and(|(sites, _)| {
            sites
                .split(',')
                .any(|site| !site.is_empty() && !site.starts_with('~'))
        })
}

/// An engine that knows nothing but what the lists hide on single sites.
pub fn engine(texts: &[String]) -> Engine {
    let mut set = FilterSet::new(false);
    for text in texts {
        let mut kept = String::new();
        for line in text.lines().filter(|line| names_sites(line)) {
            kept.push_str(line);
            kept.push('\n');
        }
        let hides_only = ParseOptions {
            rule_types: RuleTypes::CosmeticOnly,
            ..ParseOptions::default()
        };
        set.add_filter_list(kept, hides_only);
    }
    Engine::new_with_filter_set(set)
}

/// What the lists hide on `host`, by the rules for it and for the domains it is part of.
pub fn selectors(engine: &Engine, host: &str) -> BTreeSet<String> {
    let (mut hidden, mut shown) = (BTreeSet::new(), HashSet::new());
    let mut site = Some(host);
    // The engine stops at the registrable domain, and the lists have rules for whole countries.
    while let Some(name) = site {
        let rules = engine.url_cosmetic_resources(&format!("https://{name}/"));
        hidden.extend(rules.hide_selectors);
        shown.extend(rules.exceptions);
        site = name.split_once('.').map(|(_, parent)| parent);
    }
    hidden.retain(|selector| !shown.contains(selector));
    hidden
}

#[cfg(not(windows))]
pub use page::{ask_again, install};

/// The side that talks to the pages. All of it runs on the main thread.
#[cfg(not(windows))]
mod page {
    use tauri::Webview;

    use crate::browser::adblock;

    const SCRIPT: &str = include_str!("site_hides.js");
    /// The script world of `SCRIPT`, and the name it asks the app under. No page can reach either.
    const WORLD: &str = "draggy";
    const HANDLER: &str = "draggyHides";
    const ASK_AGAIN: &str = "self.draggyAskHides?.();0";

    /// Lets every page of a webview ask for its hide rules, the one that is open already included.
    pub fn install(webview: &Webview) {
        let _ = webview.with_webview(|platform| {
            webkit::install(&platform);
            webkit::run(&platform, SCRIPT);
        });
    }

    /// Lets the open page ask once more, after the blocker was switched or got newer lists. Its frames keep what they
    /// have until they load again.
    pub fn ask_again(webview: &Webview) {
        let _ = webview.with_webview(|platform| webkit::run(&platform, ASK_AGAIN));
    }

    /// The selectors to hide on `host`, as a JSON array.
    fn answer(host: &str) -> String {
        let hidden = adblock::in_use()
            .map(|engine| super::selectors(&engine, host))
            .unwrap_or_default();
        serde_json::to_string(&hidden).unwrap_or_else(|_| "[]".to_owned())
    }

    #[cfg(target_os = "macos")]
    mod webkit {
        use std::ptr;

        use block2::DynBlock;
        use objc2::rc::Retained;
        use objc2::runtime::{AnyObject, NSObject, NSObjectProtocol, ProtocolObject};
        use objc2::{MainThreadMarker, MainThreadOnly, define_class, msg_send};
        use objc2_foundation::NSString;
        use objc2_web_kit::{
            WKContentWorld, WKScriptMessage, WKScriptMessageHandlerWithReply,
            WKUserContentController, WKUserScript, WKUserScriptInjectionTime, WKWebView,
        };
        use tauri::webview::PlatformWebview;

        use super::{HANDLER, SCRIPT, WORLD, answer};

        define_class!(
            // SAFETY: NSObject has no subclassing rules, and this type has no `Drop`.
            #[unsafe(super(NSObject))]
            #[thread_kind = MainThreadOnly]
            struct Answerer;

            unsafe impl NSObjectProtocol for Answerer {}

            unsafe impl WKScriptMessageHandlerWithReply for Answerer {
                #[unsafe(method(userContentController:didReceiveScriptMessage:replyHandler:))]
                fn asked(
                    &self,
                    _: &WKUserContentController,
                    message: &WKScriptMessage,
                    reply: &DynBlock<dyn Fn(*mut AnyObject, *mut NSString)>,
                ) {
                    // SAFETY: a read-only property.
                    let host = unsafe { message.body() }.downcast::<NSString>();
                    let host = host.map(|host| host.to_string()).unwrap_or_default();
                    let selectors = NSString::from_str(&answer(&host));
                    let selectors = Retained::as_ptr(&selectors).cast_mut().cast();
                    reply.call((selectors, ptr::null_mut()));
                }
            }
        );

        fn world(mtm: MainThreadMarker) -> Retained<WKContentWorld> {
            // SAFETY: an owned name, on the main thread.
            unsafe { WKContentWorld::worldWithName(&NSString::from_str(WORLD), mtm) }
        }

        pub fn install(platform: &PlatformWebview) {
            let Some(mtm) = MainThreadMarker::new() else {
                return;
            };
            // SAFETY: on macOS the controller is a live WKUserContentController, used on the main thread.
            let controller = unsafe { &*(platform.controller() as *const WKUserContentController) };
            // SAFETY: NSObject's `init` has no rules of its own.
            let answerer: Retained<Answerer> = unsafe { msg_send![Answerer::alloc(mtm), init] };
            let world = world(mtm);
            // SAFETY: owned arguments on the main thread; the name is registered once per webview.
            unsafe {
                controller.addScriptMessageHandlerWithReply_contentWorld_name(
                    ProtocolObject::from_ref(&*answerer),
                    &world,
                    &NSString::from_str(HANDLER),
                );
                let script =
                    WKUserScript::initWithSource_injectionTime_forMainFrameOnly_inContentWorld(
                        WKUserScript::alloc(mtm),
                        &NSString::from_str(SCRIPT),
                        WKUserScriptInjectionTime::AtDocumentStart,
                        false,
                        &world,
                    );
                controller.addUserScript(&script);
            }
        }

        pub fn run(platform: &PlatformWebview, script: &str) {
            let Some(mtm) = MainThreadMarker::new() else {
                return;
            };
            // SAFETY: on macOS the handle is a live WKWebView, used on the main thread with owned arguments.
            unsafe {
                let view = &*(platform.inner() as *const WKWebView);
                view.evaluateJavaScript_inFrame_inContentWorld_completionHandler(
                    &NSString::from_str(script),
                    None,
                    &world(mtm),
                    None,
                );
            }
        }
    }

    #[cfg(target_os = "linux")]
    mod webkit {
        use javascriptcore::{Value, ValueExt};
        use tauri::webview::PlatformWebview;
        use webkit2gtk::glib::object::ObjectExt;
        use webkit2gtk::glib::translate::ToGlibPtr;
        use webkit2gtk::{
            UserContentInjectedFrames, UserContentManager, UserContentManagerExt, UserScript,
            UserScriptInjectionTime, WebViewExt, ffi, gio, glib,
        };

        use super::{HANDLER, SCRIPT, WORLD, answer};

        pub fn install(platform: &PlatformWebview) {
            if let Some(manager) = platform.inner().user_content_manager() {
                add_to(&manager);
            }
        }

        fn add_to(manager: &UserContentManager) {
            let asked = format!("script-message-with-reply-received::{HANDLER}");
            manager.connect_local(&asked, false, |values| {
                let [_, host, reply] = values else {
                    return None;
                };
                let host = host.get::<Value>().ok()?;
                let selectors = Value::new_string(&host.context()?, Some(&answer(&host.to_str())));
                // SAFETY: WebKit hands over a live reply, which takes its own reference to the value.
                unsafe {
                    let reply = glib::gobject_ffi::g_value_get_boxed(reply.to_glib_none().0);
                    ffi::webkit_script_message_reply_return_value(
                        reply.cast(),
                        selectors.to_glib_none().0,
                    );
                }
                Some(true.into())
            });
            manager.register_script_message_handler_with_reply(HANDLER, Some(WORLD));
            manager.add_script(&UserScript::for_world(
                SCRIPT,
                UserContentInjectedFrames::AllFrames,
                UserScriptInjectionTime::Start,
                WORLD,
                &[],
                &[],
            ));
        }

        pub fn run(platform: &PlatformWebview, script: &str) {
            let view = platform.inner();
            view.evaluate_javascript(script, Some(WORLD), None, gio::Cancellable::NONE, |_| {});
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hidden(list: &str, host: &str) -> Vec<String> {
        let engine = engine(&[list.to_owned()]);
        selectors(&engine, host).into_iter().collect()
    }

    #[test]
    fn a_site_gets_the_rules_for_itself_and_its_parents_and_no_other_gets_them() {
        let list = "! note#x\nsite.test##.ad\nwww.site.test###top\ncom.pl,pl##.cookies\n##.banner\n~a.test##.promo\n";
        assert_eq!(hidden(list, "site.test"), [".ad"]);
        assert_eq!(hidden(list, "www.site.test"), ["#top", ".ad"]);
        assert_eq!(hidden(list, "shop.com.pl"), [".cookies"]);
        for other in ["other.test", "mysite.test", "test", "10.0.0.1"] {
            assert!(hidden(list, other).is_empty(), "{other}");
        }
    }

    #[test]
    fn an_exception_shows_it_again_on_its_site_and_below() {
        let list = "a.test,b.test,~no.b.test##.side\nwww.a.test#@#.side\npl#@#.side\nc.pl##.side\n";
        assert_eq!(hidden(list, "a.test"), [".side"]);
        assert!(hidden(list, "www.a.test").is_empty());
        assert!(hidden(list, "x.www.a.test").is_empty());
        assert_eq!(hidden(list, "b.test"), [".side"]);
        assert!(hidden(list, "no.b.test").is_empty());
        assert!(hidden(list, "c.pl").is_empty());
    }
}
