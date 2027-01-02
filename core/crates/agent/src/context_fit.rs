//! Keeps an automatic window's prompt inside the window it was loaded at: a port of `src/agent/contextFit.ts`.
//! Lengths are UTF-16 code units, as JavaScript counts them.

use std::collections::HashMap;

use crate::agent_loop::{
    ContextBase, WireMessage, calls_text, chars_per_token, estimate_chars, prefix_units,
};
use crate::js::{is_js_space, trim_js, utf16_len, utf16_suffix};

pub use crate::compaction::FALLBACK_CHARS_PER_TOKEN;

/// Tokens a window keeps free above the prompt for the reply.
pub const REPLY_HEADROOM_TOKENS: i64 = 2048;

/// Times a pass cut off by the window is grown or fitted and asked again before the turn gives up.
pub const MAX_FIT_RETRIES: u32 = 4;

/// Characters of tool output one reply keeps for later turns, and the most any one result keeps.
pub const KEPT_RESULTS_CHARS: usize = 16_000;
pub const KEPT_RESULT_CHARS: usize = 4_000;

pub const DROPPED_NOTE: &str = "[Earlier messages were left out to fit the context window.]\n\n";

/// Whether a provider's reply that stopped at a length limit filled the window, `used` being its prompt and what it
/// wrote. Short of the window, or with either unknown, the most the model may write at once ended it.
pub fn window_filled(used: f64, window: Option<i64>) -> bool {
    window.is_some_and(|window| window > 0 && used >= window as f64 * 0.95)
}

/// The last real count per model, so the next pass and the fold after it start from it.
#[derive(Debug, Clone, Default)]
pub struct LearnedRatios(HashMap<String, f64>);

impl LearnedRatios {
    pub fn learn(&mut self, model: &str, checkpoint: ContextBase) {
        if checkpoint.tokens > 0.0 && checkpoint.chars > 0 {
            self.0
                .insert(model.to_string(), chars_per_token(Some(checkpoint)));
        }
    }

    /// Characters per token for `model`: its last real count, else the cautious fallback.
    pub fn ratio_for(&self, model: &str) -> f64 {
        self.0
            .get(model)
            .copied()
            .unwrap_or(FALLBACK_CHARS_PER_TOKEN)
    }
}

/// The prompt's token count when `text` is the engine refusing it as too long, else `None`. Zero when it was refused
/// without a count.
pub fn read_overflow(text: &str) -> Option<i64> {
    let lower = text.to_ascii_lowercase();
    let refused = [
        "exceeds the available context size",
        "exceed the available context size",
        "exceed_context_size",
        "context size has been exceeded",
    ]
    .iter()
    .any(|phrase| lower.contains(phrase));
    if !refused {
        return None;
    }
    Some(prompt_count(text).unwrap_or(0))
}

/// The first `n_prompt_tokens` count in the text, written as `"n_prompt_tokens": 123` or `n_prompt_tokens=123`.
fn prompt_count(text: &str) -> Option<i64> {
    const KEY: &str = "n_prompt_tokens";
    text.match_indices(KEY).find_map(|(at, _)| {
        let rest = &text[at + KEY.len()..];
        let rest = rest.strip_prefix('"').unwrap_or(rest);
        let rest = rest
            .trim_start_matches(is_js_space)
            .strip_prefix([':', '='])?;
        let rest = rest.trim_start_matches(is_js_space);
        let digits = &rest[..rest
            .find(|char: char| !char.is_ascii_digit())
            .unwrap_or(rest.len())];
        (!digits.is_empty()).then(|| digits.parse::<f64>().map_or(0, |count| count as i64))
    })
}

/// Keeps the head and tail of a long text and says how much was left out between them.
pub fn shrink_text(text: &str, keep: usize) -> String {
    let length = utf16_len(text);
    if length <= keep + 200 {
        return text.to_string();
    }
    let head = (keep as f64 * 0.7).ceil() as usize;
    let tail = keep - head;
    let cut = length - head - tail;
    format!(
        "{}\n[… {cut} characters left out to fit the context window …]\n{}",
        prefix_units(text, head),
        utf16_suffix(text, tail)
    )
}

/// A turn's tool output as it is stored on the reply: each result cut to fit with a marker that says so, the whole
/// held under one budget so a long research turn cannot crowd out the chat.
pub fn keep_tool_results(results: &[String]) -> Vec<String> {
    let kept: Vec<&String> = results
        .iter()
        .filter(|result| !trim_js(result).is_empty())
        .collect();
    if kept.is_empty() {
        return Vec::new();
    }
    let each = (KEPT_RESULTS_CHARS / kept.len()).clamp(400, KEPT_RESULT_CHARS);
    kept.into_iter()
        .map(|result| shrink_text(result, each))
        .collect()
}

