//! Retry, edit, version switch, rewind and fork, ported from `src/agent/turnHistory.ts`, `rewindCut` and `forkAt`.
//! The reference spreads and deletes object keys, so each step works on a message's JSON form to keep other fields.

use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::{Map, Value};

use crate::js::trim_js;
use crate::task_manager::{ChatSession, Message};

type Fields = Map<String, Value>;

/// Versions kept per message. The oldest goes with its tail, so storage stays bounded.
pub const MAX_VERSIONS: usize = 10;

/// The outcome flags a reply version keeps only when it has them.
const REPLY_FLAGS: [&str; 8] = [
    "failed",
    "error",
    "errorKind",
    "stopped",
    "cut",
    "ending",
    "toolResults",
    "startContext",
];

fn fields_of<T: Serialize>(value: &T) -> Fields {
    match serde_json::to_value(value) {
        Ok(Value::Object(fields)) => fields,
        _ => Fields::new(),
    }
}

/// Reads a value built from typed ones back. The keys keep their types, so only a hand-made value could fail.
fn typed<T: DeserializeOwned>(value: Value, fallback: impl FnOnce() -> T) -> T {
    serde_json::from_value(value).unwrap_or_else(|error| {
        tracing::warn!(target: "agent.history", %error, "a history step kept the message as it was");
        fallback()
    })
}

pub(crate) fn truthy(value: Option<&Value>) -> bool {
    match value {
        None | Some(Value::Null) => false,
        Some(Value::Bool(flag)) => *flag,
        Some(Value::Number(number)) => number.as_f64().is_some_and(|x| x != 0.0),
        Some(Value::String(text)) => !text.is_empty(),
        Some(_) => true,
    }
}

fn text_is_blank(fields: &Fields, key: &str) -> bool {
    fields
        .get(key)
        .and_then(Value::as_str)
        .is_none_or(|text| trim_js(text).is_empty())
}

fn has_items(fields: &Fields, key: &str) -> bool {
    fields
        .get(key)
        .and_then(Value::as_array)
        .is_some_and(|items| !items.is_empty())
}

fn versions_of(fields: &Fields) -> Vec<Value> {
    fields
        .get("versions")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default()
}

fn role_is(fields: &Fields, role: &str) -> bool {
    fields.get("role").and_then(Value::as_str) == Some(role)
}

fn messages_of(value: Option<&Value>) -> Vec<Value> {
    value.and_then(Value::as_array).cloned().unwrap_or_default()
}

/// Which slot a message's fields show: an index into `versions`, or `versions.len()` for the newest.
fn slot_of(fields: &Fields) -> usize {
    let count = versions_of(fields).len();
    match fields.get("currentVersionIndex").and_then(Value::as_u64) {
        Some(index) if index as usize <= count => index as usize,
        _ => count,
    }
}

/// Which slot is on screen: an index into `versions`, or `versions.len()` for the newest.
pub fn shown_slot(message: &Message) -> usize {
    slot_of(&fields_of(message))
}

/// The newest version as a stored one.
fn own_version(message: &Fields) -> Fields {
    let mut version = Fields::new();
    version.insert(
        "content".into(),
        message.get("content").cloned().unwrap_or(Value::Null),
    );
    if role_is(message, "user") {
        if truthy(message.get("attachments")) {
            version.insert("attachments".into(), message["attachments"].clone());
        }
        return version;
    }
    for key in [
        "thinkingContent",
        "textContent",
        "thoughtTime",
        "steps",
        "metrics",
    ] {
        if let Some(value) = message.get(key) {
            version.insert(key.into(), value.clone());
        }
    }
    for key in [
        "provider_state",
        "toolResults",
        "startContext",
        "error",
        "errorKind",
        "ending",
    ] {
        if truthy(message.get(key)) {
            version.insert(key.into(), message[key].clone());
        }
    }
    for key in ["failed", "stopped", "cut"] {
        if truthy(message.get(key)) {
            version.insert(key.into(), Value::Bool(true));
        }
    }
    version
}

/// A failed or stopped attempt that wrote nothing is not worth a version, such as the blank reply a rewind leaves.
fn is_empty_failure(version: &Fields) -> bool {
    (truthy(version.get("failed")) || truthy(version.get("stopped")))
        && text_is_blank(version, "content")
        && text_is_blank(version, "textContent")
        && !has_items(version, "steps")
        && !has_items(version, "tail")
}

