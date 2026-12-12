//! Whether a tool call may run: a port of `src/agent/permissions.ts`. One pure function for built-in and MCP tools,
//! with flags mirroring MCP's own annotations, so there is one answer everywhere.

use serde_json::Value;

use crate::command_rules::{
    canonical, command_covered, command_grant_targets, command_prefix, command_segments,
    dialect_for, outdated_command_grant,
};
use crate::js::trim_js;

const PLAN_REFUSAL: &str = "This conversation is in plan mode, which cannot change anything or run commands. Describe what you would do instead, and the user will decide.";

/// What a tool call can do to the world. A missing flag reads as the cautious answer.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ToolAnnotations {
    /// Reads or searches. Changes nothing, anywhere.
    pub read_only: bool,
    /// Can lose work: deletes, overwrites, moves.
    pub destructive: bool,
    /// Running it twice is the same as running it once.
    pub idempotent: bool,
    /// Reaches the network, or drives a browser at a real site.
    pub open_world: bool,
    /// Its effects stay inside Draggy's own storage.
    pub sandboxed: bool,
    /// Runs a command on the user's computer, which can do anything the user can.
    pub executes: bool,
    /// Reaches past the project sandbox. Never allowed without a question, whatever the mode but YOLO.
    pub outside_sandbox: bool,
}

/// The modes a conversation can be in, as the settings name them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PermissionMode {
    Plan,
    Ask,
    AcceptEdits,
    Turbo,
    Auto,
}

/// Something the user has already agreed to. No target covers every call of the tool; a target covers that path or
/// address and anything under it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Grant {
    pub tool: String,
    pub target: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Decision {
    Allow,
    Ask,
    Deny,
}

/// A decision and the reason, which is shown to the user and handed to the model on a refusal.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Verdict {
    pub decision: Decision,
    pub reason: String,
}

/// A rule from the Permissions page, as the settings store it.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct PermissionRule {
    pub id: String,
    /// "allow" or "deny".
    pub effect: String,
    /// "command", "path", "tool" or "site".
    pub kind: String,
    pub value: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub workspace_id: Option<String>,
}

/// One call to decide: the mode, the tool, what it can do, what it is about, and what is already allowed.
#[derive(Debug, Clone, Copy)]
pub struct PermissionQuery<'a> {
    pub mode: PermissionMode,
    pub tool: &'a str,
    pub annotations: ToolAnnotations,
    pub target: Option<&'a str>,
    pub grants: &'a [Grant],
    /// The shell a command runs in; a missing or unknown one is read as both bash and PowerShell.
    pub shell: Option<&'a str>,
    /// The "Never allow" rules that hold here. Other rules are ignored.
    pub rules: &'a [PermissionRule],
    /// Every path the call names, each checked against path rules.
    pub paths: &'a [String],
    /// A command that runs on this computer because no sandbox is ready: the user agrees to each one, whatever was
    /// allowed before and in every mode but plan.
    pub host_fallback: bool,
}

const RULE_REFUSAL: &str =
    "The user has blocked this in the Permissions settings. Do not try it another way.";

/// Whether a tool call may run.
pub fn decide(query: &PermissionQuery<'_>) -> Verdict {
    let verdict = decide_verdict(query);
    tracing::debug!(target: "agent.permissions", tool = query.tool, mode = ?query.mode, verdict = ?verdict.decision, "permission verdict");
    if verdict.decision == Decision::Deny {
        tracing::info!(target: "agent.permissions", tool = query.tool, mode = ?query.mode, "tool call denied");
    }
    verdict
}

