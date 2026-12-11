//! Hook config, matching and exit-code rules for the agent loop. Pure logic; the runner lives in the IPC layer.
//! Port of `src/agent/hooks.ts`, without `hookFileDigest`, which needs SHA-256.

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::compaction::utf16_prefix;
use crate::js::{CaseFold, Flags, JsRegex, trim_js, utf16_len};

/// When a hook runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum HookEvent {
    SessionStart,
    PreToolUse,
    PostToolUse,
    Stop,
}

pub const HOOK_EVENTS: [HookEvent; 4] = [
    HookEvent::SessionStart,
    HookEvent::PreToolUse,
    HookEvent::PostToolUse,
    HookEvent::Stop,
];

impl HookEvent {
    pub fn name(self) -> &'static str {
        match self {
            Self::SessionStart => "SessionStart",
            Self::PreToolUse => "PreToolUse",
            Self::PostToolUse => "PostToolUse",
            Self::Stop => "Stop",
        }
    }

    pub fn from_name(name: &str) -> Option<Self> {
        HOOK_EVENTS.into_iter().find(|event| event.name() == name)
    }

    fn is_tool_event(self) -> bool {
        matches!(self, Self::PreToolUse | Self::PostToolUse)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HookEntry {
    pub event: HookEvent,
    /// Regex on the tool name. Empty or "*" matches every tool; only tool events use it.
    pub matcher: String,
    pub command: String,
    /// Seconds.
    pub timeout: u32,
    pub enabled: bool,
}

pub const DEFAULT_HOOK_TIMEOUT: u32 = 60;
pub const MAX_HOOK_TIMEOUT: u32 = 600;
/// A blocking hook exits with this code.
pub const BLOCKING_EXIT_CODE: i32 = 2;
/// A Stop hook may send the model back this many times in one turn.
pub const MAX_STOP_CONTINUES: u32 = 3;

pub const NOT_AN_OBJECT: &str = "the file is not a JSON object";
pub const HOOKS_NOT_AN_OBJECT: &str = "\"hooks\" is not an object";

/// The hooks a config file declares, and one message per entry or event that was skipped.
#[derive(Debug, Clone, PartialEq, Default, Serialize)]
pub struct ParsedHooks {
    pub hooks: Vec<HookEntry>,
    pub errors: Vec<String>,
}

/// Parse `{ "hooks": { "PreToolUse": [...] } }`; bad entries are skipped and reported.
pub fn parse_hooks_config(raw: &Value) -> ParsedHooks {
    let mut parsed = ParsedHooks::default();
    let Some(raw) = raw.as_object() else {
        parsed.errors.push(NOT_AN_OBJECT.to_string());
        return parsed;
    };
    let Some(root) = raw.get("hooks").and_then(Value::as_object) else {
        if raw.contains_key("hooks") {
            parsed.errors.push(HOOKS_NOT_AN_OBJECT.to_string());
        }
        return parsed;
    };
    for (name, list) in root {
        let Some(event) = HookEvent::from_name(name) else {
            parsed.errors.push(format!("unknown event {name}"));
            continue;
        };
        let Some(list) = list.as_array() else {
            parsed.errors.push(format!("{name} must be a list"));
            continue;
        };
        for (index, item) in list.iter().enumerate() {
            match parse_entry(event, item) {
                Ok(entry) => parsed.hooks.push(entry),
                Err(error) => parsed.errors.push(format!("{name}[{index}]: {error}")),
            }
        }
    }
    parsed
}

/// Re-checks the user's saved hook list, so a hand-edited entry never reaches the runner unchecked.
pub fn sanitize_hook_entries(list: &Value) -> Vec<HookEntry> {
    let Some(list) = list.as_array() else {
        return Vec::new();
    };
    list.iter()
        .filter_map(|item| {
            let event = item.get("event")?.as_str().and_then(HookEvent::from_name)?;
            parse_entry(event, item).ok()
        })
        .collect()
}

fn parse_entry(event: HookEvent, item: &Value) -> Result<HookEntry, &'static str> {
    let Some(item) = item.as_object() else {
        return Err("entry must be an object");
    };
    let command = item
        .get("command")
        .and_then(Value::as_str)
        .map_or("", trim_js);
    if command.is_empty() {
        return Err("command is empty");
    }
    let matcher = match item.get("matcher") {
        None => "",
        Some(Value::String(matcher)) => matcher.as_str(),
        Some(_) => return Err("matcher must be a string"),
    };
    if !matcher.is_empty() && matcher != "*" && matcher_regex(matcher).is_none() {
        return Err("matcher is not a valid regex");
    }
    let timeout = item.get("timeout").and_then(Value::as_f64);
    Ok(HookEntry {
        event,
        matcher: matcher.to_string(),
        command: command.to_string(),
        timeout: timeout.map_or(DEFAULT_HOOK_TIMEOUT, clamp_timeout),
        enabled: item.get("enabled") != Some(&Value::Bool(false)),
    })
}

pub fn clamp_timeout(seconds: f64) -> u32 {
    if !seconds.is_finite() || seconds <= 0.0 {
        return DEFAULT_HOOK_TIMEOUT;
    }
    // Rounding half away from zero is JavaScript's Math.round here, since the value is positive.
    seconds.round().clamp(1.0, f64::from(MAX_HOOK_TIMEOUT)) as u32
}

