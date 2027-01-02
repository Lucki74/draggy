//! Ad blocking for the macOS and Linux pane. WebKit cannot ask the engine about each request, so the
//! same lists are turned into its content rules, compiled by WebKit and attached to each page webview.
//! What the lists hide on single sites is not among them: see `site_hides`.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
#[cfg(not(windows))]
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

use adblock::Engine;
use adblock::content_blocking::{CbTrigger, CbType};
use adblock::lists::{FilterSet, ParseOptions};
use tauri::AppHandle;

use super::adblock::{EXTRA_RULES, enabled};
use super::filter_lists::{self, Compiler};
use super::site_hides;

/// The version is in the name: a cache is a converted copy of the lists.
const CACHE_FILE: &str = "adblock-content-rules-v2.json";
/// The rules for single sites, next to it.
const SITES_FILE: &str = "adblock-site-hides-v1.bin";
/// Left by earlier versions, and large.
const OLD_CACHE_FILE: &str = "adblock-content-rules-v1.json";
/// WebKit refuses a list above this many rules.
const LIST_LIMIT: usize = 150_000;
/// Block or hide rules per list, which leaves the rest of the limit for exceptions.
const CHUNK: usize = 50_000;
/// Pages and frames still load, as they do under the Windows blocker.
const DOCUMENT_EXCEPTION: &str = r#"{"action":{"type":"ignore-previous-rules"},"trigger":{"url-filter":".*","resource-type":["document"]}}"#;

/// What the filter lists become.
#[cfg_attr(windows, allow(dead_code, reason = "Windows has an engine of its own"))]
struct Rules {
    /// WebKit rule lists, each one a JSON array.
    lists: Vec<String>,
    sites: Engine,
}

/// Where a selector must stay visible: the named sites, or every site for `None`.
type Excepted = HashMap<String, Option<HashSet<String>>>;

/// Records one cosmetic exception line, such as `site.test#@#.promo`.
fn except(excepted: &mut Excepted, sites: &str, selector: &str) {
    // A negated, wildcard or non-ASCII site cannot be written as a WebKit domain, so such an
    // exception applies everywhere.
    let named =
        !sites.is_empty() && sites.is_ascii() && !sites.contains('~') && !sites.contains(".*");
    let entry = excepted
        .entry(selector.trim().to_owned())
        .or_insert_with(|| Some(HashSet::new()));
    match entry {
        Some(known) if named => known.extend(
            sites
                .split(',')
                .map(|site| site.trim().to_ascii_lowercase()),
        ),
        _ => *entry = None,
    }
}

/// Takes the sites of its exceptions out of a hide rule for every site. Returns false when nothing is left to hide.
fn unhide(trigger: &mut CbTrigger, sites: Option<&Option<HashSet<String>>>) -> bool {
    match sites {
        Some(None) => return false,
        Some(Some(sites)) => {
            let unless = trigger.unless_domain.get_or_insert_default();
            unless.extend(sites.iter().map(|site| format!("*{site}")));
        }
        None => {}
    }
    if let Some(unless) = &mut trigger.unless_domain {
        // A filter's site covers its subdomains, which WebKit only does with a leading `*`.
        // adblock 0.13.8+ already adds it for cosmetic rules, so do not double it.
        for domain in unless.iter_mut() {
            if !domain.starts_with('*') {
                domain.insert(0, '*');
            }
        }
        unless.sort();
        unless.dedup();
    }
    true
}

/// Converts the lists into WebKit rule lists, each one a JSON array.
fn rule_lists(texts: &[String]) -> Vec<String> {
    let mut set = FilterSet::new(true);
    // The converter turns a cosmetic exception into a hide rule, so those lines are taken out and
    // applied to the hide rules here.
    let mut excepted = Excepted::new();
    for text in texts.iter().map(String::as_str).chain([EXTRA_RULES]) {
        let mut kept = String::with_capacity(text.len());
        for line in text.lines() {
            if let Some((sites, rest)) = line.split_once("#@") {
                if let Some((_, selector)) = rest.split_once('#') {
                    except(&mut excepted, sites, selector);
                }
                continue;
            }
            kept.push_str(line);
            kept.push('\n');
        }
        set.add_filter_list(kept, ParseOptions::default());
    }
    let Ok((rules, _)) = set.into_content_blocking() else {
        return Vec::new();
    };

    let (mut blocks, mut exceptions, mut hides) = (Vec::new(), Vec::new(), Vec::new());
    let mut seen = HashSet::new();
    for mut rule in rules {
        let target = match rule.action.typ {
            // For single sites, which `site_hides` takes care of.
            CbType::CssDisplayNone if rule.trigger.if_domain.is_some() => continue,
            CbType::CssDisplayNone => {
                let selector = rule.action.selector.as_deref().unwrap_or_default();
                if !unhide(&mut rule.trigger, excepted.get(selector)) {
                    continue;
                }
                &mut hides
            }
            CbType::IgnorePreviousRules => &mut exceptions,
            _ => &mut blocks,
        };
        if let Ok(json) = serde_json::to_string(&rule)
            && seen.insert(json.clone())
        {
            target.push(json);
        }
    }
    split(&blocks, &exceptions, &hides, CHUNK, LIST_LIMIT)
}