fn decide_verdict(query: &PermissionQuery<'_>) -> Verdict {
    let annotations = query.annotations;

    // A "Never allow" rule wins over every mode and every earlier "Always".
    let blocked = query
        .rules
        .iter()
        .filter(|rule| rule.effect == "deny")
        .any(|rule| {
            denies(rule, query, query.target)
                || (rule.kind == "path"
                    && query
                        .paths
                        .iter()
                        .any(|path| denies(rule, query, Some(path))))
        });
    if blocked {
        return verdict(Decision::Deny, RULE_REFUSAL);
    }

    // Reading is allowed everywhere, plan mode included: looking at the project is exactly what plan mode is for.
    if annotations.read_only {
        return verdict(Decision::Allow, "This tool only reads.");
    }
    if query.mode == PermissionMode::Plan {
        return verdict(Decision::Deny, PLAN_REFUSAL);
    }
    if query.host_fallback {
        return verdict(
            Decision::Ask,
            "This runs a command on the user's computer, so the user is asked for this one command.",
        );
    }
    if query.mode == PermissionMode::Auto {
        return verdict(Decision::Allow, "This workspace runs tools without asking.");
    }

    // A command can do anything, so accepting edits does not cover it; only an earlier "always" for every command
    // in the line does.
    if annotations.executes {
        if query.mode == PermissionMode::Turbo && !annotations.outside_sandbox {
            return verdict(
                Decision::Allow,
                "Turbo runs commands inside the project sandbox.",
            );
        }
        let allowed: Vec<String> = query
            .grants
            .iter()
            .filter(|grant| grant.tool == query.tool)
            .filter_map(|grant| grant.target.as_deref().filter(|target| !target.is_empty()))
            .filter(|target| !outdated_command_grant(target))
            .map(command_prefix)
            .collect();
        if command_covered(&allowed, query.target, dialect_for(query.shell)) {
            return verdict(
                Decision::Allow,
                "The user has already allowed this command.",
            );
        }
        return verdict(
            Decision::Ask,
            "This runs a command on the user's computer, so the user is asked first.",
        );
    }

    // Writing a file Draggy made, running code in the scratch directory, driving the embedded browser: nothing here
    // is the user's to lose.
    if annotations.sandboxed && !annotations.destructive {
        return verdict(Decision::Allow, "This stays inside Draggy's own storage.");
    }

    if query
        .grants
        .iter()
        .any(|grant| grant_covers(grant, query.tool, query.target))
    {
        return verdict(Decision::Allow, "The user has already allowed this.");
    }

    if query.mode == PermissionMode::Turbo && !annotations.outside_sandbox {
        return verdict(
            Decision::Allow,
            "Turbo has no limits inside the project folder.",
        );
    }

    if query.mode == PermissionMode::AcceptEdits && !annotations.destructive {
        return verdict(Decision::Allow, "Edits are accepted in this workspace.");
    }

    verdict(
        Decision::Ask,
        if annotations.destructive {
            "This can lose work, so the user is asked first."
        } else {
            "This changes something outside Draggy, so the user is asked first."
        },
    )
}

fn verdict(decision: Decision, reason: &str) -> Verdict {
    Verdict {
        decision,
        reason: reason.to_string(),
    }
}

fn rule_path(value: &str) -> String {
    let trimmed = value.trim();
    let trimmed = ["/**", "\\**", "/*", "\\*"]
        .iter()
        .find_map(|tail| trimmed.strip_suffix(tail))
        .unwrap_or(trimmed);
    trimmed
        .replace('\\', "/")
        .trim_end_matches('/')
        .to_lowercase()
}

fn path_covers(rule: &str, target: &str) -> bool {
    let ruled = rule_path(rule);
    let asked = rule_path(target);
    !ruled.is_empty() && (asked == ruled || asked.starts_with(&format!("{ruled}/")))
}

fn host_of(target: &str) -> Option<String> {
    let rest = match target.find("://") {
        Some(index)
            if index > 0
                && target[..index]
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || "+.-".contains(c)) =>
        {
            &target[index + 3..]
        }
        _ => target,
    };
    let authority = rest.split(['/', '?', '#', '\\']).next().unwrap_or("");
    let host = authority.rsplit('@').next().unwrap_or("");
    let host = if host.starts_with('[') {
        host.split(']')
            .next()
            .map(|h| format!("{h}]"))
            .unwrap_or_default()
    } else {
        host.split(':').next().unwrap_or("").to_string()
    };
    let host = host.trim_end_matches('.').to_lowercase();
    (!host.is_empty()).then_some(host)
}

fn site_covers(rule: &str, target: &str) -> bool {
    match (host_of(rule.trim()), host_of(target.trim())) {
        (Some(ruled), Some(asked)) => asked == ruled || asked.ends_with(&format!(".{ruled}")),
        _ => false,
    }
}

