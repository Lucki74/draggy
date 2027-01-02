//! Where the pane sits and which of its tabs is on screen. Pure, so the rules Electron's
//! `browserPane.cjs` followed can be tested without a window.

use serde_json::{Value, json};

/// The most tabs the pane keeps open.
pub const MAX_TABS: usize = 8;

/// The pane's CSS rectangle times `devicePixelRatio`, meant as the window's physical pixels. Older WebKit leaves
/// page zoom out of that ratio, so there the rectangle is off at zooms other than 100%.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Bounds {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

/// Rejects anything but a rectangle of finite numbers, then keeps it inside `limit`, as Electron did.
pub fn sanitise_bounds(raw: &Value, limit: (f64, f64)) -> Option<Bounds> {
    let object = raw.as_object()?;
    let mut values = [0.0; 4];
    for (slot, key) in values.iter_mut().zip(["x", "y", "width", "height"]) {
        let number = js_number(object.get(key)?)?;
        if !number.is_finite() {
            return None;
        }
        *slot = number.round().max(0.0);
    }
    let [x, y, width, height] = values;
    let left = x.min(limit.0);
    let top = y.min(limit.1);
    Some(Bounds {
        x: left,
        y: top,
        width: width.min(limit.0 - left),
        height: height.min(limit.1 - top),
    })
}

/// What `Number(value)` gives in the renderer: null is 0, booleans are 0 or 1, numeric text parses,
/// and anything else is NaN.
fn js_number(value: &Value) -> Option<f64> {
    match value {
        Value::Null => Some(0.0),
        Value::Bool(flag) => Some(if *flag { 1.0 } else { 0.0 }),
        Value::Number(number) => number.as_f64(),
        Value::String(text) => {
            let trimmed = text.trim();
            if trimmed.is_empty() {
                Some(0.0)
            } else {
                trimmed.parse::<f64>().ok()
            }
        }
        _ => None,
    }
}

/// Where a message about the pane stands among those its page sent. They are answered side by side, so one can come in
/// after a newer one; a late "hide" would then leave the pane empty, and nobody would show it again.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Turn {
    page: f64,
    number: f64,
}

/// The last messages that were followed. `gone` holds the pages before this one: the window loaded again since, so
/// what they still say is over. Their names are times, which a clock that was set back puts in no order.
#[derive(Debug, Default)]
struct Turns {
    page: Option<f64>,
    gone: Vec<f64>,
    visible: f64,
    bounds: f64,
}

impl Turn {
    pub fn read(raw: Option<&Value>) -> Option<Self> {
        let raw = raw?;
        Some(Self {
            page: raw.get("page")?.as_f64()?,
            number: raw.get("number")?.as_f64()?,
        })
    }
}

impl Turns {
    /// Whether this message is newer than the last one of its kind, which it then replaces. A window that loaded again
    /// counts from the start.
    fn takes(&mut self, turn: Option<Turn>, last: fn(&mut Self) -> &mut f64) -> bool {
        let Some(Turn { page, number }) = turn else {
            return true;
        };
        if self.gone.contains(&page) {
            return false;
        }
        if self.page != Some(page) {
            self.gone.extend(self.page.replace(page));
            (self.visible, self.bounds) = (0.0, 0.0);
        }
        let last = last(self);
        if *last >= number {
            return false;
        }
        *last = number;
        true
    }
}

/// Every open tab, one in front. The rest stay alive but hidden, as in Electron.
#[derive(Debug)]
pub struct Tabs<T> {
    views: Vec<T>,
    front: usize,
    visible: bool,
    bounds: Option<Bounds>,
}

impl<T> Default for Tabs<T> {
    fn default() -> Self {
        Self {
            views: Vec::new(),
            front: 0,
            visible: false,
            bounds: None,
        }
    }
}

impl<T> Tabs<T> {
    pub fn views(&self) -> &[T] {
        &self.views
    }

    pub fn front(&self) -> usize {
        self.front
    }

    pub fn current(&self) -> Option<&T> {
        self.views.get(self.front)
    }

    /// Adds a tab in front. Gives the tab back when the pane is full.
    pub fn open(&mut self, view: T) -> Result<usize, T> {
        if self.views.len() >= MAX_TABS {
            return Err(view);
        }
        self.views.push(view);
        self.front = self.views.len() - 1;
        Ok(self.front)
    }