/// An exception only reaches rules in its own list, so every block list carries all of them. Hide
/// rules go in lists of their own, where no exception can switch them off. Exceptions that would take
/// a list past `limit` are left out, so the list still compiles.
fn split(
    blocks: &[String],
    exceptions: &[String],
    hides: &[String],
    size: usize,
    limit: usize,
) -> Vec<String> {
    let room = limit.saturating_sub(size + 1);
    let exceptions = &exceptions[..exceptions.len().min(room)];
    let document = DOCUMENT_EXCEPTION.to_owned();
    let blocking = blocks.chunks(size).map(|chunk| {
        let rules: Vec<&str> = chunk
            .iter()
            .chain(exceptions)
            .chain([&document])
            .map(String::as_str)
            .collect();
        format!("[{}]", rules.join(","))
    });
    let hiding = hides
        .chunks(size)
        .map(|chunk| format!("[{}]", chunk.join(",")));
    blocking.chain(hiding).collect()
}

fn read(cache: &Path) -> Option<Rules> {
    let lists: Vec<String> = serde_json::from_slice(&fs::read(cache).ok()?).ok()?;
    let mut sites = Engine::default();
    let saved = fs::read(cache.with_file_name(SITES_FILE)).ok()?;
    sites.deserialize(&saved).ok()?;
    (!lists.is_empty()).then_some(Rules { lists, sites })
}

fn build(texts: Vec<String>, cache: &Path) -> Option<Rules> {
    let lists = rule_lists(&texts);
    if lists.is_empty() {
        return None;
    }
    let sites = site_hides::engine(&texts);
    // A cache that cannot be written only costs the next start some time.
    if let Ok(bytes) = serde_json::to_vec(&lists) {
        let _ = fs::write(cache.with_file_name(SITES_FILE), sites.serialize());
        let _ = fs::write(cache, bytes);
    }
    Some(Rules { lists, sites })
}

/// Keeps the rule lists fresh in the background and hands them to WebKit.
pub fn start(app: &AppHandle, dir: PathBuf, diag_failed: impl Fn(String) + Clone + Send + 'static) {
    let app = app.clone();
    let compiler = Compiler {
        cache: CACHE_FILE,
        read,
        build,
    };
    let failed = diag_failed.clone();
    let data = dir.clone();
    tauri::async_runtime::spawn(async move {
        let _ = tokio::fs::remove_file(dir.join(OLD_CACHE_FILE)).await;
        filter_lists::keep_fresh(
            dir,
            compiler,
            enabled,
            filter_lists::fetch,
            move |rules| compile_all(&app, data.clone(), rules, failed.clone()),
            diag_failed,
        )
        .await;
    });
}

/// How the names of Draggy's compiled lists begin in WebKit's store.
#[cfg(not(windows))]
const NAME_START: &str = "draggy-";

/// Names a compiled list after its rules and the system that compiled it, so an unchanged one is only compiled again
/// after an update of the system.
#[cfg(not(windows))]
fn identifier(system: &str, json: &str) -> String {
    use sha2::{Digest, Sha256};
    let hash = Sha256::new()
        .chain_update(system)
        .chain_update([0])
        .chain_update(json)
        .finalize();
    let hex: String = hash.iter().take(8).map(|b| format!("{b:02x}")).collect();
    format!("{NAME_START}{hex}")
}

/// The names in WebKit's store that Draggy gave to lists it no longer uses.
#[cfg(not(windows))]
fn left_over(stored: impl IntoIterator<Item = String>, used: &[String]) -> Vec<String> {
    let ours = |name: &String| name.starts_with(NAME_START) && !used.contains(name);
    stored.into_iter().filter(ours).collect()
}