/// The texts of a wire the engine's tokenizer can count: the tool definitions, then each message's words, reasoning
/// and tool calls. Images are not text, so they take the ratio these give.
pub fn wire_texts(messages: &[WireMessage], tools_text: &str) -> Vec<String> {
    std::iter::once(tools_text.to_string())
        .chain(messages.iter().flat_map(|message| {
            [
                message.content.clone(),
                message.thinking.clone().unwrap_or_default(),
                calls_text(&message.tool_calls),
            ]
        }))
        .collect()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FitResult {
    pub fits: bool,
    /// History messages taken out, all from before `turn_start`.
    pub dropped: usize,
    pub changed: bool,
}

fn has_thinking(message: &WireMessage) -> bool {
    message
        .thinking
        .as_deref()
        .is_some_and(|thinking| !thinking.is_empty())
}

fn last_assistant(wire: &[WireMessage]) -> Option<usize> {
    wire.iter().rposition(|message| message.role == "assistant")
}

/// Shrinks `wire` in place to `budget` characters, oldest and least needed first. The user's request before
/// `turn_start` and the system prompt stay whole. Pinned messages shrink last: the record of the folded part is all the
/// model has left of it.
pub fn fit_wire(
    wire: &mut Vec<WireMessage>,
    budget: i64,
    tool_chars: i64,
    turn_start: usize,
) -> FitResult {
    let over = |wire: &[WireMessage]| estimate_chars(wire, tool_chars) > budget;
    let mut result = FitResult {
        fits: !over(wire),
        dropped: 0,
        changed: false,
    };
    if result.fits {
        return result;
    }

    let mut request = (0..turn_start.min(wire.len()))
        .rev()
        .find(|&at| wire[at].role == "user" && !wire[at].pinned);

    // 1. Reasoning sent back with older replies; the last reply keeps its own.
    let newest = last_assistant(wire);
    for at in 0..wire.len() {
        if !over(wire) {
            break;
        }
        if Some(at) != newest && has_thinking(&wire[at]) {
            wire[at].thinking = None;
            result.changed = true;
        }
    }

    // 2. This turn's older tool output, keeping the two newest whole.
    let from = turn_start.max(request.map_or(0, |at| at + 1));
    let results: Vec<usize> = (from..wire.len())
        .filter(|&at| !wire[at].pinned && matches!(wire[at].role.as_str(), "tool" | "user"))
        .collect();
    for &at in &results[..results.len().saturating_sub(2)] {
        if !over(wire) {
            break;
        }
        let shrunk = shrink_text(&wire[at].content, 1200);
        if shrunk != wire[at].content {
            wire[at].content = shrunk;
            result.changed = true;
        }
    }

    // 3. Whole earlier exchanges, oldest first, each up to the next user message.
    while over(wire)
        && let Some(first) = wire
            .iter()
            .position(|message| message.role != "system" && !message.pinned)
        && let Some(asked) = request.filter(|&asked| first < asked)
    {
        let mut end = first + 1;
        while end < asked && wire[end].role != "user" {
            end += 1;
        }
        wire.drain(first..end);
        result.dropped += end - first;
        result.changed = true;
        request = Some(asked - (end - first));
    }
    if result.dropped > 0
        && let Some(asked) = request
        && !wire[asked].content.starts_with(DROPPED_NOTE)
    {
        wire[asked].content = format!("{DROPPED_NOTE}{}", wire[asked].content);
    }

    // 4. Anything long, newest results included; the request and the system prompt stay whole.
    let newest = last_assistant(wire);
    let rounds = [
        (600, false),
        (200, false),
        (3000, true),
        (600, true),
        (200, true),
    ];
    for (keep, pinned) in rounds {
        for at in 0..wire.len() {
            if !over(wire) {
                break;
            }
            if Some(at) == request || wire[at].role == "system" || wire[at].pinned != pinned {
                continue;
            }
            let shrunk = shrink_text(&wire[at].content, keep);
            if shrunk != wire[at].content {
                wire[at].content = shrunk;
                result.changed = true;
            }
            if has_thinking(&wire[at]) && Some(at) == newest {
                wire[at].thinking = None;
                result.changed = true;
            }
        }
    }

    result.fits = !over(wire);
    result
}
