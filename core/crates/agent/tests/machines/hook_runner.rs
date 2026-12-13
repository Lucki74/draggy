use std::cell::Cell;
use std::collections::{BTreeSet, HashMap, VecDeque};

use draggy_agent::hook_runner::{HookRunner, HookSet, decide_from_run, hook_notice_text};
use draggy_agent::hooks::HookEvent;
use serde_json::{Value, json};

/// One turn's hook calls, with each hook's reply scripted by its command. A once-per-chat line shows the first time.
pub fn drive(input: &Value) -> Value {
    let set: HookSet = serde_json::from_value(input["set"].clone()).expect("set");
    let mut replies: HashMap<String, VecDeque<Value>> =
        serde_json::from_value(input["replies"].clone()).unwrap_or_default();
    let strings: HashMap<String, String> =
        serde_json::from_value(input["strings"].clone()).unwrap_or_default();
    let text = |key: &str| strings.get(key).cloned().unwrap_or_else(|| key.to_owned());
    let mut runner = HookRunner::new(set);
    let mut shown: BTreeSet<String> = BTreeSet::new();
    let mut results = Vec::new();
    for call in input["calls"].as_array().expect("calls") {
        let event: HookEvent = serde_json::from_value(call["event"].clone()).expect("event");
        let aborted = Cell::new(call["aborted"] == true);
        let tool = matches!(event, HookEvent::PreToolUse | HookEvent::PostToolUse)
            .then(|| call["tool"].as_str().unwrap_or_default());
        let mut ran: Vec<String> = Vec::new();
        let mut notices: Vec<String> = Vec::new();
        let decision = runner.run(
            event,
            tool,
            &|| aborted.get(),
            &mut |entry| {
                ran.push(entry.command.clone());
                let reply = replies
                    .get_mut(&entry.command)
                    .and_then(VecDeque::pop_front)
                    .unwrap_or_else(
                        || json!({ "success": true, "exitCode": 0, "stdout": "", "stderr": "" }),
                    );
                decide_from_run(event, &reply)
            },
            &mut |noticed| {
                let new = match &noticed.once_key {
                    Some(key) => shown.insert(key.clone()),
                    None => true,
                };
                if new {
                    notices.push(hook_notice_text(&noticed.notice, &text));
                }
            },
        );
        results.push(json!({ "decision": decision, "ran": ran, "notices": notices }));
    }
    json!({ "calls": results })
}