#[cfg(windows)]
fn compile_all(
    _app: &AppHandle,
    _dir: PathBuf,
    _rules: Rules,
    _failed: impl Fn(String) + Clone + 'static,
) {
}

#[cfg(not(windows))]
fn compile_all(
    app: &AppHandle,
    dir: PathBuf,
    rules: Rules,
    failed: impl Fn(String) + Clone + Send + 'static,
) {
    super::adblock::use_engine(rules.sites);
    let system = webkit::system();
    let named: Vec<(String, String)> = rules
        .lists
        .into_iter()
        .map(|json| (identifier(&system, &json), json))
        .collect();
    let handle = app.clone();
    let _ = app.run_on_main_thread(move || {
        for_pages(&handle, site_hides::ask_again);
        let store = dir.join("content-filters");
        let names: Rc<Vec<String>> = Rc::new(named.iter().map(|(name, _)| name.clone()).collect());
        let round = NEWEST.get() + 1;
        NEWEST.set(round);
        let coming = Rc::new(RefCell::new(Coming::new(names.len())));
        for (at, (name, json)) in named.into_iter().enumerate() {
            let (app, failed, store) = (handle.clone(), failed.clone(), store.clone());
            let (names, coming) = (names.clone(), coming.clone());
            webkit::compile(&store.clone(), &name, json, move |result| {
                let list = result.map_err(failed).ok();
                let Some(lists) = coming.borrow_mut().answered(at, list) else {
                    return;
                };
                // Newer lists may have come while WebKit was at work on these.
                if NEWEST.get() != round {
                    return;
                }
                COMPILED.set(lists);
                for_pages(&app, attach);
                webkit::clean(&store, move |stored| left_over(stored, &names));
            });
        }
    });
}

/// A set of lists that WebKit is at work on. The pages get them in one step, never a part of a set.
#[cfg(not(windows))]
struct Coming<T> {
    lists: Vec<Option<T>>,
    missing: usize,
}

#[cfg(not(windows))]
impl<T> Coming<T> {
    fn new(count: usize) -> Self {
        Self {
            lists: (0..count).map(|_| None).collect(),
            missing: count,
        }
    }

    /// Notes what became of list `at`, which is None if WebKit refused it. The last answer gives the lists there are,
    /// unless there is none at all.
    fn answered(&mut self, at: usize, list: Option<T>) -> Option<Vec<T>> {
        self.lists[at] = list;
        self.missing -= 1;
        if self.missing > 0 {
            return None;
        }
        let lists: Vec<T> = self.lists.drain(..).flatten().collect();
        (!lists.is_empty()).then_some(lists)
    }
}

#[cfg(not(windows))]
thread_local! {
    /// The lists the webviews use. Main thread only, as WebKit's objects are.
    static COMPILED: RefCell<Vec<webkit::Compiled>> = const { RefCell::new(Vec::new()) };
    /// Counts the sets that were handed to WebKit.
    static NEWEST: Cell<u64> = const { Cell::new(0) };
}

/// Readies one new page webview.
#[cfg(not(windows))]
pub fn install(webview: &tauri::Webview) {
    site_hides::install(webview);
    attach(webview);
}

/// Attaches the compiled lists to one page webview, or takes them off when blocking is off.
#[cfg(not(windows))]
fn attach(webview: &tauri::Webview) {
    let _ = webview.with_webview(|platform| webkit::attach(&platform, super::adblock::enabled()));
}

/// Applies the current rules and switch to every page webview.
#[cfg(not(windows))]
pub fn apply_all(app: &AppHandle) {
    for_pages(app, |webview| {
        attach(webview);
        site_hides::ask_again(webview);
    });
}

#[cfg(not(windows))]
fn for_pages(app: &AppHandle, act: impl Fn(&tauri::Webview)) {
    use tauri::Manager;
    for (label, webview) in app.webviews() {
        if label.starts_with(crate::ipc::browser::PANE_LABEL) {
            act(&webview);
        }
    }
}

#[cfg(target_os = "macos")]
mod webkit {
    use std::cell::RefCell;
    use std::path::Path;

    use block2::RcBlock;
    use objc2::MainThreadMarker;
    use objc2::rc::Retained;
    use objc2_foundation::{NSArray, NSError, NSProcessInfo, NSString};
    use objc2_web_kit::{WKContentRuleList, WKContentRuleListStore, WKUserContentController};
    use tauri::webview::PlatformWebview;

