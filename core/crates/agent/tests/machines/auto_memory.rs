use draggy_agent::auto_memory::{
    AutoMemoryOptions, GROUP_BUDGET_CHARS, MAX_BODY_CHARS, MAX_MEMORIES_PER_SCOPE,
    MAX_PROMPT_CHARS, MAX_TITLE_CHARS, MAX_TOPIC_CHARS, MAX_TOPICS, Memory, MemoryChange,
    MemoryRefusal, MemoryScope, USER_MEMORY_DB_KEY, apply_change, clean_memory, clean_topic,
    from_legacy_notes, group_by_topic, next_id, project_memory_db_key, render_auto_memory,
    render_memory_list,
};
use serde::de::DeserializeOwned;
use serde_json::{Map, Value, json};

use super::hooks::expand_text;

const REFUSALS: [MemoryRefusal; 8] = [
    MemoryRefusal::MemoryEmpty,
    MemoryRefusal::MemoryTitleLong,
    MemoryRefusal::MemoryBodyLong,
    MemoryRefusal::MemorySecret,
    MemoryRefusal::MemoryTopicBad,
    MemoryRefusal::MemoryTopicsFull,
    MemoryRefusal::MemoryScopeFull,
    MemoryRefusal::MemoryNotFound,
];

fn typed<T: DeserializeOwned>(value: &Value, field: &str) -> T {
    serde_json::from_value(value.clone()).unwrap_or_else(|error| panic!("bad {field}: {error}"))
}

fn text<'a>(input: &'a Value, field: &str) -> &'a str {
    input[field]
        .as_str()
        .unwrap_or_else(|| panic!("{field} is not text"))
}

/// A memory list, or `{ "count": n }` for pages m1..mn updated at 1..n, as the TypeScript driver reads it.
fn memory_list(value: &Value) -> Vec<Memory> {
    match value.get("count").and_then(Value::as_u64) {
        Some(count) => (1..=count)
            .map(|index| Memory {
                id: format!("m{index}"),
                title: format!("Note {index}"),
                body: format!("Body {index}"),
                updated: index as i64,
                topic: None,
                extra: serde_json::Map::new(),
            })
            .collect(),
        None if value.is_null() => Vec::new(),
        None => typed(value, "memories"),
    }
}

fn refusal_key(refusal: MemoryRefusal) -> Value {
    serde_json::to_value(refusal).expect("a refusal serialises")
}

pub fn drive(raw: &Value) -> Value {
    let input = &expand_text(raw);
    match text(input, "op") {
        "constants" => {
            let refusals: Map<String, Value> = REFUSALS
                .into_iter()
                .map(|refusal| {
                    let key = refusal_key(refusal).as_str().unwrap_or_default().to_owned();
                    (key, Value::String(refusal.message()))
                })
                .collect();
            json!({
                "USER_MEMORY_DB_KEY": USER_MEMORY_DB_KEY,
                "projectKey": project_memory_db_key(text(input, "workspaceId")),
                "MAX_TITLE_CHARS": MAX_TITLE_CHARS,
                "MAX_BODY_CHARS": MAX_BODY_CHARS,
                "MAX_TOPIC_CHARS": MAX_TOPIC_CHARS,
                "MAX_TOPICS": MAX_TOPICS,
                "MAX_MEMORIES_PER_SCOPE": MAX_MEMORIES_PER_SCOPE,
                "GROUP_BUDGET_CHARS": GROUP_BUDGET_CHARS,
                "MAX_PROMPT_CHARS": MAX_PROMPT_CHARS,
                "REFUSALS": refusals,
            })
        }
        "nextId" => json!(next_id(&memory_list(&input["memories"]))),
        "cleanTopic" => match clean_topic(input["topic"].as_str()) {
            Ok(Some(topic)) => json!({ "topic": topic }),
            Ok(None) => json!({}),
            Err(refusal) => json!({ "refusal": refusal_key(refusal) }),
        },
        "cleanMemory" => match clean_memory(text(input, "title"), text(input, "body")) {
            Ok((title, body)) => json!({ "title": title, "body": body }),
            Err(refusal) => json!({ "title": "", "body": "", "refusal": refusal_key(refusal) }),
        },
        "applyChange" => {
            let change: MemoryChange = typed(&input["change"], "change");
            let scope: MemoryScope = typed(&input["scope"], "scope");
            let now = input["now"].as_i64().expect("now is a whole number");
            match apply_change(&memory_list(&input["memories"]), &change, scope, now) {
                Ok(memories) => json!({ "memories": memories }),
                Err(refusal) => json!({ "refusal": refusal_key(refusal), "unchanged": true }),
            }
        }
        "groupByTopic" => json!(group_by_topic(&memory_list(&input["memories"]))),
        "renderAutoMemory" => {
            let options: AutoMemoryOptions = typed(&input["options"], "options");
            json!(render_auto_memory(
                &memory_list(&input["user"]),
                &memory_list(&input["project"]),
                options
            ))
        }
        "renderMemoryList" => json!(render_memory_list(&memory_list(&input["memories"]))),
        "fromLegacyNotes" => json!(from_legacy_notes(text(input, "text"))),
        other => panic!("no auto memory case for {other}"),
    }
}
