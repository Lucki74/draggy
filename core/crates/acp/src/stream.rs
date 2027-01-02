//! What a turn reports as it runs, which `draggy acp` sends to the editor, and how it ended.

use std::cell::Cell;
use std::io;

use draggy_agent::agent_loop::GenerationMetrics;
use draggy_agent::resume::SearchStep;
use draggy_agent::retry::TurnErrorKind;
use draggy_agent::task_manager::CancelSignal;
use draggy_providers::types::{ErrorKind, FinishReason};
use serde_json::Value;

/// How a turn ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    Done,
    Failed,
    Length,
    Timeout,
    MaxTurns,
    Cancelled,
}

/// How a turn ended, with its answer, or the error that ended it.
#[derive(Debug, Clone, PartialEq)]
pub struct Summary {
    pub stop_reason: Outcome,
    pub text: String,
    pub error: Option<String>,
    /// What kind of failure that was, as the app sorts them.
    pub error_kind: TurnErrorKind,
    /// Why the provider would not take the prompt, when nothing was done with it before that.
    pub prompt_refused: Option<ErrorKind>,
    /// What the session-start hooks said, kept with the reply so later turns are told it too.
    pub start_context: Option<String>,
    /// The hooks could not be read, so the session-start hooks have not run.
    pub hooks_unread: bool,
    /// The work of the turn and what its tools returned, kept for the same reason.
    pub steps: Vec<SearchStep>,
    pub tool_results: Vec<String>,
    pub metrics: Option<GenerationMetrics>,
}

impl Summary {
    /// A turn that ended as `stop_reason` before it did anything.
    pub fn of(stop_reason: Outcome) -> Self {
        Self {
            stop_reason,
            text: String::new(),
            error: None,
            error_kind: TurnErrorKind::Unknown,
            prompt_refused: None,
            start_context: None,
            hooks_unread: false,
            steps: Vec::new(),
            tool_results: Vec::new(),
            metrics: None,
        }
    }
}

/// One thing a turn did. The turn never copies the key into one; tool output and answers pass as written.
#[derive(Debug, Clone, PartialEq)]
pub enum Event {
    MessageDelta { text: String },
    ReasoningDelta { text: String },
    ToolCall { name: String, arguments: Value },
    PermissionRequest { allowed: bool },
    ToolResult { output: String, failed: bool },
}

/// Where the events of a turn go: to the editor, for `draggy acp`.
pub trait Report {
    /// An error means the reader is gone, which stops the turn.
    fn report(&self, event: &Event) -> io::Result<()>;
}

/// Where every part of the turn reports. Shared by the ports of one turn, all on one thread.
pub struct Sink {
    report: Box<dyn Report>,
    broken: Cell<bool>,
    stop: CancelSignal,
    /// How the latest model request ended, when it ended with a reason.
    finish: Cell<Option<FinishReason>>,
}

impl Sink {
    pub fn new(report: Box<dyn Report>, stop: CancelSignal) -> Self {
        Self {
            report,
            broken: Cell::new(false),
            stop,
            finish: Cell::new(None),
        }
    }

    /// Hands one event on. A reader that is gone stops the turn, and the turn ends as a failure.
    pub fn emit(&self, event: &Event) {
        if self.broken.get() {
            return;
        }
        if self.report.report(event).is_err() {
            self.broken.set(true);
            self.stop.abort();
        }
    }

    pub fn is_broken(&self) -> bool {
        self.broken.get()
    }

    /// A model request starts: how it ends is judged on its own.
    pub fn start_pass(&self) {
        self.finish.set(None);
    }

    /// How the latest model request ended, when it ended with a reason.
    pub fn last_finish(&self) -> Option<FinishReason> {
        self.finish.get()
    }

    /// A model request finished with `reason`.
    pub fn end_pass(&self, reason: FinishReason) {
        self.finish.set(Some(reason));
    }
}

/// Model text bound for the editor or the log. Escaping control and bidi characters keeps the approved text the text
/// that runs.
pub fn printable(text: &str) -> String {
    let mut shown = String::with_capacity(text.len());
    for character in text.chars() {
        if character.is_control()
            || matches!(character, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
        {
            shown.extend(character.escape_default());
        } else {
            shown.push(character);
        }
    }
    shown
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn printable_shows_the_whole_command_on_one_line() {
        let command = "touch pwned.txt #\r\u{1b}[Kdraggy: run_command ls";
        let shown = printable(command);
        assert_eq!(shown, r"touch pwned.txt #\r\u{1b}[Kdraggy: run_command ls");
        assert!(shown.contains("touch pwned.txt"));
        assert!(!shown.chars().any(char::is_control));
        assert_eq!(printable("ls\n\u{202e}txt.exe"), r"ls\n\u{202e}txt.exe");
    }
}
