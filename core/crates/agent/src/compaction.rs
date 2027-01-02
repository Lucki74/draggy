//! Folds the older part of a chat into notes, so it never hits the context wall. Port of `src/agent/compaction.ts`.
//! Lengths are UTF-16 units, as in JavaScript, so budgets and slices agree with the reference.

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::agent_loop::is_binary;
use crate::context_fit::shrink_text;
use crate::js::{CaseFold, Flags, JsRegex, cached, trim_js, utf16_len, utf16_suffix};
use crate::task_manager::{Attachment, Message};

/// Characters a token is worth before anything was counted. Code, JSON and non-English text run well under four,
/// and guessing high lets a small window overflow before it folds.
pub const FALLBACK_CHARS_PER_TOKEN: f64 = 3.0;

/// Folding starts once the free space falls to this share of the window: room for the next question and reply.
pub const COMPACT_RESERVE_SHARE: f64 = 0.25;

/// The free space kept never grows past this, so a huge window fills almost to the top.
pub const COMPACT_RESERVE_MAX: i64 = 50_000;

/// Messages kept verbatim at the end, about three turns.
pub const KEEP_RECENT_MESSAGES: usize = 6;

/// The smallest fold worth doing.
pub const MIN_FOLD_MESSAGES: usize = 4;

/// How long a summary may run, so folding cannot itself fill the window.
pub const SUMMARY_CHAR_BUDGET: usize = 3000;

/// Tokens the summariser may write. Bounded so a fold cannot run away.
pub const SUMMARY_NUM_PREDICT: u64 = 1024;

/// Per message, in the transcript handed to the summariser: its words, its files together, its tool output together.
pub(crate) const TRANSCRIPT_MESSAGE_LIMIT: usize = 4000;
const TRANSCRIPT_FILES_LIMIT: usize = 3000;
const TRANSCRIPT_RESULTS_LIMIT: usize = 3000;

/// Newest notes kept word for word when the older ones are summarised again.
const RECENT_NOTES_CHARS: usize = 1000;

/// What the older notes are asked to fit in, which leaves room for a few more folds.
const CONDENSED_NOTES_CHARS: usize = 1200;

/// Heads notes that lost their oldest part, so the model does not take them for the whole record.
const NOTES_LEFT_OUT: &str = "[The oldest notes no longer fit and were left out.]";

pub(crate) const SUMMARY_SYSTEM: &str = "You compress a conversation so it can be carried forward in a smaller space. You are not talking to anyone: you are writing notes that another assistant will rely on as its only record of what came before.

Write facts, not narration. That something was discussed or asked is worthless.

Keep, in this order of priority: decisions reached and the reasons for them; names, numbers, dates, versions, paths, identifiers and exact quotes that matter; what the user is trying to achieve; anything the user asked for that has not been delivered yet; corrections the user made.

Drop: pleasantries, restatements, your own reasoning, anything already superseded by a later message.

Write plain prose or short dashed lines. No headings, no preamble, no closing remark. Do not address the user. Do not say \"the conversation\" or \"in summary\". Start with the first fact.";

/// A fold's stored notes: the messages before `through_index` are represented by `summary`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CompactionState {
    pub through_index: usize,
    pub summary: String,
    pub updated_at: f64,
}

/// Where a fold starts and ends. `fold_through` is exclusive.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CompactionPlan {
    pub fold_from: usize,
    pub fold_through: usize,
}

/// The knobs a plan is made with. A manual fold uses a budget of one, so it folds whenever it can.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PlanOptions {
    pub budget_chars: i64,
    pub keep_recent: usize,
    pub min_fold: usize,
}

impl PlanOptions {
    /// The defaults for an automatic fold against `budget_chars`.
    pub fn automatic(budget_chars: i64) -> Self {
        Self {
            budget_chars,
            keep_recent: KEEP_RECENT_MESSAGES,
            min_fold: MIN_FOLD_MESSAGES,
        }
    }
}

