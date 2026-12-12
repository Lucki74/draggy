//! Version history: `turnHistory` cases through `draggy_agent::turn_history`. Null fields are left out on both
//! sides, since a typed message writes null as absent.

use draggy_agent::task_manager::{ChatSession, Message};
use draggy_agent::turn_history::{
    edit_at, fork_at, retry_at, rewind_cut, shown_message, shown_slot, switch_at,
};
use serde_json::{Value, json};

fn without_nulls(value: Value) -> Value {
    match value {
        Value::Object(fields) => Value::Object(
            fields
                .into_iter()
                .filter(|(_, item)| !item.is_null())
                .map(|(key, item)| (key, without_nulls(item)))
                .collect(),
        ),
        Value::Array(items) => Value::Array(items.into_iter().map(without_nulls).collect()),
        other => other,
    }
}

fn written<T: serde::Serialize>(value: &T) -> Value {
    without_nulls(serde_json::to_value(value).unwrap_or_default())
}

pub fn drive(input: &Value) -> Value {
    let messages: Vec<Message> =
        serde_json::from_value(input["messages"].clone()).unwrap_or_default();
    let index = input["index"].as_u64().unwrap_or(0) as usize;
    match input["op"].as_str().unwrap_or_default() {
        "shownSlot" => json!(messages.iter().map(shown_slot).collect::<Vec<_>>()),
        "shownMessage" => written(&messages.iter().map(shown_message).collect::<Vec<_>>()),
        "retryAt" => written(&retry_at(&messages, index)),
        "editAt" => written(&edit_at(
            &messages,
            index,
            input["content"].as_str().unwrap_or_default(),
        )),
        "switchAt" => {
            let slot = input["slot"].as_u64().unwrap_or(0) as usize;
            let out = switch_at(&messages, index, slot);
            json!({
                "changed": out.is_some(),
                "messages": written(&out.unwrap_or(messages)),
            })
        }
        "rewindCut" => written(&rewind_cut(&messages, index)),
        "forkAt" => {
            let session: ChatSession = serde_json::from_value(input["session"].clone())
                .unwrap_or_else(|error| panic!("bad session: {error}"));
            let mut next = 0;
            let mut ids = || {
                next += 1;
                format!("copy-{next}")
            };
            let Some(fork) = fork_at(&session, index, "fork", "Fork title", 0.0, &mut ids) else {
                return Value::Null;
            };
            // The session's typed flags are always written; the copy names only those the reference sets.
            let mut copied = written(&fork.session);
            if let Value::Object(fields) = &mut copied {
                fields.remove("updatedAt");
                fields.remove("isOutOfContext");
            }
            without_nulls(json!({"session": copied, "draft": fork.draft}))
        }
        other => panic!("no history case for {other}"),
    }
}
