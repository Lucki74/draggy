//! Lint and test checks run after the agent edits files. Pure logic only: the caller runs the commands through
//! run_command so the permission and sandbox rules still apply. Port of `src/agent/lintLoop.ts`.

use std::collections::BTreeMap;
use std::sync::OnceLock;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::js::{CaseFold, Flags, JsRegex, cached, utf16_len, utf16_suffix};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum CheckId {
    Lint,
    Typecheck,
    Test,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CheckCommand {
    pub id: CheckId,
    pub command: String,
    /// What the command runs: the script text, or a hash of the manifest. Confirmation is void when it changes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub body: Option<String>,
}

/// Files at the project root that decide which checks exist, keyed by file name.
pub type ManifestFiles = BTreeMap<String, String>;

pub const DEFAULT_RETRY_CAP: u32 = 2;
const MAX_FAILURE_CHARS: usize = 4000;

const NO_FLAGS: Flags = Flags {
    case: CaseFold::Off,
    dot_all: false,
};

fn scripts_of(manifest: Option<&str>) -> BTreeMap<String, String> {
    let parsed = manifest.and_then(crate::json::parse);
    let Some(scripts) = parsed
        .as_ref()
        .and_then(|parsed| parsed.get("scripts"))
        .and_then(Value::as_object)
    else {
        return BTreeMap::new();
    };
    scripts
        .iter()
        .filter_map(|(name, value)| Some((name.clone(), value.as_str()?.to_string())))
        .collect()
}

/// Short stable hash (FNV-1a over UTF-16 units) of a manifest, so a changed file voids confirmation.
pub fn digest(text: &str) -> String {
    let hash = text.encode_utf16().fold(0x811c_9dc5_u32, |hash, unit| {
        (hash ^ u32::from(unit)).wrapping_mul(0x0100_0193)
    });
    format!("{hash:08x}")
}

/// The checks a project's manifests suggest, in run order. An empty list means nothing to run.
pub fn detect_checks(files: &ManifestFiles) -> Vec<CheckCommand> {
    let mut checks = Vec::new();
    let mut add = |id, command: &str, body: &str| {
        checks.push(CheckCommand {
            id,
            command: command.to_string(),
            body: Some(body.to_string()),
        });
    };

    let scripts = scripts_of(files.get("package.json").map(String::as_str));
    let script = |key: &str| scripts.get(key).map_or("", String::as_str);
    let npm_body = |name: &str| {
        [
            format!("pre{name}"),
            name.to_string(),
            format!("post{name}"),
        ]
        .iter()
        .map(|key| script(key))
        .collect::<Vec<_>>()
        .join("\n")
    };
    for (id, name, command) in [
        (CheckId::Lint, "lint", "npm run lint"),
        (CheckId::Typecheck, "typecheck", "npm run typecheck"),
        (CheckId::Test, "test", "npm test -- -q"),
    ] {
        if !script(name).is_empty() {
            add(id, command, &npm_body(name));
        }
    }

    if let Some(cargo) = files.get("Cargo.toml") {
        let body = format!("Cargo.toml {}", digest(cargo));
        add(
            CheckId::Lint,
            "cargo clippy --all-targets -- -D warnings",
            &body,
        );
        add(CheckId::Test, "cargo test -q", &body);
    }

    if let Some(python) = files.get("pyproject.toml") {
        let body = format!("pyproject.toml {}", digest(python));
        if python.contains("[tool.ruff") {
            add(CheckId::Lint, "ruff check .", &body);
        }
        if python.contains("[tool.pytest") {
            add(CheckId::Test, "pytest -q --tb=line", &body);
        }
    }

    let mut seen = Vec::new();
    checks.retain(|check| {
        let first = !seen.contains(&check.command);
        seen.push(check.command.clone());
        first
    });
    checks
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProjectLintConfig {
    pub enabled: bool,
    /// The exact commands the user confirmed for this project.
    pub confirmed: Vec<CheckCommand>,
}

/// Checks run only when the loop is on and the user confirmed this exact list. A changed list needs a new confirm.
pub fn runnable_checks(
    config: Option<&ProjectLintConfig>,
    detected: &[CheckCommand],
) -> Vec<CheckCommand> {
    let Some(config) = config.filter(|config| config.enabled) else {
        return Vec::new();
    };
    let key = |list: &[CheckCommand]| -> Vec<(String, String)> {
        list.iter()
            .map(|check| {
                (
                    check.command.clone(),
                    check.body.clone().unwrap_or_default(),
                )
            })
            .collect()
    };
    if detected.is_empty() || key(&config.confirmed) != key(detected) {
        return Vec::new();
    }
    detected.to_vec()
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CheckOutcome {
    pub check: CheckCommand,
    pub exit_code: i64,
    pub output: String,
}

/// Seconds a check may run before run_command hands it to the background.
pub const CHECK_TIMEOUT_SECONDS: u32 = 300;

/// Task id of a command that moved to the background, so the loop can stop it.
pub fn background_task_id(result: &str) -> Option<String> {
    static TASK: OnceLock<Option<JsRegex>> = OnceLock::new();
    // The reference's `\btask (\S+?)`: the boundary before a word character is a lookbehind, and `\S` a negated class.
    let regex = cached(
        &TASK,
        r"(?<![A-Za-z0-9_])task ([^\s]+?)\.(?:\s|$)",
        NO_FLAGS,
    )?;
    let groups = regex.captures(result)?;
    groups.get(1).copied().flatten().map(str::to_string)
}

/// A run without an exit line (timeout, background, unknown) is a failure, never a pass.
pub fn outcome_of(check: &CheckCommand, result: &str, body: &str) -> CheckOutcome {
    match parse_exit_code(result) {
        Some(exit_code) => CheckOutcome {
            check: check.clone(),
            exit_code,
            output: body.to_string(),
        },
        None => CheckOutcome {
            check: check.clone(),
            exit_code: -1,
            output: format!("Did not finish with an exit code.\n{body}"),
        },
    }
}

/// Raw output beyond this is cut from the front before any regex runs.
const MAX_RAW_CHARS: usize = 200_000;

/// Keeps the tail of a failing output, where the errors usually are. `max` counts UTF-16 units.
pub fn trim_failure(output: &str, max: Option<usize>) -> String {
    let max = max.unwrap_or(MAX_FAILURE_CHARS);
    if utf16_len(output) <= max {
        return output.to_string();
    }
    format!("...{}", utf16_suffix(output, max))
}

/// The message fed back to the model after a failed check, or None when every check passed.
pub fn failure_report(outcomes: &[CheckOutcome]) -> Option<String> {
    let failed: Vec<String> = outcomes
        .iter()
        .filter(|outcome| outcome.exit_code != 0)
        .map(|outcome| {
            let raw = utf16_suffix(&outcome.output, MAX_RAW_CHARS);
            format!(
                "{} exited {}:\n{}",
                outcome.check.command,
                outcome.exit_code,
                trim_failure(&strip_ansi(raw), None)
            )
        })
        .collect();
    (!failed.is_empty()).then(|| failed.join("\n\n"))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum LoopStep {
    Pass,
    Retry,
    Stop,
}

/// After `attempt` failed rounds (1 for the first failure), decide whether the model gets another try.
pub fn next_step(passed: bool, attempt: u32, cap: Option<u32>) -> LoopStep {
    if passed {
        return LoopStep::Pass;
    }
    if attempt < cap.unwrap_or(DEFAULT_RETRY_CAP) {
        LoopStep::Retry
    } else {
        LoopStep::Stop
    }
}

/// Reads a stored config from database JSON. Anything malformed reads as no config, so the loop stays off.
pub fn read_lint_config(value: &Value) -> Option<ProjectLintConfig> {
    let enabled = value.as_object()?.get("enabled")?.as_bool()?;
    let confirmed = value["confirmed"]
        .as_array()
        .map(|items| items.iter().filter_map(confirmed_check).collect())
        .unwrap_or_default();
    Some(ProjectLintConfig { enabled, confirmed })
}

fn confirmed_check(item: &Value) -> Option<CheckCommand> {
    let id = match item.get("id")?.as_str()? {
        "lint" => CheckId::Lint,
        "typecheck" => CheckId::Typecheck,
        "test" => CheckId::Test,
        _ => return None,
    };
    Some(CheckCommand {
        id,
        command: item.get("command")?.as_str()?.to_string(),
        body: item.get("body").and_then(Value::as_str).map(str::to_string),
    })
}

pub fn strip_ansi(text: &str) -> String {
    static ANSI: OnceLock<Option<JsRegex>> = OnceLock::new();
    match cached(&ANSI, r"\u001b\[[0-9;?]*[ -/]*[@-~]", NO_FLAGS) {
        Some(regex) => regex.replace_all(text, ""),
        None => text.to_string(),
    }
}

/// Exit code from a run_command result. None when the format is not an exit line (timeout, background).
pub fn parse_exit_code(result: &str) -> Option<i64> {
    static EXIT_LINE: OnceLock<Option<JsRegex>> = OnceLock::new();
    let regex = cached(
        &EXIT_LINE,
        r"^TOOL RESULT \(run_command\): Exit code (-?\d+)\.",
        NO_FLAGS,
    )?;
    regex
        .captures(result)?
        .get(1)
        .copied()
        .flatten()?
        .parse()
        .ok()
}

/// A run_command result that is not a run_command answer at all: a refusal or a cancel.
pub fn is_refused_result(result: &str) -> bool {
    !result.starts_with("TOOL RESULT (run_command):")
}

/// True when a file tool call changed files, so the checks should run again.
pub fn is_successful_edit(name: &str, result: &str) -> bool {
    static FAILED_EDIT: OnceLock<Option<JsRegex>> = OnceLock::new();
    let failed = cached(
        &FAILED_EDIT,
        r"^TOOL RESULT \([^)]+\): (Could not|Failed|Error)",
        NO_FLAGS,
    )
    .is_some_and(|regex| regex.is_match(result));
    ["edit_file", "write_file", "create_file"].contains(&name)
        && result.starts_with(&format!("TOOL RESULT ({name}): "))
        && !failed
}