fn shown_fields(message: &Fields) -> Fields {
    let slot = slot_of(message);
    let Some(Value::Object(version)) = versions_of(message).get(slot).cloned() else {
        return message.clone();
    };

    let mut shown = message.clone();
    let mut fields = version.clone();
    fields.remove("tail");
    let attachments = fields.remove("attachments");
    shown.extend(fields);
    if role_is(message, "user") {
        match attachments
            .filter(|value| !value.is_null())
            .or_else(|| message.get("attachments").cloned())
        {
            Some(value) => shown.insert("attachments".into(), value),
            None => shown.remove("attachments"),
        };
    }
    if role_is(message, "assistant") {
        for key in REPLY_FLAGS {
            if !version.contains_key(key) {
                shown.remove(key);
            }
        }
        shown.remove("interrupted");
    }
    shown
}

/// The message as it reads on screen, with the shown version's fields in place of the newest.
pub fn shown_message(message: &Message) -> Message {
    typed(Value::Object(shown_fields(&fields_of(message))), || {
        message.clone()
    })
}

/// Carrying on a reply needs the version on screen to be the newest, since that is where it writes.
pub fn promote_shown(message: &Message) -> Message {
    let fields = fields_of(message);
    let slot = slot_of(&fields);
    let mut versions = versions_of(&fields);
    let Some(Value::Object(mut shown)) = versions.get(slot).cloned() else {
        return message.clone();
    };
    let mut own = own_version(&fields);
    own.insert("tail".into(), Value::Array(messages_of(fields.get("tail"))));
    versions[slot] = Value::Object(own);
    shown.remove("tail");
    shown.remove("attachments");

    let mut promoted = fields;
    promoted.extend(shown);
    promoted.insert("currentVersionIndex".into(), Value::from(versions.len()));
    promoted.insert("versions".into(), Value::Array(versions));
    promoted.remove("tail");
    typed(Value::Object(promoted), || message.clone())
}

const FAILED_REPLY: &str = "[This reply failed before any text was written.]";

/// What the model is shown of the conversation: the versions on screen, failures without their error text, and
/// notes added mid-turn. Indexes are kept, since compaction counts by them.
pub fn model_history(messages: &[Message]) -> Vec<Message> {
    messages
        .iter()
        .map(|original| {
            let mut message = shown_message(original);
            if message.role != "assistant" {
                return message;
            }
            for step in message.steps.iter().flatten() {
                let note = step.content.as_deref().map(trim_js).unwrap_or_default();
                if step.kind == "steer" && !note.is_empty() {
                    message.content += &format!("\n\n[The user added during this reply: {note}]");
                }
            }
            // Older failures kept the error itself in `content`, with no visible text beside it.
            if message.failed == Some(true)
                && message
                    .text_content
                    .as_deref()
                    .is_none_or(|text| trim_js(text).is_empty())
            {
                message.content = FAILED_REPLY.to_string();
            }
            message
        })
        .collect()
}

/// Puts the conversation after a message into the slot on screen, so it comes back with it.
fn stash_tail(message: &Fields, tail: Vec<Value>) -> Fields {
    let slot = slot_of(message);
    let mut versions = versions_of(message);
    let mut stashed = message.clone();
    if let Some(Value::Object(version)) = versions.get_mut(slot) {
        version.insert("tail".into(), Value::Array(tail));
        stashed.insert("versions".into(), Value::Array(versions));
    } else {
        stashed.insert("tail".into(), Value::Array(tail));
    }
    stashed
}

/// Moves the newest version into `versions` and starts a blank one in its place.
fn push_newest(message: &Fields, tail: Vec<Value>) -> Fields {
    let stashed = stash_tail(message, tail);
    let mut newest = own_version(&stashed);
    newest.insert(
        "tail".into(),
        Value::Array(messages_of(stashed.get("tail"))),
    );
    let mut versions = versions_of(&stashed);
    if !is_empty_failure(&newest) {
        versions.push(Value::Object(newest));
    }
    if versions.len() > MAX_VERSIONS {
        versions.drain(..versions.len() - MAX_VERSIONS);
    }

    let mut next = stashed;
    next.insert("currentVersionIndex".into(), Value::from(versions.len()));
    next.insert("versions".into(), Value::Array(versions));
    next.remove("tail");
    next.remove("interrupted");
    next
}

