//! The registry the agent loop runs tools through, a port of `runTool` in `app/src/tools/registry.ts`.
//! Each group owns its specs and handlers; the registry checks names, filters and required arguments first.

use draggy_agent::agent_loop::{ToolContext, ToolRuntime, WireMessage};
use draggy_agent::permissions::ToolAnnotations;
use draggy_agent::tool_channel::ToolDefinition;
use serde_json::Value;

use crate::spec::ToolSpec;

/// The text for a translation key, in the user's language.
pub trait TextLookup {
    fn text(&self, key: &str) -> String;
}

/// The English strings of `app/src/translations.ts` for the keys these tools use. Any other key reads as itself.
#[derive(Debug, Clone, Copy, Default)]
pub struct EnglishText;

impl TextLookup for EnglishText {
    fn text(&self, key: &str) -> String {
        match key {
            "planned" => "Planned",
            "usingSkill" => "Using",
            "usedSkill" => "Used",
            "readingSite" => "Reading",
            "readSite" => "Read",
            "pageNeedsVerification" => "This page needs you to pass a verification check:",
            "creatingFile" => "Creating",
            "createdFile" => "Created",
            "createFileFailed" => "Could not create",
            "videoStepInfo" => "Reading the timeline of {name}",
            "videoStepView" => "Watching {name}, {range}",
            "videoStepFrame" => "Looking at {name} at {time}",
            other => other,
        }
        .to_owned()
    }
}

/// A set of tools that share state and a TypeScript `ToolGroup` name, such as `web` or `files`.
pub trait ToolGroup {
    /// The group name the app's `allowedGroups` filter uses.
    fn group(&self) -> &'static str;
    fn specs(&self) -> &[ToolSpec];
    /// Runs one of this group's tools. Required arguments are already checked.
    fn run(
        &mut self,
        name: &str,
        args: &Value,
        ctx: &mut ToolContext<'_>,
        text: &dyn TextLookup,
    ) -> String;
    fn prepare_wire(&mut self, _wire: &mut [WireMessage]) {}
    fn loop_limit(&self, base: usize) -> usize {
        base
    }
}

/// Every group a turn may use, with the filters the turn was given.
pub struct ToolRegistry {
    groups: Vec<Box<dyn ToolGroup>>,
    text: Box<dyn TextLookup>,
    allowed_groups: Option<Vec<String>>,
    allowed_tools: Option<Vec<String>>,
    last_failed: bool,
}

impl Default for ToolRegistry {
    fn default() -> Self {
        Self::new()
    }
}

impl ToolRegistry {
    pub fn new() -> Self {
        Self {
            groups: Vec::new(),
            text: Box::new(EnglishText),
            allowed_groups: None,
            allowed_tools: None,
            last_failed: false,
        }
    }

    pub fn with_group(mut self, group: impl ToolGroup + 'static) -> Self {
        self.groups.push(Box::new(group));
        self
    }

    pub fn with_text(mut self, text: impl TextLookup + 'static) -> Self {
        self.text = Box::new(text);
        self
    }

    /// Only these groups run, as `allowedGroups` limits a turn from the local API.
    pub fn with_allowed_groups<S: Into<String>>(
        mut self,
        groups: impl IntoIterator<Item = S>,
    ) -> Self {
        self.allowed_groups = Some(groups.into_iter().map(Into::into).collect());
        self
    }

    /// Only these tools run, as a CLI `--tools` list asks.
    pub fn with_allowed_tools<S: Into<String>>(
        mut self,
        tools: impl IntoIterator<Item = S>,
    ) -> Self {
        self.allowed_tools = Some(tools.into_iter().map(Into::into).collect());
        self
    }

    /// Whether the last call failed: a `TOOL ERROR`, or a result that names a failed run.
    pub fn last_failed(&self) -> bool {
        self.last_failed
    }

    /// The specs the filters let through, in group order.
    pub fn specs(&self) -> Vec<&ToolSpec> {
        self.groups
            .iter()
            .filter(|group| self.group_allowed(group.group()))
            .flat_map(|group| group.specs())
            .filter(|spec| self.tool_allowed(spec.name()))
            .collect()
    }

    /// What the model is sent.
    pub fn definitions(&self) -> Vec<ToolDefinition> {
        self.specs()
            .into_iter()
            .map(|spec| spec.definition.clone())
            .collect()
    }

    fn group_allowed(&self, group: &str) -> bool {
        self.allowed_groups
            .as_ref()
            .is_none_or(|allowed| allowed.iter().any(|name| name == group))
    }

    fn tool_allowed(&self, tool: &str) -> bool {
        self.allowed_tools
            .as_ref()
            .is_none_or(|allowed| allowed.iter().any(|name| name == tool))
    }

