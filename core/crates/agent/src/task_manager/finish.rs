//! How a finished turn is written back, and what the chat does next: carry on a cut reply, let the engine line
//! move, send its queue, or ask for a fold.

use super::{
    CompactGate, FoldRequest, Message, MetricRow, OutOfContextInfo, SearchStep, TaskManager, Turn,
    TurnMetrics, TurnOptions, TurnOutcome, TurnResult, reply_of,
};
use crate::agent_loop::{ReplyEnding, is_remote};
use crate::auto_continue::auto_continue_window;
use crate::context_fit::keep_tool_results;
use crate::retry::{TurnErrorKind, classify_turn_error};

impl TaskManager {
    /// Writes a finished turn back onto its reply and decides what runs next. A turn that was replaced writes
    /// nothing; a stopped one still writes its last words. `next_window` is the window a cut reply would grow to.
    pub fn finish_turn(
        &mut self,
        turn: &Turn,
        outcome: TurnOutcome,
        next_window: &dyn Fn(&str, &OutOfContextInfo) -> Option<i64>,
        now: f64,
        ids: &mut dyn FnMut() -> String,
    ) {
        let chat_id = turn.chat_id.as_str();
        // What a carried-on reply had gathered before, which this turn's own output adds to.
        let seed = turn
            .seed
            .as_ref()
            .map(|seed| seed.tool_results.clone())
            .unwrap_or_default();
        // A budget stop says what it is, since its words are in the person's language.
        let failure = match outcome {
            TurnOutcome::Finished(result) => self
                .write_result(turn, *result, &seed, now)
                .map(|(stop, gathered)| (stop, gathered, Some(TurnErrorKind::Budget))),
            TurnOutcome::Failed(message) => Some((message, self.live_results(turn), None)),
            TurnOutcome::OverBudget(message) => {
                Some((message, Vec::new(), Some(TurnErrorKind::Budget)))
            }
            TurnOutcome::Aborted => None,
        };
        let failed_kind = failure.map(|(message, gathered, kind)| {
            self.write_failure(turn, message, [seed, gathered].concat(), kind)
        });
        let failed = failed_kind.is_some();

        let Some(position) = self
            .runs
            .iter()
            .position(|run| run.chat_id == chat_id && run.generation == turn.generation)
        else {
            return;
        };
        self.runs.remove(position);
        self.live.set(chat_id, None);
        if let Some(session) = self.sessions.get_mut(chat_id) {
            session.is_generating = false;
        }
        let aborted = turn.signal.is_aborted();
        // A reply the context cut resumes at the next window up, ahead of queued messages.
        let cut = match self.sessions.get(chat_id) {
            Some(session)
                if !aborted
                    && !failed
                    && session.is_out_of_context
                    && !self.in_other_project(session) =>
            {
                session.out_of_context_info
            }
            _ => None,
        };
        let grow = cut
            .filter(|cut| auto_continue_window(Some(cut), next_window(&turn.model, cut)).is_some());
        self.end_turn(chat_id, aborted, failed, grow.is_some());

        self.queue_unread_steers(chat_id, ids);

        let others_waiting = self.line.has_waiting();
        if !aborted {
            if let Some(cut) = grow {
                let messages = self.sessions[chat_id].messages.clone();
                self.dismiss_out_of_context(chat_id);
                let agent = self.line.chat_agent.get(chat_id).cloned().flatten();
                let options = TurnOptions {
                    is_continuation: true,
                    agent,
                    grow_from: Some(cut),
                    ..TurnOptions::default()
                };
                self.start_turn(chat_id, messages, options, now, ids);
            } else if others_waiting && self.queued_turn_holds_engine(chat_id) {
                // Another chat asked first, so this chat's own queue goes behind it.
                if !failed && !self.queue(chat_id).is_empty() {
                    self.wait_for_turn(chat_id);
                }
            } else if let Some(kind) = failed_kind {
                // Retry has to see the whole conversation; only a window that cannot grow is folded first.
                if kind == TurnErrorKind::Context
                    && (self.view.fixed_context || is_remote(&turn.model))
                {
                    self.request_fold(chat_id, true);
                }
            } else if !self.dispatch_next(chat_id, now, ids) {
                self.request_fold(chat_id, false);
            }
        }
        if !self.engine_busy() && others_waiting {
            self.dispatch_waiting(now, ids);
        }
    }