fn conversation(messages: &[Message]) -> Vec<Value> {
    messages
        .iter()
        .map(|message| Value::Object(fields_of(message)))
        .collect()
}

/// None when the edited values no longer read back as messages, so a caller never mistakes the old chat for the edit.
fn read_conversation(values: Vec<Value>) -> Option<Vec<Message>> {
    serde_json::from_value(Value::Array(values))
        .inspect_err(
            |error| tracing::warn!(target: "agent.history", %error, "a history step was dropped"),
        )
        .ok()
}

/// The conversation for a fresh reply in place of the assistant message at `index`. The old reply and everything
/// after it stay reachable from its version arrows. None when `index` is not an assistant message.
pub fn retry_at(messages: &[Message], index: usize) -> Option<Vec<Message>> {
    let values = conversation(messages);
    let fresh = retry_fields(&values, index)?;
    let mut out = values[..index].to_vec();
    out.push(Value::Object(fresh));
    read_conversation(out)
}

fn retry_fields(values: &[Value], index: usize) -> Option<Fields> {
    let target = values.get(index)?.as_object()?;
    if !role_is(target, "assistant") {
        return None;
    }
    let mut fresh = push_newest(target, values[index + 1..].to_vec());
    fresh.insert("content".into(), Value::from(""));
    fresh.insert("thinkingContent".into(), Value::Null);
    fresh.insert("textContent".into(), Value::from(""));
    fresh.remove("thoughtTime");
    fresh.insert("steps".into(), Value::Array(Vec::new()));
    fresh.insert("metrics".into(), Value::Null);
    for key in ["provider_state"].into_iter().chain(REPLY_FLAGS) {
        fresh.remove(key);
    }
    Some(fresh)
}

/// The conversation after the user rewords the message at `index`. None when it is not a user message.
pub fn edit_at(messages: &[Message], index: usize, content: &str) -> Option<Vec<Message>> {
    let values = conversation(messages);
    let target = values.get(index)?.as_object()?;
    if !role_is(target, "user") {
        return None;
    }
    let mut pushed = push_newest(target, values[index + 1..].to_vec());
    pushed.insert("content".into(), Value::from(content));
    let mut out = values[..index].to_vec();
    out.push(Value::Object(pushed));
    read_conversation(out)
}

/// Shows another version of the message at `index`, with the conversation that followed it. None when nothing
/// changes: no such message, no such slot, or the slot already on screen.
pub fn switch_at(messages: &[Message], index: usize, slot: usize) -> Option<Vec<Message>> {
    let values = conversation(messages);
    let out = switch_values(&values, index, slot)?;
    read_conversation(out)
}

fn switch_values(values: &[Value], index: usize, slot: usize) -> Option<Vec<Value>> {
    let target = values.get(index)?.as_object()?;
    let count = versions_of(target).len();
    if slot > count || slot == slot_of(target) {
        return None;
    }

    let mut next = stash_tail(target, values[index + 1..].to_vec());
    let mut versions = versions_of(&next);
    next.insert("currentVersionIndex".into(), Value::from(slot));
    let tail = if slot == count {
        messages_of(next.remove("tail").as_ref())
    } else {
        let version = versions[slot].as_object_mut()?;
        messages_of(version.remove("tail").as_ref())
    };
    next.insert("versions".into(), Value::Array(versions));

    let mut out = values[..index].to_vec();
    out.push(Value::Object(next));
    out.extend(tail);
    Some(out)
}

fn is_blank_stop(message: &Fields) -> bool {
    truthy(message.get("stopped"))
        && text_is_blank(message, "content")
        && text_is_blank(message, "textContent")
        && !has_items(message, "steps")
}