    pub type Compiled = Retained<WKContentRuleList>;

    /// macOS with its build, and WebKit, which Safari can update alone.
    pub fn system() -> String {
        let macos = NSProcessInfo::processInfo().operatingSystemVersionString();
        format!("{macos} {}", tauri::webview_version().unwrap_or_default())
    }

    /// Looks the list up in WebKit's store and compiles it when it is not there. Main thread only.
    pub fn compile(
        _store: &Path,
        identifier: &str,
        json: String,
        done: impl FnOnce(Result<Compiled, String>) + 'static,
    ) {
        let Some(mtm) = MainThreadMarker::new() else {
            return done(Err("not on the main thread".to_owned()));
        };
        // SAFETY: a plain WebKit accessor on the main thread.
        let Some(store) = (unsafe { WKContentRuleListStore::defaultStore(mtm) }) else {
            return done(Err("no content rule store".to_owned()));
        };
        let name = NSString::from_str(identifier);
        let job = RefCell::new(Some((json, done)));
        let again = store.clone();
        let key = name.clone();
        let found = RcBlock::new(move |list: *mut WKContentRuleList, _: *mut NSError| {
            let Some((json, done)) = job.borrow_mut().take() else {
                return;
            };
            // SAFETY: WebKit hands over a live list or null.
            if let Some(list) = unsafe { Retained::retain(list) } {
                return done(Ok(list));
            }
            let done = RefCell::new(Some(done));
            let compiled =
                RcBlock::new(move |list: *mut WKContentRuleList, error: *mut NSError| {
                    let Some(done) = done.borrow_mut().take() else {
                        return;
                    };
                    // SAFETY: WebKit hands over a live list or null.
                    match unsafe { Retained::retain(list) } {
                        Some(list) => done(Ok(list)),
                        // SAFETY: the error is live for the length of the callback when present.
                        None => done(Err(unsafe { error.as_ref() }
                            .map(|error| error.localizedDescription().to_string())
                            .unwrap_or_default())),
                    }
                });
            // SAFETY: owned arguments; WebKit copies the block.
            unsafe {
                again.compileContentRuleListForIdentifier_encodedContentRuleList_completionHandler(
                    Some(&key),
                    Some(&NSString::from_str(&json)),
                    Some(&compiled),
                );
            }
        });
        // SAFETY: owned arguments; WebKit copies the block.
        unsafe {
            store.lookUpContentRuleListForIdentifier_completionHandler(Some(&name), Some(&found));
        }
    }

    /// Deletes those compiled lists from WebKit's store that `unused` picks from all their names. Main thread only.
    pub fn clean(_store: &Path, unused: impl Fn(Vec<String>) -> Vec<String> + 'static) {
        let Some(mtm) = MainThreadMarker::new() else {
            return;
        };
        // SAFETY: a plain WebKit accessor on the main thread.
        let Some(store) = (unsafe { WKContentRuleListStore::defaultStore(mtm) }) else {
            return;
        };
        let again = store.clone();
        let stored = RcBlock::new(move |names: *mut NSArray<NSString>| {
            // SAFETY: WebKit hands over a live array or null.
            let Some(names) = (unsafe { names.as_ref() }) else {
                return;
            };
            for name in unused(names.iter().map(|name| name.to_string()).collect()) {
                // WebKit calls the block without asking whether there is one.
                let done = RcBlock::new(|_: *mut NSError| {});
                // SAFETY: owned arguments; WebKit copies the block.
                unsafe {
                    again.removeContentRuleListForIdentifier_completionHandler(
                        Some(&NSString::from_str(&name)),
                        Some(&done),
                    );
                }
            }
        });
        // SAFETY: an owned argument; WebKit copies the block.
        unsafe { store.getAvailableContentRuleListIdentifiers(Some(&stored)) };
    }

    pub fn attach(platform: &PlatformWebview, on: bool) {
        // SAFETY: on macOS the controller is a live WKUserContentController, used on the main thread.
        let controller = unsafe { &*(platform.controller() as *const WKUserContentController) };
        // SAFETY: only this module adds rule lists to these webviews.
        unsafe { controller.removeAllContentRuleLists() };
        if on {
            super::COMPILED.with_borrow(|compiled| {
                for list in compiled {
                    // SAFETY: a compiled list.
                    unsafe { controller.addContentRuleList(list) };
                }
            });
        }
    }
}

