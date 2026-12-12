//! A conversation as it should look when the app opens again: port of `settleSession` (`app/src/storage.ts`). Nothing
//! can be running yet, so a turn, prompt, picture or child run cut short by quitting would otherwise spin forever.
//! The reference spreads object keys, so each step works on the JSON form to keep every other field.

use serde_json::{Map, Value};

use crate::js::trim_js;
use crate::task_manager::ChatSession;
use crate::turn_history::truthy;

type Fields = Map<String, Value>;

const UNFINISHED_IMAGE: [&str; 3] = ["loading-model", "queued", "generating"];

/// A chat as it should look when it is opened again: not generating, and every reply, version and stashed
/// conversation behind them settled. The last reply, if it was cut short, says so and can be carried on.
pub fn settle_session(session: ChatSession) -> ChatSession {
    let Ok(Value::Object(mut fields)) = serde_json::to_value(&session) else {
        return session;
    };
    let messages = items(fields.get("messages"));
    let last = messages.len().checked_sub(1);
    let settled = messages
        .iter()
        .enumerate()
        .map(|(index, message)| {
            let settled = settle_message(message);
            if Some(index) == last {
                let waiting = items(message.get("steps")).iter().any(is_open_prompt);
                mark_interrupted(settled, waiting)
            } else {
                settled
            }
        })
        .collect();
    fields.insert("messages".into(), Value::Array(settled));
    fields.insert("isGenerating".into(), Value::Bool(false));
    serde_json::from_value(Value::Object(fields)).unwrap_or_else(|error| {
        tracing::warn!(target: "agent.settle", %error, "a chat was kept as it was saved");
        session
    })
}

fn items(value: Option<&Value>) -> Vec<Value> {
    value.and_then(Value::as_array).cloned().unwrap_or_default()
}

fn object(value: &Value) -> Fields {
    value.as_object().cloned().unwrap_or_default()
}

fn is_complete(step: &Value) -> bool {
    truthy(step.get("isComplete"))
}

fn is_open_prompt(step: &Value) -> bool {
    (truthy(step.get("approval")) && !truthy(step.get("answer")))
        || (truthy(step.get("question")) && !truthy(step.get("reply")))
}

/// The run a prompt waited on ended with the app, so it is closed the way Stop closes it: the call refused, the
/// question skipped.
fn close_prompt(step: &Value) -> Value {
    let mut closed = object(step);
    closed.insert("isComplete".into(), Value::Bool(true));
    if truthy(step.get("approval")) {
        closed.insert("answer".into(), Value::from("no"));
    } else {
        closed.insert("reply".into(), Value::from("cancelled"));
    }
    Value::Object(closed)
}

fn completed(step: &Value) -> Value {
    if is_complete(step) {
        return step.clone();
    }
    let mut done = object(step);
    done.insert("isComplete".into(), Value::Bool(true));
    Value::Object(done)
}

fn is_unfinished_image(step: &Value) -> bool {
    truthy(step.get("image"))
        && step["image"]["status"]
            .as_str()
            .is_some_and(|status| UNFINISHED_IMAGE.contains(&status))
}

/// A child counts as unfinished when it is running, queued, or still holds an open step such as a pending approval.
fn is_unfinished_subagent(step: &Value) -> bool {
    let Some(child) = step.get("subagent").filter(|child| truthy(Some(child))) else {
        return false;
    };
    let status = child["status"].as_str();
    step["type"] == "subagent"
        && (matches!(status, Some("running" | "queued"))
            || !is_complete(step)
            || items(child.get("steps"))
                .iter()
                .any(|inner| !is_complete(inner) || is_open_prompt(inner)))
}

