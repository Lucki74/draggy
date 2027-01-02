//! Where a pane tab's page load stands on macOS and Linux, pieced together from what WebKit reports. On Windows the
//! page itself is asked through the DevTools Protocol.

/// Why a page could not be loaded, as far as WebKit can tell.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fault {
    NotFound,
    Refused,
    Offline,
    TimedOut,
    Certificate,
    Other,
}

impl Fault {
    /// The name the pane knows it by.
    pub fn code(self) -> &'static str {
        match self {
            Fault::NotFound => "notFound",
            Fault::Refused => "refused",
            Fault::Offline => "offline",
            Fault::TimedOut => "timedOut",
            Fault::Certificate => "certificate",
            Fault::Other => "failed",
        }
    }

    /// From a code of Apple's NSURLErrorDomain.
    #[cfg(any(target_os = "macos", test))]
    pub fn of_url_error(code: isize) -> Self {
        match code {
            -1003 | -1006 => Fault::NotFound,
            -1004 => Fault::Refused,
            -1009 => Fault::Offline,
            -1001 => Fault::TimedOut,
            -1206..=-1200 => Fault::Certificate,
            _ => Fault::Other,
        }
    }
}

/// One thing WebKit reported about a tab's page. `request` is the number `PageLoad::ask` gave the load, if it was asked
/// for rather than begun by a page.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LoadStep {
    /// A load began. The page at `left` stays on screen until the new one is there, except that a step in the history
    /// already names the page it goes to, and WebKitGTK the address the person sent the tab to.
    Started {
        request: Option<u64>,
        left: String,
    },
    /// The first of the page last started arrived and is on screen.
    Shown {
        url: String,
    },
    Finished,
    /// A load ended without a page and without a fault: it was stopped, or became something else. `loading` tells if
    /// another one began since.
    Stopped {
        request: Option<u64>,
        loading: bool,
    },
    /// This request only moved the page on screen to another part of it. A load of another page may still go on.
    Moved {
        request: u64,
    },
    Failed {
        request: Option<u64>,
        url: String,
        fault: Fault,
    },
}

/// What became of the address asked for last.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
enum Request {
    /// There is none, or its page is there, or it was given up.
    #[default]
    Over,
    /// WebKit has not begun to load it.
    Waiting,
    Begun,
    Failed(Fault),
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PageLoad {
    /// How many addresses were asked for. The last one's number tells its load from any other.
    requests: u64,
    request: Request,
    /// The address asked for last, or the one that failed.
    asked: String,
    /// WebKit is loading a page, whoever asked for it.
    under_way: bool,
    shown: String,
    /// The number of the request that repeats one whose page's process ended.
    repeat: Option<u64>,
    /// Where the person sent the tab on Linux, whose WebKit numbers no loads, and whether that load began. Until a page
    /// arrives.
    sent: Option<(String, bool)>,
}

impl PageLoad {
    /// The person sent the tab to `url`. Answers the number of this request.
    pub fn ask(&mut self, url: &str) -> u64 {
        self.requests += 1;
        self.request = Request::Waiting;
        url.clone_into(&mut self.asked);
        self.requests
    }

    /// The person sent the tab to `url`, and its load cannot be told from others by a number.
    #[cfg(any(target_os = "linux", test))]
    pub fn send(&mut self, url: &str) {
        self.leave();
        self.sent = Some((url.to_owned(), false));
    }

    /// The address the person asked for, if an empty page came in its place, which is all WebKitGTK says about one it
    /// never opens, as one with a mail server's port. An empty page that the tab went to by itself is no such answer.
    fn refused_by(&mut self, shown: &str) -> Option<String> {
        let (sent, _) = self.sent.take_if(|(_, begun)| *begun)?;
        (shown == "about:blank" && sent.starts_with("http")).then_some(sent)
    }

    /// Whether this request is still the last one, and WebKit has not begun to load it.
    pub fn awaits(&self, request: u64) -> bool {
        self.request == Request::Waiting && request == self.requests
    }

    fn is_pending(&self) -> bool {
        matches!(self.request, Request::Waiting | Request::Begun)
    }

