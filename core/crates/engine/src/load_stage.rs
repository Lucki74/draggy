//! The phases of one model start, as the window shows them. Every number is one the engine reported.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, LazyLock, Mutex, MutexGuard, PoisonError};

use regex::Regex;
use serde_json::{Value, json};

use crate::binary_manager::{DownloadProgress, InstallPhase};

static LOADING: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"(?i)srv\s+load_model: loading model").ok());
static LOADED: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"(?i)srv\s+\S+: model loaded").ok());

/// Why a server is started, seen from what the engine held before.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LoadCause {
    /// The engine held nothing.
    First,
    /// Another model held the engine, named by its file.
    Replaces(String),
    LargerContext,
    SmallerContext,
    /// The same model was loaded, and its server exited or stopped answering.
    EngineStopped,
    /// The engine refused the model's image projector, so it starts again without it.
    WithoutProjector,
    /// The engine refused the model's draft, so it starts again without it.
    WithoutDraft,
}

impl LoadCause {
    fn name(&self) -> Option<&'static str> {
        match self {
            Self::First => None,
            Self::Replaces(_) => Some("replaces"),
            Self::LargerContext => Some("larger-context"),
            Self::SmallerContext => Some("smaller-context"),
            Self::EngineStopped => Some("engine-stopped"),
            Self::WithoutProjector => Some("without-projector"),
            Self::WithoutDraft => Some("without-draft"),
        }
    }
}

/// Where the server says its load stands.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum LoadStep {
    /// The share of the model's weights read so far, from 0 to 1.
    Weights(f64),
    /// The weights are in; the context, the warm-up and any companion model are left.
    Readying,
}

/// Hears a load as it happens: why the server starts, the steps it reports, and every line it prints.
pub trait LoadWatch: Send + Sync + std::fmt::Debug {
    fn starting(&self, cause: LoadCause);
    fn step(&self, step: LoadStep);
    fn line(&self, line: &str);
}

/// The phase on screen: its name and percentage.
type Shown = (&'static str, Option<i64>);

#[derive(Default)]
struct State {
    /// This start's place among all starts, once it has shown something. A later start takes the screen over.
    turn: Option<u64>,
    cause: Option<LoadCause>,
    shown: Option<Shown>,
    ended: bool,
}

/// The [`LoadWatch`] of one model start. Each change of phase or percentage goes to `sink` as an event that names the
/// model, and the last event says that the start ended, however it ended.
pub struct LoadStages {
    model: String,
    latest: Arc<AtomicU64>,
    sink: Box<dyn Fn(Value) + Send + Sync>,
    state: Mutex<State>,
}

impl std::fmt::Debug for LoadStages {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("LoadStages")
    }
}

impl LoadStages {
    /// `latest` is shared by every start, so a server that was replaced can no longer report.
    pub fn new(
        model: &str,
        latest: Arc<AtomicU64>,
        sink: impl Fn(Value) + Send + Sync + 'static,
    ) -> Self {
        Self {
            model: model.to_owned(),
            latest,
            sink: Box::new(sink),
            state: Mutex::default(),
        }
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn take_over(&self, state: &mut State) {
        state.turn = Some(self.latest.fetch_add(1, Ordering::SeqCst) + 1);
        state.shown = None;
    }

    fn holds_screen(&self, state: &State) -> bool {
        !state.ended && state.turn == Some(self.latest.load(Ordering::SeqCst))
    }

    fn show(&self, state: &mut State, stage: &'static str, percent: Option<i64>) {
        if !self.holds_screen(state) || state.shown == Some((stage, percent)) {
            return;
        }
        state.shown = Some((stage, percent));
        let mut event = json!({ "model": self.model, "stage": stage });
        if let Some(percent) = percent {
            event["percent"] = json!(percent);
        }
        if let Some(cause) = &state.cause
            && let Some(name) = cause.name()
        {
            event["cause"] = json!(name);
            if let LoadCause::Replaces(previous) = cause {
                event["previous"] = json!(previous);
            }
        }
        (self.sink)(event);
    }

    /// The engine itself is being installed first; only its download has a percentage.
    pub fn installing(&self, progress: &DownloadProgress) {
        let mut state = self.state();
        if state.turn.is_none() {
            self.take_over(&mut state);
        }
        let percent = (progress.phase == InstallPhase::Downloading)
            .then(|| (progress.percent.floor() as i64).clamp(0, 100));
        self.show(&mut state, progress.phase.name(), percent);
    }

    /// The start is over, whether the model is up, failed or was given up. Nothing is shown after this.
    pub fn end(&self) {
        let mut state = self.state();
        if self.holds_screen(&state) {
            (self.sink)(json!({ "model": self.model, "stage": "ended" }));
        }
        state.ended = true;
    }
}

impl LoadWatch for LoadStages {
    fn starting(&self, cause: LoadCause) {
        let mut state = self.state();
        self.take_over(&mut state);
        state.cause = Some(cause);
        self.show(&mut state, "starting", None);
    }

