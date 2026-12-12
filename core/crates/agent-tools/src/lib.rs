//! The agent's standalone tools in Rust: plan, skills, web pages, created files, video and chat search.
//! Specs come from `shared/tools/*.json`; `ToolRegistry` runs them for the agent loop.

pub mod documents;
mod js;
pub mod memory;
pub mod plan;
pub mod registry;
pub mod skills;
pub mod spec;
pub mod video;
pub mod web;

pub use registry::{EnglishText, TextLookup, ToolGroup, ToolRegistry};
pub use spec::{SpecAnnotations, ToolSpec, parse_specs};

use draggy_agent::resume::SearchStep;

/// Settles a step a tool pushed. A step that has gone missing is left alone, as the reference does.
fn patch_step(steps: &mut [SearchStep], id: &str, patch: impl FnOnce(&mut SearchStep)) {
    if let Some(step) = steps.iter_mut().find(|step| step.id.as_deref() == Some(id)) {
        patch(step);
    }
}
