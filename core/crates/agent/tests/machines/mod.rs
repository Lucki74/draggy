//! Runners for the pure decision modules: auto memory, budget, hooks and their runner, skill drafts and version history. Each takes a
//! case's input and returns the value the TypeScript driver in `src/__tests__/fixtures/machineDrivers.ts` returns.

mod auto_memory;
mod budget;
mod hook_runner;
mod hooks;
mod skill_draft;
mod turn_history;

use serde_json::Value;

pub fn drive(area: &str, input: &Value) -> Value {
    match area {
        "autoMemory" => auto_memory::drive(input),
        "budgetGuard" => budget::drive(input),
        "hooks" => hooks::drive(input),
        "hookRunner" => hook_runner::drive(input),
        "skillDraft" => skill_draft::drive(input),
        "turnHistory" => turn_history::drive(input),
        other => panic!("no runner for {other}"),
    }
}