/// The chat rewound to the user message at `index`: its reply turns blank and stopped, with the old reply and what
/// followed behind its version arrows. None when that would drop a version.
pub fn rewind_cut(messages: &[Message], index: usize) -> Option<Vec<Message>> {
    if messages.get(index)?.role != "user" {
        return None;
    }
    let values = conversation(messages);
    let Some(Value::Object(reply)) = values.get(index + 1) else {
        return Some(messages.to_vec());
    };
    if !role_is(reply, "assistant") {
        return None;
    }

    // An earlier rewind left a blank reply with nothing after it: showing it again adds no duplicate version.
    let count = versions_of(reply).len();
    let blank_tail = if slot_of(reply) == count {
        values
            .get(index + 2..)
            .map(<[Value]>::to_vec)
            .unwrap_or_default()
    } else {
        messages_of(reply.get("tail"))
    };
    if is_blank_stop(reply) && blank_tail.is_empty() {
        let out = switch_values(&values, index + 1, count).unwrap_or(values);
        return read_conversation(out);
    }

    if count >= MAX_VERSIONS {
        return None;
    }
    let mut fresh = retry_fields(&values, index + 1)?;
    fresh.insert("stopped".into(), Value::Bool(true));
    let mut out = values[..=index].to_vec();
    out.push(Value::Object(fresh));
    read_conversation(out)
}

/// A new chat copied from another one, and the wording of the user message it started from, for the composer.
#[derive(Debug, Clone, PartialEq)]
pub struct Fork {
    pub session: ChatSession,
    pub draft: Option<String>,
}

/// Undo in the copy would revert the parent chat's rows, so copied steps, nested ones too, lose their checkpoint.
fn without_checkpoints(steps: &[Value]) -> Vec<Value> {
    steps
        .iter()
        .map(|step| {
            let Value::Object(step) = step else {
                return step.clone();
            };
            let mut step = step.clone();
            step.remove("checkpointId");
            if let Some(Value::Object(subagent)) = step.get_mut("subagent")
                && let Some(Value::Array(inner)) = subagent.get("steps")
            {
                let inner = without_checkpoints(inner);
                subagent.insert("steps".into(), Value::Array(inner));
            }
            Value::Object(step)
        })
        .collect()
}

/// A new chat holding the conversation as shown up to `index`, branches flattened. A fork from a user message ends
/// before it and hands its wording back as a draft. None when nothing would remain.
pub fn fork_at(
    session: &ChatSession,
    index: usize,
    id: &str,
    title: &str,
    now: f64,
    new_id: &mut dyn FnMut() -> String,
) -> Option<Fork> {
    let target = fields_of(session.messages.get(index)?);
    if truthy(target.get("notice")) {
        return None;
    }
    let is_user = role_is(&target, "user");
    let end = if is_user { index } else { index + 1 };
    if end == 0 {
        return None;
    }

    let kept = &session.messages[..end];
    let copied: Vec<Value> = kept
        .iter()
        .map(|message| {
            let mut shown = shown_fields(&fields_of(message));
            // A provider thread id belongs to one chat on the server, so the copy starts without it.
            for key in ["versions", "currentVersionIndex", "tail", "provider_state"] {
                shown.remove(key);
            }
            shown.insert("id".into(), Value::from(new_id()));
            if let Some(Value::Array(steps)) = shown.get("steps") {
                let steps = without_checkpoints(steps);
                shown.insert("steps".into(), Value::Array(steps));
            }
            Value::Object(shown)
        })
        .collect();

    // A summary written on another branch no longer describes the flattened conversation.
    let branched = kept.iter().any(|message| {
        message
            .versions
            .as_ref()
            .is_some_and(|list| !list.is_empty())
    });
    let compaction = session
        .compaction
        .clone()
        .filter(|state| !branched && state.through_index <= copied.len());

    let source = fields_of(session);
    let mut forked = Fields::new();
    forked.insert("id".into(), Value::from(id));
    forked.insert("title".into(), Value::from(title));
    forked.insert("messages".into(), Value::Array(copied));
    forked.insert("updatedAt".into(), Value::from(now));
    forked.insert("isGenerating".into(), Value::Bool(false));
    for key in ["workspaceId", "generation"] {
        if truthy(source.get(key)) {
            forked.insert(key.into(), source[key].clone());
        }
    }
    if let Some(state) = compaction {
        forked.insert("compaction".into(), Value::Object(fields_of(&state)));
    }

    let session = typed(Value::Object(forked), ChatSession::default);
    let draft = is_user.then(|| {
        let shown = shown_fields(&target);
        shown
            .get("content")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string()
    });
    Some(Fork { session, draft })
}
