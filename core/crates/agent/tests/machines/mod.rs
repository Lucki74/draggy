//! Runners for the pure decision modules: budget, hooks, lint checks, skill drafts and version history. Each takes a
//! case's input and returns the value the TypeScript driver in `src/__tests__/fixtures/machineDrivers.ts` returns.

mod budget;
mod hooks;
mod lint;
mod skill_draft;
mod turn_history;

use serde_json::Value;

pub fn drive(area: &str, input: &Value) -> Value {
    match area {
        "budgetGuard" => budget::drive(input),
        "hooks" => hooks::drive(input),
        "lintLoop" => lint::drive(input),
        "skillDraft" => skill_draft::drive(input),
        "turnHistory" => turn_history::drive(input),
        other => panic!("no runner for {other}"),
    }
}
