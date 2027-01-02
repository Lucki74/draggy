//! Quiet retries of a turn that failed in a way another try can fix, as `src/agent/taskManager.ts` does them.
//! The gateway already retries each request, so a pass is not retried here.

use crate::agent_loop::{
    AgentPatch, AgentResult, Ports, TailNotes, ToolCall, TurnError, TurnEvent, TurnObserver,
    TurnRequest, run_turn,
};
use crate::js::trim_js;
use crate::resume::SearchStep;
use crate::subagent::SubagentHost;

/// Quiet retries of an engine or network failure, before anything was written.
pub const QUIET_RETRIES: u32 = 2;
pub const RETRY_BACKOFF_MS: u64 = 1500;

/// What can be done about a turn's failure.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum TurnErrorKind {
    Budget,
    Memory,
    Context,
    RateLimit,
    Network,
    Engine,
    Unknown,
}

impl TurnErrorKind {
    pub fn name(self) -> &'static str {
        match self {
            Self::Budget => "budget",
            Self::Memory => "memory",
            Self::Context => "context",
            Self::RateLimit => "rate-limit",
            Self::Network => "network",
            Self::Engine => "engine",
            Self::Unknown => "unknown",
        }
    }
}

const MEMORY: [&str; 5] = [
    "out of memory",
    "failed to allocate",
    "cudamalloc",
    "outofdevicememory",
    "outofhostmemory",
];
// A shown failure is translated, but its article's slug is the same in every language.
const CONTEXT: [&str; 6] = [
    "context-too-long",
    "context size",
    "context length",
    "context window",
    "too many tokens",
    "maximum context",
];
const RATE_LIMIT: [&str; 2] = ["too many requests", "overloaded"];
const NETWORK: [&str; 8] = [
    "econnreset",
    "econnrefused",
    "etimedout",
    "network",
    "fetch failed",
    "failed to fetch",
    "socket hang up",
    "provider-unreachable",
];
const ENGINE: [&str; 9] = [
    "engine stopped",
    "engine crashed",
    "engine exited",
    "server stopped",
    "server crashed",
    "server exited",
    "not running",
    "unreachable",
    "stopped loading",
];

/// Whether `word` stands alone in `text`, between characters that are not ASCII word characters, as `\b` reads it.
fn has_word(text: &str, word: &str) -> bool {
    let is_word = |next: Option<char>| {
        next.is_some_and(|letter| letter.is_ascii_alphanumeric() || letter == '_')
    };
    text.match_indices(word).any(|(at, _)| {
        !is_word(text[..at].chars().next_back()) && !is_word(text[at + word.len()..].chars().next())
    })
}

/// `rate.?limit`: one character at most between the words, and not a line break.
fn says_rate_limit(text: &str) -> bool {
    text.match_indices("rate").any(|(at, _)| {
        let rest = &text[at + 4..];
        rest.starts_with("limit")
            || rest.chars().next().is_some_and(|between| {
                !matches!(between, '\n' | '\r' | '\u{2028}' | '\u{2029}')
                    && rest[between.len_utf8()..].starts_with("limit")
            })
    })
}

/// Sorts a turn's error into what can be done about it.
pub fn classify_turn_error(text: &str) -> TurnErrorKind {
    // JavaScript's `i` flag without `u` folds ASCII letters only.
    let lower = text.to_ascii_lowercase();
    let says = |phrases: &[&str]| phrases.iter().any(|phrase| lower.contains(phrase));
    if says(&MEMORY) {
        TurnErrorKind::Memory
    } else if says(&CONTEXT) {
        TurnErrorKind::Context
    } else if has_word(&lower, "429")
        || says_rate_limit(&lower)
        || says(&RATE_LIMIT)
        || has_word(&lower, "529")
    {
        TurnErrorKind::RateLimit
    } else if says(&NETWORK)
        || ["502", "503", "504"]
            .iter()
            .any(|code| has_word(&lower, code))
    {
        TurnErrorKind::Network
    } else if says(&ENGINE) {
        TurnErrorKind::Engine
    } else {
        TurnErrorKind::Unknown
    }
}

/// Failures worth one quiet retry before the user is told.
pub fn is_transient(kind: TurnErrorKind) -> bool {
    matches!(
        kind,
        TurnErrorKind::Engine | TurnErrorKind::Network | TurnErrorKind::RateLimit
    )
}