    pub fn step(&mut self, step: LoadStep) {
        match step {
            LoadStep::Started { request, left } => {
                if request == Some(self.requests) {
                    self.request = Request::Begun;
                } else if self.request != Request::Waiting {
                    // The page moves on by itself, which ends a failure over it and takes the place of a load.
                    self.request = Request::Over;
                }
                self.under_way = true;
                if let Some((sent, begun)) = &mut self.sent {
                    *begun = *sent == left;
                }
                self.shown = left;
            }
            LoadStep::Shown { url } => {
                if let Some(refused) = self.refused_by(&url) {
                    self.asked = refused;
                    self.request = Request::Failed(Fault::Other);
                    return;
                }
                // It may be the page of an older load, such as the empty one that every tab begins with.
                if self.request != Request::Waiting {
                    self.request = Request::Over;
                }
                self.under_way = true;
                self.shown = url;
            }
            LoadStep::Finished => self.under_way = false,
            LoadStep::Stopped { request, loading } => {
                if self.is_pending() && request == Some(self.requests) {
                    self.request = Request::Over;
                }
                self.under_way = loading;
            }
            LoadStep::Moved { request } => {
                if self.awaits(request) {
                    self.request = Request::Over;
                    self.shown.clone_from(&self.asked);
                }
            }
            LoadStep::Failed {
                request,
                url,
                fault,
            } => {
                self.under_way = false;
                if self.is_pending() && request != Some(self.requests) {
                    return;
                }
                if !url.is_empty() {
                    self.asked = url;
                }
                self.request = Request::Failed(fault);
            }
        }
    }

    /// Back to the page that is on screen, from a load or from a failure.
    pub fn leave(&mut self) {
        self.request = Request::Over;
        self.under_way = false;
    }

    /// The address to ask for again after the page's process ended, and its load with it. Only once, because the page
    /// asked for may be what ends the process.
    pub fn repeat(&mut self) -> Option<String> {
        let repeats = self.is_pending() && self.repeat != Some(self.requests);
        self.repeat = repeats.then_some(self.requests + 1);
        repeats.then(|| self.asked.clone())
    }

    pub fn loading(&self) -> bool {
        self.under_way || self.is_pending()
    }

    pub fn failure(&self) -> Option<&'static str> {
        match self.request {
            Request::Failed(fault) => Some(fault.code()),
            _ => None,
        }
    }

    /// The address that is not there yet or failed. WebKit does not know it as the tab's page, so only this can ask
    /// for it again.
    pub fn missing_address(&self) -> Option<&str> {
        (self.request != Request::Over).then_some(self.asked.as_str())
    }

    /// The address for the bar. `current` is WebKit's own answer, which during a load a page started itself is already
    /// the new address, while the old page is still the one on screen.
    pub fn address<'a>(&'a self, current: &'a str) -> &'a str {
        match self.missing_address() {
            Some(asked) => asked,
            None if self.under_way => &self.shown,
            None => current,
        }
    }
}

/// Whether going to `address` only moves within the page at `page`, to another `#part` of it. For the very same address
/// WebKit loads the page again.
pub fn is_part_of(address: &str, page: &str) -> bool {
    let without_part = page.split('#').next();
    address != page
        && address
            .split_once('#')
            .is_some_and(|(base, _)| Some(base) == without_part)
}

#[cfg(test)]
mod tests {
    use super::*;

    const OLD: &str = "https://old.test/";
    const NEW: &str = "https://new.test/";
    const BLANK: &str = "about:blank";

    /// The load of the request with this number began, or one that the page began itself.
    fn started(request: impl Into<Option<u64>>, left: &str) -> LoadStep {
        LoadStep::Started {
            request: request.into(),
            left: left.to_owned(),
        }
    }

    fn shown(url: &str) -> LoadStep {
        LoadStep::Shown {
            url: url.to_owned(),
        }
    }

    fn stopped(request: impl Into<Option<u64>>, loading: bool) -> LoadStep {
        LoadStep::Stopped {
            request: request.into(),
            loading,
        }
    }

    fn failed(request: impl Into<Option<u64>>, url: &str) -> LoadStep {
        LoadStep::Failed {
            request: request.into(),
            url: url.to_owned(),
            fault: Fault::Refused,
        }
    }

    /// A tab that shows `OLD`, its first request.
    fn on_a_page() -> PageLoad {
        let mut load = PageLoad::default();
        let request = load.ask(OLD);
        load.step(started(request, ""));
        load.step(shown(OLD));
        load.step(LoadStep::Finished);
        load
    }

