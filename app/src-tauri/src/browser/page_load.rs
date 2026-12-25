//! Where a pane tab's page load stands on macOS, pieced together from what WebKit reports. On Windows the page itself
//! is asked through the DevTools Protocol.

/// One thing WebKit reported about a tab's page. `request` is the number `PageLoad::ask` gave the load, if it was asked
/// for rather than begun by a page.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LoadStep {
    /// A load began. The page at `left` stays on screen until the new one is there.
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
    /// another one is under way.
    Stopped {
        request: Option<u64>,
        loading: bool,
    },
    Failed {
        request: Option<u64>,
        url: String,
        reason: String,
    },
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PageLoad {
    /// How many addresses were asked for. The last one's number tells its load from any other.
    requests: u64,
    /// The address the person asked for, until its page is there or its load ends. After a failure, the address that
    /// failed.
    asked: Option<String>,
    /// The load that WebKit began last is the one for that address.
    begun: bool,
    loading: bool,
    shown: String,
    failure: Option<String>,
}

impl PageLoad {
    /// The person sent the tab to `url`. Answers the number of this request.
    pub fn ask(&mut self, url: &str) -> u64 {
        self.requests += 1;
        self.asked = Some(url.to_owned());
        self.begun = false;
        self.loading = true;
        self.failure = None;
        self.requests
    }

    pub fn last_request(&self) -> u64 {
        self.requests
    }

    /// Whether this request is still the last one, and WebKit has not begun to load it.
    pub fn awaits(&self, request: u64) -> bool {
        self.is_pending() && !self.begun && request == self.requests
    }

    fn is_pending(&self) -> bool {
        self.asked.is_some() && self.failure.is_none()
    }

    pub fn step(&mut self, step: LoadStep) {
        match step {
            LoadStep::Started { request, left } => {
                // The page under a failure can move on by itself, and then the failure is over.
                if self.failure.take().is_some() {
                    self.asked = None;
                }
                self.begun = request == Some(self.requests);
                self.loading = true;
                self.shown = left;
            }
            LoadStep::Shown { url } => {
                self.shown = url;
                self.loading = true;
                // It may be the page of an older load, such as the empty one that every tab begins with.
                if self.begun || !self.is_pending() {
                    self.asked = None;
                    self.failure = None;
                }
            }
            LoadStep::Finished => self.loading = self.is_pending(),
            LoadStep::Stopped { request, loading } => {
                if self.is_pending() && request == Some(self.requests) {
                    self.asked = None;
                }
                if self.asked.is_none() {
                    self.loading = loading;
                }
            }
            LoadStep::Failed { request, .. }
                if self.is_pending() && request != Some(self.requests) => {}
            LoadStep::Failed { url, reason, .. } => {
                self.loading = false;
                if !url.is_empty() {
                    self.asked = Some(url);
                }
                self.failure = Some(reason);
            }
        }
    }

    /// Back to the page that is on screen, from a load or from a failure.
    pub fn leave(&mut self) {
        self.loading = false;
        self.asked = None;
        self.failure = None;
    }

    pub fn loading(&self) -> bool {
        self.loading
    }

    pub fn failure(&self) -> Option<&str> {
        self.failure.as_deref()
    }

    /// The address that failed, to try again.
    pub fn failed_address(&self) -> Option<&str> {
        self.failure.as_ref().and(self.asked.as_deref())
    }

    /// The address for the bar. `current` is WebKit's own answer, which during a load a page started itself is already
    /// the new address, while the old page is still the one on screen.
    pub fn address<'a>(&'a self, current: &'a str) -> &'a str {
        match &self.asked {
            Some(asked) => asked,
            None if self.loading => &self.shown,
            None => current,
        }
    }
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
            reason: "no server".to_owned(),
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
        assert_eq!(state(&load), (false, NEW, Some("no server")));
    }

    #[test]
    fn a_failure_names_the_address_that_failed() {
        let mut load = on_a_page();
        load.step(started(None, OLD));
        load.step(failed(None, NEW));
        assert_eq!(state(&load), (false, NEW, Some("no server")));
        assert_eq!(load.failed_address(), Some(NEW));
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
    fn an_address_on_the_page_already_shown_ends_without_having_begun() {
        let mut load = on_a_page();
        let request = load.ask("https://old.test/#part");
        assert!(load.awaits(request));
        load.step(stopped(request, false));
        assert!(!load.awaits(request));
        assert_eq!(state(&load), (false, "current", None));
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