/// One message of the summariser's request.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct SummaryMessage {
    pub role: &'static str,
    pub content: String,
}

/// The first `units` UTF-16 code units of `text`. A surrogate pair cut by the window is left out.
pub(crate) fn utf16_prefix(text: &str, units: usize) -> &str {
    let mut used = 0;
    let mut end = 0;
    for (index, c) in text.char_indices() {
        let width = c.len_utf16();
        if used + width > units {
            break;
        }
        used += width;
        end = index + c.len_utf8();
    }
    &text[..end]
}

/// The most a reply's work recap adds on the wire, as `HISTORY_WORK_BUDGET` in the agent loop.
const WORK_RECAP_CHARS: usize = 800;

/// What one message costs on the wire, near enough for a budget.
pub fn message_chars(message: &Message) -> i64 {
    let mut total = utf16_len(&message.content) as i64;
    for attachment in message.attachments.iter().flatten() {
        total += attachment_chars(attachment);
    }
    if message.role == "assistant" {
        total += reply_work_chars(message);
    }
    total + start_context_chars(message)
}

/// A reply goes back with its reasoning, a recap of its tool work and its tool results, which the fold has to count.
fn reply_work_chars(message: &Message) -> i64 {
    let mut thinking = 0;
    let mut work = 0;
    for step in message.steps.iter().flatten() {
        let chars = step.content.as_deref().map_or(0, utf16_len);
        if step.kind == "thinking" {
            thinking += chars;
        } else {
            work += chars;
        }
    }
    let results: usize = message
        .tool_results
        .iter()
        .flatten()
        .map(|result| utf16_len(result))
        .sum();
    (thinking + work.min(WORK_RECAP_CHARS) + results) as i64
}

fn start_context_chars(message: &Message) -> i64 {
    message.start_context.as_deref().map_or(0, utf16_len) as i64
}

fn attachment_chars(attachment: &Attachment) -> i64 {
    (utf16_len(&attachment.name) + utf16_len(&attachment.content)) as i64
}

/// Tokens of conversation a fold puts into the notes, near enough to show.
pub fn folded_tokens(messages: &[Message], plan: CompactionPlan, chars_per_token: f64) -> i64 {
    let mut chars = 0;
    for index in plan.fold_from..plan.fold_through {
        if let Some(message) = messages.get(index) {
            chars += message_chars(message);
        }
    }
    (chars as f64 / chars_per_token).ceil() as i64
}

/// The fold the user asked for: everything but the last exchange, however far under the limit the chat is.
pub fn plan_manual_compaction(
    messages: &[Message],
    existing: Option<&CompactionState>,
) -> Option<CompactionPlan> {
    plan_compaction(
        messages,
        existing,
        PlanOptions {
            budget_chars: 1,
            keep_recent: 2,
            min_fold: 2,
        },
    )
}

/// What the whole conversation costs, counting a summary already in place.
pub fn conversation_chars(messages: &[Message], existing: Option<&CompactionState>) -> i64 {
    let from = existing.map_or(0, |state| state.through_index);
    let mut total = existing.map_or(0, |state| utf16_len(&state.summary) as i64);
    // What a session-start hook said is sent beside the notes, so a fold does not take it out of the count.
    total += messages
        .iter()
        .take(from)
        .map(start_context_chars)
        .sum::<i64>();
    for message in messages.iter().skip(from) {
        total += message_chars(message);
    }
    total
}