/// A child run still going at quit reads as stopped, and its own unfinished steps are closed with it.
fn settle_subagent(step: &Value) -> Value {
    let mut child = object(&step["subagent"]);
    let nested: Vec<Value> = items(child.get("steps"))
        .iter()
        .map(|inner| {
            if is_open_prompt(inner) {
                close_prompt(inner)
            } else {
                completed(inner)
            }
        })
        .collect();
    child.insert("status".into(), Value::from("stopped"));
    child.insert("steps".into(), Value::Array(nested));
    let mut settled = object(step);
    settled.insert("isComplete".into(), Value::Bool(true));
    settled.insert("subagent".into(), Value::Object(child));
    Value::Object(settled)
}

fn settle_step(step: &Value) -> Value {
    if is_unfinished_image(step) {
        let mut settled = object(step);
        let mut image = object(&step["image"]);
        image.insert("status".into(), Value::from("cancelled"));
        image.remove("queuePosition");
        settled.insert("isComplete".into(), Value::Bool(true));
        settled.insert("image".into(), Value::Object(image));
        return Value::Object(settled);
    }
    if is_open_prompt(step) {
        return close_prompt(step);
    }
    if is_unfinished_subagent(step) {
        return settle_subagent(step);
    }
    step.clone()
}

/// The steps of a message or version. A call that was still being written never ran, so it is not kept.
fn settle_steps(holder: &mut Fields) {
    let Some(Value::Array(steps)) = holder.get("steps") else {
        return;
    };
    let writing = steps
        .iter()
        .any(|step| step["type"] == "tool_call" || truthy(step.get("liveArgs")));
    let settled: Vec<Value> = steps
        .iter()
        .filter(|step| !writing || step["type"] != "tool_call")
        .map(settle_step)
        .collect();
    holder.insert("steps".into(), Value::Array(settled));
}

/// The conversation stashed behind a message or version, which a version switch puts back on screen.
fn settle_tail(holder: &mut Fields) {
    if let Some(Value::Array(tail)) = holder.get("tail") {
        let settled = tail.iter().map(settle_message).collect();
        holder.insert("tail".into(), Value::Array(settled));
    }
}

/// A message, its versions, and every conversation stashed behind them. A fold still running is dropped.
fn settle_message(message: &Value) -> Value {
    let mut fields = object(message);
    settle_steps(&mut fields);
    settle_tail(&mut fields);
    if let Some(Value::Array(versions)) = fields.get("versions") {
        let settled = versions
            .iter()
            .map(|version| {
                let mut version = object(version);
                settle_steps(&mut version);
                settle_tail(&mut version);
                Value::Object(version)
            })
            .collect();
        fields.insert("versions".into(), Value::Array(settled));
    }
    if fields
        .get("fold")
        .is_some_and(|fold| fold["status"] == "running")
    {
        fields.remove("fold");
    }
    Value::Object(fields)
}

fn text_is_blank(fields: &Fields, key: &str) -> bool {
    fields
        .get(key)
        .and_then(Value::as_str)
        .is_none_or(|text| trim_js(text).is_empty())
}

/// A reply still spinning, waiting on a prompt, or still blank when the app closed was cut short; it says so and can
/// be carried on.
fn mark_interrupted(message: Value, waiting: bool) -> Value {
    let mut fields = object(&message);
    let settled = fields.get("role").and_then(Value::as_str) != Some("assistant")
        || ["failed", "stopped", "interrupted"]
            .iter()
            .any(|flag| truthy(fields.get(*flag)));
    if settled {
        return message;
    }
    let steps = fields.get("steps").and_then(Value::as_array).cloned();
    let spinning = waiting || steps.iter().flatten().any(|step| !is_complete(step));
    let blank = text_is_blank(&fields, "content")
        && text_is_blank(&fields, "textContent")
        && steps.as_ref().is_none_or(Vec::is_empty);
    if !spinning && !blank {
        return message;
    }
    fields.insert("interrupted".into(), Value::Bool(true));
    if let Some(steps) = steps {
        fields.insert(
            "steps".into(),
            Value::Array(steps.iter().map(completed).collect()),
        );
    }
    Value::Object(fields)
}
