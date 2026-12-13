//! Folds under the "core" runtime: Rust gates them and keeps the notes and the marker; the window writes the summary.

use draggy_agent::task_manager::{
    CancelSignal, CompactGate, FoldMarker, FoldStatus, Turn, TurnPatch, last_reply_id,
};

use super::convert::loading_step;
use super::{
    ChatTurns, CompactOutcome, FoldAsk, FoldDone, FoldMark, FoldStart, PoisonError, SLICE, State,
    TasksEvent, WindowError, now_ms, spawn,
};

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

    /// Starts folding a chat, now or in the idle gap after a turn. The window writes the summary on a thread of its
    /// own, so the chat's later commands, a stop among them, are never held behind it; `folded` tells how it went.
    pub(super) fn start_fold(&self, state: &mut State, chat_id: &str, manual: bool) -> FoldStart {
        match state.manager.compact_gate(chat_id) {
            CompactGate::InFlight => return FoldStart::Folding,
            CompactGate::Nothing => return FoldStart::Nothing,
            CompactGate::Busy => return FoldStart::Busy,
            CompactGate::Proceed => {}
        }
        let signal = state.manager.begin_fold(chat_id);
        let reply_id = state
            .manager
            .session(chat_id)
            .and_then(|session| last_reply_id(&session.messages))
            .map(str::to_owned);
        let replaced = state.folds.insert(
            chat_id.to_owned(),
            FoldMark {
                reply_id,
                started: false,
                signal: signal.clone(),
            },
        );
        // A stopped fold whose thread has not ended yet can only fail, so its marker goes now.
        if let Some(FoldMark {
            started: true,
            reply_id: Some(reply_id),
            ..
        }) = replaced
        {
            state.manager.mark_fold(chat_id, &reply_id, None);
        }
        let me = self.me.clone();
        let ask = FoldAsk {
            chat_id: chat_id.to_owned(),
            manual,
        };
        let folding = signal.clone();
        let started = spawn("chat-fold", move || {
            if let Some(turns) = me.upgrade() {
                let answer = turns.window.fold(&ask, &folding);
                turns.fold_ended(&ask.chat_id, &folding, answer);
            }
        });
        if !started {
            self.end_fold(state, chat_id, &signal, Err(WindowError::Silent));
        }
        FoldStart::Folding
    }

    /// Keeps what the window wrote, or clears the marker, and tells the window how the fold went.
    fn fold_ended(
        &self,
        chat_id: &str,
        signal: &CancelSignal,
        answer: Result<Option<FoldDone>, WindowError>,
    ) {
        let mut state = self.lock();
        self.end_fold(&mut state, chat_id, signal, answer);
        drop(state);
        self.changed.notify_all();
    }

    fn end_fold(
        &self,
        state: &mut State,
        chat_id: &str,
        signal: &CancelSignal,
        answer: Result<Option<FoldDone>, WindowError>,
    ) {
        // A stopped fold that ends after the next one began leaves that one's mark and the window's wait to it.
        if !state
            .folds
            .get(chat_id)
            .is_some_and(|mark| mark.signal.is(signal))
        {
            return;
        }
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
        state.manager.end_fold(chat_id, signal);
        if state.closing {
            return;
        }
        self.commit(state);
        self.outbox.tasks(&TasksEvent::Folded {
            chat_id: chat_id.to_owned(),
            outcome,
        });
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