    /// Writes a finished turn's closing fields. Returns the budget stop it ended on, as a failure to write next.
    fn write_result(
        &mut self,
        turn: &Turn,
        result: TurnResult,
        seed: &[String],
        now: f64,
    ) -> Option<(String, Vec<String>)> {
        // A stopped turn still spent, so it is recorded; its `aborted` keeps it out of the speed figures.
        if let Some(metrics) = &result.metrics {
            let row = self.metric_row(turn, metrics, &result, now);
            self.effects.metrics.push(row);
        }
        // The closing text can be a fallback the stream never carried, so it is written on every finish.
        if (result.exhausted || !result.aborted)
            && self.is_latest(turn)
            && let Some(session) = self.sessions.get_mut(&turn.chat_id)
        {
            session.updated_at = now;
            session.is_out_of_context = result.out_of_context;
            if let Some(message) = reply_of(session, turn.message_id.as_deref()) {
                message.steps = Some(result.steps.clone());
                message.text_content = Some(result.text_content.clone());
                let stopped_short = matches!(
                    result.ending,
                    Some(ReplyEnding::OutputLimit | ReplyEnding::Repeating)
                );
                if result.out_of_context || stopped_short {
                    message.cut = Some(true);
                }
                message.ending = result.ending.map(|ending| ending.name().to_string());
                if !result.aborted
                    && let Some(state) = result
                        .provider_state
                        .clone()
                        .filter(|state| !state.is_null())
                {
                    message.provider_state = Some(state);
                }
                if !result.tool_results.is_empty() {
                    message.tool_results =
                        Some(keep_tool_results(&[seed, &result.tool_results].concat()));
                }
            }
        }
        result.budget_stop.map(|stop| (stop, result.tool_results))
    }

    /// Marks the turn's reply failed, with its steps settled and the tool output it gathered. Returns the kind.
    fn write_failure(
        &mut self,
        turn: &Turn,
        message: String,
        gathered: Vec<String>,
        kind: Option<TurnErrorKind>,
    ) -> TurnErrorKind {
        let error = if message.is_empty() {
            self.view.text("errorFallback")
        } else {
            message
        };
        let kind = kind.unwrap_or_else(|| classify_turn_error(&error));
        tracing::warn!(target: "agent.task", chat_id = %turn.chat_id, kind = kind.name(), "turn failed");
        if !self.is_latest(turn) {
            return kind;
        }
        let Some(session) = self.sessions.get_mut(&turn.chat_id) else {
            return kind;
        };
        if let Some(reply) = turn
            .message_id
            .as_deref()
            .and_then(|id| session.messages.iter_mut().find(|message| message.id == id))
        {
            mark_failed(reply, error, kind, &gathered);
        }
        kind
    }

    /// What the calls of a turn still running gave back so far, without what a carried-on reply held before.
    fn live_results(&self, turn: &Turn) -> Vec<String> {
        let before = turn.seed.as_ref().map_or(0, |seed| seed.tool_results.len());
        self.runs
            .iter()
            .find(|run| run.chat_id == turn.chat_id && run.generation == turn.generation)
            .map(|run| run.tool_results[before..].to_vec())
            .unwrap_or_default()
    }

    /// Asks the owner for a fold when one may start, as `compactChat` checks before it plans one.
    fn request_fold(&mut self, chat_id: &str, manual: bool) {
        if self.compact_gate(chat_id) == CompactGate::Proceed {
            self.effects.folds.push(FoldRequest {
                chat_id: chat_id.to_string(),
                manual,
            });
        }
    }

    fn metric_row(
        &self,
        turn: &Turn,
        metrics: &TurnMetrics,
        result: &TurnResult,
        now: f64,
    ) -> MetricRow {
        let workspace_id = self
            .sessions
            .get(&turn.chat_id)
            .and_then(|session| session.workspace_id.clone())
            .unwrap_or_else(|| self.view.workspace_id.clone());
        let model = if metrics.model.is_empty() {
            turn.model.clone()
        } else {
            metrics.model.clone()
        };

        MetricRow {
            recorded_at: now,
            workspace_id,
            chat_id: turn.chat_id.clone(),
            model,
            prompt_tokens: metrics.prompt_tokens,
            response_tokens: metrics.response_tokens,
            response_ms: metrics.response_ms,
            first_token_ms: metrics.time_to_first_token_ms,
            load_ms: metrics.load_ms,
            task_ms: now - turn.started_at,
            loops: result.loops,
            tools: result.tool_calls.clone(),
            pass_usage: metrics.pass_usage.clone(),
            aborted: result.aborted,
        }
    }
}

/// Marks a reply failed, with its steps settled and the tool output its turn gathered.
pub fn mark_failed(reply: &mut Message, error: String, kind: TurnErrorKind, gathered: &[String]) {
    let kept = keep_tool_results(gathered);
    reply.failed = Some(true);
    reply.error = Some(error);
    reply.error_kind = Some(kind.name().to_string());
    if !kept.is_empty() {
        reply.tool_results = Some(kept);
    }
    reply.steps = settled_steps(reply.steps.take()).filter(|steps| !steps.is_empty());
}

/// Steps left spinning by a turn that ended without finishing them: a loading step goes, the rest read as done.
fn settled_steps(steps: Option<Vec<SearchStep>>) -> Option<Vec<SearchStep>> {
    steps.map(|steps| {
        steps
            .into_iter()
            .filter(|step| step.is_complete == Some(true) || step.kind != "loading")
            .map(|mut step| {
                step.is_complete = Some(true);
                step
            })
            .collect()
    })
}
