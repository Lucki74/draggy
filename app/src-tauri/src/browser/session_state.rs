//! What the agent is doing in the browser, as the pane's controls see it. Pure, so the pause, take over
//! and hand-off rules can be tested without a window.

use serde::Serialize;

/// The longest element name the pane shows next to the step.
const LABEL_LIMIT: usize = 48;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentMode {
    #[default]
    Idle,
    Active,
    Paused,
    Takeover,
    NeedsUser,
    /// The user closed the Browser pane on the agent's browsing. Until the turn ends or the user shows the pane
    /// again, no step runs, so the agent cannot open the pane, start its Chrome or add a tab.
    Closed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum HandoffKind {
    Captcha,
    Login,
    SensitiveField,
}

/// Why the agent waits for the user. Only the host is kept: a path or query can carry tokens.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct HandoffInfo {
    pub kind: HandoffKind,
    pub host: String,
}

/// The renderer's view of the agent's browsing, sent as `browser-agent-state`.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentSessionSnapshot {
    /// Whether any agent browsing is under way, whatever the mode.
    pub active: bool,
    pub mode: AgentMode,
    pub step: Option<String>,
    pub target_ref: Option<String>,
    pub target_label: Option<String>,
    pub step_count: u32,
    pub url: String,
    pub title: String,
    pub handoff: Option<HandoffInfo>,
    pub isolated: bool,
    pub vision_captioner: bool,
    pub preview_data_url: Option<String>,
}

/// What a waiting step hears: carry on, hold, or give up because the session was stopped.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ControlSignal {
    Running,
    Paused,
    Takeover,
    NeedsUser,
    Stopped(StopCause),
}

/// Why the steps waiting on a session ended, which decides the failure the agent reads.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum StopCause {
    /// Stop, Esc or the end of the agent's turn.
    #[default]
    User,
    /// The user closed the Browser pane.
    PaneClosed,
}

impl StopCause {
    /// The browser failure code a stopped step returns.
    pub fn failure_code(self) -> &'static str {
        match self {
            Self::User => "user_took_over",
            Self::PaneClosed => "browser_closed",
        }
    }
}

/// The session's state plus how many times it was stopped, which ends the steps waiting then.
#[derive(Debug, Default)]
pub struct AgentSession {
    snapshot: AgentSessionSnapshot,
    stops: u64,
    last_stop: StopCause,
    /// Whether the agent browsed since its turn began. A Stop does not clear it, so a close after a Stop still
    /// keeps the agent out.
    browsed: bool,
}

impl AgentSession {
    /// `isolated` says whether the agent's pages live in a profile of their own.
    pub fn new(isolated: bool) -> Self {
        Self {
            snapshot: AgentSessionSnapshot {
                isolated,
                ..AgentSessionSnapshot::default()
            },
            stops: 0,
            last_stop: StopCause::User,
            browsed: false,
        }
    }

    pub fn snapshot(&self) -> &AgentSessionSnapshot {
        &self.snapshot
    }

    pub fn mode(&self) -> AgentMode {
        self.snapshot.mode
    }

    /// The count to pass to `signal`, taken when a step starts waiting.
    pub fn stops(&self) -> u64 {
        self.stops
    }

    /// What a step that started waiting at `since` should do now. Once the pane is closed every step hears so.
    pub fn signal(&self, since: u64) -> ControlSignal {
        match self.snapshot.mode {
            AgentMode::Closed => ControlSignal::Stopped(StopCause::PaneClosed),
            _ if self.stops != since => ControlSignal::Stopped(self.last_stop),
            AgentMode::Idle | AgentMode::Active => ControlSignal::Running,
            AgentMode::Paused => ControlSignal::Paused,
            AgentMode::Takeover => ControlSignal::Takeover,
            AgentMode::NeedsUser => ControlSignal::NeedsUser,
        }
    }

    pub fn is_closed(&self) -> bool {
        self.snapshot.mode == AgentMode::Closed
    }

    /// Whether the agent waits while the user has paused it, has taken over or is asked to.
    pub fn held_by_person(&self) -> bool {
        matches!(
            self.snapshot.mode,
            AgentMode::Paused | AgentMode::Takeover | AgentMode::NeedsUser
        )
    }

