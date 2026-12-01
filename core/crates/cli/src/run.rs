//! One headless turn: the request, the ports, the stop signals, and the summary that ends the output.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use draggy_agent::agent_loop::{AgentResult, TurnError, TurnRequest};
use draggy_agent::task_manager::CancelSignal;

use crate::RunOptions;
use crate::stream::{Outcome, Sink, Summary};
use crate::tools::Tool;

/// Why a run was stopped from outside the loop. The first reason wins; the cancel signal stops the turn.
pub struct Halt {
    pub cancel: CancelSignal,
    reason: Mutex<Option<Outcome>>,
}

impl Halt {
    pub fn new() -> Self {
        Self {
            cancel: CancelSignal::new(),
            reason: Mutex::new(None),
        }
    }

    pub fn stop(&self, why: Outcome) {
        todo!("{why:?} {:?}", self.reason.lock().is_ok())
    }

    pub fn reason(&self) -> Option<Outcome> {
        todo!()
    }
}

/// Runs the turn and prints it. Returns the exit code.
pub fn run(options: &RunOptions) -> u8 {
    let _ = (turn_request, summarize, watch);
    todo!("{}", options.model)
}

/// The turn as the app would start it for a provider's model in a project folder.
fn turn_request(options: &RunOptions, offered: &[Tool], cwd: &str) -> TurnRequest {
    todo!("{} {} {cwd}", options.model, offered.len())
}

/// The last line: how the run ended, and what it cost in tokens.
fn summarize(result: Result<AgentResult, TurnError>, halt: &Halt, sink: &Sink) -> Summary {
    todo!("{:?} {:?}", result.is_ok(), halt.reason().is_some() && sink.is_broken())
}

/// Stops the run at the deadline, or on Ctrl-C.
fn watch(halt: Arc<Halt>, limit: Duration, runtime: &tokio::runtime::Runtime) {
    todo!("{limit:?} {:?} {}", halt.reason(), runtime.metrics().num_workers())
}