    /// Adds a tab in front at place `at`. Gives the tab back when the pane is full.
    pub fn open_at(&mut self, view: T, at: usize) -> Result<usize, T> {
        if self.views.len() >= MAX_TABS {
            return Err(view);
        }
        self.front = at.min(self.views.len());
        self.views.insert(self.front, view);
        Ok(self.front)
    }

    pub fn select(&mut self, at: usize) -> bool {
        if at >= self.views.len() {
            return false;
        }
        self.front = at;
        true
    }

    /// The last tab stays, so the pane always has a page to show.
    pub fn close(&mut self, at: usize) -> Option<T> {
        if at >= self.views.len() || self.views.len() == 1 {
            return None;
        }
        let gone = self.views.remove(at);
        if self.front >= at && self.front > 0 {
            self.front -= 1;
        }
        Some(gone)
    }

    /// Takes every tab out, keeping where the pane is for the next one.
    #[cfg(any(windows, test))]
    pub fn clear(&mut self) -> Vec<T> {
        self.front = 0;
        std::mem::take(&mut self.views)
    }

    pub fn set_visible(&mut self, on: bool) {
        self.visible = on;
    }

    /// Stores the sanitised rectangle. A zero-sized one hides the pane without losing it.
    pub fn set_bounds(&mut self, bounds: Bounds) {
        self.bounds = Some(bounds);
    }

    /// Whether the front page is on screen with a size, which is when input and screenshots mean
    /// something.
    pub fn shown(&self) -> bool {
        self.current().is_some()
            && self.visible
            && self.bounds.is_some_and(|b| b.width > 0.0 && b.height > 0.0)
    }

    /// Per tab, where it belongs: `Some` for the front tab while shown, `None` for every hidden one.
    pub fn layout(&self) -> Vec<Option<Bounds>> {
        let show = self.shown();
        (0..self.views.len())
            .map(|at| {
                if at == self.front && show {
                    self.bounds
                } else {
                    None
                }
            })
            .collect()
    }
}

/// What opening, selecting or closing a tab answers: the tabs as they are now, which the model reads to go on.
pub async fn tabs_after(done: Result<(), Value>, rows: impl Future<Output = Vec<Value>>) -> Value {
    match done {
        Ok(()) => json!({ "ok": true, "tabs": rows.await }),
        Err(failed) => failed,
    }
}

/// Who a pane tab belongs to. The user's tab strip lists only theirs, and the agent works only in its own.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum TabOwner {
    #[default]
    User,
    Agent,
}

/// The user's tabs and the agent's, side by side. One set is on screen at a time, each with its own front tab.
#[derive(Debug)]
pub struct OwnedTabs<T> {
    user: Tabs<T>,
    agent: Tabs<T>,
    showing: TabOwner,
    turns: Turns,
}

impl<T> Default for OwnedTabs<T> {
    fn default() -> Self {
        Self {
            user: Tabs::default(),
            agent: Tabs::default(),
            showing: TabOwner::User,
            turns: Turns::default(),
        }
    }
}

impl<T> OwnedTabs<T> {
    /// How large a new tab is made: as the pane was last, or as the window while the pane has no size yet. WebKitGTK
    /// keeps wrong heights for a page that it once laid out in a tab of no size.
    pub fn new_tab_size(&self, window: (f64, f64)) -> (f64, f64) {
        self.user
            .bounds
            .map(|bounds| (bounds.width, bounds.height))
            .filter(|(width, height)| *width > 0.0 && *height > 0.0)
            .unwrap_or(window)
    }

    pub fn of(&self, owner: TabOwner) -> &Tabs<T> {
        match owner {
            TabOwner::User => &self.user,
            TabOwner::Agent => &self.agent,
        }
    }

    pub fn of_mut(&mut self, owner: TabOwner) -> &mut Tabs<T> {
        match owner {
            TabOwner::User => &mut self.user,
            TabOwner::Agent => &mut self.agent,
        }
    }

    pub fn show(&mut self, owner: TabOwner) {
        self.showing = owner;
    }

    pub fn set_visible(&mut self, on: bool, turn: Option<Turn>) {
        if !self.turns.takes(turn, |last| &mut last.visible) {
            return;
        }
        self.user.set_visible(on);
        self.agent.set_visible(on);
    }

