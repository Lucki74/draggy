//! Which calls of one reply may run side by side: a port of `src/agent/parallelCalls.ts`.

use serde_json::Value;

use crate::permissions::ToolAnnotations;
use crate::subagent::RUN_SUBAGENT;

/// Most calls of one reply that run at the same moment. A model that asks for more is queued behind these, not
/// refused.
pub const MAX_PARALLEL_TOOLS: usize = 16;

/// Read-only tools that still share state or the screen, so two of them in one reply keep the order the model wrote
/// them in.
const ORDERED_TOOLS: [&str; 4] = ["update_plan", "ask_user", "use_skill", "view_image"];

/// Whether a call may run beside its neighbours. Only tools that change nothing qualify, and a missing annotation reads
/// as "not safe". The embedded browser is one page with one cursor, so its tools never overlap.
pub fn runs_in_parallel(name: &str, annotations: ToolAnnotations, group: Option<&str>) -> bool {
    if ORDERED_TOOLS.contains(&name) || group == Some("browser") || annotations.executes {
        return false;
    }
    annotations.read_only
}

/// What a call may overlap: only neighbours in the same lane go out together.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Lane {
    Read,
    /// Child agents that only read. One that may edit has no lane.
    Subagent,
}

/// The lane a call runs in, or None for one that runs on its own. A child that may edit is a write: with a lane, one
/// written after it could overtake it while its hook or approval is pending.
pub fn call_lane(
    name: &str,
    annotations: ToolAnnotations,
    group: Option<&str>,
    args: &Value,
) -> Option<Lane> {
    if name == RUN_SUBAGENT {
        let edits = match args.get("allow_edits") {
            Some(Value::Bool(flag)) => *flag,
            Some(Value::String(text)) => text == "true",
            _ => false,
        };
        return (!edits).then_some(Lane::Subagent);
    }
    runs_in_parallel(name, annotations, group).then_some(Lane::Read)
}

/// A stretch of a reply's calls, by index: a run of calls in one lane that go out together, or one call that waits
/// for everything before it and holds back everything after it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CallGroup {
    Parallel(Vec<usize>),
    Serial(usize),
}

/// Splits calls into groups in the order they were written, so a write is never reordered past a read.
pub fn partition_calls<T>(calls: &[T], lane_of: impl Fn(&T) -> Option<Lane>) -> Vec<CallGroup> {
    let mut groups = Vec::new();
    let mut previous = None;
    for (index, call) in calls.iter().enumerate() {
        let lane = lane_of(call);
        match groups.last_mut() {
            _ if lane.is_none() => groups.push(CallGroup::Serial(index)),
            Some(CallGroup::Parallel(run)) if lane == previous => run.push(index),
            _ => groups.push(CallGroup::Parallel(vec![index])),
        }
        previous = lane;
    }
    groups
}