    fn set_mode(&mut self, mode: AgentMode) {
        self.snapshot.mode = mode;
        self.snapshot.active = !matches!(mode, AgentMode::Idle | AgentMode::Closed);
        if mode != AgentMode::NeedsUser {
            self.snapshot.handoff = None;
        }
    }

    /// A tool step starts, unless the user closed the pane. `Some(true)` when it is the first step of the
    /// session, which opens the pane.
    pub fn begin_step(&mut self, step: &str, target_ref: Option<String>) -> Option<bool> {
        if self.is_closed() {
            return None;
        }
        let starting = !self.snapshot.active;
        self.browsed = true;
        self.set_mode(AgentMode::Active);
        self.snapshot.step = Some(step.to_owned());
        self.snapshot.target_ref = target_ref;
        self.snapshot.target_label = None;
        self.snapshot.step_count = self.snapshot.step_count.saturating_add(1);
        Some(starting)
    }

    /// Names the element the step works on, once the step has found it.
    pub fn label_target(&mut self, name: &str) -> bool {
        let label = clean_label(name);
        if !self.snapshot.active || self.snapshot.target_label == label {
            return false;
        }
        self.snapshot.target_label = label;
        true
    }

    /// A step ended on this page. A session the user stopped meanwhile stays stopped.
    pub fn end_step(&mut self, url: String, title: String, preview: Option<String>) -> bool {
        if !self.snapshot.active {
            return false;
        }
        self.snapshot.step = None;
        self.snapshot.target_ref = None;
        self.snapshot.target_label = None;
        self.show_page(url, title, preview)
    }

    /// The page the agent is on, without touching the step.
    pub fn show_page(&mut self, url: String, title: String, preview: Option<String>) -> bool {
        if !self.snapshot.active {
            return false;
        }
        self.snapshot.url = url;
        self.snapshot.title = title;
        self.snapshot.preview_data_url = preview;
        true
    }

    pub fn pause(&mut self) -> bool {
        self.move_from(&[AgentMode::Active], AgentMode::Paused)
    }

    pub fn take_over(&mut self) -> bool {
        self.move_from(
            &[AgentMode::Active, AgentMode::Paused, AgentMode::NeedsUser],
            AgentMode::Takeover,
        )
    }

    /// The agent reached something only the user may do.
    pub fn needs_user(&mut self, handoff: HandoffInfo) -> bool {
        if !self.move_from(
            &[AgentMode::Active, AgentMode::Paused],
            AgentMode::NeedsUser,
        ) {
            return false;
        }
        self.snapshot.handoff = Some(handoff);
        true
    }

    pub fn resume(&mut self) -> bool {
        self.move_from(
            &[AgentMode::Paused, AgentMode::Takeover, AgentMode::NeedsUser],
            AgentMode::Active,
        )
    }

    /// Ends the session and every step waiting on it. A closed pane stays closed.
    pub fn stop(&mut self) -> bool {
        let then = if self.is_closed() {
            AgentMode::Closed
        } else {
            AgentMode::Idle
        };
        self.end(StopCause::User, then)
    }

    /// The user closed the Browser pane: the session ends, the waiting steps say why, and a turn that browsed
    /// stays closed. A turn that has not browsed is not touched.
    pub fn close(&mut self) -> bool {
        let then = if self.browsed {
            AgentMode::Closed
        } else {
            AgentMode::Idle
        };
        self.end(StopCause::PaneClosed, then)
    }

    /// The user showed the Browser pane again, so the agent may browse in it.
    pub fn reopen(&mut self) -> bool {
        self.move_from(&[AgentMode::Closed], AgentMode::Idle)
    }

    fn end(&mut self, cause: StopCause, then: AgentMode) -> bool {
        self.stops = self.stops.wrapping_add(1);
        self.last_stop = cause;
        self.snapshot = AgentSessionSnapshot {
            isolated: self.snapshot.isolated,
            mode: then,
            ..AgentSessionSnapshot::default()
        };
        true
    }

    /// The agent's turn is over: the session ends, any waiting steps unblock as stopped, and a closed pane
    /// no longer holds the agent off.
    pub fn release(&mut self) -> bool {
        self.browsed = false;
        if self.snapshot.mode == AgentMode::Idle && self.snapshot.step_count == 0 {
            return false;
        }
        self.end(StopCause::User, AgentMode::Idle)
    }

