//! Which calls of one reply may run side by side: a port of `src/agent/parallelCalls.ts`.

use crate::permissions::ToolAnnotations;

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

/// A stretch of a reply's calls, by index: a run of parallel-safe calls that go out together, or one call that waits
/// for everything before it and holds back everything after it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CallGroup {
    Parallel(Vec<usize>),
    Serial(usize),
}

/// Splits calls into groups in the order they were written, so a write is never reordered past a read.
pub fn partition_calls<T>(calls: &[T], is_parallel: impl Fn(&T) -> bool) -> Vec<CallGroup> {
    let mut groups = Vec::new();
    for (index, call) in calls.iter().enumerate() {
        if !is_parallel(call) {
            groups.push(CallGroup::Serial(index));
            continue;
        }
        match groups.last_mut() {
            Some(CallGroup::Parallel(run)) => run.push(index),
            _ => groups.push(CallGroup::Parallel(vec![index])),
        }
    }
    groups
}