    fn state(load: &PageLoad) -> (bool, &str, Option<&str>) {
        // WebKit's own answer is used only for a page that is there.
        (load.loading(), load.address("current"), load.failure())
    }

    #[test]
    fn apples_codes_say_what_happened() {
        for (code, expected) in [
            (-1003, Fault::NotFound),
            (-1004, Fault::Refused),
            (-1009, Fault::Offline),
            (-1001, Fault::TimedOut),
            (-1200, Fault::Certificate),
            (-1202, Fault::Certificate),
            (-1206, Fault::Certificate),
            (-1002, Fault::Other),
        ] {
            assert_eq!(Fault::of_url_error(code), expected, "{code}");
        }
    }

    /// The steps WebKitGTK gives for a load that the person asked for.
    fn sent_to(load: &mut PageLoad, url: &str) {
        load.send(url);
        load.step(started(None, url));
    }

    #[test]
    fn a_page_without_a_number_is_loading_until_it_is_there() {
        let mut load = PageLoad::default();
        load.send(NEW);
        // The empty page that a new tab begins with.
        for step in [started(None, ""), shown(BLANK), LoadStep::Finished] {
            load.step(step);
            assert_eq!(load.failure(), None);
        }
        load.step(started(None, NEW));
        assert_eq!(state(&load), (true, NEW, None));
        load.step(shown(NEW));
        load.step(LoadStep::Finished);
        assert_eq!(state(&load), (false, "current", None));
    }

    #[test]
    fn only_an_empty_page_in_place_of_the_address_asked_for_is_a_refusal() {
        let mut load = PageLoad::default();
        sent_to(&mut load, NEW);
        load.step(shown(BLANK));
        load.step(LoadStep::Finished);
        assert_eq!(state(&load), (false, NEW, Some("failed")));

        // Back to the empty page that the tab began with, which also starts out at the page on screen.
        let mut load = PageLoad::default();
        sent_to(&mut load, NEW);
        load.step(shown(NEW));
        load.step(LoadStep::Finished);
        for step in [started(None, NEW), shown(BLANK), LoadStep::Finished] {
            load.step(step);
        }
        assert_eq!(state(&load), (false, "current", None));
    }

    #[test]
    fn a_page_that_loads_goes_from_asked_to_shown() {
        let mut load = PageLoad::default();
        let request = load.ask(OLD);
        assert_eq!(state(&load), (true, OLD, None));
        load.step(started(request, ""));
        // A redirect arrives as another address than the one asked for.
        load.step(shown(NEW));
        assert_eq!(state(&load), (true, NEW, None));
        load.step(LoadStep::Finished);
        assert_eq!(state(&load), (false, "current", None));
    }

    #[test]
    fn the_empty_page_a_new_tab_begins_with_does_not_replace_the_address_asked_for() {
        let mut load = PageLoad::default();
        let request = load.ask(NEW);
        for step in [started(None, ""), shown(BLANK), LoadStep::Finished] {
            load.step(step);
            assert_eq!(state(&load), (true, NEW, None));
        }
        load.step(started(request, BLANK));
        load.step(failed(request, ""));
        // WebKit does not always say which address failed.
        assert_eq!(state(&load), (false, NEW, Some("refused")));
    }

    #[test]
    fn a_failure_names_the_address_that_failed() {
        let mut load = on_a_page();
        load.step(started(None, OLD));
        load.step(failed(None, NEW));
        assert_eq!(state(&load), (false, NEW, Some("refused")));
        assert_eq!(load.missing_address(), Some(NEW));
    }

    #[test]
    fn a_failure_ends_when_the_person_leaves_it_or_the_tab_loads_again() {
        let mut at_failure = on_a_page();
        at_failure.step(started(None, OLD));
        at_failure.step(failed(None, NEW));

        let mut left = at_failure.clone();
        left.leave();
        assert_eq!(state(&left), (false, "current", None));

        let mut again = at_failure.clone();
        let request = again.ask(NEW);
        again.step(started(request, OLD));
        assert_eq!(state(&again), (true, NEW, None));

        let mut moved = at_failure;
        moved.step(started(None, OLD));
        assert_eq!(state(&moved), (true, OLD, None));
    }

    #[test]
    fn a_page_that_sends_itself_elsewhere_keeps_its_address_until_the_new_page_is_there() {
        let mut load = on_a_page();
        // The page may have changed its own address since it arrived.
        load.step(started(None, "https://old.test/later"));
        assert_eq!(state(&load), (true, "https://old.test/later", None));
        load.step(shown(NEW));
        assert_eq!(state(&load), (true, NEW, None));
    }

