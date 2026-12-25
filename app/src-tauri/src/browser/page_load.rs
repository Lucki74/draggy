//! Where a pane tab's page load stands on macOS, pieced together from what WebKit reports. On Windows the page itself
//! is asked through the DevTools Protocol.

/// One thing WebKit reported about a tab's page.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LoadStep {
    /// A load began. The old page stays on screen until the new one is there.
    Started,
    /// The first of the page arrived and is on screen.
    Shown {
        url: String,
    },
    Finished,
    /// The load ended without a page and without a fault: the person stopped it, or it became something else.
    Stopped,
    Failed {
        url: String,
        reason: String,
    },
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PageLoad {
    loading: bool,
    /// The address the person asked for, until a page is there or the load is stopped. After a failure, the address
    /// that failed.
    asked: Option<String>,
    shown: String,
    failure: Option<String>,
}

impl PageLoad {
    /// The person sent the tab to `url`.
    pub fn ask(&mut self, url: &str) {
        self.loading = true;
        self.asked = Some(url.to_owned());
        self.failure = None;
    }

    pub fn step(&mut self, step: LoadStep) {
        match step {
            LoadStep::Started => {
                // The page under a failure can move on by itself, and then the failure is over.
                if self.failure.take().is_some() {
                    self.asked = None;
                }
                self.loading = true;
            }
            LoadStep::Shown { url } => {
                *self = Self {
                    loading: true,
                    shown: url,
                    ..Self::default()
                };
            }
            // An address asked for since then is still loading.
            LoadStep::Finished => self.loading = self.asked.is_some() && self.failure.is_none(),
            LoadStep::Stopped => self.leave_failure(),
            LoadStep::Failed { url, reason } => {
                self.loading = false;
                if !url.is_empty() {
                    self.asked = Some(url);
                }
                self.failure = Some(reason);
            }
        }
    }

    /// Back to the page that is on screen.
    pub fn leave_failure(&mut self) {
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

    fn after(steps: impl IntoIterator<Item = LoadStep>) -> PageLoad {
        let mut load = PageLoad::default();
        load.ask(OLD);
        for step in steps {
            load.step(step);
        }
        load
    }

    fn shown(url: &str) -> LoadStep {
        LoadStep::Shown {
            url: url.to_owned(),
        }
    }

    fn failed(url: &str) -> LoadStep {
        LoadStep::Failed {
            url: url.to_owned(),
            reason: "no server".to_owned(),
        }
    }

    #[test]
    fn a_page_that_loads_goes_from_asked_to_shown() {
        let mut load = after([]);
        assert_eq!((load.loading(), load.address("")), (true, OLD));
        load.step(LoadStep::Started);
        load.step(shown(NEW));
        assert_eq!((load.loading(), load.address(NEW)), (true, NEW));
        load.step(LoadStep::Finished);
        assert_eq!(
            (load.loading(), load.address(NEW), load.failure()),
            (false, NEW, None)
        );
    }

    #[test]
    fn a_failure_names_the_address_that_failed() {
        let load = after([LoadStep::Started, failed(NEW)]);
        assert_eq!((load.loading(), load.address("")), (false, NEW));
        assert_eq!(
            (load.failure(), load.failed_address()),
            (Some("no server"), Some(NEW))
        );
        // WebKit does not always say which address it was.
        assert_eq!(after([failed("")]).failed_address(), Some(OLD));
    }

    #[test]
    fn a_failure_ends_when_the_person_leaves_it_or_loads_again() {
        let at_failure = after([shown(OLD), LoadStep::Finished, failed(NEW)]);
        let mut left = at_failure.clone();
        left.leave_failure();
        assert_eq!((left.address(OLD), left.failure()), (OLD, None));
        let mut again = at_failure.clone();
        again.ask(NEW);
        again.step(LoadStep::Started);
        assert_eq!(
            (again.loading(), again.address(OLD), again.failure()),
            (true, NEW, None)
        );
        let mut moved = at_failure;
        moved.step(LoadStep::Started);
        assert_eq!((moved.address(NEW), moved.failure()), (OLD, None));
    }

    #[test]
    fn a_page_that_sends_itself_elsewhere_keeps_its_address_until_the_new_page_is_there() {
        let mut load = after([shown(OLD), LoadStep::Finished, LoadStep::Started]);
        assert_eq!((load.loading(), load.address(NEW)), (true, OLD));
        load.step(shown(NEW));
        assert_eq!(load.address(NEW), NEW);
    }

    #[test]
    fn a_stopped_load_goes_back_to_the_page_on_screen() {
        let mut load = after([shown(OLD), LoadStep::Finished]);
        load.ask(NEW);
        load.step(LoadStep::Started);
        load.step(LoadStep::Stopped);
        assert_eq!(
            (load.loading(), load.address(OLD), load.failure()),
            (false, OLD, None)
        );
    }

    #[test]
    fn the_end_of_an_older_load_does_not_end_a_newer_one() {
        let mut load = after([shown(OLD)]);
        load.ask(NEW);
        load.step(LoadStep::Finished);
        assert_eq!((load.loading(), load.address(OLD)), (true, NEW));
    }
}
