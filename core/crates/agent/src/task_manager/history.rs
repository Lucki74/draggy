//! Commands that rewrite a chat's history and run it again: retry, edit, version switch, rewind and continue.

use super::line::Outgoing;
use super::{TaskManager, TurnOptions};
use crate::compaction::compaction_survives;
use crate::js::trim_js;
use crate::turn_history::{edit_at, retry_at, rewind_cut, switch_at};

impl TaskManager {
    /// A fresh reply in place of the one at `index`, or the last one. The old reply and what followed it stay behind
    /// its version arrows. A failed reply that got somewhere carries on in place, so Retry never throws work away.
    pub fn regenerate(
        &mut self,
        chat_id: &str,
        index: Option<usize>,
        now: f64,
        ids: &mut dyn FnMut() -> String,
    ) {
        let Some(session) = self.sessions.get(chat_id) else {
            return;
        };
        let messages = session.messages.clone();
        let Some(last_index) = messages.len().checked_sub(1) else {
            return;
        };
        let at = index.unwrap_or(last_index);
        let target = messages.get(at);
        if target.is_some_and(|message| {
            message.failed == Some(true) && message.error_kind.as_deref() == Some("budget")
        }) {
            self.line.over_budget_ok.insert(chat_id.to_string());
        }
        // A fold never reaches the last reply, so retrying it waits for the fold rather than cancelling it.
        let wait_for_fold = at == last_index;
        let agent = self.line.chat_agent.get(chat_id).cloned().flatten();

        if let Some(failed) = target.filter(|_| at == last_index) {
            let error = failed.error.clone().unwrap_or_default();
            // Tool output counts too: a tool that showed no row leaves nothing else, and starting over would run it again.
            let partial = failed
                .text_content
                .as_deref()
                .is_some_and(|text| !trim_js(text).is_empty())
                || failed.steps.as_ref().is_some_and(|steps| !steps.is_empty())
                || (!failed.content.is_empty() && failed.content != error)
                || failed
                    .tool_results
                    .as_ref()
                    .is_some_and(|results| !results.is_empty());
            // Every failed reply, a context one too, carries on in place with its steps and tool output kept.
            if failed.failed == Some(true) && !error.is_empty() && partial {
                let mut resumed = failed.clone();
                if resumed.content == error {
                    resumed.content = String::new();
                }
                resumed.failed = None;
                resumed.error = None;
                let mut context = messages[..at].to_vec();
                context.push(resumed);
                if let Some(session) = self.sessions.get_mut(chat_id) {
                    session.messages = context.clone();
                }
                let options = TurnOptions {
                    is_continuation: true,
                    wait_for_fold,
                    agent,
                    ..TurnOptions::default()
                };
                self.start_turn(chat_id, context, options, now, ids);
                return;
            }
        }

        // A question that never got its reply is simply asked again.
        if at == last_index && messages[at].role == "user" {
            let options = TurnOptions {
                agent,
                ..TurnOptions::default()
            };
            self.start_turn(chat_id, messages, options, now, ids);
            return;
        }

        let Some(next) = retry_at(&messages, at) else {
            let role = target.map_or("missing", |message| message.role.as_str());
            tracing::warn!(target: "agent.task", index = at, role = %role, "retry target not an assistant message");
            return;
        };
        // Regenerating inside the folded range rewrites history the notes claim to describe, so they have to go.
        if let Some(session) = self.sessions.get_mut(chat_id) {
            session.compaction =
                compaction_survives(session.compaction.as_ref(), &messages[..at], index).cloned();
        }
        let options = TurnOptions {
            is_retry: true,
            wait_for_fold,
            agent,
            ..TurnOptions::default()
        };
        self.start_turn(chat_id, next, options, now, ids);
    }

