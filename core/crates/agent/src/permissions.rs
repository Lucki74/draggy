//! Whether a tool call may run: a port of `src/agent/permissions.ts`. One pure function for built-in and MCP tools,
//! with flags mirroring MCP's own annotations, so there is one answer everywhere.

use serde_json::Value;

use std::collections::BTreeSet;
use std::sync::OnceLock;

use crate::command_paths::{
    CommandPaths, covers, fits, holds_path, names_path, program_in, reads_unnamed, rule_in,
    runs_no_word, runs_text, searches_folders, without_kept_text,
};
use crate::command_rules::{
    Dialect, command_covered, command_grant_targets, command_prefix, command_segments, dialect_for,
    outdated_command_grant,
};
use crate::commands::TASK_INPUT;
use crate::js::{CaseFold, Flags, JsRegex, cached, is_js_space, trim_js};
use crate::json::stringify;
use crate::smart::{Concern, NoModel, smart_check};
use crate::subagent::RUN_SUBAGENT;
use draggy_risk::Rater;
use percent_encoding::percent_decode_str;
use unicode_normalization::UnicodeNormalization;
use url::Url;

const PLAN_REFUSAL: &str = "This conversation is in plan mode, which cannot change anything or run commands. Describe what you would do instead, and the user will decide.";

/// What a tool call can do to the world. A missing flag reads as the cautious answer.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", default)]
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
    /// The flags come from an outside MCP server, so its read-only claim never skips a question on its own.
    pub server_hints: bool,
}

/// The modes a conversation can be in, as the settings name them, the strictest first.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, serde::Serialize, serde::Deserialize,
)]
#[serde(rename_all = "camelCase")]
pub enum PermissionMode {
    Plan,
    Ask,
    /// Edits run, commands ask. The app no longer offers it; `draggy acp` and agent files do.
    AcceptEdits,
    /// Accept edits, and the risk model lets sandboxed commands it rates low run unasked.
    Smart,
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
    /// What Smart mode found in a command it asks about, for the approval card.
    pub concern: Option<Concern>,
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
    /// The allow and deny rules from the Permissions page that hold here.
    pub rules: &'a [PermissionRule],
    /// Every path the call names, each checked against path rules.
    pub paths: &'a [String],
    /// Every path the words of a command could name, from `paths_in_command`, checked against the same rules.
    pub named: &'a CommandPaths,
    /// A command that runs on this computer because no sandbox is ready: the user agrees to each one, whatever was
    /// allowed before and in every mode but plan.
    pub host_fallback: bool,
    /// The local risk model that rates a sandboxed command in Smart mode. None when it is not installed, and then
    /// every command the rules would ask about is asked about.
    pub rater: Option<&'a dyn Rater>,
}