/// Decides whether to fold, and where. None when it still fits, when there is too little new material,
/// or when there is no clean boundary.
pub fn plan_compaction(
    messages: &[Message],
    existing: Option<&CompactionState>,
    options: PlanOptions,
) -> Option<CompactionPlan> {
    if options.budget_chars <= 0 {
        return None;
    }

    let fold_from = existing.map_or(0, |state| state.through_index);
    if fold_from > messages.len() {
        return None;
    }

    if conversation_chars(messages, existing) <= options.budget_chars {
        return None;
    }

    // Never touch the tail, however far over budget the conversation is.
    let ceiling = messages.len() as i64 - options.keep_recent as i64;
    if ceiling - (fold_from as i64) < options.min_fold as i64 {
        return None;
    }

    // Fold up to a user message, so what remains starts with someone asking something.
    let mut fold_through: i64 = -1;
    let mut index = ceiling;
    while index > fold_from as i64 {
        if messages
            .get(index as usize)
            .is_some_and(|message| message.role == "user")
        {
            fold_through = index;
            break;
        }
        index -= 1;
    }

    if fold_through < 0 || fold_through - (fold_from as i64) < options.min_fold as i64 {
        return None;
    }

    Some(CompactionPlan {
        fold_from,
        fold_through: fold_through as usize,
    })
}

/// Whether an attachment's content is words the summariser can read, not a picture, a video or bytes.
fn is_text_file(file: &Attachment) -> bool {
    let media = file.kind.starts_with("image/") || file.kind.starts_with("video/");
    !media
        && !trim_js(&file.content).is_empty()
        && !file.content.starts_with("data:")
        && !is_binary(&file.content)
}

/// One message for the summariser, at most about `room_chars` long. Files and tool output come as excerpts, since the
/// notes replace them and nothing else would remember what was in them.
fn render_message(message: &Message, room_chars: Option<usize>) -> String {
    let who = if message.role == "user" {
        "User"
    } else {
        "Assistant"
    };
    let body = shrink_text(trim_js(&message.content), TRANSCRIPT_MESSAGE_LIMIT);
    let files: Vec<&Attachment> = message.attachments.iter().flatten().collect();
    let texts: Vec<&&Attachment> = files.iter().filter(|file| is_text_file(file)).collect();
    let results: Vec<&str> = message
        .tool_results
        .iter()
        .flatten()
        .map(|result| trim_js(result))
        .filter(|result| !result.is_empty())
        .collect();

    let mut parts = vec![format!(
        "{who}: {}",
        if body.is_empty() { "(no text)" } else { &body }
    )];
    if !files.is_empty() {
        let names: Vec<&str> = files.iter().map(|file| file.name.as_str()).collect();
        parts.push(format!("[attached: {}]", names.join(", ")));
    }
    for file in &texts {
        let excerpt = shrink_text(trim_js(&file.content), TRANSCRIPT_FILES_LIMIT / texts.len());
        parts.push(format!("[from {}]\n{excerpt}", file.name));
    }
    for result in &results {
        let excerpt = shrink_text(result, TRANSCRIPT_RESULTS_LIMIT / results.len());
        parts.push(format!("[tool output]\n{excerpt}"));
    }
    let rendered = parts.join("\n");
    match room_chars {
        Some(room) => shrink_text(&rendered, room),
        None => rendered,
    }
}

/// The messages of a fold, for the summariser, none longer than about `room_chars`.
pub fn render_transcript(messages: &[Message], room_chars: Option<usize>) -> String {
    messages
        .iter()
        .filter(|message| {
            message.extra.get("notice").and_then(Value::as_str) != Some("skill_draft")
        })
        .map(|message| render_message(message, room_chars))
        .collect::<Vec<_>>()
        .join("\n\n")
}

/// The request messages for a fold. A previous summary is extended, never rewritten.
pub fn build_summary_messages(
    previous: Option<&str>,
    slice: &[Message],
    room_chars: Option<usize>,
) -> Vec<SummaryMessage> {
    let transcript = render_transcript(slice, room_chars);

    let instruction = match previous.filter(|text| !text.is_empty()) {
        Some(previous) => format!(
            "Here are notes already written about the earlier part of this conversation:

{previous}

Below is what happened next. Write ONLY the notes for this new part. Do not repeat, rewrite or refer back to the notes above. What you write will be appended to them.

{transcript}"
        ),
        None => format!("Write the notes for this conversation.\n\n{transcript}"),
    };

    request_of(instruction)
}

