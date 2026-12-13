//! Folds under the "core" runtime: Rust gates them and keeps the notes and the marker; the window writes the summary.

use draggy_agent::task_manager::{
    CompactGate, FoldMarker, FoldStatus, Turn, TurnPatch, last_reply_id,
};

use super::convert::loading_step;
use super::{ChatTurns, CompactOutcome, FoldAsk, FoldMark, PoisonError, SLICE, State, now_ms};

impl ChatTurns {
    /// Waits for the chat's fold before an appending turn goes on, showing that it is folding once the summary runs.
    /// False when the turn was stopped meanwhile.
    pub(super) fn wait_for_fold(&self, turn: &Turn) -> bool {
        if turn.fold_wait.is_none() {
            return true;
        }
        let mut state = self.lock();
        let mut shown = false;
        while let Some(started) = state.folds.get(&turn.chat_id).map(|fold| fold.started) {
            if turn.signal.is_aborted() || state.closing {
                return false;
            }
            if started && !shown {
                shown = true;
                let step = loading_step(&state.manager.view().strings, "compactingConversation");
                state
                    .manager
                    .patch_turn(turn, TurnPatch::Steps(vec![step]), now_ms());
                self.commit(&mut state);
            }
            state = self
                .changed
                .wait_timeout(state, SLICE)
                .unwrap_or_else(PoisonError::into_inner)
                .0;
        }
        if shown {
            state
                .manager
                .patch_turn(turn, TurnPatch::Steps(Vec::new()), now_ms());
            self.commit(&mut state);
        }
        !turn.signal.is_aborted()
    }

    /// Folds a chat now, or in the idle gap after a turn. The window writes the summary; Rust gates and keeps it.
    pub fn compact(&self, chat_id: &str, manual: bool) -> CompactOutcome {
        let mut state = self.lock();
        if state.closing {
            return CompactOutcome::Failed;
        }
        self.ensure_loaded(&mut state, chat_id);
        match state.manager.compact_gate(chat_id) {
            CompactGate::InFlight => {
                while state.folds.contains_key(chat_id) {
                    state = self
                        .changed
                        .wait(state)
                        .unwrap_or_else(PoisonError::into_inner);
                }
                return state
                    .fold_outcomes
                    .get(chat_id)
                    .copied()
                    .unwrap_or(CompactOutcome::Failed);
            }
            CompactGate::Nothing => return CompactOutcome::Nothing,
            CompactGate::Busy => return CompactOutcome::Busy,
            CompactGate::Proceed => {}
        }
        let signal = state.manager.begin_fold(chat_id);
        let reply_id = state
            .manager
            .session(chat_id)
            .and_then(|session| last_reply_id(&session.messages))
            .map(str::to_owned);
        state.folds.insert(
            chat_id.to_owned(),
            FoldMark {
                reply_id,
                started: false,
            },
        );
        drop(state);

        let ask = FoldAsk {
            chat_id: chat_id.to_owned(),
            manual,
        };
        let answer = self.window.fold(&ask, &signal);

        let mut state = self.lock();
        let mark = state.folds.remove(chat_id);
        let reply_id = mark.as_ref().and_then(|mark| mark.reply_id.clone());
        let started = mark.is_some_and(|mark| mark.started);
        let outcome = match answer {
            Ok(Some(done)) if !signal.is_aborted() => {
                state.manager.write_fold(chat_id, done.compaction);
                if let Some(reply_id) = &reply_id {
                    let marker = FoldMarker {
                        status: FoldStatus::Done,
                        tokens: done.tokens,
                        at: now_ms(),
                    };
                    state.manager.mark_fold(chat_id, reply_id, Some(marker));
                }
                CompactOutcome::Done
            }
            Ok(None) => CompactOutcome::Nothing,
            Ok(Some(_)) | Err(_) => CompactOutcome::Failed,
        };
        if outcome != CompactOutcome::Done
            && started
            && let Some(reply_id) = &reply_id
        {
            state.manager.mark_fold(chat_id, reply_id, None);
        }
        state.manager.end_fold(chat_id, &signal);
        state.fold_outcomes.insert(chat_id.to_owned(), outcome);
        if !state.closing {
            self.commit(&mut state);
        }
        drop(state);
        self.changed.notify_all();
        outcome
    }

    /// The window began the summary: the marker under the reply shows it running.
    pub(super) fn fold_started(&self, state: &mut State, chat_id: &str, tokens: i64, now: f64) {
        let Some(mark) = state.folds.get_mut(chat_id) else {
            return;
        };
        mark.started = true;
        let reply_id = mark.reply_id.clone();
        state.manager.set_fold_started(chat_id);
        if let Some(reply_id) = reply_id {
            let marker = FoldMarker {
                status: FoldStatus::Running,
                tokens,
                at: now,
            };
            state.manager.mark_fold(chat_id, &reply_id, Some(marker));
        }
        self.changed.notify_all();
    }
}