#[cfg(target_os = "linux")]
mod webkit {
    use std::ffi::{CStr, CString};
    use std::os::unix::ffi::OsStrExt;
    use std::path::Path;
    use std::ptr;

    use tauri::webview::PlatformWebview;
    use webkit2gtk::glib::translate::ToGlibPtr;
    use webkit2gtk::{WebViewExt, ffi, gio, glib};

    type Done = Box<dyn FnOnce(Result<Compiled, String>)>;

    pub fn system() -> String {
        tauri::webview_version().unwrap_or_default()
    }

    /// One reference to a compiled filter.
    pub struct Compiled(*mut ffi::WebKitUserContentFilter);

    impl Drop for Compiled {
        fn drop(&mut self) {
            // SAFETY: the pointer holds the reference this value owns.
            unsafe { ffi::webkit_user_content_filter_unref(self.0) };
        }
    }

    struct Job {
        identifier: CString,
        json: String,
        done: Done,
    }

    /// Loads the filter from the store at `store` and compiles it when it is not there.
    pub fn compile(
        store: &Path,
        identifier: &str,
        json: String,
        done: impl FnOnce(Result<Compiled, String>) + 'static,
    ) {
        let (Ok(path), Ok(identifier)) = (
            CString::new(store.as_os_str().as_bytes()),
            CString::new(identifier),
        ) else {
            return done(Err("an unusable filter path".to_owned()));
        };
        let job = Box::into_raw(Box::new(Job {
            identifier,
            json,
            done: Box::new(done),
        }));
        // SAFETY: the pending operation holds its own reference to the store, and `job` lives
        // until the callback takes it back.
        unsafe {
            let store = ffi::webkit_user_content_filter_store_new(path.as_ptr());
            let pending: &Job = &*job;
            ffi::webkit_user_content_filter_store_load(
                store,
                pending.identifier.as_ptr(),
                ptr::null_mut(),
                Some(loaded),
                job.cast(),
            );
            glib::gobject_ffi::g_object_unref(store.cast());
        }
    }

    type Unused = Box<dyn Fn(Vec<String>) -> Vec<String>>;

    /// Deletes those compiled filters from the store that `unused` picks from all their names.
    pub fn clean(store: &Path, unused: impl Fn(Vec<String>) -> Vec<String> + 'static) {
        let Ok(path) = CString::new(store.as_os_str().as_bytes()) else {
            return;
        };
        let unused: Box<Unused> = Box::new(Box::new(unused));
        // SAFETY: the pending operation holds its own reference to the store, and the callback takes `unused` back.
        unsafe {
            let store = ffi::webkit_user_content_filter_store_new(path.as_ptr());
            ffi::webkit_user_content_filter_store_fetch_identifiers(
                store,
                ptr::null_mut(),
                Some(listed),
                Box::into_raw(unused).cast(),
            );
            glib::gobject_ffi::g_object_unref(store.cast());
        }
    }

    unsafe extern "C" fn listed(
        source: *mut glib::gobject_ffi::GObject,
        result: *mut gio::ffi::GAsyncResult,
        data: glib::ffi::gpointer,
    ) {
        // SAFETY: `source` is the store and `data` the box handed to the call, taken back exactly once here. The names
        // are an array of strings that ends with a null and is this function's to free.
        unsafe {
            let store = source.cast();
            let unused = Box::from_raw(data.cast::<Unused>());
            let names = glib::StrV::from_glib_full(
                ffi::webkit_user_content_filter_store_fetch_identifiers_finish(store, result),
            );
            for name in unused(names.iter().map(|name| name.to_string()).collect()) {
                let Ok(name) = CString::new(name) else {
                    continue;
                };
                // Without a callback WebKit removes nothing.
                ffi::webkit_user_content_filter_store_remove(
                    store,
                    name.as_ptr(),
                    ptr::null_mut(),
                    Some(removed),
                    ptr::null_mut(),
                );
            }
        }
    }

    unsafe extern "C" fn removed(
        source: *mut glib::gobject_ffi::GObject,
        result: *mut gio::ffi::GAsyncResult,
        _: glib::ffi::gpointer,
    ) {
        // SAFETY: `source` is the store. A list that could not be removed is tried again after the next set.
        unsafe {
            ffi::webkit_user_content_filter_store_remove_finish(
                source.cast(),
                result,
                ptr::null_mut(),
            );
        }
    }

