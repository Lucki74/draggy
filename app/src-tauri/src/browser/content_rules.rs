//! Ad blocking for the macOS and Linux pane. WebKit cannot ask the engine about each request, so the
//! same lists are turned into its content rules, compiled by WebKit and attached to each page webview.
//! What the lists hide on single sites is not among them: see `site_hides`.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
#[cfg(not(windows))]
use std::{cell::RefCell, rc::Rc};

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

/// Names a compiled list after its rules, so an unchanged one is not compiled again.
#[cfg(not(windows))]
fn identifier(json: &str) -> String {
    use sha2::{Digest, Sha256};
    let hash = Sha256::digest(json.as_bytes());
    let hex: String = hash.iter().take(8).map(|b| format!("{b:02x}")).collect();
    format!("draggy-{hex}")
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
    let lists = rules.lists;
    let handle = app.clone();
    let _ = app.run_on_main_thread(move || {
        for_pages(&handle, site_hides::ask_again);
        let store = dir.join("content-filters");
        let names: Rc<Vec<String>> = Rc::new(lists.iter().map(|json| identifier(json)).collect());
        COMPILED.with_borrow_mut(|compiled| compiled.newest = names.clone());
        for (json, name) in lists.iter().zip(names.iter()) {
            let (app, failed, store) = (handle.clone(), failed.clone(), store.clone());
            let (name, names) = (name.clone(), names.clone());
            webkit::compile(&store.clone(), &name.clone(), json, move |result| {
                match result {
                    Ok(filter) => {
                        let old = COMPILED.with_borrow_mut(|compiled| {
                            // Newer lists may have come while WebKit was at work on these.
                            Rc::ptr_eq(&compiled.newest, &names).then(|| compiled.add(name, filter))
                        });
                        let Some(old) = old else { return };
                        for_pages(&app, attach);
                        for name in old {
                            webkit::remove(&store, &name);
                        }
                    }
                    Err(reason) => failed(reason),
                }
            });
        }
    });
}

/// The compiled lists the webviews use, by name.
#[cfg(not(windows))]
struct InUse<T> {
    lists: Vec<(String, T)>,
    newest: Rc<Vec<String>>,
}

#[cfg(not(windows))]
impl<T> InUse<T> {
    /// Adds a list of the newest set. The older ones stay until that set is complete, and their names are returned.
    fn add(&mut self, name: String, list: T) -> Vec<String> {
        self.lists.retain(|(known, _)| *known != name);
        self.lists.push((name, list));
        let there = |name: &String| self.lists.iter().any(|(known, _)| known == name);
        if !self.newest.iter().all(there) {
            return Vec::new();
        }
        let newest = self.newest.clone();
        self.lists
            .extract_if(.., |(name, _)| !newest.contains(name))
            .map(|(name, _)| name)
            .collect()
    }
}

