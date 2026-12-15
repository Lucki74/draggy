//! When a finished turn earns the offer to save it as a skill, what the draft is built from, and reading the model's
//! draft back. Port of `src/agent/skillDraft.ts`, without `requestSkillDraft`, which calls the model.

use std::collections::BTreeMap;
use std::sync::OnceLock;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::compaction::utf16_prefix;
use crate::js::{CaseFold, Flags, JsRegex, cached, trim_js};
use crate::resume::SearchStep;
use crate::task_manager::Message;

/// A turn this long is worth offering to write down.
pub const SKILL_DRAFT_MIN_TOOL_CALLS: u32 = 5;
const MAX_TOOL_LINES: usize = 40;
const MAX_ASK_CHARS: usize = 1500;
pub const SKILL_NAME_MAX: usize = 64;

const NO_FLAGS: Flags = Flags {
    case: CaseFold::Off,
    dot_all: false,
};
const IGNORE_CASE: Flags = Flags {
    case: CaseFold::AsciiOnly,
    dot_all: false,
};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SkillDraft {
    pub name: String,
    pub description: String,
    pub body: String,
}

/// What the draft is written from: the user's ask and the tools the turn ran.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SkillDraftSource {
    pub chat_id: String,
    /// The model that wrote the turn, which writes the draft.
    pub model: String,
    pub ask: String,
    pub tools: Vec<String>,
}

/// A finished turn, as the offer sees it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OfferInput<'a> {
    /// The user's setting; only `Some(false)` turns the offer off.
    pub skill_suggestions: Option<bool>,
    /// True when the turn ran in a project folder, which is what Code mode is.
    pub code_mode: bool,
    pub aborted: bool,
    pub failed: bool,
    pub tool_calls: Option<&'a BTreeMap<String, u32>>,
}

/// One message of the draft request.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct DraftMessage {
    pub role: &'static str,
    pub content: String,
}

pub fn total_tool_calls(tool_calls: Option<&BTreeMap<String, u32>>) -> u32 {
    tool_calls.map_or(0, |calls| calls.values().sum())
}

/// Whether a finished turn earns the offer: it worked, in Code, through enough tool calls, and the user has not turned it off.
pub fn should_offer_skill_draft(input: &OfferInput) -> bool {
    if input.skill_suggestions == Some(false) {
        return false;
    }
    if !input.code_mode || input.aborted || input.failed {
        return false;
    }
    total_tool_calls(input.tool_calls) >= SKILL_DRAFT_MIN_TOOL_CALLS
}

/// The user's last real message, which is what the turn answered. A notice is not one.
pub fn last_ask(messages: &[Message]) -> String {
    messages
        .iter()
        .rev()
        .find(|message| message.role == "user" && !is_notice(message))
        .map(|message| {
            trim_js(message.text_content.as_deref().unwrap_or(&message.content)).to_string()
        })
        .unwrap_or_default()
}

fn is_notice(message: &Message) -> bool {
    message
        .extra
        .get("notice")
        .and_then(Value::as_str)
        .is_some_and(|notice| !notice.is_empty())
}

/// JavaScript's `.replace(/\s+/g, " ")`.
fn collapse_space(text: &str) -> String {
    static SPACE: OnceLock<Option<JsRegex>> = OnceLock::new();
    match cached(&SPACE, r"\s+", NO_FLAGS) {
        Some(regex) => regex.replace_all(text, " "),
        None => text.to_string(),
    }
}

/// One line per tool step, in the order they ran.
pub fn tool_sequence(steps: Option<&[SearchStep]>) -> Vec<String> {
    let mut lines = Vec::new();
    for step in steps.unwrap_or_default() {
        let tool = step.extra.get("tool").and_then(Value::as_str).unwrap_or("");
        // A research card's searches and reads have lines of their own, and only one runtime names the card's tool.
        if tool.is_empty() || step.kind == "tool_call" || step.kind == "research_run" {
            continue;
        }
        let collapsed = collapse_space(step.content.as_deref().unwrap_or(""));
        let detail = utf16_prefix(trim_js(&collapsed), 100);
        lines.push(if detail.is_empty() {
            tool.to_string()
        } else {
            format!("{tool}: {detail}")
        });
        if lines.len() >= MAX_TOOL_LINES {
            break;
        }
    }
    lines
}

