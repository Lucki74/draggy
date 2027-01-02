//! Writes the notes of a fold with a model, for a caller without a window. Port of `runCompaction` in
//! `src/agent/compaction.ts`: the pieces it asks for, the retries, and what is kept when one of them fails.

use crate::compaction::{
    CompactionPlan, CompactionState, SUMMARY_CHAR_BUDGET, SUMMARY_NUM_PREDICT, SUMMARY_SYSTEM,
    SummaryMessage, SummaryReply, TRANSCRIPT_MESSAGE_LIMIT, append_summary,
    build_condense_messages, build_summary_messages, render_transcript, split_notes, trim_summary,
};
use crate::js::utf16_len;
use crate::task_manager::Message;

/// Tokens a model that reasons although it was asked not to may use, so it gets past its thoughts to the notes.
const SUMMARY_THINKING_PREDICT: u64 = 4096;
/// The least transcript a request carries, however small the window.
const SMALLEST_PIECE_CHARS: usize = 1000;
/// How many times a refused piece is retried at half its size.
const PIECE_HALVINGS: u32 = 4;

/// Why a summary request brought no reply at all.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NoReply {
    /// The user stopped it, so nothing of the fold is kept.
    Stopped,
    Failed(String),
}

/// Sends one summary request, for at most that many tokens of notes.
pub type Ask<'a> = dyn FnMut(&[SummaryMessage], u64) -> Result<SummaryReply, NoReply> + 'a;

/// What to fold, and the window each summary request must fit: None when its provider does not say.
#[derive(Debug, Clone, Copy)]
pub struct Fold<'a> {
    pub window_tokens: Option<i64>,
    pub messages: &'a [Message],
    pub plan: CompactionPlan,
    pub existing: Option<&'a CompactionState>,
    /// When the fold runs, for `updated_at`.
    pub now: f64,
}

/// Runs the fold. A summariser too small for all of it reads it in pieces, and the pieces that succeeded are kept when
/// a later one fails. None when nothing was folded.
pub fn run_compaction(fold: &Fold<'_>, ask: &mut Ask<'_>) -> Option<CompactionState> {
    let mut state = fold.existing.cloned();
    let mut progressed = false;
    let mut from = fold.plan.fold_from;
    let mut cap: Option<usize> = None;
    let mut halvings = 0;
    let mut thinks = false;
    while from < fold.plan.fold_through {
        let previous = state.as_ref().map(|state| state.summary.as_str());
        let reply_tokens = summary_tokens(fold.window_tokens, thinks);
        let room = [
            cap,
            summary_room_chars(fold.window_tokens, previous, reply_tokens),
        ]
        .into_iter()
        .flatten()
        .min();
        let through = first_chunk(fold, from, room);
        let slice = fold.messages.get(from..through)?;
        let notes = match ask(&build_summary_messages(previous, slice, room), reply_tokens) {
            Ok(SummaryReply::Notes(notes)) => notes,
            Ok(SummaryReply::OnlyThoughts) if thinks => break,
            Ok(SummaryReply::OnlyThoughts) => {
                thinks = true;
                continue;
            }
            Ok(SummaryReply::Failed) => {
                // A window the provider does not state can still refuse the piece, so a smaller one is tried.
                let size = utf16_len(&render_transcript(slice, room));
                if size <= SMALLEST_PIECE_CHARS || halvings >= PIECE_HALVINGS {
                    break;
                }
                cap = Some(size / 2);
                halvings += 1;
                continue;
            }
            Err(NoReply::Stopped) => return None,
            Err(NoReply::Failed(error)) => {
                tracing::warn!(target: "agent.compaction", %error, "summary request failed");
                break;
            }
        };
        let summary = keep_short(
            fold.window_tokens,
            append_summary(previous, &notes),
            reply_tokens,
            ask,
        )?;
        state = Some(CompactionState {
            through_index: through,
            summary,
            updated_at: fold.now,
        });
        progressed = true;
        from = through;
    }
    state.filter(|_| progressed)
}

/// Tokens a summary request asks for. A model that thinks first gets more, but never over half its window.
fn summary_tokens(window_tokens: Option<i64>, thinks: bool) -> u64 {
    if !thinks {
        return SUMMARY_NUM_PREDICT;
    }
    let half = window_tokens.map_or(u64::MAX, |window| window.max(0) as u64 / 2);
    SUMMARY_NUM_PREDICT.max(SUMMARY_THINKING_PREDICT.min(half))
}

/// Transcript characters one summary request can carry. Counted at two characters a token, as code and Cyrillic run,
/// with the instructions, the notes so far and the reply taken out.
fn summary_room_chars(
    window_tokens: Option<i64>,
    previous: Option<&str>,
    reply_tokens: u64,
) -> Option<usize> {
    let window = window_tokens?;
    let taken = utf16_len(SUMMARY_SYSTEM) + previous.map_or(0, utf16_len);
    let room = (window - reply_tokens as i64) * 2 - taken as i64;
    Some(usize::try_from(room).map_or(SMALLEST_PIECE_CHARS, |room| room.max(SMALLEST_PIECE_CHARS)))
}

/// The longest the notes may get when they cannot be summarised again: the next fold still has to fit beside them.
fn notes_limit(window_tokens: Option<i64>) -> usize {
    summary_room_chars(window_tokens, None, SUMMARY_NUM_PREDICT).map_or(
        2 * SUMMARY_CHAR_BUDGET,
        |room| {
            room.saturating_sub(TRANSCRIPT_MESSAGE_LIMIT)
                .clamp(SUMMARY_CHAR_BUDGET, 2 * SUMMARY_CHAR_BUDGET)
        },
    )
}

/// Where the longest run from `from` ends whose transcript fits `room_chars`, never less than one message on.
fn first_chunk(fold: &Fold<'_>, from: usize, room_chars: Option<usize>) -> usize {
    let Some(room) = room_chars else {
        return fold.plan.fold_through;
    };
    let mut chars = 0;
    for index in from..fold.plan.fold_through {
        let message = fold.messages.get(index..=index).unwrap_or_default();
        chars += utf16_len(&render_transcript(message, room_chars)) + 2;
        if chars > room && index > from {
            return index;
        }
    }
    fold.plan.fold_through
}

/// Notes over their budget have their older part summarised again. When that fails they stay as they are for the next
/// fold to try, up to the limit where the oldest have to go. None when the user stopped it.
fn keep_short(
    window_tokens: Option<i64>,
    summary: String,
    reply_tokens: u64,
    ask: &mut Ask<'_>,
) -> Option<String> {
    if utf16_len(&summary) <= SUMMARY_CHAR_BUDGET {
        return Some(summary);
    }
    let limit = notes_limit(window_tokens);
    let (older, recent) = split_notes(&summary);
    let room = summary_room_chars(window_tokens, None, reply_tokens);
    match ask(&build_condense_messages(&older, room), reply_tokens) {
        Ok(SummaryReply::Notes(notes)) if utf16_len(&notes) < utf16_len(&older) => {
            Some(trim_summary(&append_summary(Some(&notes), &recent), limit))
        }
        Err(NoReply::Stopped) => None,
        Err(NoReply::Failed(error)) => {
            tracing::warn!(target: "agent.compaction", %error, "long notes could not be summarised again");
            Some(trim_summary(&summary, limit))
        }
        Ok(_) => Some(trim_summary(&summary, limit)),
    }
}
