//! The ports a headless turn needs besides the model and the tools: the person at the terminal, the event log, and
//! stand-ins for the engine, skills, ids and the clock, which a run against a provider does not use.

use std::cell::Cell;
use std::io::{self, BufRead, IsTerminal, Write};
use std::rc::Rc;
use std::sync::mpsc::{self, RecvTimeoutError};
use std::time::Duration;
use std::time::Instant;

use draggy_agent::agent_loop::{
    ApprovalAnswer, ApprovalRequest, Clock, DraggyRef, Engine, FixedContext, IdSource, MessageRefs,
    PlanItem, ToolCall, TurnEvent, TurnHost, TurnObserver,
};
use draggy_agent::permissions::Grant;
use draggy_agent::skills::{LoadedSkill, SkillReader};
use draggy_agent::task_manager::{CancelSignal, Message};

use crate::stream::{Decision, Event, Sink, printable};

/// How often a wait that cannot see a stop, on the terminal, the network or the editor, looks for one.
pub const STOP_POLL: Duration = Duration::from_millis(50);

/// Whoever answers a turn's permission questions: the person at the terminal, or the editor.
pub trait Asker {
    /// `remembers` says whether an "always" may be offered. `None` means nobody could be asked, which refuses.
    fn ask(&mut self, request: &ApprovalRequest, remembers: bool) -> Option<ApprovalAnswer>;

    /// A grant the answer made for good, which the asker may keep for later turns.
    fn on_grant(&mut self, _grant: &Grant) {}
}

/// The loop's host: asks through an `Asker` and logs every question with its answer.
pub struct Host {
    sink: Rc<Sink>,
    asker: Box<dyn Asker>,
    /// Tools that run commands. Their questions offer no "always", since command prefixes cannot be read safely yet.
    commands: Vec<String>,
    /// Where those commands run, for their questions: the engine's reason says the user's computer either way.
    place: &'static str,
}

impl Host {
    pub fn new(
        sink: Rc<Sink>,
        asker: Box<dyn Asker>,
        commands: Vec<String>,
        place: &'static str,
    ) -> Self {
        Self {
            sink,
            asker,
            commands,
            place,
        }
    }
}

/// Asks at the terminal when there is one, and refuses when there is not.
pub struct Terminal {
    interactive: bool,
    cancel: CancelSignal,
}

impl Terminal {
    /// Asks only when stdin is a terminal, so a script or a pipe never waits on a question.
    pub fn new(cancel: CancelSignal) -> Self {
        Self {
            interactive: io::stdin().is_terminal(),
            cancel,
        }
    }
}

impl Asker for Terminal {
    /// Puts the call on stderr and reads one line. Anything but `y`, or `a` where offered, is a no.
    fn ask(&mut self, request: &ApprovalRequest, remembers: bool) -> Option<ApprovalAnswer> {
        if !self.interactive {
            return None;
        }
        let target = request
            .target
            .as_deref()
            .map_or_else(String::new, |target| format!(" {}", printable(target)));
        let always = if remembers {
            "[a] this path for the rest of the run, "
        } else {
            ""
        };
        eprint!(
            "draggy: {}{target}\n  {}\n  Allow? [y] once, {always}[N] no: ",
            printable(&request.tool),
            request.reason
        );
        let _ = io::stderr().flush();
        // The read blocks and cannot see a stop, so it runs aside and the wait gives up with a no when the run stops.
        let (send, answer) = mpsc::channel();
        std::thread::spawn(move || {
            let mut line = String::new();
            let _ = send.send(io::stdin().lock().read_line(&mut line).map(|_| line));
        });
        let line = loop {
            match answer.recv_timeout(STOP_POLL) {
                Ok(Ok(line)) => break line,
                Err(RecvTimeoutError::Timeout) if !self.cancel.is_aborted() => {}
                _ => {
                    eprintln!();
                    return Some(ApprovalAnswer::No);
                }
            }
        };
        Some(read_answer(&line, remembers))
    }
}

/// Reads a typed answer. `a` counts only where the question offered it.
fn read_answer(line: &str, remembers: bool) -> ApprovalAnswer {
    match line.trim().to_ascii_lowercase().as_str() {
        "y" | "yes" => ApprovalAnswer::Once,
        "a" | "always" if remembers => ApprovalAnswer::Task,
        _ => ApprovalAnswer::No,
    }
}

impl TurnHost for Host {
    fn text(&self, key: &str) -> String {
        key.to_owned()
    }

