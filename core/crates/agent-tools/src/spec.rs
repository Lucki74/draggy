//! The tool specs in `shared/tools/*.json`: what the model is told and what the permission engine reads.
//! A vitest test holds each file to the app's TypeScript definitions.

use draggy_agent::permissions::ToolAnnotations;
use draggy_agent::tool_channel::ToolDefinition;
use serde::Deserialize;
use serde_json::Value;

/// The flags as the shared files spell them. Only a tool that leaves the sandbox names `outsideSandbox`.
#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SpecAnnotations {
    pub read_only: bool,
    pub destructive: bool,
    pub idempotent: bool,
    pub open_world: bool,
    pub sandboxed: bool,
    pub executes: bool,
    #[serde(default)]
    pub outside_sandbox: bool,
}

impl From<SpecAnnotations> for ToolAnnotations {
    fn from(flags: SpecAnnotations) -> Self {
        Self {
            read_only: flags.read_only,
            destructive: flags.destructive,
            idempotent: flags.idempotent,
            open_world: flags.open_world,
            sandboxed: flags.sandboxed,
            executes: flags.executes,
            outside_sandbox: flags.outside_sandbox,
            ..Self::default()
        }
    }
}

#[derive(Deserialize)]
struct SharedSpec {
    #[serde(flatten)]
    definition: ToolDefinition,
    annotations: SpecAnnotations,
    #[serde(default, rename = "mayBeEmpty")]
    may_be_empty: Vec<String>,
}

/// One tool as the shared file describes it.
#[derive(Debug, Clone, PartialEq)]
pub struct ToolSpec {
    pub definition: ToolDefinition,
    pub annotations: ToolAnnotations,
    /// Required arguments that may be an empty string. Any other counts as missing then.
    pub may_be_empty: Vec<String>,
}

impl ToolSpec {
    pub fn name(&self) -> &str {
        &self.definition.function.name
    }

    /// For a tool of an MCP server, which knows itself which of its arguments may be empty.
    pub fn with_any_empty(mut self) -> Self {
        self.may_be_empty = self
            .required_args()
            .into_iter()
            .map(str::to_owned)
            .collect();
        self
    }

    /// The required arguments a call does not carry.
    pub fn missing_args(&self, args: &Value) -> Vec<&str> {
        let is_missing = |key: &&str| match args.get(*key) {
            None | Some(Value::Null) => true,
            Some(value) => value == "" && !self.may_be_empty.iter().any(|name| name == key),
        };
        self.required_args()
            .into_iter()
            .filter(is_missing)
            .collect()
    }

    /// The arguments a call must carry, in the order the spec lists them.
    pub fn required_args(&self) -> Vec<&str> {
        self.definition.function.parameters["required"]
            .as_array()
            .map(|names| names.iter().filter_map(Value::as_str).collect())
            .unwrap_or_default()
    }
}

/// Reads one shared spec file. Panics on text that is not a spec list: the files ship inside the crate and tests read
/// each one.
pub fn parse_specs(json: &str) -> Vec<ToolSpec> {
    let specs: Vec<SharedSpec> =
        serde_json::from_str(json).expect("shared/tools specs are valid, a test reads them");
    specs
        .into_iter()
        .map(|spec| ToolSpec {
            definition: spec.definition,
            annotations: spec.annotations.into(),
            may_be_empty: spec.may_be_empty,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_subagent_tool_needs_a_task_and_may_change_files() {
        let specs = parse_specs(include_str!("../../../../shared/tools/agent.json"));
        let names: Vec<&str> = specs.iter().map(ToolSpec::name).collect();
        assert_eq!(names, [draggy_agent::subagent::RUN_SUBAGENT]);
        assert_eq!(specs[0].required_args(), ["task"]);
        assert!(!specs[0].annotations.read_only && !specs[0].annotations.executes);
        assert!(
            specs[0].definition.function.parameters["properties"]
                .get("tier")
                .is_none()
        );
    }

    #[test]
    fn reads_names_required_args_and_flags() {
        let specs = parse_specs(include_str!("../../../../shared/tools/web.json"));
        let names: Vec<&str> = specs.iter().map(ToolSpec::name).collect();
        assert_eq!(names, ["search_web", "read_url"]);
        assert_eq!(specs[0].required_args(), ["query"]);
        assert_eq!(specs[1].required_args(), ["url"]);
        let empty = serde_json::json!({"query": "", "url": ""});
        assert_eq!(specs[0].missing_args(&empty), ["query"]);
        let served = specs[0].clone().with_any_empty();
        assert!(served.missing_args(&empty).is_empty());
        assert_eq!(served.missing_args(&serde_json::json!({})), ["query"]);
        for spec in &specs {
            assert!(spec.annotations.read_only && spec.annotations.open_world);
            assert!(!spec.annotations.executes);
        }
    }
}
