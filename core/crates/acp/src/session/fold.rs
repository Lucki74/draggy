//! Folds the oldest part of a session into notes before a prompt, with the app's own plans and notes.

use std::io;
use std::rc::Rc;
use std::time::{SystemTime, UNIX_EPOCH};

use draggy_agent::compaction::{
    CompactionState, FALLBACK_CHARS_PER_TOKEN, PlanOptions, plan_compaction, plan_manual_compaction,
};
use draggy_agent::context_breakdown::{ContextBreakdown, compact_budget_chars};
use draggy_agent::fold::{Fold, run_compaction};
use draggy_agent::retry::TurnErrorKind;
use draggy_agent::task_manager::Message;
use draggy_providers::catalog::capabilities_for;
use serde::Deserialize;

use super::{Halt, Session, Turn, message};
use crate::stream::{Event, Report, Sink};

/// Tells the editor before a fold, which can take as long as a reply.
const FOLDING: &str =
    "this conversation is getting long, so its oldest part is written up as notes first.";

/// Notes are for the model. The editor is not shown them as a reply.
struct Unshown;

impl Report for Unshown {
    fn report(&self, _event: &Event) -> io::Result<()> {
        Ok(())
    }
}

impl Session {
    /// Folds the conversation when it is about to outgrow the model, or already did. Returns the new notes, or None
    /// when there is nothing to fold or no notes came. `on_start` runs before the model is asked.
    pub fn fold(&self, turn: &Turn, halt: &Halt, on_start: &dyn Fn()) -> Option<CompactionState> {
        let entry = self.connected.target.connection.entry.as_ref();
        let window = capabilities_for(entry, &turn.model)
            .context_length
            .and_then(|tokens| i64::try_from(tokens).ok());
        let existing = turn.compaction.as_ref();
        let plan = if was_too_long(&turn.history, existing) {
            // An editor cannot take a message out again, so all of it goes into the notes and not only the oldest part.
            let mut next = turn.history.clone();
            next.push(turn.prompt.clone());
            next.push(message("assistant", "", next.len()));
            plan_manual_compaction(&next, existing)
        } else {
            let budget = compact_budget_chars(
                window,
                None,
                entry.is_some_and(|entry| entry.kind != "local"),
                fixed_tokens(&turn.history),
                FALLBACK_CHARS_PER_TOKEN,
            );
            plan_compaction(&turn.history, existing, PlanOptions::automatic(budget))
        }?;
        self.notices.line(FOLDING);
        on_start();
        let sink = Rc::new(Sink::new(Box::new(Unshown), halt.cancel.clone()));
        let client = self.model_client(&turn.model, halt, sink);
        let fold = Fold {
            window_tokens: window,
            messages: &turn.history,
            plan,
            existing,
            now: SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_or(0.0, |since| since.as_millis() as f64),
        };
        run_compaction(&fold, &mut |messages, reply_tokens| {
            client.summarize(messages, reply_tokens)
        })
    }
}

/// Whether the model refused the conversation as too long and no fold has covered that since.
fn was_too_long(history: &[Message], existing: Option<&CompactionState>) -> bool {
    history
        .iter()
        .skip(existing.map_or(0, |state| state.through_index))
        .any(|message| message.error_kind.as_deref() == Some(TurnErrorKind::Context.name()))
}

/// Tokens of the prompt parts every turn carries, as the last measured reply sent them.
fn fixed_tokens(history: &[Message]) -> i64 {
    history
        .iter()
        .rev()
        .filter_map(|message| message.metrics.as_ref()?.get("breakdown"))
        .find_map(|breakdown| ContextBreakdown::deserialize(breakdown).ok())
        .map_or(0, |parts| {
            parts.system + parts.tools + parts.memory + parts.skills + parts.loaded_skills
        })
}