/// A word as bash runs it: quotes and escapes removed, folders dropped.
fn bash_word(word: &str) -> String {
    let bare: String = word
        .chars()
        .filter(|c| !matches!(c, '"' | '\'' | '\\'))
        .collect();
    bare.rsplit('/').next().unwrap_or("").to_string()
}

/// A word as Windows runs it: quotes and cmd's leading "@", "," and "=" removed, folders and extension dropped.
fn windows_word(word: &str) -> String {
    let bare: String = word.chars().filter(|c| !matches!(c, '"' | '\'')).collect();
    let bare = bare.trim_start_matches(['@', ',', '=']);
    let base = bare.rsplit(['/', '\\']).next().unwrap_or("");
    [".exe", ".cmd", ".bat", ".ps1"]
        .iter()
        .find_map(|ext| base.strip_suffix(ext))
        .unwrap_or(base)
        .to_string()
}

/// Whether the rule's words appear in a row anywhere in the command, read as bash or as Windows would run it.
fn command_mentions(segment: &str, rule: &str) -> bool {
    let rule = rule.trim().to_lowercase();
    let wanted: Vec<&str> = rule.split_whitespace().collect();
    if wanted.is_empty() {
        return false;
    }
    let lower = segment.trim().to_lowercase();
    let words: Vec<&str> = lower.split_whitespace().collect();
    let in_row = |reading: &[String]| {
        (0..reading.len()).any(|start| {
            wanted
                .iter()
                .enumerate()
                .all(|(offset, word)| reading.get(start + offset).is_some_and(|got| got == word))
        })
    };
    let bash: Vec<String> = words.iter().map(|word| bash_word(word)).collect();
    let windows: Vec<String> = words.iter().map(|word| windows_word(word)).collect();
    let canon: Vec<String> = canonical(segment)
        .to_lowercase()
        .split(' ')
        .map(str::to_string)
        .collect();
    in_row(&bash) || in_row(&windows) || in_row(&canon)
}

/// Whether a "Never allow" rule stops this call about `target`. A line no reader can split is refused when the rule
/// appears anywhere in it.
fn denies(rule: &PermissionRule, query: &PermissionQuery<'_>, target: Option<&str>) -> bool {
    let target = target.unwrap_or("");
    let value = rule.value.trim();
    if value.is_empty() {
        return false;
    }
    match rule.kind.as_str() {
        "tool" => query.tool == value,
        "command" => {
            if !query.annotations.executes || target.is_empty() {
                return false;
            }
            match command_segments(Some(target), dialect_for(query.shell)) {
                Some(segments) => segments
                    .iter()
                    .any(|segment| command_mentions(segment, value)),
                None => target.to_lowercase().contains(&value.to_lowercase()),
            }
        }
        "path" => !target.is_empty() && !query.annotations.executes && path_covers(value, target),
        "site" => !target.is_empty() && site_covers(value, target),
        _ => false,
    }
}

const PATH_KEYS: [&str; 11] = [
    "path",
    "filepath",
    "file_path",
    "filename",
    "file",
    "directory",
    "folder",
    "source",
    "video",
    "reference_image",
    "paths",
];

/// Every path a call names, for "Never allow" path rules. A list of paths may come one per line.
pub fn paths_from_args(args: &Value) -> Vec<String> {
    PATH_KEYS
        .iter()
        .filter_map(|key| args.get(*key).and_then(Value::as_str))
        .flat_map(|value| {
            value
                .lines()
                .map(str::trim)
                .filter(|line| !line.is_empty())
                .map(str::to_string)
                .collect::<Vec<_>>()
        })
        .collect()
}

/// Compares paths and addresses the way the file system does on this platform: separators unified, trailing
/// separators dropped, case ignored.
fn normalise_path(value: &str) -> String {
    value
        .trim_end_matches(['\\', '/'])
        .replace('\\', "/")
        .to_lowercase()
}

fn same_or_inside(granted: &str, target: &str) -> bool {
    let granted = normalise_path(granted);
    let asked = normalise_path(target);

    // TS quirk: a grant of only separators normalises to empty and covers every path.
    if granted.is_empty() {
        return true;
    }
    if granted == asked {
        return true;
    }
    asked.starts_with(&format!("{granted}/"))
}