    unsafe extern "C" fn loaded(
        source: *mut glib::gobject_ffi::GObject,
        result: *mut gio::ffi::GAsyncResult,
        data: glib::ffi::gpointer,
    ) {
        // SAFETY: `source` is the store and `data` the job handed to the load call.
        unsafe {
            let store = source.cast();
            let mut error = ptr::null_mut();
            let filter =
                ffi::webkit_user_content_filter_store_load_finish(store, result, &mut error);
            let job = data.cast::<Job>();
            if !filter.is_null() {
                return (Box::from_raw(job).done)(Ok(Compiled(filter)));
            }
            if !error.is_null() {
                glib::ffi::g_error_free(error);
            }
            let pending: &Job = &*job;
            let bytes = glib::ffi::g_bytes_new(pending.json.as_ptr().cast(), pending.json.len());
            ffi::webkit_user_content_filter_store_save(
                store,
                pending.identifier.as_ptr(),
                bytes,
                ptr::null_mut(),
                Some(saved),
                data,
            );
            glib::ffi::g_bytes_unref(bytes);
        }
    }

    unsafe extern "C" fn saved(
        source: *mut glib::gobject_ffi::GObject,
        result: *mut gio::ffi::GAsyncResult,
        data: glib::ffi::gpointer,
    ) {
        // SAFETY: `source` is the store and `data` the job, taken back exactly once here.
        unsafe {
            let mut error: *mut glib::ffi::GError = ptr::null_mut();
            let filter = ffi::webkit_user_content_filter_store_save_finish(
                source.cast(),
                result,
                &mut error,
            );
            let job = Box::from_raw(data.cast::<Job>());
            if !filter.is_null() {
                return (job.done)(Ok(Compiled(filter)));
            }
            let mut reason = String::new();
            if !error.is_null() {
                reason = CStr::from_ptr((*error).message)
                    .to_string_lossy()
                    .into_owned();
                glib::ffi::g_error_free(error);
            }
            (job.done)(Err(reason));
        }
    }