    fn step(&self, step: LoadStep) {
        let mut state = self.state();
        match step {
            LoadStep::Weights(share) => {
                let percent = ((share * 100.0).floor() as i64).clamp(0, 99);
                self.show(&mut state, "loading", Some(percent));
            }
            LoadStep::Readying => self.show(&mut state, "readying", None),
        }
    }

    /// An engine older than the load feed only prints that it loads, so its phases have no percentage.
    fn line(&self, line: &str) {
        let mut state = self.state();
        if !self.holds_screen(&state) {
            return;
        }
        let matches = |pattern: &LazyLock<Option<Regex>>| {
            pattern.as_ref().is_some_and(|regex| regex.is_match(line))
        };
        // The line can come after the feed's first percentage, which must stay.
        if state.shown == Some(("starting", None)) && matches(&LOADING) {
            self.show(&mut state, "loading", None);
        } else if matches(&LOADED) {
            self.show(&mut state, "readying", None);
        }
    }
}

/// What one line of the server's `/models/sse` feed says about its load.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum FeedLine {
    Step(LoadStep),
    /// The load succeeded or failed; the health check and the exit say which.
    Over,
}

/// Reads a line of the feed by its payload: llama.cpp's docs and its server name the event differently.
pub fn read_feed_line(line: &str) -> Option<FeedLine> {
    let event: Value = serde_json::from_str(line.strip_prefix("data:")?).ok()?;
    let data = &event["data"];
    match data["status"].as_str()? {
        "loading" => {
            let progress = &data["progress"];
            let share = progress["value"].as_f64()?;
            Some(FeedLine::Step(match progress["current"].as_str()? {
                "text_model" if share < 1.0 => LoadStep::Weights(share),
                _ => LoadStep::Readying,
            }))
        }
        "loaded" | "unloaded" => Some(FeedLine::Over),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::binary_manager::ENGINE_LABEL;

    type Events = Arc<Mutex<Vec<Value>>>;

    fn stages(model: &str, latest: &Arc<AtomicU64>, events: &Events) -> LoadStages {
        let events = Arc::clone(events);
        LoadStages::new(model, Arc::clone(latest), move |event| {
            events.lock().expect("events").push(event);
        })
    }

    fn taken(events: &Events) -> Vec<Value> {
        std::mem::take(&mut *events.lock().expect("events"))
    }

    /// What build b13642 sent for a small model, with the last event cut after its status.
    const RECORDED: [&str; 3] = [
        r#"data: {"model":"small.gguf","event":"status_change","data":{"progress":{"stages":["text_model"],"current":"text_model","value":0.0},"status":"loading"}}"#,
        r#"data: {"model":"small.gguf","event":"status_change","data":{"progress":{"stages":["text_model"],"current":"text_model","value":1.0},"status":"loading"}}"#,
        r#"data: {"model":"small.gguf","event":"status_change","data":{"info":{"id":"small.gguf"},"status":"loaded"}}"#,
    ];

    #[test]
    fn the_recorded_feed_reads_as_weights_then_readying_then_over() {
        let read: Vec<_> = RECORDED
            .iter()
            .filter_map(|line| read_feed_line(line))
            .collect();
        assert_eq!(
            read,
            [
                FeedLine::Step(LoadStep::Weights(0.0)),
                FeedLine::Step(LoadStep::Readying),
                FeedLine::Over
            ]
        );
    }

    #[test]
    fn a_companion_model_never_sends_the_weights_back_to_zero() {
        let line = |stage: &str, value: f64| {
            format!(
                "data: {}",
                json!({"data": {"status": "loading", "progress": {"current": stage, "value": value}}})
            )
        };
        assert_eq!(
            read_feed_line(&line("mmproj_model", 0.2)),
            Some(FeedLine::Step(LoadStep::Readying))
        );
        assert_eq!(read_feed_line(": ping"), None);
        assert_eq!(read_feed_line("data: not json"), None);
        assert_eq!(
            read_feed_line(r#"data: {"data":{"status":"loading"}}"#),
            None
        );
    }

    #[test]
    fn a_start_names_each_phase_once_and_says_when_it_ended() {
        let (latest, events) = (Arc::default(), Events::default());
        let start = stages("qwen.gguf", &latest, &events);
        start.starting(LoadCause::First);
        start.step(LoadStep::Weights(0.0));
        start.line("0.00.012 I srv    load_model: loading model 'qwen.gguf'");
        start.step(LoadStep::Weights(0.341));
        start.step(LoadStep::Weights(0.349));
        start.step(LoadStep::Readying);
        start.line("0.00.607 I srv  server_run_i: model loaded");
        start.end();
        start.line("0.09.012 I srv    load_model: loading model 'qwen.gguf'");
        assert_eq!(
            taken(&events),
            [
                json!({"model": "qwen.gguf", "stage": "starting"}),
                json!({"model": "qwen.gguf", "stage": "loading", "percent": 0}),
                json!({"model": "qwen.gguf", "stage": "loading", "percent": 34}),
                json!({"model": "qwen.gguf", "stage": "readying"}),
                json!({"model": "qwen.gguf", "stage": "ended"}),
            ]
        );
    }

    #[test]
    fn an_engine_without_the_feed_shows_its_phases_without_a_percentage() {
        let (latest, events) = (Arc::default(), Events::default());
        let start = stages("old.gguf", &latest, &events);
        start.starting(LoadCause::LargerContext);
        start.line("srv    load_model: loading model '/models/old.gguf'");
        start.line("srv          main: model loaded");
        assert_eq!(
            taken(&events),
            [
                json!({"model": "old.gguf", "stage": "starting", "cause": "larger-context"}),
                json!({"model": "old.gguf", "stage": "loading", "cause": "larger-context"}),
                json!({"model": "old.gguf", "stage": "readying", "cause": "larger-context"}),
            ]
        );
    }

    #[test]
    fn a_replaced_start_can_neither_report_nor_clear_the_new_one() {
        let (latest, events) = (Arc::default(), Events::default());
        let first = stages("a.gguf", &latest, &events);
        first.starting(LoadCause::First);
        first.step(LoadStep::Weights(0.5));
        let second = stages("b.gguf", &latest, &events);
        second.starting(LoadCause::Replaces("a.gguf".to_owned()));
        taken(&events);

        first.step(LoadStep::Weights(0.6));
        first.line("srv server_run_i: model loaded");
        first.end();
        assert!(taken(&events).is_empty());

        second.step(LoadStep::Weights(0.1));
        assert_eq!(
            taken(&events),
            [
                json!({"model": "b.gguf", "stage": "loading", "percent": 10, "cause": "replaces", "previous": "a.gguf"})
            ]
        );
    }

    #[test]
    fn a_start_that_found_the_model_running_says_nothing() {
        let (latest, events) = (Arc::default(), Events::default());
        let loading = stages("a.gguf", &latest, &events);
        loading.starting(LoadCause::First);
        taken(&events);
        stages("a.gguf", &latest, &events).end();
        assert!(taken(&events).is_empty());
        loading.end();
        assert_eq!(taken(&events).len(), 1);
    }

    #[test]
    fn the_engines_own_download_comes_before_the_start() {
        let (latest, events) = (Arc::default(), Events::default());
        let start = stages("a.gguf", &latest, &events);
        for phase in [
            InstallPhase::Preparing,
            InstallPhase::Downloading,
            InstallPhase::Verifying,
            InstallPhase::Extracting,
        ] {
            start.installing(&DownloadProgress {
                percent: 41.7,
                completed: 417,
                total: 1000,
                phase,
                label: ENGINE_LABEL,
            });
        }
        start.starting(LoadCause::First);
        assert_eq!(
            taken(&events),
            [
                json!({"model": "a.gguf", "stage": "preparing"}),
                json!({"model": "a.gguf", "stage": "downloading", "percent": 41}),
                json!({"model": "a.gguf", "stage": "verifying"}),
                json!({"model": "a.gguf", "stage": "extracting"}),
                json!({"model": "a.gguf", "stage": "starting"}),
            ]
        );
    }
}