    fn move_from(&mut self, from: &[AgentMode], to: AgentMode) -> bool {
        if !from.contains(&self.snapshot.mode) {
            return false;
        }
        self.set_mode(to);
        true
    }
}

/// An element's name on one line, cut to fit the bar. Empty names give nothing.
fn clean_label(name: &str) -> Option<String> {
    let words: Vec<&str> = name.split_whitespace().collect();
    let joined = words.join(" ");
    let label: String = joined.chars().take(LABEL_LIMIT).collect();
    (!label.is_empty()).then_some(label)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn login() -> HandoffInfo {
        HandoffInfo {
            kind: HandoffKind::Login,
            host: "github.com".to_owned(),
        }
    }

    #[test]
    fn a_step_makes_the_session_active_and_counts() {
        let mut session = AgentSession::new(true);
        assert!(!session.snapshot().active);
        session.begin_step("clicking", Some("@e12".to_owned()));
        let snapshot = session.snapshot();
        assert!(snapshot.active);
        assert_eq!(snapshot.mode, AgentMode::Active);
        assert_eq!(snapshot.step.as_deref(), Some("clicking"));
        assert_eq!(snapshot.target_ref.as_deref(), Some("@e12"));
        assert_eq!(snapshot.step_count, 1);
        assert!(snapshot.isolated);
        assert!(!snapshot.vision_captioner);
    }

    #[test]
    fn the_snapshot_reaches_the_renderer_in_its_shape() {
        let mut session = AgentSession::new(false);
        session.begin_step("typing", None);
        session.needs_user(login());
        let value = serde_json::to_value(session.snapshot()).unwrap();
        assert_eq!(value["mode"], "needs_user");
        assert_eq!(value["stepCount"], 1);
        assert_eq!(value["handoff"]["kind"], "login");
        assert_eq!(value["handoff"]["host"], "github.com");
        assert_eq!(value["visionCaptioner"], false);
        assert!(value["previewDataUrl"].is_null());
    }

    #[test]
    fn pause_holds_steps_until_resume() {
        let mut session = AgentSession::new(true);
        let since = session.stops();
        assert!(!session.pause(), "nothing to pause while idle");
        session.begin_step("reading", None);
        assert!(session.pause());
        assert_eq!(session.signal(since), ControlSignal::Paused);
        assert!(session.resume());
        assert_eq!(session.signal(since), ControlSignal::Running);
        assert!(!session.resume(), "already running");
    }

    #[test]
    fn take_over_comes_from_any_live_mode() {
        let mut session = AgentSession::new(true);
        session.begin_step("clicking", None);
        assert!(session.take_over());
        assert_eq!(session.signal(0), ControlSignal::Takeover);
        assert!(!session.take_over(), "already in control");
        let mut paused = AgentSession::new(true);
        paused.begin_step("clicking", None);
        paused.pause();
        assert!(paused.take_over());
        let mut idle = AgentSession::new(true);
        assert!(!idle.take_over());
    }

    #[test]
    fn a_handoff_keeps_the_host_and_clears_on_resume() {
        let mut session = AgentSession::new(true);
        session.begin_step("navigating", None);
        assert!(session.needs_user(login()));
        assert_eq!(session.signal(0), ControlSignal::NeedsUser);
        assert_eq!(session.snapshot().handoff, Some(login()));
        assert!(session.take_over());
        assert_eq!(session.snapshot().handoff, None);
        assert!(session.resume());
        assert_eq!(session.mode(), AgentMode::Active);
    }

    #[test]
    fn stop_ends_the_waiting_steps_but_not_the_next_one() {
        let mut session = AgentSession::new(true);
        session.begin_step("clicking", None);
        session.pause();
        let waiting = session.stops();
        assert!(session.stop());
        assert_eq!(
            session.signal(waiting),
            ControlSignal::Stopped(StopCause::User)
        );
        assert!(!session.snapshot().active);
        assert_eq!(session.snapshot().step_count, 0);
        assert_eq!(session.signal(session.stops()), ControlSignal::Running);
    }

    #[test]
    fn closing_the_pane_ends_the_waiting_steps_with_its_own_cause() {
        let mut session = AgentSession::new(true);
        session.begin_step("navigating", None);
        let waiting = session.stops();
        assert!(session.close());
        assert_eq!(
            session.signal(waiting),
            ControlSignal::Stopped(StopCause::PaneClosed)
        );
        assert!(!session.snapshot().active);
        session.release();
        session.begin_step("navigating", None);
        let next = session.stops();
        session.stop();
        assert_eq!(
            session.signal(next),
            ControlSignal::Stopped(StopCause::User)
        );
    }

    #[test]
    fn closing_the_pane_on_a_browsing_turn_keeps_its_later_steps_out() {
        let mut session = AgentSession::new(true);
        session.begin_step("navigating", None);
        let running = session.stops();
        session.close();
        let queued = session.stops();
        session.stop();
        assert_eq!(
            session.signal(running),
            ControlSignal::Stopped(StopCause::PaneClosed),
            "a Stop right after the close still reads as the close"
        );
        assert_eq!(
            session.signal(queued),
            ControlSignal::Stopped(StopCause::PaneClosed)
        );
        assert_eq!(session.begin_step("reading", None), None);
        assert!(!session.snapshot().active);
        assert!(session.release());
        assert_eq!(session.signal(session.stops()), ControlSignal::Running);
        assert_eq!(
            session.begin_step("navigating", None),
            Some(true),
            "the next turn opens the pane again"
        );
    }

    #[test]
    fn a_close_after_a_stop_keeps_the_turn_out_too() {
        let mut session = AgentSession::new(true);
        session.begin_step("navigating", None);
        session.stop();
        session.close();
        assert_eq!(session.begin_step("navigating", None), None);
    }

    #[test]
    fn showing_the_pane_again_lets_the_turn_browse() {
        let mut session = AgentSession::new(true);
        assert!(!session.reopen(), "nothing was closed");
        session.begin_step("navigating", None);
        session.close();
        assert!(session.reopen());
        assert_eq!(session.signal(session.stops()), ControlSignal::Running);
        assert_eq!(session.begin_step("navigating", None), Some(true));
        session.close();
        assert_eq!(
            session.begin_step("reading", None),
            None,
            "a second close in the same turn holds again"
        );
    }

    #[test]
    fn closing_the_pane_before_the_turn_browses_changes_nothing() {
        let mut session = AgentSession::new(true);
        session.close();
        assert_eq!(session.signal(session.stops()), ControlSignal::Running);
        assert_eq!(session.begin_step("navigating", None), Some(true));
        let mut ended = AgentSession::new(true);
        ended.begin_step("navigating", None);
        ended.stop();
        ended.release();
        ended.close();
        assert_eq!(
            ended.begin_step("navigating", None),
            Some(true),
            "a release clears the turn even when a Stop had emptied the session"
        );
    }

    #[test]
    fn a_step_ending_after_stop_does_not_bring_the_session_back() {
        let mut session = AgentSession::new(true);
        session.begin_step("clicking", None);
        session.stop();
        assert!(!session.end_step("https://a.test/".into(), "A".into(), None));
        assert!(!session.snapshot().active);
    }

    #[test]
    fn release_clears_the_session_once() {
        let mut session = AgentSession::new(true);
        assert!(!session.release());
        session.begin_step("reading", None);
        session.pause();
        let waiting = session.stops();
        session.end_step("https://a.test/".into(), "A".into(), Some("data:".into()));
        assert!(session.release());
        assert_eq!(
            session.signal(waiting),
            ControlSignal::Stopped(StopCause::User)
        );
        assert_eq!(session.snapshot(), AgentSession::new(true).snapshot());
        assert!(!session.release());
    }

    #[test]
    fn labels_are_one_short_line() {
        let mut session = AgentSession::new(true);
        assert!(
            !session.label_target("Search"),
            "idle sessions show nothing"
        );
        session.begin_step("clicking", Some("@e3".into()));
        assert!(session.label_target("  Filter\n  labels  "));
        assert_eq!(
            session.snapshot().target_label.as_deref(),
            Some("Filter labels")
        );
        session.label_target(&"x".repeat(200));
        assert_eq!(
            session
                .snapshot()
                .target_label
                .as_ref()
                .map(|label| label.chars().count()),
            Some(LABEL_LIMIT)
        );
        session.label_target("   ");
        assert_eq!(session.snapshot().target_label, None);
    }
}
