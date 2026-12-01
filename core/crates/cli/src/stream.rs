//! What a run reports, and the three ways it prints: the answer as text, one JSON result, or one event per line.
//! The events are the stream-json protocol; `SCHEMA_VERSION` changes whenever a field changes meaning or goes away.

use std::cell::{Cell, RefCell};
use std::io::{self, Write};

use draggy_agent::task_manager::CancelSignal;
use draggy_providers::types::{FinishReason, TokenUsage, Usage, UsageSource};
use serde::Serialize;
use serde_json::Value;

/// The stream-json schema this build writes, carried on the `start` line.
pub const SCHEMA_VERSION: u32 = 1;

/// How the run prints.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Format {
    Text,
    Json,
    StreamJson,
}

/// How the run ended. Each has its own exit code, so a script can tell them apart without reading the output.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Outcome {
    Done,
    Failed,
    Length,
    Timeout,
    MaxTurns,
    Cancelled,
}

impl Outcome {
    pub fn code(self) -> u8 {
        match self {
            Self::Done => 0,
            Self::Failed => 1,
            Self::Length => 3,
            Self::Timeout => 4,
            Self::MaxTurns => 5,
            Self::Cancelled => 130,
        }
    }
}

/// The answer to a permission question, as the log reports it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Decision {
    AllowOnce,
    AllowForRun,
    Deny,
}

/// Token counts summed over every request of the run. The buckets do not overlap.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
pub struct Tokens {
    pub input: u64,
    pub output: u64,
    pub reasoning: u64,
    pub cache_read: u64,
    pub cache_write: u64,
}

impl Tokens {
    /// Adds one request's usage. A provider that reports no split counts all output as output.
    pub fn add(&mut self, usage: &Usage) {
        match usage.tokens {
            Some(split) => {
                self.input += split.input;
                self.output += split.output;
                self.reasoning += split.reasoning;
                self.cache_read += split.cache_read;
                self.cache_write += split.cache_write;
            }
            None => {
                self.input += usage.prompt_tokens;
                self.output += usage.output_tokens;
            }
        }
    }
}

/// What the run cost in whole micro-dollars. `source` is `table`, `reported` by the provider, or `estimated` from unsplit totals.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RunCost {
    pub micros: u64,
    pub currency: &'static str,
    pub source: &'static str,
}

/// The last line of a run, and the whole output of `--output json`.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Summary {
    pub stop_reason: Outcome,
    pub exit_code: u8,
    pub turns: usize,
    pub usage: Tokens,
    /// Null when the model has no known price or runs locally: a guess would read as a bill.
    pub cost: Option<RunCost>,
    pub text: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// Why the answer is empty or cut short, when the run can tell.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub notice: Option<String>,
}

/// One line of stream-json. The run never copies the prompt or the key into it; tool output and answers pass as written.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Event {
    Start {
        version: u32,
        provider: String,
        model: String,
        mode: &'static str,
        cwd: String,
        tools: Vec<String>,
    },
    MessageDelta {
        text: String,
    },
    ReasoningDelta {
        text: String,
    },
    ToolCall {
        #[serde(skip_serializing_if = "Option::is_none")]
        id: Option<String>,
        name: String,
        arguments: Value,
    },
    PermissionRequest {
        tool: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        target: Option<String>,
        reason: String,
        decision: Decision,
    },
    ToolResult {
        #[serde(skip_serializing_if = "Option::is_none")]
        id: Option<String>,
        name: String,
        output: String,
        /// For the editor's status only; stream-json has never carried it.
        #[serde(skip)]
        failed: bool,
    },
    Result(Summary),
}

/// Where the events of a turn go: printed by `draggy run`, or sent to an editor by `draggy acp`.
pub trait Report {
    /// An error means the reader is gone, which stops the turn.
    fn report(&self, event: &Event) -> io::Result<()>;
}

/// Where every part of the run reports. Shared by the ports of one turn, all on one thread.
pub struct Sink {
    report: Box<dyn Report>,
    broken: Cell<bool>,
    stop: CancelSignal,
    tokens: Cell<Tokens>,
    /// Each request's usage, since a price tier applies per request.
    usages: RefCell<Vec<TokenUsage>>,
    pass: Cell<Pass>,
    passes: Cell<usize>,
}

/// What the latest model request wrote, to explain an empty answer.
#[derive(Debug, Clone, Copy, Default)]
struct Pass {
    text: bool,
    reasoning: bool,
    finish: Option<FinishReason>,
}

impl Sink {
    pub fn new(report: Box<dyn Report>, stop: CancelSignal) -> Self {
        Self {
            report,
            broken: Cell::new(false),
            stop,
            tokens: Cell::new(Tokens::default()),
            usages: RefCell::new(Vec::new()),
            pass: Cell::new(Pass::default()),
            passes: Cell::new(0),
        }
    }