const EDITED_LINE_REFUSAL: &str = "The commands blocked in the Permissions settings cannot be checked in text with control characters. Type the command as plain text.";
const NO_ANSWER_REFUSAL: &str = "Draggy could not check in time whether this reaches a file the user has blocked, so it was not run. Name a smaller folder.";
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
    if query.named.unanswered {
        return verdict(Decision::Deny, NO_ANSWER_REFUSAL);
    }

    // A "Never allow" rule wins over every mode and every earlier "Always".
    let blocked = query
        .rules
        .iter()
        .filter(|rule| rule.effect == "deny")
        .any(|rule| {
            denies(rule, query, query.target)
                || (rule.kind == "path"
                    && (query
                        .paths
                        .iter()
                        .any(|path| path_covers(&rule.value, path))
                        || names_blocked(&rule.value, query.named)))
        });
    if blocked {
        return verdict(Decision::Deny, RULE_REFUSAL);
    }
    // Comparing or deleting a folder takes everything in it, so a folder that holds a blocked path is refused too.
    let held = query.rules.iter().find(|rule| {
        rule.effect == "deny"
            && rule.kind == "path"
            && (query
                .paths
                .iter()
                .any(|path| path_covers(path, &rule.value) || holds(&rule.value, path))
                || takes_blocked(&rule.value, query.named))
    });
    if (annotations.executes || query.tool == "git_diff")
        && let Some(rule) = held
    {
        let reason = format!(
            "A folder this names holds {}, which the user has blocked in the Permissions settings. Name the other files one by one instead.",
            rule.value
        );
        return verdict(Decision::Deny, &reason);
    }
    if query.tool == TASK_INPUT
        && query
            .rules
            .iter()
            .any(|rule| rule.effect == "deny" && rule.kind == "command")
        && edits_its_line(query.target.unwrap_or(""))
    {
        return verdict(Decision::Deny, EDITED_LINE_REFUSAL);
    }

    // Reading is allowed everywhere, plan mode included: looking at the project is exactly what plan mode is for.
    if annotations.read_only && !annotations.server_hints {
        return verdict(Decision::Allow, "This tool only reads.");
    }
    if query.mode == PermissionMode::Plan {
        if query.tool == RUN_SUBAGENT {
            return verdict(
                Decision::Allow,
                "In plan mode a subagent gets read-only tools.",
            );
        }
        if annotations.read_only {
            return verdict(
                Decision::Ask,
                "The server says this tool only reads, so the user confirms it first.",
            );
        }
        return verdict(Decision::Deny, PLAN_REFUSAL);
    }
    if query.host_fallback {
        return verdict(
            Decision::Ask,
            "This runs a command on the user's computer, so the user is asked for this one command.",
        );
    }
    if query
        .rules
        .iter()
        .any(|rule| rule.effect == "allow" && allows(rule, query))
    {
        return verdict(
            Decision::Allow,
            "The user allows this in the Permissions settings.",
        );
    }
    if query.mode == PermissionMode::Auto {
        return verdict(Decision::Allow, "This workspace runs tools without asking.");
    }

    // A command can do anything, so accepting edits does not cover it; only an earlier "always" for every command
    // in the line does.
    if annotations.executes {
        // A search can print a blocked file without naming it.
        let blocks_path = query
            .rules
            .iter()
            .any(|rule| rule.effect == "deny" && rule.kind == "path");
        let shows_blocked = blocks_path && reads_unnamed(query.target.unwrap_or(""));
        if !annotations.outside_sandbox {
            if query.mode == PermissionMode::Turbo {
                return verdict(
                    Decision::Allow,
                    "Turbo runs commands inside the project sandbox.",
                );
            }
            if !shows_blocked && command_read_only(query.target, query.shell) {
                return verdict(
                    Decision::Allow,
                    "This command only reads, inside the sandbox.",
                );
            }
        }
        let allowed: Vec<String> = query
            .grants
            .iter()
            .filter(|grant| grant.tool == query.tool)
            .filter_map(|grant| grant.target.as_deref().filter(|target| !target.is_empty()))
            .filter(|target| !outdated_command_grant(target))
            .map(command_prefix)
            .chain(allowed_commands(query.rules))
            .collect();
        if command_covered(&allowed, query.target, dialect_for(query.shell)) {
            return verdict(
                Decision::Allow,
                "The user has already allowed this command.",
            );
        }
        if let (PermissionMode::Smart, false, false, Some(command)) = (
            query.mode,
            annotations.outside_sandbox,
            shows_blocked || (blocks_path && searches_folders(query.target.unwrap_or(""))),
            query.target,
        ) {
            let outcome = smart_check(command, query.shell, query.rater.unwrap_or(&NoModel));
            return Verdict {
                decision: if outcome.allow {
                    Decision::Allow
                } else {
                    Decision::Ask
                },
                reason: outcome.reason.to_string(),
                concern: outcome.concern,
            };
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

    // Posting on the user's behalf outside the computer (a pull request, a comment) is asked every time.
    if !annotations.outside_sandbox
        && query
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

    if matches!(
        query.mode,
        PermissionMode::AcceptEdits | PermissionMode::Smart
    ) && !annotations.destructive
    {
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
        concern: None,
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
        .nfc()
        .collect::<String>()
        .to_lowercase()
}

/// Whether a path is the one a rule names, or lies in it.
pub fn path_covers(rule: &str, target: &str) -> bool {
    covers(&rule_path(rule), &rule_path(target), false)
}

/// The same for an Always allow rule, where a `[...]` allows no more than it says.
pub fn path_allowed(rule: &str, target: &str) -> bool {
    covers(&rule_path(rule), &rule_path(target), true)
}

/// Whether a path is the folder or lies in it, by its text alone.
fn lies_in(path: &str, folder: &str) -> bool {
    let top = rule_path(folder);
    !top.is_empty() && format!("{}/", rule_path(path)).starts_with(&format!("{top}/"))
}

/// A path rule as full paths. A blocked `/secrets` may mean the project's own folder, as in a .gitignore, so it counts
/// for both.
pub fn rule_paths(root: Option<&str>, effect: &str, value: &str) -> Vec<String> {
    let full = rule_in(root, value);
    let bare = value.trim().trim_matches(['"', '\'']);
    match (root, bare.strip_prefix('/')) {
        (Some(folder), Some(rest))
            if effect == "deny"
                && !rest.is_empty()
                && !rest.starts_with('/')
                && !lies_in(&full, folder) =>
        {
            vec![full, rule_in(root, rest)]
        }
        _ => vec![full],
    }
}

/// What someone typed for a rule, as one value for each rule it makes: "*.key, .env" is two, and "*.{pem,key}" and
/// "*.pem *.key" as well. A command stays as it is, and so does a name in quotes.
pub fn typed_rules(kind: &str, text: &str) -> Vec<String> {
    static LISTED: Pattern = OnceLock::new();
    static GROUP: Pattern = OnceLock::new();
    fn spread(value: &str) -> Vec<String> {
        let group = cached(&GROUP, r"^([^{}]*)\{([^{}]*,[^{}]*)\}([\s\S]*)$", NO_FLAGS);
        match group.and_then(|group| group.captures(value)).as_deref() {
            Some([_, Some(before), Some(names), Some(after)]) => names
                .split(',')
                .flat_map(|one| spread(&format!("{before}{}{after}", trim_js(one))))
                .collect(),
            _ => vec![value.to_owned()],
        }
    }
    let text = trim_js(text);
    if text.is_empty() || kind == "command" {
        return (!text.is_empty())
            .then(|| text.to_owned())
            .into_iter()
            .collect();
    }
    // One entry of a list: a name in quotes, or all up to the next comma or semicolon but for the ones in braces.
    let listed = cached(
        &LISTED,
        r#"\s*(?:"[^"]*"|'[^']*')(?=\s*(?:[,;"']|$))|(?:\{[^{}]*\}|[^,;])+"#,
        NO_FLAGS,
    );
    let mut values = Vec::new();
    for (start, end) in listed
        .map(|listed| listed.find_all(text))
        .unwrap_or_default()
    {
        let part = trim_js(&text[start..end]);
        let quoted = ['"', '\'']
            .iter()
            .any(|quote| part.len() > 1 && part.starts_with(*quote) && part.ends_with(*quote));
        if part.len() == 2 && quoted {
            continue;
        }
        let mut depth = 0;
        let words: Vec<&str> = part
            .split(|c: char| {
                match c {
                    '{' => depth = 1,
                    '}' => depth = 0,
                    _ => {}
                }
                is_js_space(c) && depth == 0
            })
            .filter(|word| !word.is_empty())
            .collect();
        // A name can hold a space, so words are taken apart only when they all look like paths, or when each could end
        // a path (a pattern, a dotfile, a folder) and the next could start one.
        let named_file = |word: &&str| {
            let ending = word
                .rsplit_once('/')
                .and_then(|(_, name)| name.rsplit_once('.'));
            ending.is_some_and(|(_, tail)| {
                !tail.is_empty() && tail.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
            })
        };
        let marked = |word: &str| word.contains(['*', '?']) || word.ends_with('/');
        let patterns = words
            .iter()
            .all(|word| word.starts_with(['.', '~', '/', '*']))
            || words.iter().all(named_file)
            || words.windows(2).all(|pair| {
                (marked(pair[0]) || (pair[0].starts_with('.') && !pair[0].contains('/')))
                    && (marked(pair[1]) || pair[1].starts_with(['.', '~', '/']))
            });
        if quoted {
            values.push(part.to_owned());
        } else if kind != "path" {
            values.extend(words.into_iter().map(str::to_owned));
        } else if patterns {
            values.extend(words.into_iter().flat_map(spread));
        } else {
            values.extend(spread(part));
        }
    }
    let mut seen = std::collections::HashSet::new();
    values.retain(|value| seen.insert(value.clone()));
    values
}

/// A saved rule's values. One saved as a list before lists were taken apart also blocks what the list names.
pub fn saved_values(rule: &PermissionRule) -> Vec<String> {
    let mut values = vec![rule.value.clone()];
    if rule.effect == "deny" {
        values.extend(typed_rules(&rule.kind, &rule.value));
        values.dedup();
    }
    values
}

/// Rules with full paths, as they hold in a task's worktree. A path in the repository counts for the worktree's copy of
/// it: a blocked one as well, an allowed one instead. `project` is the folder the paths were read from.
pub fn rules_in_worktree(
    rules: &[PermissionRule],
    worktree: &str,
    project: Option<&str>,
) -> Vec<PermissionRule> {
    // The worktree lies in ".draggy/worktrees/<id>" of its repository.
    let place = worktree.replace('\\', "/");
    let mut parts: Vec<&str> = place.trim_end_matches('/').split('/').collect();
    parts.truncate(parts.len().saturating_sub(3));
    let repository = parts.join("/");
    let mut held = Vec::new();
    for rule in rules {
        let from = [Some(repository.as_str()), project]
            .into_iter()
            .flatten()
            .find(|folder| {
                rule.kind == "path"
                    && !lies_in(&rule.value, worktree)
                    && lies_in(&rule.value, folder)
            })
            .and_then(|folder| rule.value.get(folder.trim_end_matches(['/', '\\']).len()..));
        let Some(rest) = from else {
            held.push(rule.clone());
            continue;
        };
        let own = PermissionRule {
            value: format!(
                "{}/{}",
                worktree.trim_end_matches(['/', '\\']),
                rest.trim_start_matches(['/', '\\'])
            ),
            ..rule.clone()
        };
        if rule.effect == "deny" {
            held.push(rule.clone());
        }
        held.push(own);
    }
    held
}

/// Whether one of the paths a command names is the rule's path or lies in it.
pub fn names_blocked(rule: &str, command: &CommandPaths) -> bool {
    let ruled = rule_path(rule);
    command.named.iter().any(|path| names_path(&ruled, path))
}

/// Whether a folder a command takes away holds the rule's path.
pub fn takes_blocked(rule: &str, command: &CommandPaths) -> bool {
    let ruled = rule_path(rule);
    command
        .removed
        .iter()
        .any(|path| holds(rule, path) || names_path(&ruled, path))
}

/// Whether a folder holds the rule's path.
fn holds(rule: &str, folder: &str) -> bool {
    let is_folder = rule.trim().trim_end_matches('*').ends_with(['/', '\\']);
    holds_path(&rule_path(rule), is_folder, folder)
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

fn is_flag(word: &str) -> bool {
    static FLAG: Pattern = OnceLock::new();
    hits(&FLAG, r#"^["'\\]*(-|\/[a-z]{1,2}["']?$)"#, NO_FLAGS, word)
}

/// The flags among the words, one per letter: `-rf`, `-r -f`, `--recursive --force` and `/r /f` are the same.
fn flags_in(words: &[&str]) -> BTreeSet<String> {
    let mut flags = BTreeSet::new();
    for word in words.iter().filter(|word| is_flag(word)) {
        let bare = word.replace(['"', '\'', '\\'], "");
        let flag = bare.split('=').next().unwrap_or("");
        let letters = flag.strip_prefix(['-', '/']).unwrap_or("");
        match flag {
            "--recursive" => {
                flags.insert("r".to_owned());
            }
            "--force" => {
                flags.insert("f".to_owned());
            }
            _ if (1..=5).contains(&letters.len())
                && letters.bytes().all(|letter| letter.is_ascii_lowercase()) =>
            {
                flags.extend(letters.chars().map(String::from));
            }
            _ => {
                flags.insert(flag.to_owned());
            }
        }
    }
    flags
}

/// Whether the command runs what the rule names: its words in order, with flags between them or after. `anywhere`: the
/// words may start at any place, which catches the program behind a wrapper such as `env` or `time`.
fn command_mentions(segment: &str, rule: &str, anywhere: bool) -> bool {
    static WHOLE: Pattern = OnceLock::new();
    static VARIABLE: Pattern = OnceLock::new();
    let rule = rule.trim().to_lowercase();
    let ruled: Vec<&str> = rule.split_whitespace().collect();
    if ruled.is_empty() {
        return false;
    }
    let flags = flags_in(&ruled);
    let wanted: Vec<&str> = ruled.into_iter().filter(|word| !is_flag(word)).collect();
    let line = segment.trim().to_lowercase();
    let follows = |words: &[&str], read: fn(&str) -> String| {
        let flagged =
            |start: usize| flags.is_empty() || flags.is_subset(&flags_in(&words[start..]));
        if wanted.is_empty() {
            return flagged(0);
        }
        let last = if anywhere {
            words.len()
        } else {
            last_start(words)
        };
        // Bash also runs a program whose path is written with wildcards.
        let named = |at: usize, name: &str| {
            let word = read(words[at]);
            // A rule such as `./deploy.sh` is matched as written, its folder included.
            word == name
                || words[at] == name
                || words[at].replace(['"', '\'', '\\'], "") == name
                || ((at == 0 || words[at].contains('/'))
                    && word.contains(['*', '?', '['])
                    && word.contains(|c: char| !matches!(c, '*' | '?' | '.'))
                    && fits(&word, name))
        };
        (0..words.len()).take(last.saturating_add(1)).any(|start| {
            let mut found = 0;
            let mut value = false;
            for (at, word) in words.iter().enumerate().skip(start) {
                let flag = is_flag(word);
                if !flag && named(at, wanted[found]) {
                    found += 1;
                    value = false;
                    if found == wanted.len() {
                        return flagged(start);
                    }
                } else if found > 0 && hits(&VARIABLE, r"^\$\w+$", NO_FLAGS, word) {
                    continue;
                } else if found > 0 && (flag || value) {
                    value = flag && !word.contains('=');
                } else {
                    return false;
                }
            }
            false
        })
    };
    let words: Vec<&str> = line.split_whitespace().collect();
    // A quoted value with spaces in it is one word.
    let source = r#"(?:\\.|"(?:\\.|[^"\\])*"|'[^']*'|[^\s"'\\])+"#;
    let whole: Vec<&str> = cached(&WHOLE, source, NO_FLAGS)
        .map(|regex| regex.find_all(&line))
        .unwrap_or_default()
        .into_iter()
        .map(|(start, end)| &line[start..end])
        .collect();
    follows(&words, bash_word) || follows(&whole, bash_word) || follows(&words, windows_word)
}

/// The last word a rule's first word may stand at: the program itself, where the words after it are only text.
fn last_start(words: &[&str]) -> usize {
    let bare: Vec<String> = words
        .iter()
        .map(|word| word.replace(['"', '\'', '\\'], ""))
        .collect();
    let pairs: Vec<(&str, &str)> = bare
        .iter()
        .map(|word| (word.as_str(), word.as_str()))
        .collect();
    let (program, name) = program_in(&pairs);
    let rest: Vec<&str> = bare[program..].iter().map(String::as_str).collect();
    if runs_no_word(&name, &rest) {
        program
    } else {
        words.len()
    }
}

/// Whether one of the commands in a line runs what it is sent, as a shell does.
fn line_runs_text(segments: &[String]) -> bool {
    segments.iter().any(|segment| {
        let bare = segment.to_lowercase().replace(['"', '\'', '\\'], "");
        let words: Vec<&str> = bare.split_whitespace().collect();
        let pairs: Vec<(&str, &str)> = words.iter().map(|word| (*word, *word)).collect();
        runs_text(&program_in(&pairs).1, &words)
    })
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
                Some(segments) => {
                    let anywhere = line_runs_text(&segments);
                    segments
                        .iter()
                        .any(|segment| command_mentions(segment, value, anywhere))
                }
                None => {
                    let line = without_kept_text(target);
                    let bare = line.replace(['"', '\'', '\\', '^', '`'], "");
                    let names = |text: &str| text.to_lowercase().contains(&value.to_lowercase());
                    let words =
                        bare.replace(['(', ')', '{', '}', ';', '|', '&', '<', '>', '$'], " ");
                    names(&line) || names(&bare) || command_mentions(&words, value, true)
                }
            }
        }
        "path" => !target.is_empty() && !query.annotations.executes && path_covers(value, target),
        "site" => !target.is_empty() && site_covers(value, target),
        _ => false,
    }
}

/// What a search of the project found, without the files a rule blocks: the person never named those, so the call
/// itself is allowed. A line starts with `path:line`, or follows the `path:` it belongs to.
pub fn without_blocked_files(
    output: String,
    rules: &[PermissionRule],
    full: impl Fn(&str, &[String]) -> Vec<String>,
) -> String {
    static SYMBOL: Pattern = OnceLock::new();
    static HEADING: Pattern = OnceLock::new();
    static ROW: Pattern = OnceLock::new();
    let blocked: Vec<String> = rules
        .iter()
        .filter(|rule| rule.effect == "deny" && rule.kind == "path")
        .map(|rule| rule.value.clone())
        .collect();
    if blocked.is_empty() {
        return output;
    }
    let hidden = |path: &str| {
        full(path, &blocked)
            .iter()
            .any(|path| blocked.iter().any(|rule| path_covers(rule, path)))
    };
    let named = |cell: &'static Pattern, source: &str, line: &str| {
        cached(cell, source, NO_FLAGS)
            .and_then(|regex| regex.captures(line))
            .and_then(|groups| groups.get(1).copied().flatten())
            .is_some_and(hidden)
    };
    let mut inside = false;
    let lines: Vec<&str> = output.split('\n').collect();
    let kept: Vec<&str> = lines
        .iter()
        .copied()
        .filter(|line| {
            if hits(&SYMBOL, r"^\s*\d+│", NO_FLAGS, line) {
                return !inside;
            }
            inside = named(&HEADING, r"^(\S.*):$", line);
            !inside && !named(&ROW, r"^(\S.*?)(?::\d+ | file$)", line)
        })
        .collect();
    if kept.len() == lines.len() {
        return output;
    }
    format!(
        "{}\nFiles the user has blocked in the Permissions settings were left out.",
        kept.join("\n")
    )
}