fn request_of(instruction: String) -> Vec<SummaryMessage> {
    vec![
        SummaryMessage {
            role: "system",
            content: SUMMARY_SYSTEM.to_string(),
        },
        SummaryMessage {
            role: "user",
            content: instruction,
        },
    ]
}

/// Asks for the older notes again in less space, once the notes themselves have become the problem.
pub fn build_condense_messages(older: &str, room_chars: Option<usize>) -> Vec<SummaryMessage> {
    let notes = match room_chars {
        Some(room) => shrink_text(older, room),
        None => older.to_string(),
    };
    request_of(format!(
        "These are your notes so far. They have grown too long. Write them again in at most {CONDENSED_NOTES_CHARS} characters. Merge what repeats, shorten what can be said in fewer words, and leave out only what a later note replaced. Keep every decision, name, number, path and open request that still matters.

{notes}"
    ))
}

/// The chat request that asks for notes, in at most `reply_tokens`. Thinking is off, so a reasoning model writes the
/// notes directly.
pub fn summary_request_body(model: &str, messages: &[SummaryMessage], reply_tokens: u64) -> Value {
    json!({
        "model": gguf_model_name(model),
        "stream": false,
        "temperature": 0.2,
        "max_tokens": reply_tokens,
        "messages": messages,
        "chat_template_kwargs": { "enable_thinking": false },
        "think": false,
    })
}

/// A `gguf:` prefix names a local file, which the server does not know by that name.
fn gguf_model_name(model: &str) -> &str {
    match model.get(..5) {
        Some(prefix) if prefix.eq_ignore_ascii_case("gguf:") => model.get(5..).unwrap_or(model),
        _ => model,
    }
}

/// How the summary appears on the wire, framed as a record rather than a bare block of facts.
pub fn render_compaction_block(state: &CompactionState) -> String {
    format!(
        "[Record of the earlier part of this conversation, condensed to save space. These are established facts, not a new question. Continue from the messages that follow.]

{}

[End of record. The conversation continues below, in full.]",
        state.summary
    )
}

/// Joins a new section onto an existing summary without disturbing it.
pub fn append_summary(previous: Option<&str>, addition: &str) -> String {
    let next = trim_js(addition);
    match previous.filter(|text| !text.is_empty()) {
        None => next.to_string(),
        Some(previous) if next.is_empty() => previous.to_string(),
        Some(previous) => format!("{previous}\n\n{next}"),
    }
}

/// Splits notes that grew too long into the older ones, to be summarised again, and the newest, kept as they are.
pub fn split_notes(summary: &str) -> (String, String) {
    let sections: Vec<&str> = summary.split("\n\n").collect();
    let mut from = sections.len();
    while from > 1 && utf16_len(&sections[from - 1..].join("\n\n")) <= RECENT_NOTES_CHARS {
        from -= 1;
    }
    (sections[..from].join("\n\n"), sections[from..].join("\n\n"))
}

/// The last resort for notes that could not be summarised again: drops the oldest and says so.
pub fn trim_summary(summary: &str, budget: usize) -> String {
    if utf16_len(summary) <= budget {
        return summary.to_string();
    }

    let room = budget.saturating_sub(NOTES_LEFT_OUT.len() + 2).max(1);
    let mut sections: Vec<&str> = summary
        .split("\n\n")
        .filter(|section| *section != NOTES_LEFT_OUT)
        .collect();
    while sections.len() > 1 && utf16_len(&sections.join("\n\n")) > room {
        sections.remove(0);
    }

    let joined = sections.join("\n\n");
    format!("{NOTES_LEFT_OUT}\n\n{}", utf16_suffix(&joined, room))
}

