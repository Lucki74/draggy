//! The agent's tools in Rust: plan, skills, web pages, created files, video, chat search, and for a headless host the
//! project's files, commands, background tasks, git and MCP servers.
//! Specs come from `shared/tools/*.json`; `ToolRegistry` runs them for the agent loop.

pub mod commands;
pub mod diagnostics;
pub mod documents;
pub mod files;
pub mod git;
pub mod github;
mod js;
pub mod mcp;
pub mod mcp_schema;
pub mod memory;
pub mod plan;
pub mod registry;
pub mod repomap;
pub mod research;
pub mod skills;
pub mod spec;
pub mod tasks;
pub mod video;
pub mod web;
pub mod workspace;

pub use commands::{CommandBlocks, CommandRunner, EditorTerminal};
pub use diagnostics::{Diagnostics, Found, LspDiagnostics};
pub use files::{EditorFiles, FileChannels};
pub use registry::{
    ConcurrentGroup, ConcurrentOutcome, EnglishText, TextLookup, ToolGroup, ToolOutcome,
    ToolRegistry,
};
pub use spec::{SpecAnnotations, ToolSpec, parse_specs};
pub use tasks::{CoreTaskBackend, TaskBackend};
pub use workspace::{NoCheckpoints, NoRecycler, WorkspaceContext};

use draggy_agent::resume::SearchStep;

/// Settles a step a tool pushed. A step that has gone missing is left alone, as the reference does.
fn patch_step(steps: &mut [SearchStep], id: &str, patch: impl FnOnce(&mut SearchStep)) {
    if let Some(step) = steps.iter_mut().find(|step| step.id.as_deref() == Some(id)) {
        patch(step);
    }
}
