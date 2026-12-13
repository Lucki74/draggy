use std::cell::Cell;
use std::collections::{BTreeSet, HashMap, VecDeque};

use draggy_agent::hook_runner::{HookRunner, HookSet, hook_notice_text};
use draggy_agent::hooks::{HookDecision, HookEvent, UnansweredCause, decide_from_exit};
use serde_json::{Value, json};

/// What the app's runner makes of one `hooks:run` reply, as `runOne` in `hookRunner.ts` does.
fn decision_of(event: HookEvent, reply: &Value) -> HookDecision {
    if let Some(error) = reply["error"].as_str() {
        return HookDecision::Unanswered {
            cause: UnansweredCause::CannotStart,
            message: error.to_owned(),
        };
    }
    let exit = reply["exitCode"].as_i64().map(|code| code as i32);
    let text = |field: &str| reply[field].as_str().unwrap_or_default().to_owned();
    decide_from_exit(event, exit, &text("stdout"), &text("stderr"), reply["timedOut"] == true)
}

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
        let round = runner.run(event, tool, &|| aborted.get(), &mut |entry| {
            ran.push(entry.command.clone());
            let reply = replies
                .get_mut(&entry.command)
                .and_then(VecDeque::pop_front)
                .unwrap_or_else(|| json!({ "success": true, "exitCode": 0, "stdout": "", "stderr": "" }));
            decision_of(event, &reply)
        });
        let notices: Vec<String> = round
            .notices
            .iter()
            .filter(|noticed| match &noticed.once_key {
                Some(key) => shown.insert(key.clone()),
                None => true,
            })
            .map(|noticed| hook_notice_text(&noticed.notice, &text))
            .collect();
        results.push(json!({ "decision": round.decision, "ran": ran, "notices": notices }));
    }
    json!({ "calls": results })
}