/// Whether text typed into a task holds keys that edit the line, such as Ctrl+U or Tab, so the command that runs is not
/// the one a rule reads. One key on its own types no command, unless it brings back an old one as Up does.
fn edits_its_line(text: &str) -> bool {
    let one_key = matches!(
        text,
        "\t" | "\u{1b}" | "\u{3}" | "\u{4}" | "\u{1a}" | "\u{7f}" | "\u{1b}[C" | "\u{1b}[D"
    );
    !one_key && text.contains(|c: char| c.is_ascii_control() && !matches!(c, '\n' | '\r'))
}

/// Whether an allow rule lets this call through without a question. Commands are matched through the grants
/// instead, so every command in a line must be allowed.
fn allows(rule: &PermissionRule, query: &PermissionQuery<'_>) -> bool {
    let target = query.target.unwrap_or("");
    let value = rule.value.trim();
    if value.is_empty() {
        return false;
    }
    match rule.kind.as_str() {
        "tool" => query.tool == value,
        // A ".." can lead out of the folder the rule names.
        "path" => {
            let named = match query.paths {
                [] => path_allowed(value, target),
                paths => paths.iter().all(|path| path_allowed(value, path)),
            };
            named
                && !target.is_empty()
                && !query.annotations.executes
                && !target.split(['/', '\\']).any(|part| part == "..")
        }
        "site" => !target.is_empty() && !query.annotations.executes && site_covers(value, target),
        _ => false,
    }
}

