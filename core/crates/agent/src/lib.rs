//! Pure agent logic ported from `src/toolParsing.ts`, `src/prompts.ts` and `src/agent/*.ts`; `agent_loop` runs a turn.
//! The TypeScript stays the reference, and `shared/fixtures/agent` pins both.

pub mod agent_loop;
pub mod announcement;
pub mod auto_continue;
pub mod auto_memory;
pub mod blocked_paths;
pub mod budget;
pub mod command_paths;
pub mod command_rules;
pub mod commands;
pub mod compaction;
pub mod context_breakdown;
pub mod context_fit;
pub mod effort;
pub mod engine_errors;
pub mod fold;
pub mod hook_runner;
pub mod hooks;
pub mod image_reference;
mod js;
pub mod json;
pub mod live_turn;
pub mod parallel_calls;
pub mod parsing;
pub mod partial_args;
pub mod permissions;
pub mod pricing;
pub mod project_files;
pub mod project_memory;
pub mod prompts;
pub mod repetition;
pub mod resume;
pub mod retry;
pub mod settle;
pub mod skill_doctor;
pub mod skill_draft;
pub mod skills;
pub mod smart;
pub mod sound_text;
pub mod stopped_reply;
pub mod subagent;
pub mod task_inbox;
pub mod task_manager;
pub mod token_count;
pub mod tool_args;
pub mod tool_channel;
pub mod tool_grammar;
pub mod turn_history;
pub mod video_handle;

/// Failures while building the agent's patterns. A runtime matching error is logged and reads as no match.
#[derive(Debug, thiserror::Error)]
pub enum AgentError {
    /// A JavaScript regex uses syntax the translation does not cover. Built-in patterns are covered by tests.
    #[error("unsupported regex syntax in {pattern}: {reason}")]
    Unsupported { pattern: String, reason: String },
    /// The translated pattern did not compile.
    #[error("regex did not compile: {0}")]
    Pattern(#[from] fancy_regex::Error),
}
