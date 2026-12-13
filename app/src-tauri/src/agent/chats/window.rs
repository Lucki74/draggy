//! The turn setup, window size and fold summary the window still provides, asked for on `agent:tasks` and answered
//! on `agent:host-reply`.

use std::collections::HashMap;
use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use draggy_agent::auto_continue::OutOfContextInfo;
use draggy_agent::task_manager::CancelSignal;
use serde_json::Value;

use super::{FoldAsk, FoldDone, Outbox, SLICE, SetupRequest, TasksEvent, TurnWindow};

/// How long a turn waits for the window to send its setup before it fails.
pub const REPLY_WAIT: Duration = Duration::from_secs(30);

/// Why the window gave no answer to use.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WindowError {
    /// The turn was stopped while it waited.
    Stopped,
    /// No window answered in time, or the one asked went away.
    Silent,
    /// The window answered with this failure.
    Failed(String),
}

type Answer = Result<Value, String>;

/// Asks the main window and waits for its answer.
pub struct AskWindow {
    outbox: Arc<dyn Outbox>,
    pending: Mutex<HashMap<String, Sender<Answer>>>,
    within: Duration,
}

impl AskWindow {
    pub fn new(outbox: Arc<dyn Outbox>, within: Duration) -> Self {
        Self {
            outbox,
            pending: Mutex::default(),
            within,
        }
    }

    /// The window's answer to `request_id`. False when nothing waits for it any more.
    pub fn answer(&self, request_id: &str, answer: Answer) -> bool {
        let waiting = self
            .pending
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(request_id);
        waiting.is_some_and(|sender| sender.send(answer).is_ok())
    }

    /// Sends `request` and waits for its answer, up to `within` when given, until `cancel` stops it.
    fn ask(
        &self,
        request: impl FnOnce(String) -> TasksEvent,
        cancel: &CancelSignal,
        within: Option<Duration>,
    ) -> Result<Value, WindowError> {
        let request_id = format!("req-{}", crate::ipc::api_server::new_id());
        let (sender, answers) = mpsc::channel();
        self.pending
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(request_id.clone(), sender);
        self.outbox.tasks(&request(request_id.clone()));
        let deadline = within.map(|within| Instant::now() + within);
        loop {
            if cancel.is_aborted() {
                self.give_up(&request_id);
                return Err(WindowError::Stopped);
            }
            let left = deadline.map(|deadline| deadline.saturating_duration_since(Instant::now()));
            if left.is_some_and(|left| left.is_zero()) {
                self.give_up(&request_id);
                return Err(WindowError::Silent);
            }
            match answers.recv_timeout(left.unwrap_or(SLICE).min(SLICE)) {
                Ok(answer) => return answer.map_err(WindowError::Failed),
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => return Err(WindowError::Silent),
            }
        }
    }

    fn give_up(&self, request_id: &str) {
        self.pending
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(request_id);
        self.outbox.tasks(&TasksEvent::Cancel {
            request_id: request_id.to_owned(),
        });
    }
}

impl TurnWindow for AskWindow {
    fn setup(&self, request: &SetupRequest, cancel: &CancelSignal) -> Result<Value, WindowError> {
        let request = request.clone();
        self.ask(
            |request_id| TasksEvent::SetupRequest {
                request_id,
                request,
            },
            cancel,
            Some(self.within),
        )
    }

    fn next_window(&self, model: &str, cut: &OutOfContextInfo) -> Option<i64> {
        let model = model.to_owned();
        let cut = *cut;
        let asked = self.ask(
            |request_id| TasksEvent::WindowRequest {
                request_id,
                model,
                cut,
            },
            &CancelSignal::new(),
            Some(self.within),
        );
        asked.ok().and_then(|value| value.as_i64())
    }

    /// No limit: a summary on a slow model takes minutes. A stop or a new window ends the wait.
    fn fold(
        &self,
        request: &FoldAsk,
        cancel: &CancelSignal,
    ) -> Result<Option<FoldDone>, WindowError> {
        let request = request.clone();
        let value = self.ask(
            |request_id| TasksEvent::FoldRequest {
                request_id,
                request,
            },
            cancel,
            None,
        )?;
        if value.is_null() {
            return Ok(None);
        }
        serde_json::from_value(value)
            .map(Some)
            .map_err(|error| WindowError::Failed(error.to_string()))
    }

    fn attached(&self) {
        // Dropping the senders ends each wait as unanswered.
        self.pending
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clear();
    }
}