    /// Always true: a refusal for want of someone to ask goes through `request_approval`, so the log shows it.
    fn can_ask(&self) -> bool {
        true
    }

    fn request_approval(&mut self, request: &ApprovalRequest) -> Option<ApprovalAnswer> {
        let remembers = !self.commands.contains(&request.tool);
        let mut request = request.clone();
        if !remembers {
            request.reason = format!(
                "This runs a command {}, so you are asked first.",
                self.place
            );
        }
        let request = &request;
        let answer = self.asker.ask(request, remembers);
        let decision = match answer {
            Some(ApprovalAnswer::Once) => Decision::AllowOnce,
            Some(ApprovalAnswer::Task | ApprovalAnswer::Workspace) => Decision::AllowForRun,
            Some(ApprovalAnswer::No) | None => Decision::Deny,
        };
        self.sink.emit(&Event::PermissionRequest {
            tool: request.tool.clone(),
            target: request.target.clone(),
            reason: request.reason.clone(),
            decision,
        });
        answer
    }

    fn on_grant(&mut self, grant: &Grant) {
        self.asker.on_grant(grant);
    }

    fn get_plan(&mut self) -> Option<Vec<PlanItem>> {
        None
    }

    fn on_plan(&mut self, _items: &[PlanItem]) {}
}

/// Turns the loop's tool hooks into log lines. The timeline snapshots are the app's, and are dropped.
pub struct Observer {
    pub sink: Rc<Sink>,
    /// Set by the tools when a call fails. Taken with each result, so a refusal never inherits an earlier failure.
    pub failed: Rc<Cell<bool>>,
}

impl TurnObserver for Observer {
    fn on_events(&mut self, _events: &[TurnEvent]) {}

    fn on_tool_call(&mut self, call: &ToolCall) {
        self.sink.emit(&Event::ToolCall {
            id: call.id.clone(),
            name: call.name.clone(),
            arguments: call.arguments.clone(),
        });
    }

    fn on_tool_result(&mut self, call: &ToolCall, result: &str) {
        self.sink.emit(&Event::ToolResult {
            id: call.id.clone(),
            name: call.name.clone(),
            output: result.to_owned(),
            failed: self.failed.take(),
        });
    }
}

/// A provider's model has no local engine; the loop still asks for a window, which only sizes its estimates.
pub struct NoEngine;

impl Engine for NoEngine {
    fn context_size(
        &mut self,
        _model: &str,
        _chars: i64,
        max_context: Option<i64>,
        _fixed: Option<FixedContext>,
    ) -> i64 {
        max_context.unwrap_or(0)
    }

    fn is_loaded_at(&mut self, _model: &str, _num_ctx: i64) -> Option<bool> {
        None
    }

    fn start(&mut self, _model: &str, _num_ctx: i64, _exact: bool) -> Result<(), String> {
        Ok(())
    }

    fn gpu_percent(&mut self, _model: &str) -> Option<f64> {
        None
    }
}

/// A run loads no skills.
pub struct NoSkills;

impl SkillReader for NoSkills {
    fn read(&mut self, _workspace_id: &str, _id: &str) -> Option<LoadedSkill> {
        None
    }
}

/// The CLI's requests carry no message references, so the reference is the id alone.
pub struct PlainRefs;

impl MessageRefs for PlainRefs {
    fn reference(&mut self, message: &Message) -> DraggyRef {
        DraggyRef {
            id: message.id.clone(),
            hash: String::new(),
        }
    }
}

/// Step ids, counted from one.
#[derive(Default)]
pub struct Counter(u64);

impl IdSource for Counter {
    fn next_id(&mut self) -> String {
        self.0 += 1;
        format!("s{}", self.0)
    }
}

/// Milliseconds since the run started.
pub struct Elapsed(pub Instant);

impl Clock for Elapsed {
    fn now_ms(&self) -> f64 {
        self.0.elapsed().as_secs_f64() * 1000.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn always_is_taken_for_a_file_and_refused_for_a_command() {
        assert_eq!(read_answer("a\n", true), ApprovalAnswer::Task);
        assert_eq!(read_answer("always\n", false), ApprovalAnswer::No);
        assert_eq!(read_answer("a\n", false), ApprovalAnswer::No);
        assert_eq!(read_answer(" Y \n", false), ApprovalAnswer::Once);
        assert_eq!(read_answer("\n", true), ApprovalAnswer::No);
    }
}