#[cfg(not(windows))]
thread_local! {
    /// Main thread only, as WebKit's objects are.
    static COMPILED: RefCell<InUse<webkit::Compiled>> = RefCell::new(InUse {
        lists: Vec::new(),
        newest: Rc::default(),
    });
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
    use objc2_foundation::{NSError, NSString};
    use objc2_web_kit::{WKContentRuleList, WKContentRuleListStore, WKUserContentController};
    use tauri::webview::PlatformWebview;

    pub type Compiled = Retained<WKContentRuleList>;

    /// Looks the list up in WebKit's store and compiles it when it is not there. Main thread only.
    pub fn compile(
        _store: &Path,
        identifier: &str,
        json: &str,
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
        let json = NSString::from_str(json);
        let done = RefCell::new(Some(done));
        let again = store.clone();
        let key = name.clone();
        let found = RcBlock::new(move |list: *mut WKContentRuleList, _: *mut NSError| {
            let Some(done) = done.borrow_mut().take() else {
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
                    Some(&json),
                    Some(&compiled),
                );
            }
        });
        // SAFETY: owned arguments; WebKit copies the block.
        unsafe {
            store.lookUpContentRuleListForIdentifier_completionHandler(Some(&name), Some(&found));
        }
    }

    /// Deletes a compiled list from WebKit's store. Main thread only.
    pub fn remove(_store: &Path, identifier: &str) {
        let Some(mtm) = MainThreadMarker::new() else {
            return;
        };
        // SAFETY: a plain WebKit accessor on the main thread.
        let Some(store) = (unsafe { WKContentRuleListStore::defaultStore(mtm) }) else {
            return;
        };
        let name = NSString::from_str(identifier);
        // WebKit calls the block without asking whether there is one.
        let done = RcBlock::new(|_: *mut NSError| {});
        // SAFETY: owned arguments; WebKit copies the block.
        unsafe {
            store.removeContentRuleListForIdentifier_completionHandler(Some(&name), Some(&done));
        }
    }

    pub fn attach(platform: &PlatformWebview, on: bool) {
        // SAFETY: on macOS the controller is a live WKUserContentController, used on the main thread.
        let controller = unsafe { &*(platform.controller() as *const WKUserContentController) };
        // SAFETY: only this module adds rule lists to these webviews.
        unsafe { controller.removeAllContentRuleLists() };
        if on {
            super::COMPILED.with_borrow(|compiled| {
                for (_, list) in &compiled.lists {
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
        json: &str,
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
            json: json.to_owned(),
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

    /// Deletes a compiled filter from the store.
    pub fn remove(store: &Path, identifier: &str) {
        let (Ok(path), Ok(identifier)) = (
            CString::new(store.as_os_str().as_bytes()),
            CString::new(identifier),
        ) else {
            return;
        };
        // SAFETY: the pending operation holds its own reference to the store and copies the name.
        unsafe {
            let store = ffi::webkit_user_content_filter_store_new(path.as_ptr());
            ffi::webkit_user_content_filter_store_remove(
                store,
                identifier.as_ptr(),
                ptr::null_mut(),
                None,
                ptr::null_mut(),
            );
            glib::gobject_ffi::g_object_unref(store.cast());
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
                    for (_, filter) in &compiled.lists {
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
    fn old_lists_go_once_every_new_one_is_there() {
        let names = |names: &[&str]| Rc::new(names.iter().map(|n| n.to_string()).collect());
        let mut used = InUse {
            lists: Vec::new(),
            newest: names(&["blocks", "hides"]),
        };
        assert!(used.add("blocks".to_owned(), 1).is_empty());
        assert!(used.add("hides".to_owned(), 1).is_empty());

        used.newest = names(&["new blocks", "hides"]);
        assert_eq!(used.add("new blocks".to_owned(), 2), ["blocks"]);
        assert!(used.add("hides".to_owned(), 2).is_empty());
        let left = [("new blocks".to_owned(), 2), ("hides".to_owned(), 2)];
        assert_eq!(used.lists, left);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn webkit_accepts_the_converted_rules() {
        use std::cell::RefCell;
        use std::rc::Rc;
        use webkit2gtk::glib::MainContext;

        let lists = rule_lists(&[concat!(
            "||ads.example^\n||track.example^$third-party,script\n",
            "@@||ads.example/allowed^$image\n/banner/*/ad_\n",
            "##.banner\nsite.test##div[id^=\"promo\"]\n"
        )
        .to_owned()]);
        assert!(lists.len() >= 2);

        let store = tempfile::tempdir().expect("a temporary directory");
        let context = MainContext::new();
        context
            .with_thread_default(|| {
                for json in &lists {
                    let outcome = Rc::new(RefCell::new(None));
                    let seen = outcome.clone();
                    webkit::compile(store.path(), &identifier(json), json, move |result| {
                        *seen.borrow_mut() = Some(result.map(|_| ()));
                    });
                    while outcome.borrow().is_none() {
                        context.iteration(true);
                    }
                    assert_eq!(outcome.borrow_mut().take(), Some(Ok(())));
                }
            })
            .expect("a main context for this thread");
    }
}