/// The command starts the allow rules name, read alongside the grants saved from "Always".
fn allowed_commands(rules: &[PermissionRule]) -> impl Iterator<Item = String> + '_ {
    rules
        .iter()
        .filter(|rule| rule.effect == "allow" && rule.kind == "command")
        .map(|rule| rule.value.trim().to_string())
}

/// Commands that only read. The sandbox mount does the real enforcing; this list only decides when the question can
/// be skipped.
const READ_ONLY_COMMANDS: [&str; 30] = [
    "dir",
    "type",
    "ls",
    "cat",
    "head",
    "tail",
    "pwd",
    "echo",
    "wc",
    "find",
    "grep",
    "rg",
    "tree",
    "where",
    "which",
    "whoami",
    "hostname",
    "get-childitem",
    "get-content",
    "select-string",
    "get-location",
    "findstr",
    "sort",
    "uniq",
    "stat",
    "file",
    "du",
    "more",
    "cd",
    "set-location",
];
const READ_ONLY_GIT: [&str; 10] = [
    "status",
    "log",
    "diff",
    "show",
    "branch",
    "blame",
    "ls-files",
    "rev-parse",
    "remote",
    "describe",
];
const BRANCH_LIST_FLAGS: [&str; 10] = [
    "-a",
    "-r",
    "-v",
    "-vv",
    "-l",
    "--all",
    "--remotes",
    "--list",
    "--verbose",
    "--show-current",
];

