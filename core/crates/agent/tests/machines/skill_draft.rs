use std::collections::BTreeMap;

use draggy_agent::resume::SearchStep;
use draggy_agent::skill_draft::{
    OfferInput, SKILL_DRAFT_MIN_TOOL_CALLS, SKILL_NAME_MAX, build_draft_source, draft_messages,
    last_ask, parse_skill_draft, should_offer_skill_draft, slugify, tool_sequence,
    total_tool_calls,
};
use draggy_agent::task_manager::Message;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};

fn typed<T: DeserializeOwned>(value: &Value, field: &str) -> T {
    serde_json::from_value(value.clone()).unwrap_or_else(|error| panic!("bad {field}: {error}"))
}

fn text<'a>(input: &'a Value, field: &str) -> &'a str {
    input[field]
        .as_str()
        .unwrap_or_else(|| panic!("{field} is not text"))
}

fn flag(value: &Value, field: &str) -> bool {
    value[field].as_bool().unwrap_or_default()
}

pub fn drive(input: &Value) -> Value {
    let steps: Option<Vec<SearchStep>> = typed(&input["steps"], "steps");
    let messages = || -> Vec<Message> { typed(&input["messages"], "messages") };
    match text(input, "op") {
        "constants" => json!({
            "SKILL_DRAFT_MIN_TOOL_CALLS": SKILL_DRAFT_MIN_TOOL_CALLS,
            "SKILL_NAME_MAX": SKILL_NAME_MAX,
        }),
        "totalToolCalls" => {
            let calls: Option<BTreeMap<String, u32>> = typed(&input["toolCalls"], "toolCalls");
            json!(total_tool_calls(calls.as_ref()))
        }
        "shouldOfferSkillDraft" => {
            let offer = &input["offer"];
            let calls: Option<BTreeMap<String, u32>> = typed(&offer["toolCalls"], "toolCalls");
            json!(should_offer_skill_draft(&OfferInput {
                skill_suggestions: offer["settings"]["skillSuggestions"].as_bool(),
                code_mode: flag(offer, "codeMode"),
                aborted: flag(offer, "aborted"),
                failed: flag(offer, "failed"),
                tool_calls: calls.as_ref(),
            }))
        }
        "lastAsk" => json!(last_ask(&messages())),
        "toolSequence" => json!(tool_sequence(steps.as_deref())),
        "buildDraftSource" => json!(build_draft_source(
            text(input, "chatId"),
            text(input, "model"),
            &messages(),
            steps.as_deref()
        )),
        "draftMessages" => json!(draft_messages(&typed(&input["source"], "source"))),
        "slugify" => json!(slugify(text(input, "text"))),
        "parseSkillDraft" => json!(parse_skill_draft(text(input, "raw"))),
        other => panic!("no skill draft case for {other}"),
    }
}
