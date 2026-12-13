//! The bookkeeping of folds: whether one may start, the signal that stops it, and the marker under the reply.

use std::sync::Arc;

use super::{CancelSignal, CompactGate, FoldMarker, FoldRun, TaskManager, mark_fold};
use crate::compaction::CompactionState;

impl TaskManager {
    /// Whether a fold may start for a chat now, and what the caller should do instead when it may not.
    pub fn compact_gate(&self, chat_id: &str) -> CompactGate {
        if self.folds.contains_key(chat_id) {
            return CompactGate::InFlight;
        }
        if self.view.model.as_deref().is_none_or(str::is_empty) {
            return CompactGate::Nothing;
        }
        match self.sessions.get(chat_id) {
            None => CompactGate::Nothing,
            Some(session) if session.is_generating || self.is_running(chat_id) => CompactGate::Busy,
            Some(_) => CompactGate::Proceed,
        }
    }

    /// Records that a fold has started for a chat. Returns the signal that stops it.
    pub fn begin_fold(&mut self, chat_id: &str) -> CancelSignal {
        let signal = CancelSignal::new();
        self.folds.insert(
            chat_id.to_string(),
            FoldRun {
                started: false,
                signal: signal.clone(),
            },
        );
        signal
    }

    /// Notes that there is now something being folded, which is when a waiting turn has anything worth saying.
    pub fn set_fold_started(&mut self, chat_id: &str) {
        if let Some(fold) = self.folds.get_mut(chat_id) {
            fold.started = true;
        }
    }

    /// Clears a fold once it has finished, unless a newer fold has replaced it.
    pub fn end_fold(&mut self, chat_id: &str, signal: &CancelSignal) {
        let current = self
            .folds
            .get(chat_id)
            .is_some_and(|fold| Arc::ptr_eq(&fold.signal.0, &signal.0));
        if current {
            self.folds.remove(chat_id);
        }
    }

    /// Sets or clears the fold marker on a message of a chat.
    pub fn mark_fold(&mut self, chat_id: &str, message_id: &str, fold: Option<FoldMarker>) {
        if message_id.is_empty() {
            return;
        }
        if let Some(session) = self.sessions.get_mut(chat_id) {
            mark_fold(&mut session.messages, message_id, fold);
        }
    }

    /// Keeps a fold's notes, unless the conversation went back past what they cover while the fold ran.
    pub fn write_fold(&mut self, chat_id: &str, compaction: CompactionState) {
        if let Some(session) = self.sessions.get_mut(chat_id)
            && session.messages.len() >= compaction.through_index
        {
            session.compaction = Some(compaction);
        }
    }
}
