//! The ports a headless turn needs besides the model and the tools: the person at the terminal, the event log, and
//! stand-ins for the engine, skills, ids and the clock, which a run against a provider does not use.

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

/// How often a question waiting on the terminal looks for Ctrl-C or the deadline.
const STOP_POLL: Duration = Duration::from_millis(50);

/// Answers permission questions: at the terminal when there is one, and with a refusal when there is not.
pub struct Host {
    sink: Rc<Sink>,
    interactive: bool,
    cancel: CancelSignal,
    /// Tools that run commands. Their questions offer no "always", since command prefixes cannot be read safely yet.
    commands: Vec<String>,
}

impl Host {
    /// Asks only when stdin is a terminal, so a script or a pipe never waits on a question.
    pub fn new(sink: Rc<Sink>, cancel: CancelSignal, commands: Vec<String>) -> Self {
        Self {
            sink,
            interactive: io::stdin().is_terminal(),
            cancel,
            commands,
        }
    }

    /// Puts the call on stderr and reads one line. Anything but `y`, or `a` where offered, is a no.
    fn ask(&self, request: &ApprovalRequest) -> ApprovalAnswer {
        let target = request
            .target
            .as_deref()
            .map_or_else(String::new, |target| format!(" {}", printable(target)));
        let remembers = !self.commands.contains(&request.tool);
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
                    return ApprovalAnswer::No;
                }
            }
        };
        read_answer(&line, remembers)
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

    /// Always true: the refusal of a run without a terminal goes through `request_approval`, so the log shows it.
    fn can_ask(&self) -> bool {
        true
    }

    fn request_approval(&mut self, request: &ApprovalRequest) -> Option<ApprovalAnswer> {
        let answer = self.interactive.then(|| self.ask(request));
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

    fn on_grant(&mut self, _grant: &Grant) {}

    fn get_plan(&mut self) -> Option<Vec<PlanItem>> {
        None
    }

    fn on_plan(&mut self, _items: &[PlanItem]) {}
}

/// Turns the loop's tool hooks into log lines. The timeline snapshots are the app's, and are dropped.
pub struct Observer {
    pub sink: Rc<Sink>,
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
