//! `stoppedReply.ts`: a reply the user stopped, how it is kept and what the model is told about it on later turns.

use std::collections::BTreeSet;

use serde_json::Value;

use crate::compaction::utf16_prefix;
use crate::js::{is_js_space, trim_js, utf16_len};
use crate::resume::SearchStep;
use crate::task_manager::Message;

const LABEL_CHARS: usize = 120;

/// Steps that are not a call, so a stop leaves none of them unfinished.
fn is_call(step: &SearchStep) -> bool {
    !matches!(
        step.kind.as_str(),
        "thinking" | "text" | "loading" | "tool_call" | "steer"
    )
}

fn is_done(step: &SearchStep) -> bool {
    step.is_complete == Some(true)
}

/// The steps of a stopped turn: nothing spins on, and a call the stop cut off says so.
fn settle_stopped(steps: Vec<SearchStep>, unfinished: &BTreeSet<String>) -> Vec<SearchStep> {
    steps
        .into_iter()
        .filter(|step| {
            is_done(step) || !matches!(step.kind.as_str(), "loading" | "text" | "tool_call")
        })
        .map(|mut step| {
            let known = step.id.as_ref().is_some_and(|id| unfinished.contains(id));
            if known || (!is_done(&step) && is_call(&step)) {
                step.unfinished = Some(true);
            }
            step.is_complete = Some(true);
            step
        })
        .collect()
}

/// The reply as it stood on screen at the stop. Its streaming text is still a step then, and a message sent at once is
/// answered before the stopped turn can write that text itself.
pub fn stop_reply(message: &mut Message) {
    message.stopped = Some(true);
    let Some(steps) = message.steps.take() else {
        return;
    };
    let streaming = steps
        .iter()
        .find(|step| step.kind == "text" && !is_done(step))
        .and_then(|step| step.content.clone())
        .filter(|text| !text.is_empty());
    if let Some(text) = streaming {
        let before = message.text_content.as_deref().unwrap_or_default();
        message
            .content
            .push_str(text.strip_prefix(before).unwrap_or(&text));
        message.text_content = Some(text);
    }
    message.steps = Some(settle_stopped(steps, &BTreeSet::new()));
}

/// The steps a stopped turn still writes while it unwinds: how its calls ended, never more words.
pub fn late_steps(message: &Message, steps: Vec<SearchStep>) -> Vec<SearchStep> {
    let unfinished = message
        .steps
        .iter()
        .flatten()
        .filter(|step| step.unfinished == Some(true))
        .filter_map(|step| step.id.clone())
        .collect();
    settle_stopped(steps, &unfinished)
}

fn call_name(step: &SearchStep) -> String {
    let (tool, label) = match &step.approval {
        Some(approval) => (
            approval.tool.as_str(),
            approval.target.as_deref().unwrap_or_default(),
        ),
        None => (
            step.extra
                .get("tool")
                .and_then(Value::as_str)
                .unwrap_or_default(),
            step.content.as_deref().unwrap_or_default(),
        ),
    };
    let plain = label.replace("**", "");
    let label = plain
        .split(is_js_space)
        .filter(|word| !word.is_empty())
        .collect::<Vec<_>>()
        .join(" ");
    let short = if utf16_len(&label) > LABEL_CHARS {
        format!("{}\u{2026}", utf16_prefix(&label, LABEL_CHARS))
    } else {
        label
    };
    match (tool.is_empty(), short.is_empty()) {
        (false, false) => format!("{tool} ({short})"),
        (false, true) => tool.to_string(),
        _ => short,
    }
}

/// Said right after the words of a stopped reply: where it was cut off, and which calls never finished.
pub fn stopped_reply_note(message: &Message) -> String {
    let steps = message.steps.as_deref().unwrap_or_default();
    let place = if !trim_js(&message.content).is_empty() {
        "here. They saw nothing after this point."
    } else if steps.last().is_some_and(|step| step.kind == "thinking") {
        "while you were thinking, before you had written any of it."
    } else {
        "before you had written any of it."
    };
    let mut calls: Vec<String> = Vec::new();
    for step in steps.iter().filter(|step| step.unfinished == Some(true)) {
        let name = call_name(step);
        if !name.is_empty() && !calls.contains(&name) {
            calls.push(name);
        }
    }
    let open = if calls.is_empty() {
        String::new()
    } else {
        format!(" Not finished when it stopped: {}.", calls.join("; "))
    };
    format!("[The user stopped this reply {place}{open} Do not continue it unless they ask.]")
}