/// Names the file tools refuse (fs_guard.rs): credentials and key folders. A command that names one asks first.
const SECRET_FOLDERS: [&str; 9] = [
    ".ssh",
    ".aws",
    ".gnupg",
    ".gpg",
    ".docker",
    ".kube",
    ".password-store",
    "keychains",
    "credentials.d",
];
const SECRET_FILES: [&str; 5] = [
    ".netrc",
    ".npmrc",
    ".pypirc",
    "credentials",
    ".git-credentials",
];
const KEY_FILES: [&str; 4] = ["id_rsa", "id_dsa", "id_ecdsa", "id_ed25519"];
const KEY_EXTENSIONS: [&str; 5] = [".pem", ".pfx", ".p12", ".key", ".keystore"];

/// Commands that print what a file holds, where a wildcard could pick up a credential file.
const CONTENT_READERS: [&str; 6] = ["cat", "type", "head", "tail", "more", "get-content"];
/// Commands that take patterns or search files, where only some wildcards could pick up a credential file.
const PATTERN_READERS: [&str; 9] = [
    "grep",
    "rg",
    "findstr",
    "select-string",
    "sort",
    "uniq",
    "git",
    "cd",
    "set-location",
];
/// Commands no expanded variable can make write a file or print one.
const NAME_READERS: [&str; 12] = [
    "echo",
    "pwd",
    "ls",
    "dir",
    "cd",
    "set-location",
    "get-location",
    "get-childitem",
    "which",
    "where",
    "whoami",
    "hostname",
];
/// Git options before the subcommand that leave the repository and its programs as they are.
const PLAIN_GIT_OPTIONS: [&str; 3] = ["--no-pager", "-P", "--no-optional-locks"];

/// Matched as JavaScript's `/i` does without the `u` flag, which folds ASCII letters only.
fn secret_part(part: &str) -> bool {
    let part = part.to_ascii_lowercase();
    SECRET_FOLDERS.contains(&part.as_str())
        || SECRET_FILES.contains(&part.as_str())
        || part == ".env"
        || part.starts_with(".env.")
        || KEY_FILES.iter().any(|key| part.starts_with(key))
        || KEY_EXTENSIONS.iter().any(|ext| part.ends_with(ext))
}

/// Longer than any flag with a file name joined to it.
const LONGEST_FLAG: usize = 300;

pub(crate) fn names_secret(word: &str) -> bool {
    let word = word.strip_prefix(['\'', '"']).unwrap_or(word);
    let word = word.strip_suffix(['\'', '"']).unwrap_or(word);
    // A disk that ignores case also reads these letters as the plain ones.
    let path = word
        .replace('\u{17F}', "s")
        .replace('\u{212A}', "k")
        .replace(['\u{DF}', '\u{1E9E}'], "ss")
        .replace(['\u{FB05}', '\u{FB06}'], "st");
    let secret = |text: &str| text.split(['/', '\\', ':', ',', '=']).any(secret_part);
    if secret(&path) {
        return true;
    }
    // A short flag can have the file name joined to it, as in "-f.env".
    let mut letters = path.chars();
    if letters.next() != Some('-') || letters.next().is_none_or(|second| second == '-') {
        return false;
    }
    path.encode_utf16().count() > LONGEST_FLAG
        || path
            .char_indices()
            .skip(2)
            .any(|(at, _)| secret(&path[at..]))
}

type Pattern = OnceLock<Option<JsRegex>>;
const NO_FLAGS: Flags = Flags {
    case: CaseFold::Off,
    dot_all: false,
};
const IGNORE_CASE: Flags = Flags {
    case: CaseFold::AsciiOnly,
    dot_all: false,
};

/// Whether the pattern matches. One that did not compile counts as a match, so the user is asked.
fn hits(cell: &'static Pattern, source: &str, flags: Flags, text: &str) -> bool {
    cached(cell, source, flags).is_none_or(|regex| regex.is_match(text))
}

fn any_hits(cell: &'static Pattern, source: &str, words: &[&str]) -> bool {
    words.iter().any(|word| hits(cell, source, NO_FLAGS, word))
}

/// A search that walks into hidden or ignored files can read a credential file without naming it.
fn searches_hidden(head: &str, args: &[&str]) -> bool {
    static GREP: Pattern = OnceLock::new();
    static RG: Pattern = OnceLock::new();
    static FINDSTR: Pattern = OnceLock::new();
    match head {
        "grep" => any_hits(&GREP, r"^(-[^-]*[rR]|--(rec|deref|direc)|recurse$)", args),
        "rg" => any_hits(
            &RG,
            r"^(--hidden|--no-ignore|--unrestricted|-(?![tTgefr])[A-Za-z0-9]*[u.])",
            args,
        ),
        "findstr" => args
            .iter()
            .any(|word| hits(&FINDSTR, r"^[/-][a-z]*s[a-z]*$", IGNORE_CASE, word)),
        _ => false,
    }
}

/// Whether a wildcard could stand for a credential file: `*.ts` cannot, while `.e*`, `*` and `*.pem` can.
fn globs_secret(word: &str) -> bool {
    static WILDCARD: Pattern = OnceLock::new();
    static ONE_LETTER: Pattern = OnceLock::new();
    static HIDDEN: Pattern = OnceLock::new();
    static KINDS: Pattern = OnceLock::new();
    let parts: Vec<&str> = word
        .strip_prefix('!')
        .unwrap_or(word)
        .split(['/', '\\'])
        .collect();
    parts.iter().enumerate().any(|(at, part)| {
        // "[id]" alone stands for one letter.
        if !hits(&WILDCARD, r"[*?[]", NO_FLAGS, part)
            || cached(&ONE_LETTER, r"^\[{1,2}[\w.-]+\]{1,2}$", NO_FLAGS)
                .is_some_and(|regex| regex.is_match(part))
        {
            return false;
        }
        if at + 1 < parts.len() {
            return hits(&HIDDEN, r"^\.|\[", NO_FLAGS, part);
        }
        let source = r"^[\w*?-][\w.*?-]*\.(\w+|\{\w+(?:,\w+)*\})$";
        let kinds = cached(&KINDS, source, NO_FLAGS)
            .and_then(|regex| regex.captures(part))
            .and_then(|groups| groups.get(1).copied().flatten());
        kinds.is_none_or(|kinds| {
            kinds.trim_matches(['{', '}']).split(',').any(|kind| {
                ["pem", "pfx", "p12", "key", "keystore", "env", "local"]
                    .iter()
                    .any(|secret| kind.eq_ignore_ascii_case(secret))
            })
        })
    })
}