/// Whether one grant covers a call to `tool` about `target`.
pub fn grant_covers(grant: &Grant, tool: &str, target: Option<&str>) -> bool {
    if grant.tool != tool {
        return false;
    }
    let Some(granted) = grant
        .target
        .as_deref()
        .filter(|granted| !granted.is_empty())
    else {
        return true;
    };
    let Some(target) = target.filter(|target| !target.is_empty()) else {
        return false;
    };
    same_or_inside(granted, target)
}

/// True when a command prefix such as "npm run" takes in a longer one such as "npm run build". Paths never match.
fn prefix_covers(grant: &Grant, existing: &Grant) -> bool {
    let (Some(granted), Some(kept)) = (grant.target.as_deref(), existing.target.as_deref()) else {
        return false;
    };
    if grant.tool != existing.tool || granted.is_empty() || granted.contains(['\\', '/']) {
        return false;
    }
    let (granted, kept) = (granted.to_lowercase(), kept.to_lowercase());
    kept == granted || kept.starts_with(&format!("{granted} "))
}

/// Adds a grant, dropping any it makes redundant.
pub fn add_grant(grants: &[Grant], grant: Grant) -> Vec<Grant> {
    let mut kept: Vec<Grant> = grants
        .iter()
        .filter(|existing| {
            !grant_covers(&grant, &existing.tool, existing.target.as_deref())
                && !prefix_covers(&grant, existing)
        })
        .cloned()
        .collect();
    kept.push(grant);
    kept
}

/// What an approval remembers. A command keeps the start of each command in it, so "always" for "npm test --watch"
/// allows "npm test" again but not anything chained after it.
pub fn grants_for(
    tool: &str,
    target: Option<&str>,
    annotations: ToolAnnotations,
    shell: Option<&str>,
) -> Vec<Grant> {
    if annotations.executes {
        return command_grant_targets(target, dialect_for(shell))
            .into_iter()
            .map(|prefix| Grant {
                tool: tool.to_string(),
                target: Some(prefix),
            })
            .collect();
    }
    vec![Grant {
        tool: tool.to_string(),
        target: target
            .filter(|target| !target.is_empty())
            .map(str::to_string),
    }]
}

/// The argument names that say what a call is about, in the order they are looked for.
const TARGET_KEYS: [&str; 10] = [
    "path",
    "filepath",
    "file_path",
    "filename",
    "file",
    "directory",
    "folder",
    "source",
    "url",
    "command",
];

/// The path, file or address a call is about, trimmed. `None` when the call is about nothing in particular.
pub fn target_from_args(args: &Value) -> Option<String> {
    TARGET_KEYS.iter().find_map(|key| {
        args.get(*key)
            .and_then(Value::as_str)
            .map(trim_js)
            .filter(|value| !value.is_empty())
            .map(str::to_string)
    })
}

fn mode_name(mode: &str) -> &str {
    match mode {
        "plan" => "Plan",
        "ask" => "Ask",
        "acceptEdits" => "Accept edits",
        "turbo" => "Turbo",
        "auto" => "Auto",
        other => other,
    }
}

/// Told to the model on the first turn after the user switched mode, since earlier replies still speak of the old one.
pub fn mode_change_note(previous: Option<&str>, current: &str) -> Option<String> {
    let previous = previous.filter(|previous| *previous != current)?;
    let (old, new) = (mode_name(previous), mode_name(current));
    Some(format!(
        "[The permission mode changed from {old} to {new}. Work by {new} mode from now on; what earlier messages say about {old} mode no longer applies.]"
    ))
}

/// What a refusal reads like to the model, in the shape tools answer in.
pub fn refusal_for(tool: &str, verdict: &Verdict) -> String {
    format!("TOOL RESULT ({tool}): Not allowed. {}", verdict.reason)
}

/// What a declined call reads like to the model.
pub fn denied_by_user(tool: &str) -> String {
    format!(
        "TOOL RESULT ({tool}): The user declined this. Do not try it again; ask them what to do instead, or carry on without it."
    )
}