    /// The group that holds `name` and its spec, filtered or not.
    fn find(&self, name: &str) -> Option<(usize, &ToolSpec)> {
        self.groups.iter().enumerate().find_map(|(at, group)| {
            let spec = group.specs().iter().find(|spec| spec.name() == name)?;
            Some((at, spec))
        })
    }

    fn dispatch(&mut self, name: &str, args: &Value, ctx: &mut ToolContext<'_>) -> Outcome {
        let Some((at, spec)) = self.find(name) else {
            let names: Vec<&str> = self.specs().into_iter().map(ToolSpec::name).collect();
            return Outcome::failed(format!(
                "TOOL ERROR: There is no tool called \"{name}\". Available tools: {}.",
                names.join(", ")
            ));
        };
        // A tool outside what this turn was given is not there, however the model came to know its name.
        if !self.group_allowed(self.groups[at].group()) || !self.tool_allowed(name) {
            return Outcome::ok(format!(
                "TOOL RESULT ({name}): This tool is not available here."
            ));
        }
        let missing: Vec<&str> = spec
            .required_args()
            .into_iter()
            .filter(|key| matches!(args.get(*key), None | Some(Value::Null)) || args[*key] == "")
            .collect();
        if !missing.is_empty() {
            return Outcome::failed(format!(
                "TOOL ERROR ({name}): missing required argument(s): {}.",
                missing.join(", ")
            ));
        }
        let result = self.groups[at].run(name, args, ctx, self.text.as_ref());
        Outcome {
            failed: reads_as_failure(&result),
            text: result,
        }
    }
}

struct Outcome {
    text: String,
    failed: bool,
}

impl Outcome {
    fn ok(text: String) -> Self {
        Self {
            text,
            failed: false,
        }
    }

    fn failed(text: String) -> Self {
        Self { text, failed: true }
    }
}

/// `startsWith("TOOL ERROR")` or `^TOOL RESULT \([^)]+\): (Exit code -?[1-9]|Could not run|Failed)`.
fn reads_as_failure(result: &str) -> bool {
    if result.starts_with("TOOL ERROR") {
        return true;
    }
    let Some(rest) = result.strip_prefix("TOOL RESULT (") else {
        return false;
    };
    let Some(close) = rest.find(')').filter(|close| *close > 0) else {
        return false;
    };
    let Some(said) = rest[close..].strip_prefix("): ") else {
        return false;
    };
    if said.starts_with("Could not run") || said.starts_with("Failed") {
        return true;
    }
    said.strip_prefix("Exit code ").is_some_and(|code| {
        let code = code.strip_prefix('-').unwrap_or(code);
        code.starts_with(|digit: char| ('1'..='9').contains(&digit))
    })
}

impl ToolRuntime for ToolRegistry {
    fn annotations(&self, name: &str) -> ToolAnnotations {
        match self.find(name) {
            Some((at, spec))
                if self.group_allowed(self.groups[at].group()) && self.tool_allowed(name) =>
            {
                spec.annotations
            }
            _ => ToolAnnotations::default(),
        }
    }

    fn run(&mut self, name: &str, args: &Value, ctx: &mut ToolContext<'_>) -> String {
        let outcome = self.dispatch(name, args, ctx);
        self.last_failed = outcome.failed;
        if outcome.failed {
            tracing::warn!(target: "agent-tools", tool = %name, chars = outcome.text.len(), "tool failed");
        }
        outcome.text
    }

    fn prepare_wire(&mut self, wire: &mut [WireMessage]) {
        for group in &mut self.groups {
            group.prepare_wire(wire);
        }
    }

    fn loop_limit(&self, base: usize) -> usize {
        self.groups
            .iter()
            .filter(|group| self.group_allowed(group.group()))
            .map(|group| group.loop_limit(base))
            .max()
            .unwrap_or(base)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn failures_read_like_the_reference_pattern() {
        for failed in [
            "TOOL ERROR: no",
            "TOOL RESULT (run_command): Exit code 2",
            "TOOL RESULT (run_command): Exit code -1",
            "TOOL RESULT (run_command): Could not run it",
            "TOOL RESULT (read_url): Failed to read URL.",
        ] {
            assert!(reads_as_failure(failed), "{failed}");
        }
        for fine in [
            "TOOL RESULT (run_command): Exit code 0",
            "TOOL RESULT (): Failed",
            "TOOL RESULT (x) : Failed",
            "TOOL RESULT (read_url): Title: Failed",
            "Failed",
        ] {
            assert!(!reads_as_failure(fine), "{fine}");
        }
    }
}