    /// Hands one event on. A reader that is gone stops the turn, and the run ends as a failure.
    pub fn emit(&self, event: &Event) {
        let mut pass = self.pass.get();
        match event {
            Event::MessageDelta { text } if !text.trim().is_empty() => pass.text = true,
            Event::ReasoningDelta { text } if !text.trim().is_empty() => pass.reasoning = true,
            _ => {}
        }
        self.pass.set(pass);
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

    /// A model request starts: what it writes is judged on its own.
    pub fn start_pass(&self) {
        self.pass.set(Pass::default());
        self.passes.set(self.passes.get() + 1);
    }

    /// How the latest model request ended, when it ended with a reason.
    pub fn last_finish(&self) -> Option<FinishReason> {
        self.pass.get().finish
    }

    /// How many model requests the run made.
    pub fn passes(&self) -> usize {
        self.passes.get()
    }

    /// A model request finished: its usage counts, and its reason explains an empty answer.
    pub fn end_pass(&self, reason: FinishReason, usage: &Usage) {
        let mut tokens = self.tokens.get();
        tokens.add(usage);
        self.tokens.set(tokens);
        // Without a split the totals are all there is, so the price made from them is marked estimated.
        self.usages
            .borrow_mut()
            .push(usage.tokens.unwrap_or(TokenUsage {
                input: usage.prompt_tokens,
                output: usage.output_tokens,
                source: UsageSource::Estimated,
                ..TokenUsage::default()
            }));
        let mut pass = self.pass.get();
        pass.finish = Some(reason);
        self.pass.set(pass);
    }

    /// Why the last request gave no answer, when it reasoned instead of answering.
    pub fn notice(&self) -> Option<String> {
        let pass = self.pass.get();
        if pass.text || !pass.reasoning {
            return None;
        }
        Some(if pass.finish == Some(FinishReason::Length) {
            "The model spent its whole output budget reasoning and wrote no answer. Raise --max-tokens.".to_owned()
        } else {
            "The model spent its output on reasoning and wrote no answer.".to_owned()
        })
    }

    pub fn tokens(&self) -> Tokens {
        self.tokens.get()
    }

    /// Each request's usage, in the order the run made them.
    pub fn usages(&self) -> Vec<TokenUsage> {
        self.usages.borrow().clone()
    }
}

/// How `draggy run` prints: the answer as text, one JSON result, or one event per line.
pub struct Printer {
    format: Format,
    out: RefCell<Box<dyn Write>>,
    /// What text mode has printed of the answer: nothing, a line in progress, or whole lines.
    printed: Cell<Printed>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Printed {
    Nothing,
    MidLine,
    Lines,
}

impl Printer {
    pub fn new(format: Format, out: Box<dyn Write>) -> Self {
        Self {
            format,
            out: RefCell::new(out),
            printed: Cell::new(Printed::Nothing),
        }
    }

    fn line(&self, value: &impl Serialize) -> io::Result<()> {
        let text = serde_json::to_string(value).map_err(io::Error::other)?;
        self.write(&format!("{text}\n"))
    }

    fn write(&self, text: &str) -> io::Result<()> {
        let mut out = self.out.borrow_mut();
        out.write_all(text.as_bytes())?;
        out.flush()
    }

    /// Text mode ends the answer with a newline, or prints the result text when nothing streamed.
    fn finish_text(&self, summary: &Summary) -> io::Result<()> {
        match self.printed.get() {
            Printed::MidLine => self.write("\n"),
            Printed::Lines => Ok(()),
            Printed::Nothing if summary.text.is_empty() => Ok(()),
            Printed::Nothing if summary.text.ends_with('\n') => self.write(&summary.text),
            Printed::Nothing => self.write(&format!("{}\n", summary.text)),
        }
    }
}

impl Report for Printer {
    fn report(&self, event: &Event) -> io::Result<()> {
        match (self.format, event) {
            (Format::StreamJson, _) => self.line(event),
            (Format::Json, Event::Result(summary)) => self.line(summary),
            (Format::Text, Event::MessageDelta { text }) if !text.is_empty() => {
                self.printed.set(if text.ends_with('\n') {
                    Printed::Lines
                } else {
                    Printed::MidLine
                });
                self.write(text)
            }
            (Format::Text, Event::Result(summary)) => self.finish_text(summary),
            (Format::Text, Event::ToolCall { name, .. }) => {
                eprintln!("draggy: {}", printable(name));
                Ok(())
            }
            _ => Ok(()),
        }
    }
}

/// Model text bound for the terminal. Escaping control and bidi characters keeps the approved text the text that runs.
pub fn printable(text: &str) -> String {
    let mut shown = String::with_capacity(text.len());
    for c in text.chars() {
        if c.is_control() || matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}') {
            shown.extend(c.escape_default());
        } else {
            shown.push(c);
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