    #[test]
    fn a_stopped_load_goes_back_to_the_page_on_screen() {
        let mut load = on_a_page();
        let request = load.ask(NEW);
        load.step(started(request, OLD));
        load.step(stopped(request, false));
        assert_eq!(state(&load), (false, "current", None));
    }

    #[test]
    fn a_move_within_the_page_ends_at_once_and_leaves_another_load_alone() {
        let mut still = on_a_page();
        let request = still.ask("https://old.test/#part");
        assert!(still.awaits(request));
        still.step(LoadStep::Moved { request });
        assert_eq!(state(&still), (false, "current", None));

        // A page of another site is on its way, and still replaces this one.
        let mut moving = on_a_page();
        let slow = moving.ask(NEW);
        moving.step(started(slow, OLD));
        let request = moving.ask("https://old.test/#part");
        moving.step(LoadStep::Moved { request });
        assert_eq!(state(&moving), (true, "https://old.test/#part", None));
        // A page of the same site is not: WebKit drops it for the move.
        let mut dropped = moving.clone();
        dropped.step(stopped(None, false));
        assert_eq!(state(&dropped), (false, "current", None));

        moving.step(shown(NEW));
        assert_eq!(state(&moving), (true, NEW, None));
        moving.step(LoadStep::Finished);
        assert_eq!(state(&moving), (false, "current", None));
    }

    #[test]
    fn an_address_is_asked_for_again_once_when_the_process_ends() {
        let mut load = on_a_page();
        assert_eq!(load.repeat(), None);
        for _ in 0..2 {
            load.ask(NEW);
            assert_eq!(load.repeat().as_deref(), Some(NEW));
            let request = load.ask(NEW);
            load.step(started(request, OLD));
            assert_eq!(load.repeat(), None);
        }
        let request = load.ask(NEW);
        load.step(failed(request, NEW));
        assert_eq!(load.repeat(), None);
    }

    #[test]
    fn a_request_given_up_too_early_comes_back_when_its_load_begins() {
        let mut load = on_a_page();
        let request = load.ask(NEW);
        load.step(stopped(request, false));
        assert_eq!(state(&load), (false, "current", None));
        load.step(started(request, OLD));
        assert_eq!(state(&load), (true, NEW, None));
    }

    #[test]
    fn only_another_part_of_the_page_on_screen_is_reached_without_a_load() {
        for (address, page, expected) in [
            ("https://a.test/#one", "https://a.test/", true),
            ("https://a.test/#two", "https://a.test/#one", true),
            ("https://a.test/#", "https://a.test/#one", true),
            ("https://a.test/#one", "https://a.test/#one", false),
            ("https://a.test/", "https://a.test/#one", false),
            ("https://a.test/", "https://a.test/", false),
            ("https://a.test/b#one", "https://a.test/", false),
            ("https://a.test/#one", "", false),
        ] {
            assert_eq!(is_part_of(address, page), expected, "{address} on {page}");
        }
    }

    #[test]
    fn what_becomes_of_an_older_load_does_not_touch_a_newer_one() {
        let mut slow = on_a_page();
        let older = slow.ask(OLD);
        slow.step(started(older, OLD));
        let newer = slow.ask(NEW);
        for step in [
            shown(OLD),
            LoadStep::Finished,
            stopped(older, true),
            failed(older, OLD),
            started(None, OLD),
            failed(None, OLD),
        ] {
            slow.step(step);
            assert_eq!(state(&slow), (true, NEW, None));
            assert!(slow.awaits(newer));
        }
        slow.step(started(newer, OLD));
        slow.step(shown(NEW));
        slow.step(LoadStep::Finished);
        assert_eq!(state(&slow), (false, "current", None));
    }

    #[test]
    fn a_page_that_moves_on_by_itself_takes_the_place_of_a_pending_address() {
        for stop_first in [true, false] {
            let mut load = on_a_page();
            let request = load.ask(NEW);
            load.step(started(request, OLD));
            let mut steps = [stopped(request, true), started(None, OLD)];
            if !stop_first {
                steps.reverse();
            }
            steps.into_iter().for_each(|step| load.step(step));
            assert_eq!(state(&load), (true, OLD, None));
        }
    }
}