/// Whether a summary still describes this conversation. Editing inside the folded range rewrites what it claims.
pub fn compaction_survives<'a>(
    state: Option<&'a CompactionState>,
    messages: &[Message],
    edited_index: Option<usize>,
) -> Option<&'a CompactionState> {
    let state = state?;
    if state.through_index > messages.len() {
        return None;
    }
    if edited_index.is_some_and(|index| index < state.through_index) {
        return None;
    }
    Some(state)
}

/// Removes reasoning as the reference does: closed `<think>` pairs, then an unclosed tail, then all up to a lone closer,
/// since some templates open the reasoning in the prompt.
fn strip_thinking(text: &str) -> String {
    static PAIR: std::sync::OnceLock<Option<JsRegex>> = std::sync::OnceLock::new();
    static OPEN_TAIL: std::sync::OnceLock<Option<JsRegex>> = std::sync::OnceLock::new();
    static CLOSER: std::sync::OnceLock<Option<JsRegex>> = std::sync::OnceLock::new();
    let flags = Flags {
        case: CaseFold::AsciiOnly,
        dot_all: false,
    };

    let mut out = text.to_string();
    if let Some(pair) = cached(&PAIR, "<think>[\\s\\S]*?</think>", flags) {
        out = pair.replace_all(&out, "");
    }
    if let Some(tail) = cached(&OPEN_TAIL, "<think>[\\s\\S]*$", flags) {
        out = tail.replace_all(&out, "");
    }
    if let Some(closer) = cached(&CLOSER, "^[\\s\\S]*</think>", flags) {
        out = closer.replace_all(&out, "");
    }
    out
}

/// What a summary request brought: notes, or why there are none.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SummaryReply {
    Notes(String),
    /// The model only reasoned, so it needs more room to get to the notes.
    OnlyThoughts,
    Failed,
}

/// Reads the notes out of a reply. Reasoning is never taken for them: it is about writing notes, not the notes.
pub fn read_summary_reply(ok: bool, body: &str) -> SummaryReply {
    let parsed: Option<Value> = ok.then(|| serde_json::from_str(body).ok()).flatten();
    let text_of = |key: &str| -> String {
        parsed
            .as_ref()
            .and_then(|value| value.pointer("/choices/0/message"))
            .and_then(|message| message.get(key))
            .and_then(Value::as_str)
            .map(|text| trim_js(text).to_string())
            .unwrap_or_default()
    };
    let content = text_of("content");
    let notes = strip_thinking(&content);
    let notes = trim_js(&notes);
    if !notes.is_empty() {
        SummaryReply::Notes(notes.to_string())
    } else if content.is_empty() && text_of("reasoning_content").is_empty() {
        SummaryReply::Failed
    } else {
        SummaryReply::OnlyThoughts
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn say(role: &str, content: &str) -> Message {
        Message {
            id: format!("{role}-{}", content.len()),
            role: role.to_string(),
            content: content.to_string(),
            ..Message::default()
        }
    }

    #[test]
    fn utf16_prefix_keeps_whole_characters_only() {
        // A surrogate pair counts two units; a window of three keeps the pair and the ASCII before it.
        assert_eq!(utf16_prefix("a\u{1F600}bc", 3), "a\u{1F600}");
        assert_eq!(utf16_prefix("a\u{1F600}bc", 2), "a");
    }

    #[test]
    fn a_manual_plan_folds_everything_but_the_last_exchange() {
        let messages = vec![
            say("user", "a"),
            say("assistant", "b"),
            say("user", "c"),
            say("assistant", "d"),
        ];
        assert_eq!(
            plan_manual_compaction(&messages, None),
            Some(CompactionPlan {
                fold_from: 0,
                fold_through: 2
            })
        );
    }

    #[test]
    fn thinking_tags_are_removed_before_the_notes_are_kept() {
        assert_eq!(strip_thinking("<think>x</think>kept"), "kept");
        assert_eq!(strip_thinking("kept<think>open"), "kept");
        assert_eq!(strip_thinking("a</THINK>b"), "b");
    }
}