/// The command with the parts its shell takes as plain text removed: what is left can still expand.
fn expandable(segment: &str, shell: Dialect) -> String {
    static CMD: Pattern = OnceLock::new();
    static PWSH: Pattern = OnceLock::new();
    static BASH: Pattern = OnceLock::new();
    let (quoted, escapes) = match shell {
        Dialect::Cmd => (cached(&CMD, r#""[^"]*""#, NO_FLAGS), false),
        Dialect::Pwsh => (cached(&PWSH, r#""[^"]*"|'[^']*'"#, NO_FLAGS), false),
        _ => (
            cached(&BASH, r#"\\.|"(?:\\.|[^"\\])*"|'[^']*'"#, NO_FLAGS),
            true,
        ),
    };
    let mut out = String::with_capacity(segment.len());
    let mut last = 0;
    for (start, end) in quoted
        .map(|regex| regex.find_all(segment))
        .unwrap_or_default()
    {
        out.push_str(&segment[last..start]);
        last = end;
        if !segment[start..end].starts_with('"') || shell == Dialect::Cmd {
            continue;
        }
        let mut inside = segment[start..end].chars();
        while let Some(letter) = inside.next() {
            match letter {
                '\\' if escapes => {
                    inside.next();
                }
                '*' | '?' | '[' => {}
                _ => out.push(letter),
            }
        }
    }
    out.push_str(&segment[last..]);
    if shell == Dialect::Cmd {
        out = out.replace('$', "");
    }
    out
}

/// Whether a wildcard or a variable could make a reading command open a credential file, write or run something.
fn expands_to_more(segment: &str, head: &str, args: &[&str], shell: Dialect) -> bool {
    static VARIABLE: Pattern = OnceLock::new();
    static GLOB_FLAG: Pattern = OnceLock::new();
    static JOINED_GLOB: Pattern = OnceLock::new();
    let shells: &[Dialect] = match shell {
        Dialect::Any => &[Dialect::Bash, Dialect::Pwsh, Dialect::Cmd],
        _ => &[shell],
    };
    let live: Vec<String> = shells
        .iter()
        .map(|shell| expandable(segment, *shell))
        .collect();
    if !NAME_READERS.contains(&head)
        && live
            .iter()
            .any(|text| hits(&VARIABLE, r"\$[\w@*#?!{$-]", NO_FLAGS, text))
    {
        return true;
    }
    if CONTENT_READERS.contains(&head) {
        return args.iter().any(|word| globs_secret(word));
    }
    if !PATTERN_READERS.contains(&head) {
        return false;
    }
    // PowerShell's own search expands a quoted wildcard too.
    if head == "select-string" {
        return args.iter().any(|word| globs_secret(word));
    }
    // ripgrep reads a hidden file its --glob matches.
    if head == "rg" {
        let named = args.windows(2).any(|pair| {
            hits(&GLOB_FLAG, r"^(-[^-]*g|--i?glob)$", NO_FLAGS, pair[0]) && globs_secret(pair[1])
        });
        let joined = args.iter().any(|word| {
            cached(&JOINED_GLOB, r"^(?:-[^-]*?g|--i?glob=)(.+)$", NO_FLAGS)
                .and_then(|regex| regex.captures(word))
                .and_then(|groups| groups.get(1).copied().flatten())
                .is_some_and(globs_secret)
        });
        if named || joined {
            return true;
        }
    }
    live.iter()
        .any(|text| text.split(is_js_space).skip(1).any(globs_secret))
}

/// `git branch` and `git remote` list things when bare, and change things with arguments.
fn git_args_read_only(sub: &str, rest: &[&str]) -> bool {
    // --output writes a file; --ext-diff and --textconv run a program the repository's config names. Git takes them
    // cut short.
    static RUNS: Pattern = OnceLock::new();
    if any_hits(&RUNS, r"^--(ou(t|=|$)|ext|textc)", rest) {
        return false;
    }
    // Two folders compared outside the project show every file in them, hidden ones too.
    static OUTSIDE: Pattern = OnceLock::new();
    let source = r"^(--no-i|[\\/~]|[A-Za-z]:)|(^|[\\/])\.\.([\\/]|$)";
    if sub == "diff" && any_hits(&OUTSIDE, source, rest) {
        return false;
    }
    // Outside a repository two plain words are two files or folders to compare, unless the first is clearly a commit.
    // Two names with an ending are files, and what they are called is checked with every other word.
    static COMMIT: Pattern = OnceLock::new();
    static ENDING: Pattern = OnceLock::new();
    let names: Vec<&str> = rest
        .iter()
        .copied()
        .filter(|word| !word.starts_with('-'))
        .collect();
    if sub == "diff" && names.len() > 1 {
        let branch = names.len() == 2
            && names
                .iter()
                .any(|word| matches!(*word, "main" | "master" | "develop"))
            && !names
                .iter()
                .any(|word| word.starts_with('.') || word.ends_with('/'));
        let source = r"^(HEAD|@|v?\d+(\.\d+)+|(origin|upstream)\/.+|[0-9a-f]{7,40})([~^@].*)?$|^stash@\{\d+\}$|[~^]\d*$|\.\.";
        let files = names
            .iter()
            .all(|word| hits(&ENDING, r"[\w-]\.\w+$", NO_FLAGS, word));
        if !branch && !files && !hits(&COMMIT, source, NO_FLAGS, names[0]) {
            return false;
        }
    }
    match sub {
        "branch" => rest
            .iter()
            .all(|word| BRANCH_LIST_FLAGS.contains(&word.to_lowercase().as_str())),
        "remote" => match rest.iter().find(|word| !word.starts_with('-')) {
            None => rest.iter().all(|word| matches!(*word, "-v" | "--verbose")),
            Some(action) => matches!(*action, "show" | "get-url"),
        },
        _ => true,
    }
}

const FIND_WRITES: [&str; 9] = [
    "-delete", "-exec", "-execdir", "-ok", "-okdir", "-fprint", "-fprint0", "-fprintf", "-fls",
];

/// Flags and arguments that make a reading command write a file or run a program. GNU takes a long flag cut short.
fn writes_or_runs(head: &str, args: &[&str]) -> bool {
    let long = |starts: &[&str]| {
        args.iter()
            .any(|word| starts.iter().any(|start| word.starts_with(start)))
    };
    let short = |letters: &[char]| {
        args.iter().any(|word| {
            word.strip_prefix('-')
                .is_some_and(|rest| rest.split('-').next().unwrap_or("").contains(letters))
        })
    };
    match head {
        // --files0-from prints every file another file names.
        "sort" => {
            short(&['o', 'O'])
                || long(&["--o", "--co", "--fi"])
                || args
                    .iter()
                    .any(|word| word.len() > 1 && "/output".starts_with(&word.to_ascii_lowercase()))
        }
        "tree" => short(&['o', 'R']) || long(&["--output"]),
        // The second name is where uniq writes. After "--" every word is a name; before it a number can belong to its
        // flag.
        "uniq" => {
            static FLAG: Pattern = OnceLock::new();
            let end = args.iter().position(|word| *word == "--");
            let counts = |at: usize, word: &str| {
                at > 0
                    && matches!(args[at - 1], "-f" | "-s" | "-w")
                    && word.bytes().all(|digit| digit.is_ascii_digit())
            };
            let names = args.iter().enumerate().filter(|(at, word)| {
                end.is_some_and(|end| *at > end)
                    || (Some(*at) != end
                        && !counts(*at, word)
                        && !cached(&FLAG, r"^(-.|\+\d+$)", NO_FLAGS)
                            .is_some_and(|regex| regex.is_match(word)))
            });
            names.count() > 1
        }
        "file" => short(&['C']) || long(&["--c"]),
        "rg" => args
            .iter()
            .any(|word| matches!(word.split('=').next(), Some("--pre" | "--hostname-bin"))),
        _ => false,
    }
}

fn read_only_words(words: &[&str]) -> bool {
    let head = words.first().copied().unwrap_or("").to_lowercase();
    let args = words.get(1..).unwrap_or(&[]);
    if args.iter().any(|word| names_secret(word)) || searches_hidden(&head, args) {
        return false;
    }
    if head == "git" {
        let Some(at) = args
            .iter()
            .position(|word| !PLAIN_GIT_OPTIONS.contains(word))
        else {
            return false;
        };
        let sub = args[at].to_lowercase();
        return READ_ONLY_GIT.contains(&sub.as_str()) && git_args_read_only(&sub, &args[at + 1..]);
    }
    if head == "find"
        && words.iter().any(|word| {
            FIND_WRITES
                .iter()
                .any(|flag| word.eq_ignore_ascii_case(flag))
        })
    {
        return false;
    }
    if writes_or_runs(&head, args) {
        return false;
    }
    READ_ONLY_COMMANDS.contains(&head.as_str())
}

/// Read as written, and as the program gets it once the shell has taken the quotes and escapes away.
fn read_only_segment(segment: &str, shell: Dialect) -> bool {
    let words: Vec<&str> = trim_js(segment)
        .split(is_js_space)
        .filter(|word| !word.is_empty())
        .collect();
    let plain: Vec<String> = words
        .iter()
        .map(|word| word.replace(['"', '\'', '\\', '^', '`'], ""))
        .collect();
    let plain: Vec<&str> = plain.iter().map(String::as_str).collect();
    if !read_only_words(&words) || !read_only_words(&plain) {
        return false;
    }
    let head = plain.first().copied().unwrap_or("").to_lowercase();
    !expands_to_more(segment, &head, plain.get(1..).unwrap_or(&[]), shell)
}

/// True when every command in the line is on the read-only list. A line no reader can split is not.
pub fn command_read_only(command: Option<&str>, shell: Option<&str>) -> bool {
    let shell = dialect_for(shell);
    command_segments(command, shell).is_some_and(|segments| {
        // Another folder can hold a repository whose settings name a program for git to run.
        let runs = |names: &[&str]| {
            segments.iter().any(|segment| {
                let bare = segment
                    .replace(['"', '\'', '\\', '^', '`'], "")
                    .to_lowercase();
                names.iter().any(|name| {
                    bare.strip_prefix(name).is_some_and(|rest| {
                        !rest.starts_with(|c: char| c.is_ascii_alphanumeric() || c == '_')
                    })
                })
            })
        };
        !segments.is_empty()
            && !(runs(&["cd", "set-location"]) && runs(&["git"]))
            && segments
                .iter()
                .all(|segment| read_only_segment(segment, shell))
    })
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

/// Every path a call names, for path rules. A list of paths may come one per line, as a list, or as a list written as
/// text, which reaches a connected tool as a list.
pub fn paths_from_args(args: &Value) -> Vec<String> {
    let mut paths = Vec::new();
    for value in PATH_KEYS.iter().filter_map(|key| args.get(*key)) {
        match value {
            Value::String(text) => paths.extend(paths_in_text(text)),
            Value::Array(list) => paths.extend(list.iter().filter_map(path_in)),
            _ => {}
        }
    }
    paths
}

/// How a connected tool's argument names paths: by a name of the list above, or by one that only reads like it.
#[derive(Clone, Copy, PartialEq, Eq)]
enum PathName {
    Listed,
    Alike,
}

/// Which names inside an argument are paths.
#[derive(Clone, Copy, PartialEq, Eq)]
enum KeyPaths {
    None,
    /// Only a name written as a path, with a separator or a dot in it.
    Written,
    All,
}

fn path_name(key: &str) -> Option<PathName> {
    if PATH_KEYS.contains(&key) {
        return Some(PathName::Listed);
    }
    let plain = plain_key(key);
    let alike = ["files", "filenames", "uri", "uris", "dir"].contains(&plain.as_str())
        || ends_in_path(&plain)
        || PATH_KEYS.iter().any(|listed| plain_key(listed) == plain);
    alike.then_some(PathName::Alike)
}

fn plain_key(key: &str) -> String {
    key.replace(['_', '-'], "").to_lowercase()
}

/// Whether the names inside an argument are paths, as in {"files": {"src/a.ts": "text"}}.
fn holds_path_names(key: &str) -> KeyPaths {
    let plain = plain_key(key);
    if plain == "files" || plain == "filenames" || (plain.ends_with('s') && ends_in_path(&plain)) {
        KeyPaths::All
    } else {
        KeyPaths::None
    }
}

/// An XPath or a JSONPath names a place in a page or in data, never a file.
fn ends_in_path(plain: &str) -> bool {
    let one = plain.strip_suffix('s').unwrap_or(plain);
    one.ends_with("path") && one != "xpath" && one != "jsonpath"
}

/// Every path in the arguments a connected tool's server gets, however deep, for path rules. Draggy's own tools take only
/// the paths above, so a file whose text is JSON with a "path" in it is not one.
pub fn paths_sent(sent: &Value) -> Vec<String> {
    let mut paths = Vec::new();
    // A list of what is left to read and no recursion, so no depth hides a path.
    let mut left = vec![(sent, None, KeyPaths::None)];
    while let Some((value, name, names)) = left.pop() {
        match (value, name) {
            (Value::String(text), Some(name)) => {
                let found = paths_in_text(text);
                paths.extend(found.iter().flat_map(|path| paths_meant(path, name)));
            }
            (Value::Array(list), _) => {
                // The objects in a list of files have fields such as "content", so there only a name written as a path
                // is one.
                let names = match names {
                    KeyPaths::None => KeyPaths::None,
                    _ => KeyPaths::Written,
                };
                left.extend(list.iter().map(|item| (item, name, names)));
            }
            (Value::Object(fields), _) => {
                for (key, item) in fields {
                    let is_path = match names {
                        KeyPaths::None => false,
                        KeyPaths::Written => key.contains(['\\', '/', '.']),
                        KeyPaths::All => true,
                    };
                    if is_path {
                        paths.extend(paths_meant(key.trim(), PathName::Alike));
                    }
                    left.push((item, path_name(key), holds_path_names(key)));
                }
            }
            _ => {}
        }
    }
    paths.retain(|path| !path.is_empty());
    paths
}

/// The paths a text stands for. Under a listed name the text itself always counts, so that no rule reads less of it.
fn paths_meant(text: &str, name: PathName) -> Vec<String> {
    let mut paths = Vec::new();
    let scheme = text.split_once("://").map(|(scheme, _)| scheme);
    let is_file = text
        .get(..5)
        .is_some_and(|start| start.eq_ignore_ascii_case("file:"));
    if name == PathName::Listed || !(is_file || scheme.is_some_and(is_scheme)) {
        paths.push(text.to_string());
    }
    if is_file {
        paths.extend(paths_in_address(text));
    }
    paths
}

/// One letter before the colon is a Windows drive.
fn is_scheme(text: &str) -> bool {
    text.len() > 1
        && text.starts_with(|c: char| c.is_ascii_alphabetic())
        && text
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "+.-".contains(c))
}

/// The paths servers read in a file address: the one it stands for, and what is left when only its start is cut off.
fn paths_in_address(address: &str) -> Vec<String> {
    let decoded = |text: &str| percent_decode_str(text).decode_utf8_lossy().into_owned();
    let rest = &address["file:".len()..];
    let cut = rest.strip_prefix("//").unwrap_or(rest);
    let mut paths = vec![cut.to_string(), decoded(cut)];
    if let Ok(url) = Url::parse(address) {
        let host = url.host_str().filter(|host| !host.is_empty());
        let host = host.map(|host| format!("//{host}")).unwrap_or_default();
        paths.push(host + &decoded(url.path()));
    }
    for path in &mut paths {
        // "/C:/a.txt" is a path on a Windows drive.
        if matches!(path.as_bytes(), [b'/', drive, b':', ..] if drive.is_ascii_alphabetic()) {
            path.remove(0);
        }
    }
    paths.dedup();
    paths
}

fn paths_in_text(text: &str) -> Vec<String> {
    let listed = Some(text)
        .filter(|text| text.trim_start().starts_with('['))
        .and_then(|text| serde_json::from_str::<Vec<Value>>(text).ok())
        .unwrap_or_default();
    let lines = text.lines().map(str::trim).filter(|line| !line.is_empty());
    lines
        .map(str::to_string)
        .chain(listed.iter().filter_map(path_in))
        .collect()
}

fn path_in(item: &Value) -> Option<String> {
    let path = item.as_str()?.trim();
    (!path.is_empty()).then(|| path.to_string())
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

/// The words of an argument that names something. A connected tool may take a list or an object there, which is named by
/// its JSON, so that "Always" never covers more than the call that was shown.
fn named(value: Option<&Value>) -> Option<String> {
    let words = match value? {
        Value::String(text) => trim_js(text).to_string(),
        value @ (Value::Array(_) | Value::Object(_)) => stringify(value),
        _ => return None,
    };
    Some(words).filter(|words| !words.is_empty())
}

/// What a call was given besides `target`, one argument a line, so its question shows all of it.
pub fn given_beside(args: &Value, target: Option<&str>) -> Option<String> {
    let args = args.as_object()?;
    let about = target.and_then(|target| {
        args.iter()
            .find(|(_, value)| named(Some(value)).as_deref() == Some(target))
            .map(|(key, _)| key)
    });
    let lines: Vec<String> = args
        .iter()
        .filter(|(key, value)| {
            Some(*key) != about && !value.is_null() && value.as_str() != Some("")
        })
        .map(|(key, value)| match value {
            Value::String(text) => format!("{key}: {text}"),
            value => format!("{key}: {}", stringify(value)),
        })
        .collect();
    Some(lines.join("\n")).filter(|lines| !lines.is_empty())
}

/// The argument a call must have to be about anything, when it is missing: "Always" on such a call would cover every
/// file or address. `None` for a complete call and for a tool that is about nothing in particular.
pub fn missing_target<'a>(args: &Value, required: &[&'a str], executes: bool) -> Option<&'a str> {
    // The command tools here run a command only as text, so any other kind is missing too.
    let given = |key: &str| {
        let value = args.get(key);
        value.is_some_and(|value| !executes || value.is_string()) && named(value).is_some()
    };
    if let Some(command) = required.iter().find(|key| **key == "command")
        && !given(command)
    {
        return Some(command);
    }
    let mut names = required
        .iter()
        .filter(|key| **key != "command" && TARGET_KEYS.contains(key));
    let first = names.clone().next()?;
    (!names.any(|key| given(key))).then_some(first)
}

/// The path, file or address a call is about, trimmed. `None` when the call is about nothing in particular.
pub fn target_from_args(args: &Value) -> Option<String> {
    TARGET_KEYS.iter().find_map(|key| named(args.get(*key)))
}

fn mode_name(mode: &str) -> &str {
    match mode {
        "plan" => "Plan",
        "ask" => "Ask",
        "acceptEdits" => "Accept edits",
        "smart" => "Smart",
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

/// The verdict on a post to a place that may belong to someone else, which no mode, rule or earlier answer covers.
pub fn asked_every_time() -> Verdict {
    verdict(
        Decision::Ask,
        "This posts to a repository that may belong to someone else, so the user is asked every time.",
    )
}

/// What a call that needs a yes reads like where nobody answers, as in a routine.
pub fn nobody_to_ask(tool: &str) -> String {
    format!(
        "TOOL RESULT ({tool}): Not allowed. This needs the user's yes, and nobody is here to give it. Carry on without it, and say in your reply what was left out."
    )
}

/// What a declined call reads like to the model.
pub fn denied_by_user(tool: &str) -> String {
    format!(
        "TOOL RESULT ({tool}): The user declined this. Do not try it again; ask them what to do instead, or carry on without it."
    )
}