/// Whether the turn has shown anything of its own: words, or a step that is more than a wait.
pub fn wrote_anything(content: &str, text_content: &str, steps: &[SearchStep]) -> bool {
    !trim_js(content).is_empty()
        || !trim_js(text_content).is_empty()
        || steps
            .iter()
            .any(|step| step.kind != "loading" && step.kind != "thinking")
}

/// The wait before quiet retry `attempt`, counted from one.
pub fn quiet_retry_delay_ms(attempt: u32) -> u64 {
    RETRY_BACKOFF_MS * u64::from(attempt)
}

/// Passes events on and notes whether the turn wrote anything. A tool that ran counts, since trying again would run
/// it twice even when it showed nothing.
struct Watched<'o> {
    inner: &'o mut dyn TurnObserver,
    /// Whether the latest events show words, and whether they show a step.
    text_written: bool,
    step_written: bool,
    tool_ran: bool,
}

impl Watched<'_> {
    fn wrote(&self) -> bool {
        self.tool_ran || self.text_written || self.step_written
    }
}

impl TurnObserver for Watched<'_> {
    fn on_events(&mut self, events: &[TurnEvent]) {
        for event in events {
            match event {
                TurnEvent::Patch(patch) => {
                    self.text_written = wrote_anything(&patch.content, &patch.text_content, &[]);
                    self.step_written = wrote_anything("", "", &patch.steps);
                }
                TurnEvent::Steps(steps) => self.step_written = wrote_anything("", "", steps),
                _ => {}
            }
        }
        self.inner.on_events(events);
    }

    fn on_tool_call(&mut self, call: &ToolCall) {
        self.tool_ran = true;
        self.inner.on_tool_call(call);
    }

    fn on_tool_result(&mut self, call: &ToolCall, result: &str) {
        self.inner.on_tool_result(call, result);
    }

    fn on_result_kept(&mut self, result: &str) {
        self.inner.on_result_kept(result);
    }
}

/// Runs a turn, and runs it again up to `QUIET_RETRIES` times after an engine, network or rate-limit failure that
/// came before anything was written. `wait` sleeps the given milliseconds, or less once the turn is stopped.
pub fn run_turn_with_quiet_retry(
    request: &TurnRequest,
    tail_notes: &mut TailNotes,
    ports: Ports<'_>,
    wait: &mut dyn FnMut(u64),
) -> Result<AgentResult, TurnError> {
    let Ports {
        model,
        engine,
        skills,
        tools,
        host,
        observer,
        refs,
        ids,
        clock,
        cancel,
        mut subagents,
    } = ports;
    for attempt in 1.. {
        let mut watched = Watched {
            inner: &mut *observer,
            text_written: false,
            step_written: false,
            tool_ran: false,
        };
        let ports = Ports {
            model: &mut *model,
            engine: &mut *engine,
            skills: &mut *skills,
            tools: &mut *tools,
            host: &mut *host,
            observer: &mut watched,
            refs: &mut *refs,
            ids: &mut *ids,
            clock,
            cancel,
            subagents: subagents
                .as_mut()
                .map(|subagents| &mut **subagents as &mut dyn SubagentHost),
        };
        let error = match run_turn(request, tail_notes, ports) {
            Ok(result) => return Ok(result),
            Err(error) => error,
        };
        let kind = classify_turn_error(&error.to_string());
        if !is_transient(kind) || attempt > QUIET_RETRIES || cancel.is_aborted() || watched.wrote()
        {
            return Err(error);
        }
        tracing::warn!(target: "agent.loop", kind = kind.name(), attempt, "turn retried");
        let notice = host
            .text("turnRetrying")
            .replace("{n}", &attempt.to_string())
            .replace("{max}", &QUIET_RETRIES.to_string());
        let step = SearchStep {
            id: Some(ids.next_id()),
            kind: "loading".to_string(),
            content: Some(notice),
            is_complete: Some(false),
            ..SearchStep::default()
        };
        observer.on_events(&[TurnEvent::Patch(AgentPatch {
            steps: vec![step],
            ..AgentPatch::default()
        })]);
        wait(quiet_retry_delay_ms(attempt));
        observer.on_events(&[TurnEvent::Patch(AgentPatch::default())]);
    }
    unreachable!("the retry loop returns")
}