fn matcher_regex(matcher: &str) -> Option<JsRegex> {
    let flags = Flags {
        case: CaseFold::Off,
        dot_all: false,
    };
    JsRegex::new(matcher, flags).ok()
}

/// Whether a tool-event hook applies to this tool name. Non-tool events always apply.
pub fn hook_matches_tool(entry: &HookEntry, tool_name: &str) -> bool {
    if !entry.enabled {
        return false;
    }
    if !entry.event.is_tool_event() || entry.matcher.is_empty() || entry.matcher == "*" {
        return true;
    }
    matcher_regex(&entry.matcher).is_some_and(|regex| regex.is_match(tool_name))
}

/// The hooks to run for an event, in config order.
pub fn hooks_for(hooks: &[HookEntry], event: HookEvent, tool_name: Option<&str>) -> Vec<HookEntry> {
    hooks
        .iter()
        .filter(|entry| entry.event == event && hook_matches_tool(entry, tool_name.unwrap_or("")))
        .cloned()
        .collect()
}

/// What the agent knows when a hook fires. The tool fields are absent outside tool events.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct HookContext {
    pub session_id: String,
    pub cwd: String,
    pub permission_mode: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_input: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_response: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stop_hook_active: Option<bool>,
}

/// The JSON a hook reads on stdin. Field names follow Claude Code's.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct HookPayload {
    pub hook_event_name: HookEvent,
    #[serde(flatten)]
    pub context: HookContext,
}

/// Longest string a hook receives in tool_input or tool_response, in UTF-16 units.
pub const HOOK_PAYLOAD_STRING_LIMIT: usize = 32 * 1024;

fn cap_strings(value: Value) -> Value {
    match value {
        Value::String(text) if utf16_len(&text) > HOOK_PAYLOAD_STRING_LIMIT => Value::String(
            format!("{}[cut]", utf16_prefix(&text, HOOK_PAYLOAD_STRING_LIMIT)),
        ),
        Value::Array(items) => Value::Array(items.into_iter().map(cap_strings).collect()),
        Value::Object(map) => Value::Object(
            map.into_iter()
                .map(|(key, item)| (key, cap_strings(item)))
                .collect::<Map<String, Value>>(),
        ),
        other => other,
    }
}

pub fn build_hook_payload(event: HookEvent, mut context: HookContext) -> HookPayload {
    if event.is_tool_event() {
        context.tool_input = context.tool_input.map(cap_strings);
        context.tool_response = context.tool_response.map(cap_strings);
    } else {
        context.tool_name = None;
        context.tool_input = None;
        context.tool_response = None;
    }
    HookPayload {
        hook_event_name: event,
        context,
    }
}

/// Why a hook gave no answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum UnansweredCause {
    CannotStart,
    TimedOut,
    Killed,
}

/// What the loop does after a hook exits.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "lowercase")]
pub enum HookDecision {
    Continue {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        context: Option<String>,
    },
    Deny {
        message: String,
    },
    Error {
        message: String,
    },
    Unanswered {
        cause: UnansweredCause,
        message: String,
    },
}

/// Exit 2 blocks with stderr, or stdout if empty; other non-zero exits are errors. A hook that timed out or was killed
/// never answered, so it allows nothing.
pub fn decide_from_exit(
    event: HookEvent,
    exit_code: Option<i32>,
    stdout: &str,
    stderr: &str,
    timed_out: bool,
) -> HookDecision {
    if timed_out {
        return HookDecision::Unanswered {
            cause: UnansweredCause::TimedOut,
            message: "hook timed out".to_string(),
        };
    }
    let Some(exit_code) = exit_code else {
        return HookDecision::Unanswered {
            cause: UnansweredCause::Killed,
            message: "hook was stopped before it finished".to_string(),
        };
    };
    let stdout = trim_js(stdout);
    if exit_code == BLOCKING_EXIT_CODE {
        let fallback = if event == HookEvent::Stop {
            "Stop hook blocked the finish."
        } else {
            "Blocked by hook."
        };
        let message = [trim_js(stderr), stdout]
            .into_iter()
            .find(|text| !text.is_empty())
            .unwrap_or(fallback);
        return HookDecision::Deny {
            message: message.to_string(),
        };
    }
    if exit_code != 0 {
        return HookDecision::Error {
            message: format!("hook exited with {exit_code}"),
        };
    }
    let context =
        (event == HookEvent::SessionStart && !stdout.is_empty()).then(|| stdout.to_string());
    HookDecision::Continue { context }
}

/// Whether a Stop hook that blocked may still send the model back again this turn.
pub fn can_continue_stop(continues_so_far: u32) -> bool {
    continues_so_far < MAX_STOP_CONTINUES
}

/// Project hooks run only when the file's current digest is the one the user trusted.
pub fn is_project_hooks_trusted(trusted: Option<&str>, digest: &str) -> bool {
    trusted.is_some_and(|trusted| !trusted.is_empty() && trusted == digest)
}

/// Log form of a command: its length and never its text.
pub fn describe_command_for_log(command: &str) -> String {
    format!("command({} chars)", utf16_len(command))
}