    pub fn attach(platform: &PlatformWebview, on: bool) {
        let Some(manager) = platform.inner().user_content_manager() else {
            return;
        };
        let manager: *mut ffi::WebKitUserContentManager = manager.to_glib_none().0;
        // SAFETY: a live manager on the main thread; only this module adds filters to it.
        unsafe {
            ffi::webkit_user_content_manager_remove_all_filters(manager);
            if on {
                super::COMPILED.with_borrow(|compiled| {
                    for filter in compiled {
                        ffi::webkit_user_content_manager_add_filter(manager, filter.0);
                    }
                });
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn converted(list: &str) -> Vec<Vec<serde_json::Value>> {
        rule_lists(&[list.to_owned()])
            .iter()
            .map(|json| serde_json::from_str(json).expect("a JSON array"))
            .collect()
    }

    #[test]
    fn blocked_hosts_and_their_exceptions_share_a_list() {
        let lists = converted("||ads.example^\n@@||ads.example/allowed^\n");
        let blocking = &lists[0];
        let text = |rule: &serde_json::Value| rule.to_string();
        let block = blocking
            .iter()
            .position(|rule| rule["action"]["type"] == "block" && text(rule).contains("ads"))
            .expect("a block rule");
        let exception = blocking
            .iter()
            .position(|rule| text(rule).contains("allowed"))
            .expect("an exception");
        assert!(block < exception);
        let document: serde_json::Value = serde_json::from_str(DOCUMENT_EXCEPTION).unwrap();
        assert_eq!(blocking.last(), Some(&document));
    }

    #[test]
    fn webkit_hides_by_rules_for_every_site_and_by_no_other() {
        let lists = converted(concat!(
            "||ads.example^\n##.banner\n##.promo\nsite.test#@#.promo\n#@#.banner\n",
            "~here.test##.side\nsite.test##.ad\na.test,b.test##.side\n"
        ));
        let hiding = lists.last().expect("a hide list");
        let rules: Vec<_> = hiding
            .iter()
            .map(|rule| {
                assert_eq!(rule["action"]["type"], "css-display-none");
                assert_eq!(rule["trigger"]["if-domain"], serde_json::Value::Null);
                (
                    &rule["action"]["selector"],
                    &rule["trigger"]["unless-domain"],
                )
            })
            .collect();
        let expected = [
            (".promo".into(), serde_json::json!(["*site.test"])),
            (".side".into(), serde_json::json!(["*here.test"])),
        ];
        assert_eq!(rules, expected.each_ref().map(|(a, b)| (a, b)));
    }

    #[test]
    fn the_cache_brings_back_both_kinds_of_rules() {
        let dir = tempfile::tempdir().expect("a temporary directory");
        let cache = dir.path().join(CACHE_FILE);
        let texts = vec!["||ads.example^\nsite.test##.ad\n".to_owned()];
        let built = build(texts, &cache).expect("rules");
        let kept = read(&cache).expect("the same rules");
        assert_eq!(kept.lists, built.lists);
        let hidden = |host: &str| kept.sites.url_cosmetic_resources(host).hide_selectors.len();
        assert_eq!(hidden("https://site.test/"), 1);
        assert_eq!(hidden("https://other.test/"), 0);

        fs::remove_file(dir.path().join(SITES_FILE)).expect("the second file");
        assert!(read(&cache).is_none(), "half a cache is none");
    }

    #[test]
    fn every_block_list_repeats_the_exceptions_within_the_limit() {
        let owned = |items: &[&str]| items.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let blocks = owned(&["1", "2", "3"]);
        let lists = split(&blocks, &owned(&["8", "9"]), &[], 2, 10);
        assert_eq!(
            lists,
            [
                format!("[1,2,8,9,{DOCUMENT_EXCEPTION}]"),
                format!("[3,8,9,{DOCUMENT_EXCEPTION}]"),
            ]
        );
        let full = split(&blocks, &owned(&["8", "9"]), &[], 2, 4);
        assert_eq!(full[0], format!("[1,2,8,{DOCUMENT_EXCEPTION}]"));
    }

    #[cfg(not(windows))]
    #[test]
    fn a_set_of_lists_comes_in_one_step_and_without_the_refused_ones() {
        let mut coming = Coming::new(3);
        assert_eq!(coming.answered(2, Some("hides")), None);
        assert_eq!(coming.answered(1, None), None);
        assert_eq!(
            coming.answered(0, Some("blocks")),
            Some(vec!["blocks", "hides"])
        );

        let mut refused = Coming::<()>::new(1);
        assert_eq!(refused.answered(0, None), None, "the lists in use stay");
    }

    #[cfg(not(windows))]
    #[test]
    fn a_name_stands_for_the_rules_and_the_system() {
        let name = identifier("27.3", "[1]");
        assert!(name.starts_with(NAME_START));
        assert_eq!(name, identifier("27.3", "[1]"));
        assert_ne!(name, identifier("27.3", "[2]"));
        assert_ne!(name, identifier("27.3.1", "[1]"));

        let stored = ["draggy-old", "draggy-new", "other"].map(str::to_owned);
        assert_eq!(
            left_over(stored, &["draggy-new".to_owned()]),
            ["draggy-old"]
        );
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn webkit_accepts_the_converted_rules_and_forgets_them_again() {
        use std::cell::RefCell;
        use std::rc::Rc;
        use webkit2gtk::glib::MainContext;

        let lists = rule_lists(&[concat!(
            "||ads.example^\n||track.example^$third-party,script\n",
            "@@||ads.example/allowed^$image\n/banner/*/ad_\n",
            "##.banner\nsite.test##div[id^=\"promo\"]\n"
        )
        .to_owned()]);
        let count = lists.len();
        assert!(count >= 2);

        let store = tempfile::tempdir().expect("a temporary directory");
        let context = MainContext::new();
        context
            .with_thread_default(|| {
                for json in lists {
                    let outcome = Rc::new(RefCell::new(None));
                    let seen = outcome.clone();
                    let name = identifier(&webkit::system(), &json);
                    webkit::compile(store.path(), &name, json, move |result| {
                        *seen.borrow_mut() = Some(result.map(|_| ()));
                    });
                    while outcome.borrow().is_none() {
                        context.iteration(true);
                    }
                    assert_eq!(outcome.borrow_mut().take(), Some(Ok(())));
                }

                let names = Rc::new(RefCell::new(Vec::new()));
                let seen = names.clone();
                webkit::clean(store.path(), move |stored| {
                    *seen.borrow_mut() = stored.clone();
                    left_over(stored, &[])
                });
                while fs::read_dir(store.path()).is_ok_and(|left| left.count() > 0) {
                    context.iteration(true);
                }
                assert_eq!(names.borrow().len(), count);
            })
            .expect("a main context for this thread");
    }
}