pub fn build_draft_source(
    chat_id: &str,
    model: &str,
    messages: &[Message],
    steps: Option<&[SearchStep]>,
) -> SkillDraftSource {
    SkillDraftSource {
        chat_id: chat_id.to_string(),
        model: model.to_string(),
        ask: utf16_prefix(&last_ask(messages), MAX_ASK_CHARS).to_string(),
        tools: tool_sequence(steps),
    }
}

pub fn draft_messages(source: &SkillDraftSource) -> Vec<DraftMessage> {
    let ask = if source.ask.is_empty() {
        "(unknown)"
    } else {
        &source.ask
    };
    let tools = if source.tools.is_empty() {
        "(none recorded)".to_string()
    } else {
        source.tools.join("\n")
    };
    vec![
        DraftMessage {
            role: "system",
            content: concat!(
                "You write reusable skills for a coding assistant. A skill is a SKILL.md file. Reply with the file only, no code fence and no commentary.\n",
                "Format:\n---\nname: short-lowercase-hyphenated-name\ndescription: One sentence saying what it does and when to use it.\n---\n\n## When to use\n...\n\n## Steps\n1. ...\n\n",
                "Generalise: describe the method, not this one task's file names or values.",
            )
            .to_string(),
        },
        DraftMessage {
            role: "user",
            content: format!(
                "The user asked:\n{ask}\n\nThe assistant then used these tools, in order:\n{tools}\n\nWrite the skill that would let it do this kind of task again."
            ),
        },
    ]
}

/// A folder name from whatever the model called the skill.
pub fn slugify(text: &str) -> String {
    static NOT_SLUG: OnceLock<Option<JsRegex>> = OnceLock::new();
    let lower = text.to_lowercase();
    let hyphenated = match cached(&NOT_SLUG, "[^a-z0-9]+", NO_FLAGS) {
        Some(regex) => regex.replace_all(&lower, "-"),
        None => lower,
    };
    utf16_prefix(hyphenated.trim_matches('-'), SKILL_NAME_MAX)
        .trim_end_matches('-')
        .to_string()
}

/// `^key:[ \t]*(.*)$` with the `i` and `m` flags, trimmed and stripped of one quote at each end. The `m` flag starts
/// a line after any JavaScript line terminator, so the lines are split on all four.
fn field(frontmatter: &str, key: &str) -> String {
    let value = frontmatter
        .split(['\n', '\r', '\u{2028}', '\u{2029}'])
        .find_map(|line| {
            let head = line.get(..key.len())?;
            let rest = line.get(key.len()..)?.strip_prefix(':')?;
            head.eq_ignore_ascii_case(key).then_some(rest)
        })
        .map_or("", trim_js);
    let value = value.strip_prefix(['"', '\'']).unwrap_or(value);
    value.strip_suffix(['"', '\'']).unwrap_or(value).to_string()
}

/// Reads the model's reply as a draft. Tolerates a code fence and a think block; None without a name, description and body.
pub fn parse_skill_draft(raw: &str) -> Option<SkillDraft> {
    static CLOSED_THINK: OnceLock<Option<JsRegex>> = OnceLock::new();
    static OPEN_THINK: OnceLock<Option<JsRegex>> = OnceLock::new();
    static FENCE: OnceLock<Option<JsRegex>> = OnceLock::new();
    static FRONTMATTER: OnceLock<Option<JsRegex>> = OnceLock::new();

    let closed = cached(&CLOSED_THINK, r"<think>[\s\S]*?<\/think>", IGNORE_CASE)?;
    let open = cached(&OPEN_THINK, r"<think>[\s\S]*$", IGNORE_CASE)?;
    let unix = open
        .replace_all(&closed.replace_all(raw, ""), "")
        .replace("\r\n", "\n");
    let mut text = trim_js(&unix);
    let fence = cached(&FENCE, r"^```[a-z]*\n([\s\S]*?)\n```$", IGNORE_CASE)?;
    if let Some(inner) = fence.captures(text).and_then(|groups| groups[1]) {
        text = trim_js(inner);
    }

    let frontmatter = cached(
        &FRONTMATTER,
        r"^---\n([\s\S]*?)\n---\n?([\s\S]*)$",
        NO_FLAGS,
    )?;
    let groups = frontmatter.captures(text)?;
    let (header, body) = (groups[1].unwrap_or(""), trim_js(groups[2].unwrap_or("")));
    let name = slugify(&field(header, "name"));
    let description = collapse_space(&field(header, "description"));
    if name.is_empty() || description.is_empty() || body.is_empty() {
        return None;
    }
    Some(SkillDraft {
        name,
        description,
        body: body.to_string(),
    })
}