    /// Rewords the user message at `index` and sends the conversation from there; its old text and what followed
    /// are kept as a version. Refused while the chat runs or waits, since saving an edit rewinds files first.
    pub fn edit_message(
        &mut self,
        chat_id: &str,
        index: usize,
        content: &str,
        now: f64,
        ids: &mut dyn FnMut() -> String,
    ) -> bool {
        if self.is_running(chat_id) || self.line.is_parked(chat_id) {
            return false;
        }
        let Some(session) = self.sessions.get_mut(chat_id) else {
            return false;
        };
        let Some(messages) = edit_at(&session.messages, index, content) else {
            let role = session
                .messages
                .get(index)
                .map_or("missing", |message| message.role.as_str());
            tracing::warn!(target: "agent.task", role = %role, "edit target not a user message");
            return false;
        };
        session.compaction =
            compaction_survives(session.compaction.as_ref(), &messages, Some(index)).cloned();
        session.messages = messages.clone();
        let options = TurnOptions {
            agent: self.line.chat_agent.get(chat_id).cloned().flatten(),
            ..TurnOptions::default()
        };
        self.start_turn(chat_id, messages, options, now, ids);
        true
    }

    /// Shows another version of a message with the conversation that followed it. Refused during a turn for any
    /// message but the last, since swapping an earlier branch would take the reply being written off screen.
    pub fn switch_version(&mut self, chat_id: &str, index: usize, version: usize) {
        let running = self.is_running(chat_id);
        let Some(session) = self.sessions.get_mut(chat_id) else {
            return;
        };
        if running && index + 1 < session.messages.len() {
            tracing::warn!(target: "agent.task", index, "version switch refused during a turn");
            return;
        }
        if let Some(messages) = switch_at(&session.messages, index, version) {
            session.compaction =
                compaction_survives(session.compaction.as_ref(), &messages, Some(index)).cloned();
            session.messages = messages;
        }
    }

    /// Rewinds the chat to the user message at `index`, its reply left blank and stopped with the old one behind its
    /// version arrows. False while the chat runs or waits, or when the cut would drop a version.
    pub fn rewind_to(&mut self, chat_id: &str, index: usize) -> bool {
        if self.is_running(chat_id) || self.line.is_parked(chat_id) {
            return false;
        }
        let Some(session) = self.sessions.get_mut(chat_id) else {
            return false;
        };
        let Some(messages) = rewind_cut(&session.messages, index) else {
            return false;
        };
        session.compaction =
            compaction_survives(session.compaction.as_ref(), &messages, Some(index + 1)).cloned();
        session.messages = messages;
        true
    }

    /// Carries on from a reply that ran out of room. The same window would cut it again, so it grows first.
    pub fn continue_generation(
        &mut self,
        chat_id: &str,
        now: f64,
        ids: &mut dyn FnMut() -> String,
    ) {
        let Some(session) = self.sessions.get(chat_id) else {
            return;
        };
        let messages = session.messages.clone();
        let grow_from = session.out_of_context_info.filter(|cut| {
            cut.can_grow
                && self
                    .view
                    .model
                    .as_ref()
                    .is_some_and(|model| !model.is_empty())
        });
        self.dismiss_out_of_context(chat_id);
        let options = TurnOptions {
            is_continuation: true,
            agent: self.line.chat_agent.get(chat_id).cloned().flatten(),
            grow_from,
            ..TurnOptions::default()
        };
        self.start_turn(chat_id, messages, options, now, ids);
    }

    pub fn dismiss_out_of_context(&mut self, chat_id: &str) {
        if let Some(session) = self.sessions.get_mut(chat_id) {
            session.is_out_of_context = false;
            session.out_of_context_info = None;
        }
    }

    /// A turn that carries on an interrupted research run from its saved state, with `content` as the user's line.
    pub fn resume_research(
        &mut self,
        chat_id: &str,
        run_id: &str,
        content: &str,
        title: &str,
        now: f64,
        ids: &mut dyn FnMut() -> String,
    ) {
        if self.is_running(chat_id) || self.line.is_parked(chat_id) {
            return;
        }
        let send = Outgoing {
            content: content.to_string(),
            title: title.to_string(),
            ..Outgoing::default()
        };
        self.deliver(chat_id, send, Some(run_id.to_string()), now, ids);
    }
}