    pub fn set_bounds(&mut self, bounds: Bounds, turn: Option<Turn>) {
        if !self.turns.takes(turn, |last| &mut last.bounds) {
            return;
        }
        self.user.set_bounds(bounds);
        self.agent.set_bounds(bounds);
    }

    /// Whether this owner's front tab is the one on screen.
    pub fn shown(&self, owner: TabOwner) -> bool {
        self.showing == owner && self.of(owner).shown()
    }

    /// Every tab with where it belongs: only the showing owner's front tab gets a rectangle.
    pub fn layout(&self) -> Vec<(&T, Option<Bounds>)> {
        [TabOwner::User, TabOwner::Agent]
            .into_iter()
            .flat_map(|owner| {
                let tabs = self.of(owner);
                let showing = owner == self.showing;
                tabs.views()
                    .iter()
                    .zip(tabs.layout())
                    .map(move |(view, slot)| (view, slot.filter(|_| showing)))
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LIMIT: (f64, f64) = (1200.0, 800.0);

    #[test]
    fn bounds_are_rounded_and_clamped_into_the_window() {
        let raw = json!({ "x": 10.4, "y": 20.6, "width": 5000, "height": 300 });
        let got = sanitise_bounds(&raw, LIMIT).unwrap();
        assert_eq!(
            got,
            Bounds {
                x: 10.0,
                y: 21.0,
                width: 1190.0,
                height: 300.0
            }
        );
    }

    #[test]
    fn a_start_past_the_edge_is_pulled_back_to_it() {
        let raw = json!({ "x": 5000, "y": 900, "width": 10, "height": 10 });
        let got = sanitise_bounds(&raw, LIMIT).unwrap();
        assert_eq!(
            got,
            Bounds {
                x: 1200.0,
                y: 800.0,
                width: 0.0,
                height: 0.0
            }
        );
    }

    #[test]
    fn negative_values_become_zero_and_numeric_text_is_read() {
        let raw = json!({ "x": -4, "y": "12", "width": "", "height": null });
        let got = sanitise_bounds(&raw, LIMIT).unwrap();
        assert_eq!(
            got,
            Bounds {
                x: 0.0,
                y: 12.0,
                width: 0.0,
                height: 0.0
            }
        );
    }

    #[test]
    fn non_rectangles_are_rejected() {
        assert!(sanitise_bounds(&json!(null), LIMIT).is_none());
        assert!(sanitise_bounds(&json!([1, 2, 3, 4]), LIMIT).is_none());
        assert!(
            sanitise_bounds(
                &json!({ "x": 1, "y": 2, "width": "wide", "height": 3 }),
                LIMIT
            )
            .is_none()
        );
        assert!(sanitise_bounds(&json!({ "x": 1, "y": 2, "width": 3 }), LIMIT).is_none());
    }

    fn rect() -> Bounds {
        Bounds {
            x: 0.0,
            y: 48.0,
            width: 900.0,
            height: 600.0,
        }
    }

    #[test]
    fn a_new_tab_is_as_large_as_the_pane_was_last() {
        let mut tabs: OwnedTabs<&str> = OwnedTabs::default();
        assert_eq!(tabs.new_tab_size(LIMIT), LIMIT);
        tabs.set_bounds(rect(), None);
        assert_eq!(tabs.new_tab_size(LIMIT), (900.0, 600.0));
        let empty = Bounds {
            width: 0.0,
            ..rect()
        };
        tabs.set_bounds(empty, None);
        assert_eq!(tabs.new_tab_size(LIMIT), LIMIT);
    }

    #[test]
    fn only_the_front_tab_is_laid_out_and_only_when_shown() {
        let mut tabs: Tabs<&str> = Tabs::default();
        assert!(!tabs.shown());
        tabs.open("a").unwrap();
        tabs.open("b").unwrap();
        tabs.set_bounds(rect());
        assert_eq!(tabs.layout(), [None, None], "hidden until made visible");
        tabs.set_visible(true);
        assert_eq!(tabs.layout(), [None, Some(rect())]);
        assert!(tabs.select(0));
        assert_eq!(tabs.layout(), [Some(rect()), None]);
    }

    #[test]
    fn a_zero_sized_pane_is_not_shown() {
        let mut tabs: Tabs<&str> = Tabs::default();
        tabs.open("a").unwrap();
        tabs.set_visible(true);
        tabs.set_bounds(Bounds {
            x: 0.0,
            y: 0.0,
            width: 0.0,
            height: 10.0,
        });
        assert!(!tabs.shown());
        assert_eq!(tabs.layout(), [None]);
    }

    #[test]
    fn the_pane_holds_eight_tabs_and_the_ninth_is_given_back() {
        let mut tabs: Tabs<usize> = Tabs::default();
        for n in 0..MAX_TABS {
            tabs.open(n).unwrap();
        }
        assert_eq!(tabs.open(99), Err(99));
        assert_eq!(tabs.views().len(), MAX_TABS);
    }

    #[test]
    fn a_tab_opened_at_a_place_comes_to_the_front_there() {
        let mut tabs: Tabs<&str> = Tabs::default();
        for page in ["a", "b", "c"] {
            tabs.open(page).unwrap();
        }
        assert_eq!(tabs.open_at("link", 1), Ok(1));
        assert_eq!(tabs.views(), ["a", "link", "b", "c"]);
        assert_eq!(tabs.current(), Some(&"link"));
        assert_eq!(tabs.open_at("last", 9), Ok(4));
        assert_eq!(tabs.views(), ["a", "link", "b", "c", "last"]);
    }

    #[test]
    fn a_full_pane_gives_a_link_tab_back() {
        let mut tabs: Tabs<usize> = Tabs::default();
        for tab in 0..MAX_TABS {
            tabs.open(tab).unwrap();
        }
        assert_eq!(tabs.open_at(99, 1), Err(99));
        assert_eq!(tabs.front(), MAX_TABS - 1);
    }

    #[test]
    fn closing_keeps_the_front_pointing_at_a_page() {
        let mut tabs: Tabs<&str> = Tabs::default();
        tabs.open("a").unwrap();
        tabs.open("b").unwrap();
        tabs.open("c").unwrap();
        assert_eq!(tabs.front(), 2);
        assert_eq!(tabs.close(0), Some("a"));
        assert_eq!(tabs.front(), 1);
        assert_eq!(tabs.current(), Some(&"c"));
        assert_eq!(tabs.close(1), Some("c"));
        assert_eq!(tabs.front(), 0);
        assert_eq!(tabs.close(0), None, "the last tab stays");
        assert_eq!(tabs.close(5), None);
    }

    #[test]
    fn the_users_tabs_never_list_the_agents() {
        let mut tabs: OwnedTabs<&str> = OwnedTabs::default();
        tabs.of_mut(TabOwner::User).open("docs").unwrap();
        tabs.of_mut(TabOwner::Agent).open("agent page").unwrap();
        tabs.of_mut(TabOwner::User).open("news").unwrap();
        assert_eq!(tabs.of(TabOwner::User).views(), ["docs", "news"]);
        assert_eq!(tabs.of(TabOwner::Agent).views(), ["agent page"]);
        assert_eq!(
            tabs.of(TabOwner::User).front(),
            1,
            "the agent's tab did not take the front"
        );
    }

    #[test]
    fn only_the_showing_owners_front_tab_is_on_screen() {
        let mut tabs: OwnedTabs<&str> = OwnedTabs::default();
        tabs.of_mut(TabOwner::User).open("mine").unwrap();
        tabs.of_mut(TabOwner::Agent).open("agent").unwrap();
        tabs.set_bounds(rect(), None);
        tabs.set_visible(true, None);
        assert_eq!(tabs.layout(), [(&"mine", Some(rect())), (&"agent", None)]);
        assert!(tabs.shown(TabOwner::User));
        assert!(!tabs.shown(TabOwner::Agent));
        tabs.show(TabOwner::Agent);
        assert_eq!(tabs.layout(), [(&"mine", None), (&"agent", Some(rect()))]);
        assert!(tabs.shown(TabOwner::Agent));
        tabs.set_visible(false, None);
        assert_eq!(tabs.layout(), [(&"mine", None), (&"agent", None)]);
    }

    #[test]
    fn clearing_one_owners_tabs_keeps_the_other_and_the_rectangle() {
        let mut tabs: OwnedTabs<&str> = OwnedTabs::default();
        tabs.of_mut(TabOwner::User).open("mine").unwrap();
        tabs.of_mut(TabOwner::Agent).open("a").unwrap();
        tabs.of_mut(TabOwner::Agent).open("b").unwrap();
        tabs.set_bounds(rect(), None);
        tabs.set_visible(true, None);
        assert_eq!(tabs.of_mut(TabOwner::Agent).clear(), ["a", "b"]);
        assert!(tabs.of(TabOwner::Agent).views().is_empty());
        assert_eq!(tabs.of(TabOwner::User).views(), ["mine"]);
        tabs.of_mut(TabOwner::Agent).open("c").unwrap();
        tabs.show(TabOwner::Agent);
        assert!(
            tabs.shown(TabOwner::Agent),
            "a new agent tab shows where the pane is"
        );
    }

    #[test]
    fn select_rejects_a_missing_index() {
        let mut tabs: Tabs<&str> = Tabs::default();
        tabs.open("a").unwrap();
        assert!(!tabs.select(1));
        assert_eq!(tabs.front(), 0);
    }

    #[tokio::test]
    async fn a_changed_tab_answers_with_the_tabs_as_they_are_now() {
        let rows = vec![
            json!({ "index": 0, "active": false, "title": "A", "url": "https://a.test/" }),
            json!({ "index": 1, "active": true, "title": "B", "url": "https://b.test/" }),
        ];
        assert_eq!(
            tabs_after(Ok(()), std::future::ready(rows.clone())).await,
            json!({ "ok": true, "tabs": rows })
        );
        let failed = json!({ "ok": false, "error": { "code": "invalid_tab" } });
        let nothing_asked = std::future::pending();
        assert_eq!(tabs_after(Err(failed.clone()), nothing_asked).await, failed);
    }

    fn turn(page: f64, number: f64) -> Option<Turn> {
        Turn::read(Some(&json!({ "page": page, "number": number })))
    }

    #[test]
    fn a_hide_that_comes_in_after_the_newer_show_is_dropped() {
        let mut tabs: OwnedTabs<&str> = OwnedTabs::default();
        tabs.of_mut(TabOwner::User).open("a").unwrap();
        tabs.set_bounds(rect(), turn(1.0, 1.0));
        tabs.set_visible(true, turn(1.0, 3.0));
        tabs.set_visible(false, turn(1.0, 2.0));
        assert!(tabs.shown(TabOwner::User));
        tabs.set_visible(false, turn(1.0, 4.0));
        assert!(!tabs.shown(TabOwner::User));
    }

    #[test]
    fn an_old_place_never_replaces_the_newer_one() {
        let mut tabs: OwnedTabs<&str> = OwnedTabs::default();
        tabs.of_mut(TabOwner::User).open("a").unwrap();
        tabs.set_visible(true, turn(1.0, 9.0));
        tabs.set_bounds(rect(), turn(1.0, 6.0));
        let old = Bounds {
            width: 1.0,
            ..rect()
        };
        tabs.set_bounds(old, turn(1.0, 5.0));
        assert_eq!(tabs.layout(), [(&"a", Some(rect()))]);
    }

    #[test]
    fn a_window_that_loaded_again_counts_from_the_start() {
        let mut tabs: OwnedTabs<&str> = OwnedTabs::default();
        tabs.of_mut(TabOwner::User).open("a").unwrap();
        tabs.set_bounds(rect(), turn(1.0, 40.0));
        tabs.set_visible(false, turn(1.0, 41.0));
        tabs.set_visible(true, turn(2.0, 1.0));
        assert!(tabs.shown(TabOwner::User));
    }

    #[test]
    fn what_the_page_before_a_reload_still_says_is_dropped() {
        // The clock may have been set back in between, so the newer page can have the lower name.
        for (before, after) in [(1.0, 2.0), (2.0, 1.0)] {
            let mut tabs: OwnedTabs<&str> = OwnedTabs::default();
            tabs.of_mut(TabOwner::User).open("a").unwrap();
            tabs.set_visible(true, turn(before, 7.0));
            tabs.set_bounds(rect(), turn(after, 1.0));
            let old = Bounds {
                width: 1.0,
                ..rect()
            };
            tabs.set_visible(false, turn(before, 8.0));
            tabs.set_bounds(old, turn(before, 9.0));
            assert_eq!(tabs.layout(), [(&"a", Some(rect()))]);
            tabs.set_visible(false, turn(after, 2.0));
            assert!(!tabs.shown(TabOwner::User));
        }
    }
}
