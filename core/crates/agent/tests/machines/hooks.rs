use draggy_agent::hooks::{
    BLOCKING_EXIT_CODE, DEFAULT_HOOK_TIMEOUT, HOOK_EVENTS, HOOK_PAYLOAD_STRING_LIMIT,
    HOOKS_NOT_AN_OBJECT, HookEntry, HookEvent, MAX_HOOK_TIMEOUT, MAX_STOP_CONTINUES, NOT_AN_OBJECT,
    build_hook_payload, can_continue_stop, clamp_timeout, decide_from_exit,
    describe_command_for_log, hook_matches_tool, hooks_for, is_project_hooks_trusted,
    parse_hooks_config, sanitize_hook_entries,
};
use serde::de::DeserializeOwned;
use serde_json::{Value, json};

/// Long text without a long fixture: `{ "$text": ["head", ["x", 200000]] }` joins its pieces, repeating each pair.
/// The TypeScript driver expands the same form.
pub fn expand_text(value: &Value) -> Value {
    match value {
        Value::Array(items) => Value::Array(items.iter().map(expand_text).collect()),
        Value::Object(map) => match map.get("$text").and_then(Value::as_array) {
            Some(pieces) => Value::String(pieces.iter().map(piece_text).collect()),
            None => Value::Object(
                map.iter()
                    .map(|(key, item)| (key.clone(), expand_text(item)))
                    .collect(),
            ),
        },
        other => other.clone(),
    }
}

fn piece_text(piece: &Value) -> String {
    match piece {
        Value::String(text) => text.clone(),
        _ => {
            let times = piece[1].as_u64().unwrap_or_default() as usize;
            piece[0].as_str().unwrap_or_default().repeat(times)
        }
    }
}

fn typed<T: DeserializeOwned>(value: &Value, field: &str) -> T {
    serde_json::from_value(value.clone()).unwrap_or_else(|error| panic!("bad {field}: {error}"))
}

fn event(input: &Value) -> HookEvent {
    typed(&input["event"], "event")
}

fn text<'a>(input: &'a Value, field: &str) -> &'a str {
    input[field]
        .as_str()
        .unwrap_or_else(|| panic!("{field} is not text"))
}

pub fn drive(raw: &Value) -> Value {
    let input = &expand_text(raw);
    match text(input, "op") {
        "constants" => json!({
            "HOOK_EVENTS": HOOK_EVENTS,
            "DEFAULT_HOOK_TIMEOUT": DEFAULT_HOOK_TIMEOUT,
            "MAX_HOOK_TIMEOUT": MAX_HOOK_TIMEOUT,
            "BLOCKING_EXIT_CODE": BLOCKING_EXIT_CODE,
            "MAX_STOP_CONTINUES": MAX_STOP_CONTINUES,
            "NOT_AN_OBJECT": NOT_AN_OBJECT,
            "HOOKS_NOT_AN_OBJECT": HOOKS_NOT_AN_OBJECT,
            "HOOK_PAYLOAD_STRING_LIMIT": HOOK_PAYLOAD_STRING_LIMIT,
        }),
        "parseHooksConfig" => json!(parse_hooks_config(&input["raw"])),
        "sanitizeHookEntries" => json!(sanitize_hook_entries(&input["list"])),
        "clampTimeout" => json!(clamp_timeout(input["seconds"].as_f64().unwrap_or(f64::NAN))),
        "hookMatchesTool" => {
            let entry: HookEntry = typed(&input["entry"], "entry");
            json!(hook_matches_tool(&entry, text(input, "toolName")))
        }
        "hooksFor" => {
            let hooks: Vec<HookEntry> = typed(&input["hooks"], "hooks");
            json!(hooks_for(&hooks, event(input), input["toolName"].as_str()))
        }
        "buildHookPayload" => json!(build_hook_payload(
            event(input),
            typed(&input["context"], "context")
        )),
        "decideFromExit" => json!(decide_from_exit(
            event(input),
            input["exitCode"].as_i64().map(|code| code as i32),
            text(input, "stdout"),
            text(input, "stderr"),
            input["timedOut"].as_bool().unwrap_or(false)
        )),
        "canContinueStop" => json!(can_continue_stop(
            input["continuesSoFar"].as_u64().unwrap_or_default() as u32
        )),
        "isProjectHooksTrusted" => json!(is_project_hooks_trusted(
            input["trusted"].as_str(),
            text(input, "digest")
        )),
        "describeCommandForLog" => json!(describe_command_for_log(text(input, "command"))),
        other => panic!("no hooks case for {other}"),
    }
}
