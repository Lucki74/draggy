//! What a run reports, and the three ways it prints: the answer as text, one JSON result, or one event per line.
//! The events are the stream-json protocol; `SCHEMA_VERSION` changes whenever a field changes meaning or goes away.

use std::cell::{Cell, RefCell};
use std::io::{self, Write};

use draggy_providers::types::Usage;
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

/// The last line of a run, and the whole output of `--output json`.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Summary {
    pub stop_reason: Outcome,
    pub exit_code: u8,
    pub turns: usize,
    pub usage: Tokens,
    pub text: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// Why the answer is empty or cut short, when the run can tell.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub notice: Option<String>,
}

/// One line of stream-json. Prompts and keys never appear in it.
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
    },
    Result(Summary),
}

/// Where every part of the run reports. Shared by the ports of one turn, all on one thread.
pub struct Sink {
    format: Format,
    out: RefCell<Box<dyn Write>>,
    broken: Cell<bool>,
    tokens: Cell<Tokens>,
    answered: Cell<bool>,
}

impl Sink {
    pub fn new(format: Format, out: Box<dyn Write>) -> Self {
        Self {
            format,
            out: RefCell::new(out),
            broken: Cell::new(false),
            tokens: Cell::new(Tokens::default()),
            answered: Cell::new(false),
        }
    }

    pub fn format(&self) -> Format {
        self.format
    }

    /// Writes one event in the run's format. A closed stdout is remembered and ends the run as a failure.
    pub fn emit(&self, event: &Event) {
        if self.broken.get() {
            return;
        }
        let written = match (self.format, event) {
            (Format::StreamJson, _) => self.line(event),
            (Format::Json, Event::Result(summary)) => self.line(summary),
            (Format::Text, Event::MessageDelta { text }) => {
                self.answered.set(true);
                self.write(text)
            }
            (Format::Text, Event::Result(summary)) => self.finish_text(summary),
            (Format::Text, Event::ToolCall { name, .. }) => {
                eprintln!("draggy: {name}");
                Ok(())
            }
            _ => Ok(()),
        };
        if written.is_err() {
            self.broken.set(true);
        }
    }

    pub fn is_broken(&self) -> bool {
        self.broken.get()
    }

    pub fn add_usage(&self, usage: &Usage) {
        let mut tokens = self.tokens.get();
        tokens.add(usage);
        self.tokens.set(tokens);
    }

    pub fn tokens(&self) -> Tokens {
        self.tokens.get()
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
        if !self.answered.get() && !summary.text.is_empty() {
            self.write(&summary.text)?;
        }
        if self.answered.get() || !summary.text.is_empty() {
            self.write("\n")?;
        }
        Ok(())
    }
}
