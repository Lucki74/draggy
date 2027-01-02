//! The agent turn loop: a port of `src/agent/agentLoop.ts`. The model, engine, tools, host and observer are traits, so a
//! turn runs the same way against a scripted fake in a test as against a real engine. Clock and ids come in as values.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Component, Path, PathBuf};

use draggy_providers::types::TokenUsage;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tracing::{debug, warn};

use crate::announcement::announces_action;
use crate::auto_continue::OutOfContextInfo;
use crate::blocked_paths::{blocked_aliases, led_out, on_disk_in_command};
use crate::command_paths::{CommandPaths, outside_sandbox, paths_in_command};
use crate::commands::{REQUEST_OUTSIDE_SANDBOX, RUN_AS_ADMIN, RUN_COMMAND, TASK_INPUT, input_for};
use crate::compaction::{CompactionState, FALLBACK_CHARS_PER_TOKEN, render_compaction_block};
use crate::context_breakdown::{ContextBreakdown, LoadedSkillPart, PromptParts, measure_breakdown};
use crate::context_fit::{
    LearnedRatios, MAX_FIT_RETRIES, REPLY_HEADROOM_TOKENS, fit_wire, keep_tool_results,
    read_overflow, window_filled, wire_texts,
};
use crate::effort::{
    Effort, EffortInput, Surface, effective_effort, effort_on_wire, local_budget, supported_efforts,
};
use crate::hooks::{HookDecision, HookEvent, can_continue_stop};
use crate::js::{is_js_space, trim_js, trim_start_js, utf16_len, utf16_suffix};
use crate::live_turn::LiveTurn;
use crate::parallel_calls::{CallGroup, MAX_PARALLEL_TOOLS, call_lane, partition_calls};
use crate::parsing::{
    ParsedToolCall, ToolParser, extract_file_streaming_args, extract_thought, has_think_closer,
    has_think_tag, has_tool_marker_across, parse_tool_call, strip_thought,
};
use crate::partial_args::PartialArgsScanner;
use crate::permissions::{
    Decision, Grant, PermissionMode, PermissionQuery, PermissionRule, ToolAnnotations, Verdict,
    add_grant, asked_every_time, decide, denied_by_user, given_beside, grants_for, missing_target,
    nobody_to_ask, path_covers, paths_from_args, paths_sent, refusal_for, target_from_args,
    without_blocked_files,
};
use crate::project_files::{ProjectFiles, render_project_files};
use crate::prompts::{
    CommandSandbox, ProjectMemory, PromptEnvironment, PromptMode, PromptProfile, PromptSettings,
    PromptSkill, PromptTool, SystemPromptInput, WebMode, build_system_prompt, current_time_note,
    describe_skills, describe_tools_for_prompt, render_memory,
};
use crate::repetition::find_repetition;
use crate::resume::{
    SearchStep, StepApproval, WORK_RECAP_HEADING, build_resume_message, describe_completed_work,
    join_continuation, strip_work_recap,
};
use crate::skills::{
    InstalledSkill, LoadedSkill, Side, SkillReader, loaded_skill_ids, render_invoked_skill,
    render_loaded_skills, render_skill, skill_invocation, skills_for,
};
use crate::sound_text::{is_sound, sound_text};
use crate::stopped_reply::stopped_reply_note;
use crate::subagent::{
    ChildRunResult, ChildRunSpec, MAX_SUBAGENT_LOOPS, ParentSpend, RUN_SUBAGENT, SubagentConfig,
    SubagentHost, SubagentStatus, SubagentStepState, SubagentUpdate, add_child_metrics,
    admit_child, offer_tier, offer_worktree, read_spawn, subagent_slots, tool_result,
};
use crate::task_inbox::{TaskInboxItem, describe_ended, english_ended};
use crate::task_manager::{CancelSignal, Message, Seed};
use crate::token_count::{TokenCache, chars_per_token_of};
use crate::tool_channel::{
    MAX_UNREADABLE_PASSES, RepairedCall, ToolDefinition, looks_like_call, read_repair,
    repair_prompt, repair_schema, unreadable_arguments,
};
use crate::tool_grammar::tool_grammar;
use crate::video_handle::{TrackedVideo, track_videos, video_handle_line, video_ref_of};

/// How often a streamed pass may repaint the timeline, in milliseconds.
pub const STREAM_UI_INTERVAL_MS: f64 = 50.0;
/// How often the speed line and the context meter hear from a running pass, in milliseconds.
pub const LIVE_INTERVAL_MS: f64 = 250.0;
/// The reply shown when the loop limit is reached with no answer written.
pub const EXHAUSTED_MESSAGE: &str = "I apologize, but I reached the maximum number of search steps without finding a definitive final answer.";
/// Sent when the model announced an action and stopped; asked once.
pub const ACT_ON_ANNOUNCEMENT: &str = "You said what you would do next but did not do it. Make that tool call now, or if you have finished, give your final answer.";
/// Sent when a reply was cut off, so the model carries on rather than restarting.
pub const CONTINUE_PROMPT: &str = "Your previous reply was cut off. Carry straight on from the exact character it stopped at, even if that is in the middle of a word or a sentence. Write only what comes next: no greeting, no preamble, no repetition of what you already wrote, and no repeating work you already finished.";
/// Sent once when a reasoning model stopped after its tools without writing an answer.
pub const FINAL_ANSWER_PROMPT: &str = "Please provide your final answer to the user based on your reasoning and the gathered information.";

const IMAGE_EXTENSIONS: [&str; 6] = ["png", "jpg", "jpeg", "gif", "webp", "bmp"];
/// The one call streamed as a file card; project writes stay one row each, as in the web loop.
const FILE_TOOL: &str = "create_file";
const UPDATE_PLAN: &str = "update_plan";
/// Step kinds that clear every live call row when they arrive.
const CLEARS_ALL_LIVE: [&str; 5] = ["text", "thinking", "loading", "steer", "tool_call"];
const STARTED_AT: &str = "startedAt";
const MAX_IMAGE_CHARS: i64 = 4000;
/// The workspace a conversation without one reads its skills from.
const DEFAULT_WORKSPACE: &str = "default";

/// Cancellation shared by the loop, its tools and whoever stops the turn.
pub type CancelToken = CancelSignal;

// ---------------------------------------------------------------------------------------------------------------
// Values that cross the boundary
// ---------------------------------------------------------------------------------------------------------------

/// The answer to a permission question, as the approval card gives it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ApprovalAnswer {
    Once,
    Task,
    Workspace,
    No,
    /// The card's setup button: set the sandbox up and run the command in it.
    Sandbox,
}

impl ApprovalAnswer {
    fn as_str(self) -> &'static str {
        match self {
            Self::Once => "once",
            Self::Task => "task",
            Self::Workspace => "workspace",
            Self::No => "no",
            Self::Sandbox => "sandbox",
        }
    }
}

/// State a provider hands back with a reply, to be returned with the next request of the same turn or conversation.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProviderState {
    pub instance_id: String,
    pub state: Value,
}

/// A tool call the model made. Its arguments are the object the model wrote, or a string holding their text when that
/// is no JSON object.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ToolCall {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    pub name: String,
    pub arguments: Value,
}

/// A message as it goes to the model. Only the fields a request carries.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct WireMessage {
    pub role: String,
    pub content: String,
    /// An earlier reply's reasoning, sent back so the model keeps reasoning.
    pub thinking: Option<String>,
    pub images: Vec<String>,
    pub tool_calls: Vec<ToolCall>,
    pub tool_call_id: Option<String>,
    pub tool_name: Option<String>,
    /// Whatever the provider handed back with the reply, passed on as it was stored.
    pub provider_state: Option<Value>,
    /// The stored message's reference, sent to a provider so it can match turns. Never sent to the built-in engine.
    pub draggy_ref: Option<DraggyRef>,
    /// Kept when a long chat is squeezed into the window: the folded part's record and what a start hook said. Never sent.
    pub pinned: bool,
}

/// Identifies a stored message to a provider, by its id and a hash of what it holds.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DraggyRef {
    pub id: String,
    pub hash: String,
}

/// Computes the reference of each message a provider turn carries. Hashing lives with the provider code.
pub trait MessageRefs {
    fn reference(&mut self, message: &Message) -> DraggyRef;
}

impl WireMessage {
    pub fn text(role: &str, content: impl Into<String>) -> Self {
        Self {
            role: role.to_string(),
            content: content.into(),
            ..Self::default()
        }
    }

    /// A user message that stays when a long chat is squeezed into the window.
    fn pinned(content: impl Into<String>) -> Self {
        Self {
            pinned: true,
            ..Self::text("user", content)
        }
    }
}

/// The result of a tool, or a refusal, as the model reads it back.
fn tool_message(call: &ToolCall, content: String) -> WireMessage {
    WireMessage {
        role: "tool".to_string(),
        content,
        tool_call_id: call.id.clone(),
        tool_name: Some(call.name.clone()),
        ..WireMessage::default()
    }
}

/// The metrics of one generation, as the speed line and the statistics page read them.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GenerationMetrics {
    pub prompt_tokens: f64,
    pub response_tokens: f64,
    pub prompt_ms: f64,
    pub response_ms: f64,
    pub load_ms: f64,
    pub total_ms: f64,
    pub tokens_per_second: f64,
    pub time_to_first_token_ms: Option<f64>,
    pub context_window: f64,
    pub model: String,
    pub gpu_percent: Option<f64>,
    pub breakdown: Option<ContextBreakdown>,
    /// One entry per request the turn made, in order. Each is priced alone because a long prompt can move a single
    /// request into a dearer tier; empty for an engine that reports no split (a local model).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub pass_usage: Vec<TokenUsage>,
}

/// The counts a finished generation reports. Durations are in nanoseconds, as the engine sends them.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct FinalCounts {
    pub done_reason: Option<String>,
    pub prompt_eval_count: f64,
    pub eval_count: f64,
    pub prompt_eval_duration_ns: f64,
    pub eval_duration_ns: f64,
    pub load_duration_ns: f64,
    pub total_duration_ns: f64,
    /// The cache and reasoning split, from a provider that reports one.
    pub usage: Option<TokenUsage>,
}

/// `readMetrics`: the figures of one generation, or none when the engine reported nothing.
pub fn read_metrics(
    counts: &FinalCounts,
    model: &str,
    context_window: f64,
    time_to_first_token_ms: Option<f64>,
) -> Option<GenerationMetrics> {
    if counts.eval_count == 0.0 && counts.eval_duration_ns == 0.0 {
        return None;
    }
    let response_ms = counts.eval_duration_ns / NS_PER_MS;
    Some(GenerationMetrics {
        prompt_tokens: counts.prompt_eval_count,
        response_tokens: counts.eval_count,
        prompt_ms: counts.prompt_eval_duration_ns / NS_PER_MS,
        response_ms,
        load_ms: counts.load_duration_ns / NS_PER_MS,
        total_ms: counts.total_duration_ns / NS_PER_MS,
        tokens_per_second: rate(counts.eval_count, response_ms),
        time_to_first_token_ms,
        context_window,
        model: model.to_string(),
        gpu_percent: None,
        breakdown: None,
        pass_usage: counts.usage.into_iter().collect(),
    })
}

const NS_PER_MS: f64 = 1_000_000.0;

fn rate(tokens: f64, ms: f64) -> f64 {
    if ms > 0.0 { tokens / ms * 1000.0 } else { 0.0 }
}

/// `mergeMetrics`: adds one generation's figures to the turn so far.
pub fn merge_metrics(
    earlier: Option<GenerationMetrics>,
    later: Option<GenerationMetrics>,
) -> Option<GenerationMetrics> {
    let (Some(a), Some(b)) = (earlier.as_ref(), later.as_ref()) else {
        return later.or(earlier);
    };
    let response_tokens = a.response_tokens + b.response_tokens;
    let response_ms = a.response_ms + b.response_ms;
    Some(GenerationMetrics {
        prompt_tokens: a.prompt_tokens.max(b.prompt_tokens),
        response_tokens,
        prompt_ms: a.prompt_ms + b.prompt_ms,
        response_ms,
        load_ms: a.load_ms.max(b.load_ms),
        total_ms: a.total_ms + b.total_ms,
        tokens_per_second: rate(response_tokens, response_ms),
        time_to_first_token_ms: a.time_to_first_token_ms.or(b.time_to_first_token_ms),
        context_window: a.context_window.max(b.context_window),
        model: a.model.clone(),
        gpu_percent: b.gpu_percent.or(a.gpu_percent),
        breakdown: None,
        pass_usage: a.pass_usage.iter().chain(&b.pass_usage).copied().collect(),
    })
}

/// A plan step's status, as the checklist marks it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PlanStatus {
    Todo,
    Doing,
    Done,
}

/// One step of a turn's plan.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlanItem {
    pub id: String,
    pub text: String,
    pub status: PlanStatus,
}

/// How many steps are worth showing before a plan is just a wall.
pub const MAX_PLAN_ITEMS: usize = 20;

/// `parsePlan`: reads a checklist the model wrote. A list item counts even without brackets, since the model meant it.
pub fn parse_plan(text: &str) -> Vec<PlanItem> {
    let mut items: Vec<PlanItem> = Vec::new();
    for line in text
        .split('\n')
        .map(trim_js)
        .filter(|line| !line.is_empty())
    {
        if items.len() >= MAX_PLAN_ITEMS {
            break;
        }
        let without_bullet = strip_bullet(line);
        let (status, body) = match marked(without_bullet) {
            Some((mark, rest)) => (status_of(mark), trim_js(rest)),
            None => (PlanStatus::Todo, trim_js(without_bullet)),
        };
        if body.is_empty() {
            continue;
        }
        items.push(PlanItem {
            id: format!("step-{}", items.len() + 1),
            text: body.to_string(),
            status,
        });
    }

    // Exactly one step can be in hand at a time; a second "doing" is told back as a waiting step.
    let mut seen_doing = false;
    for item in &mut items {
        if item.status != PlanStatus::Doing {
            continue;
        }
        if seen_doing {
            item.status = PlanStatus::Todo;
        }
        seen_doing = true;
    }
    items
}

/// `^(?:[-*•]|\d+[.)])\s*` removed from the front of a line.
fn strip_bullet(line: &str) -> &str {
    if let Some(rest) = line.strip_prefix(['-', '*', '•']) {
        return trim_start_js(rest);
    }
    let digits = line.bytes().take_while(u8::is_ascii_digit).count();
    if digits > 0 && matches!(line.as_bytes().get(digits), Some(b'.' | b')')) {
        return trim_start_js(&line[digits + 1..]);
    }
    line
}

/// `^\[([^\]]*)\]\s*(.*)$`: the text inside the first brackets, and what follows them.
fn marked(line: &str) -> Option<(&str, &str)> {
    let inner = line.strip_prefix('[')?;
    let close = inner.find(']')?;
    let rest = trim_start_js(&inner[close + 1..]);
    // JS `.` stops at a line terminator, so one left in the rest makes the whole pattern miss.
    if rest.contains(['\r', '\u{2028}', '\u{2029}']) {
        return None;
    }
    Some((&inner[..close], rest))
}

fn status_of(mark: &str) -> PlanStatus {
    match trim_js(mark).to_lowercase().as_str() {
        "x" | "done" => PlanStatus::Done,
        ">" | "-" | "doing" => PlanStatus::Doing,
        _ => PlanStatus::Todo,
    }
}

/// `renderPlan`: the checklist as text, one line per step.
pub fn render_plan(items: &[PlanItem]) -> String {
    items
        .iter()
        .map(|item| {
            let mark = match item.status {
                PlanStatus::Todo => "[ ]",
                PlanStatus::Doing => "[>]",
                PlanStatus::Done => "[x]",
            };
            format!("{mark} {}", item.text)
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// `samePlan`: the same texts in the same states, in the same order.
pub fn same_plan(left: &[PlanItem], right: &[PlanItem]) -> bool {
    left.len() == right.len()
        && left
            .iter()
            .zip(right)
            .all(|(a, b)| a.text == b.text && a.status == b.status)
}

/// `describeEdit`: what the model is told when the user changed the plan under it.
pub fn describe_edit(items: &[PlanItem]) -> String {
    if items.is_empty() {
        return "The user cleared the plan. Ask them what they want instead of carrying on with the old steps.".to_string();
    }
    format!(
        "The user edited the plan. It now reads:\n\n{}\n\nWork to this, not to the version you wrote. Mark a step done as you finish it.",
        render_plan(items)
    )
}

/// What becomes of a plan the model wrote.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SettledPlan {
    /// It is not recorded, and the tool answers this.
    Refused(String),
    /// These steps are recorded, and `note` is added to the tool's answer.
    Taken { steps: String, note: String },
}

/// `settlePlan`: what becomes of a plan the model wrote, given the one it knew and the one there is now. A step the user
/// only ticked goes into the model's plan. After any other change it is not recorded; the next request brings the user's.
pub fn settle_plan(
    steps: &str,
    seen: Option<&[PlanItem]>,
    live: Option<&[PlanItem]>,
) -> SettledPlan {
    let as_written = || SettledPlan::Taken {
        steps: steps.to_owned(),
        note: String::new(),
    };
    let known = seen.unwrap_or_default();
    let Some(live) = live.filter(|live| !same_plan(known, live)) else {
        return as_written();
    };
    if live.is_empty() {
        return SettledPlan::Refused("TOOL RESULT (update_plan): Not recorded. The user cleared the plan while you were writing this one.".to_owned());
    }
    let same_steps =
        live.len() == known.len() && live.iter().zip(known).all(|(a, b)| a.text == b.text);
    if !same_steps {
        return SettledPlan::Refused("TOOL RESULT (update_plan): Not recorded. The user changed the plan while you were writing this one. Their version follows. Send the whole plan again with their changes in it.".to_owned());
    }

    let mut items = parse_plan(steps);
    let mut unmatched: Vec<&mut PlanItem> = items.iter_mut().collect();
    let mut marked = Vec::new();
    for (item, before) in live.iter().zip(known) {
        let at = unmatched.iter().position(|step| step.text == item.text);
        let step = at.map(|at| unmatched.remove(at));
        let is_done = |status: PlanStatus| status == PlanStatus::Done;
        if item.status == before.status
            || step
                .as_ref()
                .is_some_and(|step| is_done(step.status) == is_done(item.status))
        {
            continue;
        }
        if let Some(step) = step {
            step.status = item.status;
        }
        marked.push(item.clone());
    }
    if items.is_empty() || marked.is_empty() {
        return as_written();
    }
    SettledPlan::Taken {
        steps: render_plan(&items),
        note: format!(
            "\nWhile you were writing, the user marked these steps:\n{}\nKeep that in your next plan.",
            render_plan(&marked)
        ),
    }
}

/// `describePlan`: what the model is told at the start of a turn that already has a plan.
pub fn describe_plan(items: &[PlanItem]) -> String {
    format!(
        "The plan for this task so far:\n\n{}\n\nCarry on from it. Call update_plan with the whole list whenever a step changes, and stop when every step is done.",
        render_plan(items)
    )
}

// ---------------------------------------------------------------------------------------------------------------
// Wire messages
// ---------------------------------------------------------------------------------------------------------------

/// Characters of earlier tool work kept per reply; the same text each turn keeps the cache prefix.
const HISTORY_WORK_BUDGET: usize = 800;

/// Steps that hold a result worth remembering; a bare "searching" label says nothing.
const HISTORY_WORK_STEPS: [&str; 10] = [
    "command",
    "run_code",
    "create_file",
    "image",
    "video",
    "results",
    "library",
    "reading",
    "loaded",
    "scanned",
];

/// The tool output a past reply worked from, under its heading, so a later turn can still use it.
fn tool_results_block(results: &[String]) -> Option<String> {
    (!results.is_empty())
        .then(|| format!("[Tool results this reply used]\n{}", results.join("\n\n")))
}

/// What a later turn is told about a past reply besides its text: that it was stopped, its work and its tool results.
fn reply_notes(message: &Message) -> Vec<String> {
    let steps: Vec<SearchStep> = message
        .steps
        .iter()
        .flatten()
        .filter(|step| HISTORY_WORK_STEPS.contains(&step.kind.as_str()))
        .cloned()
        .collect();
    let stopped = message.stopped.unwrap_or(false);
    let work = describe_completed_work(&steps, HISTORY_WORK_BUDGET);
    [
        stopped.then(|| stopped_reply_note(message)),
        work.map(|work| format!("{WORK_RECAP_HEADING}\n{work}")),
        tool_results_block(message.tool_results.as_deref().unwrap_or_default()),
    ]
    .into_iter()
    .flatten()
    .collect()
}

/// `toWireMessage`: one stored message as the model reads it. Images are sent as bare base64; anything the model
/// cannot take is said in words, so it does not guess at what was attached.
pub fn to_wire_message(message: &Message, allow_images: bool, keep_thinking: bool) -> WireMessage {
    to_wire_message_with_videos(
        message,
        allow_images,
        keep_thinking,
        &track_videos(&[message]),
    )
}

/// `toWireMessage` with the chat's video numbering, so `v2` stays `v2` in every turn.
pub fn to_wire_message_with_videos(
    message: &Message,
    allow_images: bool,
    keep_thinking: bool,
    videos: &[TrackedVideo],
) -> WireMessage {
    let mut content = message.content.clone();
    let mut images: Vec<String> = Vec::new();

    for attachment in message.attachments.iter().flatten() {
        let extension = attachment
            .name
            .rsplit('.')
            .next()
            .unwrap_or_default()
            .to_lowercase();
        let is_image =
            attachment.kind.starts_with("image/") || IMAGE_EXTENSIONS.contains(&extension.as_str());

        if is_image && allow_images {
            let base64 = match attachment.content.find(',') {
                Some(comma) => &attachment.content[comma + 1..],
                None => attachment.content.as_str(),
            };
            let base64 = trim_js(base64);
            // Empty data makes the model reject the whole request, so say the image was not read.
            if base64.is_empty() {
                content.push_str(&format!(
                    "\n\n[Attached image: {}. The image data could not be read, so it was not sent.]",
                    attachment.name
                ));
            } else {
                images.push(base64.to_string());
            }
        } else if is_image {
            content.push_str(&format!(
                "\n\n[Attached image: {}. This model cannot read images, so describe the limitation instead of guessing its contents.]",
                attachment.name
            ));
        } else if attachment.kind.starts_with("video/") {
            let video = video_ref_of(attachment)
                .and_then(|(hash, ..)| videos.iter().find(|video| video.hash == hash));
            match video {
                Some(video) => {
                    content.push_str("\n\n");
                    content.push_str(&video_handle_line(video, allow_images));
                }
                None => content.push_str(&format!(
                    "\n\n[Attached video: {}. It could not be read.]",
                    attachment.name
                )),
            }
        } else if is_sound(attachment) {
            content.push_str("\n\n");
            content.push_str(&sound_text(attachment));
        } else if !is_binary(&attachment.content) {
            content.push_str(&format!(
                "\n\n--- ATTACHED FILE: {} ---\n{}\n--- END ATTACHED FILE ---",
                attachment.name, attachment.content
            ));
        } else {
            content.push_str(&format!("\n\n[Attached Binary File: {}]", attachment.name));
        }
    }

    if message.role == "assistant" {
        for note in reply_notes(message) {
            content.push_str("\n\n");
            content.push_str(&note);
        }
    }

    // Thinking read from between tags is in the text already, so it goes back there and not a second time.
    let in_text =
        |thought: &str| message.content.contains(thought) && has_think_tag(&message.content);
    let thinking = if keep_thinking && message.role == "assistant" {
        let parts: Vec<&str> = message
            .steps
            .iter()
            .flatten()
            .filter(|step| step.kind == "thinking")
            .filter_map(|step| step.content.as_deref())
            .filter(|text| !trim_js(text).is_empty() && !in_text(text))
            .collect();
        parts.join("\n\n")
    } else {
        String::new()
    };

    let trimmed = trim_js(&content);
    WireMessage {
        role: message.role.clone(),
        content: if trimmed.is_empty() {
            " ".to_string()
        } else {
            trimmed.to_string()
        },
        thinking: (!thinking.is_empty()).then_some(thinking),
        images,
        provider_state: message
            .provider_state
            .clone()
            .filter(|state| draggy_js::truthy(state) && !signs_thinking(state)),
        ..WireMessage::default()
    }
}

/// Signed thinking binds the exact request it answered, which later turns rewrite, so the API refuses it there.
/// Only the turn under way replays it; an account's thread id stays.
fn signs_thinking(tagged: &Value) -> bool {
    tagged
        .get("state")
        .and_then(|state| state.get("blocks"))
        .is_some_and(Value::is_array)
}

/// `isBinary`: control characters and U+FFFD mark binary. Letters outside ASCII are ordinary text, and a data URL is
/// never binary.
pub fn is_binary(text: &str) -> bool {
    if text.is_empty() || text.starts_with("data:") {
        return false;
    }
    text.chars().any(|c| {
        matches!(c, '\u{0}'..='\u{8}' | '\u{B}' | '\u{C}' | '\u{E}'..='\u{1F}' | '\u{7F}'..='\u{9F}' | '\u{FFFD}')
    })
}

/// The call as a request may carry it back. An engine's chat template parses the arguments, so unreadable ones go as
/// none.
fn sendable_call(call: &ToolCall) -> ToolCall {
    let mut sent = call.clone();
    if sent.arguments.is_string() {
        sent.arguments = json!({});
    }
    sent
}

/// `callsText`: native tool calls as the request carries them, JSON with their arguments.
pub(crate) fn calls_text(calls: &[ToolCall]) -> String {
    if calls.is_empty() {
        return String::new();
    }
    let wire = calls.iter().map(|call| {
        let mut out = json!({"function": {"name": call.name, "arguments": call.arguments}});
        if let Some(id) = &call.id {
            out["id"] = json!(id);
        }
        out
    });
    Value::Array(wire.collect()).to_string()
}

/// `estimateChars`: what a request weighs on the wire, in UTF-16 units. Each image counts as a fixed allowance.
pub fn estimate_chars(messages: &[WireMessage], tool_chars: i64) -> i64 {
    tool_chars
        + messages
            .iter()
            .map(|message| {
                utf16_len(&message.content) as i64
                    + message
                        .thinking
                        .as_deref()
                        .map_or(0, |t| utf16_len(t) as i64)
                    + utf16_len(&calls_text(&message.tool_calls)) as i64
                    + message.images.len() as i64 * MAX_IMAGE_CHARS
            })
            .sum::<i64>()
}

/// Keeps a provider's state only on messages bound for that provider, as `scopeToTarget` does.
pub fn scope_to_target(messages: &[WireMessage], model: &str) -> Vec<WireMessage> {
    let instance = provider_of(model);
    messages
        .iter()
        .map(|message| {
            let mut kept = message.clone();
            // As `scopeToTarget` reads it, a state with no string instance id belongs to no provider.
            if let Some(state) = &message.provider_state {
                let owner = match state.get("instanceId") {
                    Some(Value::String(id)) => Some(id.as_str()),
                    _ => None,
                };
                if owner.is_none() || owner != instance {
                    kept.provider_state = None;
                }
            }
            // A reference means something only to a provider; the built-in engine never sees one.
            if instance.is_none() {
                kept.draggy_ref = None;
            }
            kept
        })
        .collect()
}

/// `isRemote`: a provider's model is named `@instance/model`; anything else runs on the built-in engine.
pub fn is_remote(model: &str) -> bool {
    model.starts_with('@')
}

/// The prefix of a model the auxiliary engine serves: `aux:<file>`. It has its own server next to the main one.
pub const AUX_PREFIX: &str = "aux:";
/// The window the auxiliary engine loads its model at. Summaries and small subagent turns fit in it.
pub const AUX_CONTEXT: i64 = 16384;

/// `isAux`: the model runs on the auxiliary engine, so the main engine is never started or swapped for it.
pub fn is_aux(model: &str) -> bool {
    model.starts_with(AUX_PREFIX)
}

/// `providerOf`: the instance a provider's model belongs to, or none for the built-in engine.
pub fn provider_of(model: &str) -> Option<&str> {
    let rest = model.strip_prefix('@')?;
    Some(rest.split('/').next().unwrap_or(rest))
}

// ---------------------------------------------------------------------------------------------------------------
// Requests, chunks and the traits a turn runs through
// ---------------------------------------------------------------------------------------------------------------

/// What the loop asks the model for on each pass. The client turns it into its own request body.
#[derive(Debug, Clone, PartialEq)]
pub struct ChatRequest {
    pub model: String,
    pub num_ctx: i64,
    pub messages: Vec<WireMessage>,
    /// `None` when the model is sent no tool schemas at all; `Some(vec![])` when it is sent an empty list.
    pub tools: Option<Vec<ToolDefinition>>,
    /// `None` when nothing is asked about thinking, as under Auto.
    pub think: Option<bool>,
    /// Only a provider takes a level; the built-in engine's body stays as it was.
    pub thinking_level: Option<String>,
    /// The reasoning tokens the built-in engine allows before it moves on to the answer.
    pub thinking_budget: Option<u64>,
    /// The GBNF grammar a text-channel reply is decoded against, for the built-in engine.
    pub grammar: Option<String>,
}

/// A one-off repair of a broken text tool call, constrained to a schema.
#[derive(Debug, Clone, PartialEq)]
pub struct RepairRequest {
    pub model: String,
    pub schema: Value,
    pub messages: Vec<WireMessage>,
}

/// A tool call whose arguments are still arriving, as the engine reports it.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct StreamingCall {
    pub id: Option<String>,
    pub name: String,
    pub args_string: String,
}

/// A delta on a native tool call: the name, id or argument text that just arrived.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct ToolCallDelta {
    pub id: Option<String>,
    pub name: Option<String>,
    pub arguments: Option<String>,
}

/// A provider's wait before its next attempt, shown as a countdown.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Retry {
    pub attempt: u32,
    pub of: u32,
    pub retry_after_ms: f64,
}

/// One parsed item of a model's stream. A chunk can carry text, reasoning, tool data and the final counts together.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct ModelChunk {
    pub content: String,
    pub thinking: String,
    pub tool_calls: Vec<ToolCall>,
    pub streaming_calls: Option<Vec<StreamingCall>>,
    pub tool_call_deltas: Vec<ToolCallDelta>,
    pub done: Option<FinalCounts>,
    pub provider_state: Option<ProviderState>,
    pub retry: Option<Retry>,
    /// The engine is still reading the prompt; such a chunk carries nothing of the reply.
    pub prompt_progress: Option<PromptProgress>,
    /// A failure the provider reports after the stream has opened, already worded for the user.
    pub error: Option<String>,
}

/// How far the engine is with reading a prompt, as llama-server counts it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct PromptProgress {
    pub total: u64,
    /// Tokens still in the engine's cache from an earlier request, which `processed` counts too.
    pub cache: u64,
    pub processed: u64,
    /// Milliseconds since the engine began on this prompt.
    pub time_ms: u64,
}

/// A stream of chunks. Dropping it stops the generation.
pub type ChunkStream = Box<dyn Iterator<Item = Result<ModelChunk, TurnError>>>;

/// Why a turn failed. Stopping a turn is not an error; it returns an aborted result.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum TurnError {
    /// The built-in engine could not be started for this model.
    #[error("{0}")]
    Engine(String),
    /// The model or its provider failed, with the message to show.
    #[error("{0}")]
    Model(String),
    /// The engine refused a prompt longer than its window, with its count of the prompt when it gave one. `memory` is
    /// set when a bigger window was tried and would not start, so growing again is pointless.
    #[error("{message}")]
    ContextOverflow {
        message: String,
        prompt_tokens: Option<i64>,
        memory: bool,
    },
    /// The engine refused the request's grammar: a refusal that is not an overflow, for a request that carried one.
    #[error("{0}")]
    GrammarRefused(String),
}

/// Millisecond time as the turn needs it, read as the web loop reads it.
pub trait Clock {
    /// A steady clock, as `performance.now()`: the throttles and every duration the turn measures.
    fn now_ms(&self) -> f64;
    /// Milliseconds since 1970, as `Date.now()`, read again each time: when a step started, how long it took and when a
    /// retry is due, which the window compares with its own `Date.now()`.
    fn wall_ms(&self) -> f64;
}

/// Source of step ids. Injected so a test sees the same ids every run.
pub trait IdSource {
    fn next_id(&mut self) -> String;
}

/// The model, reached through whatever transport the shell uses.
pub trait ModelClient {
    /// Starts one generation. Errors here are failures before any text arrived.
    fn stream(&mut self, request: ChatRequest) -> Result<ChunkStream, TurnError>;
    /// The reply to a repair request, or `None` when the repair itself failed.
    fn repair(&mut self, request: RepairRequest) -> Option<String>;
}

/// How a start went. The engine may serve a bigger or a smaller window than asked.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct EngineStart {
    pub context_size: Option<i64>,
}

/// Why the engine did not start. A missing engine is not helped by a smaller window.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EngineFailure {
    pub message: String,
    pub engine_missing: bool,
}

/// The engine that holds the model in memory. Window sizing and loading live behind it. The defaults suit an engine
/// that sizes from characters alone and learns nothing between starts.
pub trait Engine {
    /// The window a request of this many characters should ask for.
    fn context_size(
        &mut self,
        model: &str,
        chars: i64,
        max_context: Option<i64>,
        fixed: Option<FixedContext>,
    ) -> i64;
    /// Whether the model is loaded at this window: `Some(false)` means a load is needed; `None` means unknown. `exact`
    /// is set for a window the user fixed, which a bigger one does not serve.
    fn is_loaded_at(&mut self, model: &str, num_ctx: i64, exact: bool) -> Option<bool>;
    /// Starts the engine for the model. `exact` is set when the user fixed the window.
    fn start(&mut self, model: &str, num_ctx: i64, exact: bool) -> Result<(), String>;
    /// How much of the model sits on the GPU, when the engine can say.
    fn gpu_percent(&mut self, model: &str) -> Option<f64>;
    /// The window a prompt of this many tokens should ask for, kept as the window the model is loaded at.
    fn context_size_for_tokens(
        &mut self,
        model: &str,
        prompt_tokens: i64,
        max_context: Option<i64>,
        fixed: Option<FixedContext>,
    ) -> i64 {
        let chars = (prompt_tokens as f64 * FALLBACK_CHARS_PER_TOKEN) as i64;
        self.context_size(model, chars, max_context, fixed)
    }
    /// The window a turn would ask for, without committing to it.
    fn peek_context_size(
        &mut self,
        _model: &str,
        _prompt_tokens: i64,
        _max_context: Option<i64>,
        _fixed: Option<FixedContext>,
    ) -> i64 {
        0
    }
    /// A bigger window would not start: the automatic window stays at `size` from now on.
    fn limit_context_size(&mut self, _model: &str, _size: i64) {}
    /// The next window above the one loaded, or `None` when the model cannot go higher.
    fn next_context_size(&mut self, _model: &str, _max_context: Option<i64>) -> Option<i64> {
        None
    }
    /// Raises the window the next pass loads at, from at least `from`, and returns it.
    fn grow_context(&mut self, _model: &str, _max_context: Option<i64>, _from: i64) -> Option<i64> {
        None
    }
    /// Starts the engine and says which window it serves.
    fn start_with_info(
        &mut self,
        model: &str,
        num_ctx: i64,
        exact: bool,
    ) -> Result<EngineStart, EngineFailure> {
        self.start(model, num_ctx, exact)
            .map(|()| EngineStart::default())
            .map_err(|message| EngineFailure {
                message,
                engine_missing: false,
            })
    }
    /// Whether the engine refused a tool grammar for this model since it last started.
    fn grammar_refused(&mut self, _model: &str) -> bool {
        false
    }
    fn note_grammar_refused(&mut self, _model: &str) {}
    /// The engine's own token count of a text, or `None` when it cannot count.
    fn tokenize(&mut self, _model: &str, _text: &str) -> Option<usize> {
        None
    }
}

/// A window the user fixed in settings.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FixedContext {
    Tokens(i64),
    /// The model's own maximum.
    Max,
}

/// What a tool can see and change while it runs.
pub struct ToolContext<'a> {
    /// The timeline. A tool pushes or patches its own steps here.
    pub steps: &'a mut Vec<SearchStep>,
    pub ids: &'a mut dyn IdSource,
    pub cancel: &'a CancelToken,
    /// Set by a tool that rewrites the plan; the loop reports it to the host and remembers it as seen.
    pub plan: Option<Vec<PlanItem>>,
    /// Base64 JPEGs a tool wants the model to see; they follow the tool results as one user message.
    pub images: Vec<String>,
    /// Puts the steps on screen now. The loop sets it; where nobody watches the steps it is unset.
    pub show: Option<&'a mut ShowSteps<'a>>,
}

/// What puts a tool's steps on screen while it runs.
pub type ShowSteps<'a> = dyn FnMut(&mut Vec<SearchStep>) + 'a;

impl ToolContext<'_> {
    /// A fresh id for a step the tool is about to push.
    pub fn new_id(&mut self) -> String {
        self.ids.next_id()
    }

    /// `syncSteps` in the web loop's tools: a row pushed before slow work is on screen while the work runs.
    pub fn show_steps(&mut self) {
        if let Some(show) = self.show.as_mut() {
            show(self.steps);
        }
    }

    /// Queues a picture for the model. False once the turn holds `MAX_TURN_IMAGES`, so the tool can say so.
    pub fn attach_image(&mut self, base64: String) -> bool {
        if self.images.len() >= MAX_TURN_IMAGES {
            return false;
        }
        self.images.push(base64);
        true
    }
}

/// How many tool pictures one pass may add, as on Windows.
pub const MAX_TURN_IMAGES: usize = 24;

/// The text of the message that carries tool pictures to the model.
pub const TOOL_IMAGES_TEXT: &str = "Image from the tool result above.";

/// The place outside this computer a call posts to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Destination {
    /// The place as the question names it.
    pub target: String,
    /// Whether it may belong to someone else, as far as can be told. Such a post is asked about in every mode.
    pub others: bool,
}

/// The tools the turn may run. Definitions travel with the request; this trait runs them.
pub trait ToolRuntime {
    /// What a tool can do to the world. An unknown tool reads as the cautious answer.
    fn annotations(&self, name: &str) -> ToolAnnotations;
    /// What a call would write to a file, for the card that asks about it. None for a call that changes no file.
    fn file_change(&self, _name: &str, _args: &Value) -> Option<Value> {
        None
    }
    /// The arguments as they leave for a connected tool's server, which is what the permission check reads.
    fn sent_args(&self, _name: &str, args: &Value) -> Value {
        args.clone()
    }
    /// Runs one tool and returns what the model reads back. An unknown name returns a message, not an error.
    fn run(&mut self, name: &str, args: &Value, ctx: &mut ToolContext<'_>) -> String;
    /// The place outside this computer a call posts to, looked up before the call runs or is asked about. An error is
    /// the call's result, and the user is not asked.
    fn destination(&mut self, _name: &str, _args: &Value) -> Result<Option<Destination>, String> {
        Ok(None)
    }
    /// Lets the tools rewrite the wire before each model call, as research receipts shrink read pages.
    fn prepare_wire(&mut self, _wire: &mut [WireMessage]) {}
    /// The loop cap for this pass; a research run raises it. The default keeps the base.
    fn loop_limit(&self, base: usize) -> usize {
        base
    }
    /// What to tell a model that answered without a tool call while a research run still gathers, or `None` to let
    /// the answer stand.
    fn gather_nudge(&mut self) -> Option<String> {
        None
    }
    /// Checks the marks the model wrote after statements against the pages the tools read, and keeps what they stand on
    /// on the steps. While `streaming`, what could still change is left out. `None` leaves the text as it is.
    fn check_marks(
        &mut self,
        _text: &str,
        _streaming: bool,
        _steps: &mut Vec<SearchStep>,
    ) -> Option<String> {
        None
    }
    /// The turn begins: a research run it carries on shows its step first, before anything the model writes.
    fn start_turn(&mut self, _steps: &mut Vec<SearchStep>) {}
    /// The turn ended with a reply, or was stopped. A research run settles here and may update its steps, which the
    /// turn's result and last patch then carry.
    fn finish_turn(&mut self, _report: &str, _aborted: bool, _steps: &mut Vec<SearchStep>) {}
    /// The turn failed or ran out of passes or budget: a research run is let go as it stands, so it can be resumed.
    fn detach_turn(&mut self, _steps: &mut Vec<SearchStep>) {}
    /// Where the last command on this computer ended, which is where the next one starts. None for the project folder.
    fn command_folder(&self) -> Option<PathBuf> {
        None
    }
    /// The group a tool belongs to; the browser's tools never overlap.
    fn group(&self, _name: &str) -> Option<&str> {
        None
    }
    /// Runs read-only calls that may overlap, at most `limit` at once, with results in the order given. A call that
    /// never started because the turn was stopped is `None`. The default runs them one after another.
    fn run_parallel(
        &mut self,
        calls: &[(&str, &Value)],
        _limit: usize,
        ctx: &mut ToolContext<'_>,
    ) -> Vec<Option<String>> {
        let mut results = Vec::with_capacity(calls.len());
        for (name, args) in calls {
            let started = !ctx.cancel.is_aborted();
            results.push(started.then(|| self.run(name, args, ctx)));
        }
        results
    }
}

/// What the loop asks of the person driving the turn, and tells them immediately rather than in a batch.
pub trait TurnHost {
    /// The text for a key, in the user's language.
    fn text(&self, key: &str) -> String;
    /// Whether anyone can answer an approval. Without someone to ask, a call that needs an answer is refused.
    fn can_ask(&self) -> bool;
    /// Puts a call to the user and waits for the answer. `None` only when nobody is there to answer.
    fn request_approval(&mut self, request: &ApprovalRequest) -> Option<ApprovalAnswer>;
    /// A permission the user wants kept for the workspace, not just this task.
    fn on_grant(&mut self, grant: &Grant);
    /// The plan as the host holds it now, so the loop catches up on the user's edits.
    fn get_plan(&mut self) -> Option<Vec<PlanItem>>;
    /// A plan the model wrote, so the host shows it at once.
    fn on_plan(&mut self, items: &[PlanItem]);
    /// Notes the user typed while the turn ran, handed over once each before every model request.
    fn take_steering(&mut self) -> Vec<String> {
        Vec::new()
    }
    /// The project's mode as it is now. A stricter one than the turn started with holds from the next call.
    fn permission_mode(&mut self) -> Option<PermissionMode> {
        None
    }
    /// Why a child run on `model` may not start, asked again before each child turn, or None to let it run.
    fn check_budget(&mut self, _model: &str) -> Option<String> {
        None
    }
    /// Why the turn must stop before another pass through `model`, given what it has spent so far and not saved, one
    /// entry per model, or None to go on.
    fn pass_budget(&mut self, _model: &str, _spent: &[GenerationMetrics]) -> Option<String> {
        None
    }
    /// What a child on another model than this turn's spent, so it is priced and capped as that model.
    fn on_child_metrics(&mut self, _metrics: &GenerationMetrics) {}
    /// Runs the PreToolUse or PostToolUse hooks for a call. `response` is the tool's result, for PostToolUse.
    fn run_tool_hook(
        &mut self,
        _event: HookEvent,
        _tool: &str,
        _input: &Value,
        _response: Option<&str>,
    ) -> HookDecision {
        HookDecision::Continue { context: None }
    }
    /// Runs the SessionStart or Stop hooks. `stop_hook_active` says a Stop hook already sent the model back this turn.
    fn run_lifecycle_hook(&mut self, _event: HookEvent, _stop_hook_active: bool) -> HookDecision {
        HookDecision::Continue { context: None }
    }
    /// Background tasks of this chat that ended since the last call, each handed over once.
    fn take_task_inbox(&mut self) -> Vec<TaskInboxItem> {
        Vec::new()
    }
    /// The sandbox as the app sees it, read before each command. Without it a turn keeps the place it started with.
    fn command_places(&mut self) -> Option<&mut dyn CommandPlaces> {
        None
    }
}

/// The window did not say where commands run: no answer in time, an answer that could not be read, or a stop.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Unanswered;

/// `commandPlace`, `sandboxSettled` and `setUpSandbox` of the web loop's host. Each returns once the turn's stop fires.
pub trait CommandPlaces {
    /// Where commands run now. `Ok(None)` while the sandbox's state is not known yet.
    fn place(&mut self) -> Result<Option<CommandSandbox>, Unanswered>;
    /// Returns once a sandbox setup that is running has ended.
    fn settled(&mut self);
    /// Sets the sandbox up, as the user chose on an approval card, and returns once that has ended.
    fn set_up(&mut self);
}

/// A call waiting for an answer.
#[derive(Debug, Clone, PartialEq)]
pub struct ApprovalRequest {
    pub id: String,
    pub tool: String,
    pub target: Option<String>,
    /// Where the call posts to, for a tool that names no target of its own.
    pub destination: Option<String>,
    /// Why this needs an answer, in the permission engine's words.
    pub reason: String,
}

/// The timeline and the reply as they stand. Sent as a whole, so a later snapshot replaces an earlier one.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct AgentPatch {
    pub content: String,
    pub text_content: String,
    pub steps: Vec<SearchStep>,
}

/// One thing the observer is told. Each one is a snapshot of the state it describes.
#[derive(Debug, Clone, PartialEq)]
pub enum TurnEvent {
    Patch(AgentPatch),
    Steps(Vec<SearchStep>),
    OutOfContext(bool),
    /// What the SessionStart hooks said, kept with the reply so later turns are told it too.
    StartContext(String),
    Metrics(GenerationMetrics),
    Live(LiveTurn),
}

impl TurnEvent {
    fn same_kind(&self, other: &Self) -> bool {
        std::mem::discriminant(self) == std::mem::discriminant(other)
    }
}

/// Receives batches of events. A batch holds the latest snapshot of each kind, in the order they last changed.
pub trait TurnObserver {
    fn on_events(&mut self, events: &[TurnEvent]);
    /// A call the model made, told before it is checked or run, so a log can follow the order of things.
    fn on_tool_call(&mut self, _call: &ToolCall) {}
    /// What the model reads back for a call, refusals included, which never reach the tool runtime.
    fn on_tool_result(&mut self, _call: &ToolCall, _result: &str) {}
    /// A call finished before any stop: its result is kept with the reply even when the turn is stopped later.
    fn on_result_kept(&mut self, _result: &str) {}
}

/// Delivers events at most once per interval: the first at once, then the latest of each kind when the interval has
/// passed. Whatever waits is handed over by the next event, or by `flush` when the turn ends.
#[derive(Debug, Clone)]
pub struct Batcher {
    interval_ms: f64,
    pending: Vec<TurnEvent>,
    last_delivered: Option<f64>,
}

/// `16 ms` is one frame: a burst of tokens reaches the screen as one update.
pub const BATCH_INTERVAL_MS: f64 = 16.0;

impl Batcher {
    pub fn new(interval_ms: f64) -> Self {
        Self {
            interval_ms,
            pending: Vec::new(),
            last_delivered: None,
        }
    }

    /// Queues an event at `now`. Returns a batch when the interval has passed since the last one was handed over.
    #[must_use = "the batch handed back must be delivered, or its events are lost"]
    pub fn push(&mut self, event: TurnEvent, now: f64) -> Option<Vec<TurnEvent>> {
        if let Some(position) = self.pending.iter().position(|kept| kept.same_kind(&event)) {
            self.pending.remove(position);
        }
        self.pending.push(event);
        let due = self
            .last_delivered
            .is_none_or(|at| now - at >= self.interval_ms);
        if due {
            return self.flush(now);
        }
        None
    }

    /// Takes whatever is queued, if anything, and starts the next interval at `now`.
    #[must_use = "the batch handed back must be delivered, or its events are lost"]
    pub fn flush(&mut self, now: f64) -> Option<Vec<TurnEvent>> {
        if self.pending.is_empty() {
            return None;
        }
        self.last_delivered = Some(now);
        Some(std::mem::take(&mut self.pending))
    }
}

/// The permission a turn runs under, and what the user has already allowed.
#[derive(Debug, Clone, PartialEq)]
pub struct Permission {
    pub mode: PermissionMode,
    pub grants: Vec<Grant>,
    /// The "Never allow" rules from the Permissions page that hold for this turn.
    pub rules: Vec<PermissionRule>,
    /// Commands run on this computer because no sandbox is set up: each one is asked about, in every mode but plan.
    pub host_commands: bool,
    /// The risk model that lets low-rated sandboxed commands run unasked in Smart mode. None when not installed.
    pub rater: Option<crate::smart::SharedRater>,
}

/// The context the last pass ended at, as the model counted it. The meter starts from it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ContextBase {
    pub tokens: f64,
    pub chars: i64,
}

/// `charsPerToken`: the ratio the engine's last real count gives, held between 1.5 and 4, else the fallback.
pub fn chars_per_token(checkpoint: Option<ContextBase>) -> f64 {
    match checkpoint {
        Some(known) if known.tokens > 0.0 && known.chars > 0 => {
            (known.chars as f64 / known.tokens).clamp(1.5, 4.0)
        }
        _ => FALLBACK_CHARS_PER_TOKEN,
    }
}

/// How the model is reached and what it can do. The shell works this out from the model's probe.
#[derive(Debug, Clone, PartialEq)]
pub struct ModelProfile {
    pub model: String,
    pub tool_access: ToolAccess,
    /// Whether the model thinks, or none while nobody knows: it is then treated as one that may.
    pub can_think: Option<bool>,
    /// The thinking levels it takes, in its endpoint's names, where they are known.
    pub efforts: Option<Vec<String>>,
    /// Whether the settings allow reasoning for this model at all.
    pub thinking_allowed: bool,
    pub native_vision: bool,
    pub prompt_profile: PromptProfile,
    /// Whether the full prompt shows a whole 3D scene too.
    pub scene_example: bool,
    /// The most passes a turn may make; none lets it run until the model answers or it is stopped.
    pub loop_limit: Option<usize>,
    /// The largest window the model reports, when it reports one.
    pub max_context: Option<i64>,
    pub fixed_context: Option<FixedContext>,
    /// Whether a text-channel reply is decoded against the tools' grammar.
    pub constrained_tool_calls: bool,
    /// Served by a colibri engine, which takes no grammar.
    pub colibri: bool,
}

/// How a model may call tools.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToolAccess {
    /// The model calls tools natively.
    Native,
    /// The model writes its calls as text, in the prompt's format.
    Text,
    /// The model cannot call tools; it is given none and told web access is off.
    Unavailable,
}

/// Everything a turn is started with.
#[derive(Debug, Clone)]
pub struct TurnRequest {
    pub profile: ModelProfile,
    /// The workspace the skills and their loaded instructions belong to; empty reads as the default one.
    pub workspace_id: String,
    pub settings: PromptSettings,
    pub environment: PromptEnvironment,
    /// The tools offered to a model that calls them natively, and the schema of a repair.
    pub tools: Vec<ToolDefinition>,
    /// The tools listed in the prompt for a model that writes its calls as text.
    pub prompt_tools: Vec<PromptTool>,
    pub memory: Option<ProjectMemory>,
    /// The skills on the shelf. A turn offers the ones switched on for its side, Code when there is a folder.
    pub skills: Vec<InstalledSkill>,
    /// The date, already formatted for the user's locale.
    pub date: String,
    /// The clock, already formatted; it goes on the last user message, not in the system prompt.
    pub now: String,
    pub messages: Vec<Message>,
    pub is_continuation: bool,
    pub seed: Option<Seed>,
    pub compaction: Option<CompactionState>,
    pub permission: Option<Permission>,
    pub context_base: Option<ContextBase>,
    /// Where the turn sits among subagents and what a child it starts may get.
    pub subagent: SubagentConfig,
    /// The saved memories, rendered with their guide, for the system prompt.
    pub auto_memory: Option<String>,
    /// The files kept with the chat's project, sent ahead of the conversation.
    pub project_files: Option<ProjectFiles>,
    /// What carries the model on with a research run the app was closed during. It goes on the last user message.
    pub resume_research_prompt: Option<String>,
    /// The chat has No limits on: the prompt leaves Draggy's own content rules out.
    pub no_limits: bool,
}

/// The time notes a conversation has already stamped, by message id. A stamp stays put so the cached prefix holds.
/// The reference keeps one map for the whole app; message ids are unique, so one per conversation reads the same.
#[derive(Debug, Clone, Default)]
pub struct TailNotes(HashMap<String, String>);

/// How a reply ended short of an answer: at the most the model may write at once, with the context window full, stopped
/// because it kept repeating itself, or with nothing written.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ReplyEnding {
    OutputLimit,
    ContextFull,
    Repeating,
    Nothing,
}

impl ReplyEnding {
    pub fn name(self) -> &'static str {
        match self {
            Self::OutputLimit => "outputLimit",
            Self::ContextFull => "contextFull",
            Self::Repeating => "repeating",
            Self::Nothing => "nothing",
        }
    }
}

/// What one turn produced when it ends.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct AgentResult {
    pub content: String,
    pub text_content: String,
    pub steps: Vec<SearchStep>,
    pub metrics: Option<GenerationMetrics>,
    pub out_of_context: bool,
    pub loops: usize,
    pub exhausted: bool,
    pub aborted: bool,
    /// How many times the model reached for each tool, refused calls included.
    pub tool_calls: BTreeMap<String, u32>,
    /// How the reply ended short of an answer, when it did.
    pub ending: Option<ReplyEnding>,
    /// The last provider state handed back, stored on the reply for its next turn.
    pub provider_state: Option<ProviderState>,
    /// What the tools returned, cut to fit, kept on the reply so later turns see it and not only a recap.
    pub tool_results: Vec<String>,
    /// The window the reply ran out in, when it did.
    pub out_of_context_info: Option<OutOfContextInfo>,
    /// The budget's words when the turn stopped between passes because it reached a limit.
    pub budget_stop: Option<String>,
}

/// The parts of the outside world a turn uses. Each is a borrow, so the shell keeps ownership of its own objects.
pub struct Ports<'a> {
    pub model: &'a mut dyn ModelClient,
    pub engine: &'a mut dyn Engine,
    pub skills: &'a mut dyn SkillReader,
    pub tools: &'a mut dyn ToolRuntime,
    pub host: &'a mut dyn TurnHost,
    pub observer: &'a mut dyn TurnObserver,
    pub refs: &'a mut dyn MessageRefs,
    pub ids: &'a mut dyn IdSource,
    pub clock: &'a dyn Clock,
    pub cancel: &'a CancelToken,
    /// Runs `run_subagent` children; without it the tool says subagents are not available.
    pub subagents: Option<&'a mut dyn SubagentHost>,
}

// ---------------------------------------------------------------------------------------------------------------
// Preparing the turn
// ---------------------------------------------------------------------------------------------------------------

/// Everything a turn sends before the model says a word, worked out once from the request.
#[derive(Debug, Clone)]
pub struct PreparedTurn {
    pub system: String,
    pub wire: Vec<WireMessage>,
    pub definitions: Vec<ToolDefinition>,
    pub native_tools: bool,
    pub native_thinking: bool,
    pub can_think: Option<bool>,
    pub efforts: Option<Vec<String>>,
    pub clean_stream: bool,
    pub settings: PromptSettings,
    /// The level the turn runs at, after the rules in [`effective_effort`] have applied.
    pub effective_effort: Effort,
    pub prompt_parts: PromptParts,
    pub tool_chars: i64,
    /// The skill the last message started with a slash command, once its instructions are loaded.
    pub invoked_skill: Option<InvokedSkill>,
}

/// A skill a slash command started, by the id and name the context view shows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InvokedSkill {
    pub id: String,
    pub name: String,
}

/// `prepareTurn`: the system prompt, the tools and the wire for one turn. Time-stamps the last user message and keeps
/// the stamps of earlier ones in `tail_notes`, so the prefix a local engine cached is not disturbed.
pub fn prepare_turn(
    request: &TurnRequest,
    tail_notes: &mut TailNotes,
    refs: &mut dyn MessageRefs,
    skill_reader: &mut dyn SkillReader,
) -> PreparedTurn {
    let profile = &request.profile;
    let remote = is_remote(&profile.model);
    let unavailable = profile.tool_access == ToolAccess::Unavailable;

    // Only a model known not to think is run as if thinking were off.
    let surface = if request.environment.has_folder {
        Surface::Code
    } else {
        Surface::Chat
    };
    let supported = supported_efforts(profile.efforts.as_deref());
    let outcome = effective_effort(EffortInput {
        asked: request.settings.effort,
        surface,
        allow_max_in_chat: request.settings.allow_max_in_chat,
        can_think: profile.can_think,
        supported: supported.as_deref(),
        // A slow model does not think until the settings allow it.
        slow_blocks_thinking: !profile.thinking_allowed,
    });
    let sent = outcome.sent;
    let native_tools = profile.tool_access == ToolAccess::Native;
    let native_thinking = sent.is_thinking();
    let clean_stream = native_tools && native_thinking && profile.can_think == Some(true);

    // A model that cannot call tools is offered none, is told web access is off, and loses the prompt sections that
    // describe its tools. The folder stays, since its rules are still text.
    let mut settings = request.settings.clone();
    settings.effort = sent;
    if unavailable {
        settings.web_mode = WebMode::Off;
    }
    let environment = if unavailable {
        without_tools(&request.environment)
    } else {
        request.environment.clone()
    };
    // The side follows the folder, as the reference's loadSkills does. Skills are read only where the environment has them.
    let side = if environment.has_folder {
        Side::Code
    } else {
        Side::Chat
    };
    let offered: Vec<PromptSkill> = if environment.has_skills {
        skills_for(&request.skills, side)
            .into_iter()
            .map(PromptSkill::from)
            .collect()
    } else {
        Vec::new()
    };
    // A child, or a turn held to read-only tools, cannot start a child, so it is not told it could.
    let spawns = request.subagent.depth == 0 && !request.subagent.read_only_tools;
    let definitions: Vec<ToolDefinition> = if unavailable {
        Vec::new()
    } else {
        request
            .tools
            .iter()
            .filter(|definition| spawns || definition.function.name != RUN_SUBAGENT)
            .map(|definition| {
                let settings = &request.subagent.settings;
                let offered = offer_tier(definition.clone(), &settings.tier_models, &profile.model);
                offer_worktree(offered, settings.worktrees)
            })
            .collect()
    };
    let prompt_tools: Vec<PromptTool> = if unavailable {
        Vec::new()
    } else {
        request
            .prompt_tools
            .iter()
            .filter(|tool| spawns || tool.name != RUN_SUBAGENT)
            .cloned()
            .collect()
    };

    // The skills a conversation loaded stay in the system prompt. A skill that cannot be read is left out.
    let workspace = if request.workspace_id.is_empty() {
        DEFAULT_WORKSPACE
    } else {
        request.workspace_id.as_str()
    };
    let loaded_ids = loaded_skill_ids(&request.messages, &offered);
    let loaded: Vec<LoadedSkill> = loaded_ids
        .iter()
        .filter_map(|id| skill_reader.read(workspace, id))
        .collect();
    let loaded_section = render_loaded_skills(&loaded);

    // "/code-review src/app.ts" starts that skill with the message, as a slash command should.
    let invoked = match request.messages.last() {
        Some(last) if !request.is_continuation && last.role == "user" => {
            skill_invocation(&last.content, &offered)
                .map(|found| (found.skill.clone(), found.request.to_string()))
        }
        _ => None,
    };
    let invoked = invoked.filter(|(skill, _)| loaded.iter().any(|one| one.id == skill.id));
    let skill_tail = invoked
        .as_ref()
        .map(|(skill, request)| render_invoked_skill(skill, request));

    let mut system = build_system_prompt(&SystemPromptInput {
        settings: &settings,
        mode: PromptMode {
            native_tools,
            native_thinking,
            profile: Some(profile.prompt_profile),
            scene_example: profile.scene_example,
            no_limits: request.no_limits,
        },
        environment: &environment,
        tools: &prompt_tools,
        date: &request.date,
        memory: request.memory.as_ref(),
        auto_memory: request.auto_memory.as_deref(),
        skills: &offered,
        model: Some(request.profile.model.as_str()),
        cloud: None,
    });
    if !loaded_section.is_empty() {
        system.push_str("\n\n");
        system.push_str(&loaded_section);
    }
    if settings.web_mode != WebMode::Off && holds_finished_run(&request.messages) {
        system.push_str("\n\n");
        system.push_str(FOLLOW_UP_INSTRUCTION);
    }

    let mut wire = build_wire(
        request,
        &system,
        // A provider decides for itself what to do with earlier reasoning, and some refuse a request without it.
        native_thinking || remote,
        remote,
        skill_tail.as_deref(),
        tail_notes,
        refs,
    );
    let files = request
        .project_files
        .as_ref()
        .and_then(|files| render_project_files(files, environment.library_ready));
    // They go with every message too, beside the system prompt and not in it.
    let file_chars = files.as_deref().map_or(0, utf16_len) as i64;
    if let Some(files) = files {
        wire.insert(1, WireMessage::pinned(files));
    }
    if let Some(resumed) = request.resume_research_prompt.as_deref() {
        add_resume_prompt(&mut wire, resumed);
    }

    // What the fixed parts of the prompt cost, so the context view can say where the window went.
    let tool_chars = if native_tools {
        serde_json::to_string(&definitions).map_or(0, |text| utf16_len(&text) as i64)
    } else {
        0
    };
    let catalogue_chars = if native_tools {
        0
    } else {
        utf16_len(&describe_tools_for_prompt(&prompt_tools)) as i64
    };
    let memory_chars = request
        .memory
        .as_ref()
        .map_or(0, |memory| utf16_len(&render_memory(memory)) as i64)
        + request
            .auto_memory
            .as_deref()
            .map_or(0, |text| utf16_len(text) as i64);
    let skill_chars = utf16_len(&describe_skills(&offered)) as i64;
    let loaded_skill_chars = utf16_len(&loaded_section) as i64;
    let summary_chars = request
        .compaction
        .as_ref()
        .map_or(0, |state| utf16_len(&render_compaction_block(state)) as i64);
    let prompt_parts = PromptParts {
        system_chars: (utf16_len(&system) as i64
            - memory_chars
            - skill_chars
            - loaded_skill_chars
            - catalogue_chars)
            .max(0),
        tool_chars: if native_tools {
            tool_chars
        } else {
            catalogue_chars
        },
        memory_chars: memory_chars + file_chars,
        skill_chars,
        summary_chars,
        loaded_skill_chars: Some(loaded_skill_chars),
        loaded_skills: Some(
            loaded
                .iter()
                .map(|skill| LoadedSkillPart {
                    id: skill.id.clone(),
                    name: skill.name.clone(),
                    chars: utf16_len(&render_skill(skill)) as i64,
                })
                .collect(),
        ),
        tool_count: Some(definitions.len() as i64),
        skill_count: Some(
            offered
                .iter()
                .filter(|skill| skill.model_invocable != Some(false))
                .count() as i64,
        ),
    };

    PreparedTurn {
        system,
        wire,
        definitions,
        native_tools,
        native_thinking,
        can_think: profile.can_think,
        efforts: profile.efforts.clone(),
        clean_stream,
        settings,
        effective_effort: sent,
        prompt_parts,
        tool_chars,
        invoked_skill: invoked.map(|(skill, _)| InvokedSkill {
            id: skill.id,
            name: skill.name,
        }),
    }
}

/// `followUpInstruction`: a chat that holds a finished research run answers follow-ups from its notes first.
pub const FOLLOW_UP_INSTRUCTION: &str = "This chat holds a finished research run. For a follow-up question, call search_notes first: it looks through that run's notes and saved pages. Search the web only when the notes do not cover it.";

/// `holdsFinishedRun`: whether any message carries a research run that has ended.
pub fn holds_finished_run(messages: &[Message]) -> bool {
    messages
        .iter()
        .flat_map(|message| message.steps.iter().flatten())
        .any(|step| {
            step.kind == "research_run"
                && step
                    .extra
                    .get("researchRun")
                    .and_then(|run| run.get("endedAt"))
                    .is_some()
        })
}

/// The saved state of a resumed research run goes with the user's own message, so chat templates that want turns to
/// alternate still take it.
fn add_resume_prompt(wire: &mut Vec<WireMessage>, resumed: &str) {
    match wire.iter_mut().rev().find(|entry| entry.role == "user") {
        Some(asked) => {
            asked.content = trim_js(&format!("{}\n\n{resumed}", asked.content)).to_string();
        }
        None => wire.push(WireMessage::text("user", resumed)),
    }
}

/// `withoutTools`: the environment as a model that cannot call tools sees it. Library and code execution are off.
fn without_tools(environment: &PromptEnvironment) -> PromptEnvironment {
    PromptEnvironment {
        library_ready: false,
        code_execution: false,
        has_skills: false,
        browser_absence: None,
        ..environment.clone()
    }
}

/// The wire for a turn: the system prompt, any folded summary, the messages it carries, and on a continuation the
/// rebuilt work and the instruction to carry on. The last user message gets the clock, and a slash command's note.
fn build_wire(
    request: &TurnRequest,
    system: &str,
    sends_thinking_back: bool,
    remote: bool,
    skill_tail: Option<&str>,
    tail_notes: &mut TailNotes,
    refs: &mut dyn MessageRefs,
) -> Vec<WireMessage> {
    let profile = &request.profile;
    let messages = &request.messages;

    // A continuation's half-written reply moves to the very end, where the model completes it.
    let history: &[Message] = match messages.last() {
        Some(last) if request.is_continuation && last.role == "assistant" => {
            &messages[..messages.len() - 1]
        }
        _ => messages,
    };

    // Messages a summary covers are not sent again, unless the summary claims more than the conversation has.
    let compaction = request
        .compaction
        .as_ref()
        .filter(|state| state.through_index < history.len());
    // A skill offer is for the user to read: it stays in the chat but is never sent.
    let carried: Vec<&Message> = match compaction {
        Some(state) => &history[state.through_index..],
        None => history,
    }
    .iter()
    .filter(|message| message.extra.get("notice").and_then(Value::as_str) != Some("skill_draft"))
    .collect();

    let mut wire = vec![WireMessage::text("system", system)];
    // What a session-start hook said stays word for word, also once the reply it came with is folded into the notes.
    let start_of = |message: &Message| {
        message
            .start_context
            .as_deref()
            .filter(|context| !context.is_empty())
            .map(WireMessage::pinned)
    };
    if let Some(state) = compaction {
        wire.push(WireMessage::pinned(render_compaction_block(state)));
        wire.extend(history[..state.through_index].iter().filter_map(start_of));
    }
    let mut message_at: HashMap<usize, &Message> = HashMap::new();
    let videos = track_videos(&history.iter().collect::<Vec<_>>());
    for message in &carried {
        let mut entry = to_wire_message_with_videos(
            message,
            profile.native_vision,
            sends_thinking_back,
            &videos,
        );
        if remote {
            entry.draggy_ref = Some(refs.reference(message));
        }
        wire.extend(start_of(message));
        message_at.insert(wire.len(), message);
        wire.push(entry);
    }

    for note in unsendable_notes(&wire) {
        match note {
            Unsendable::UnknownRole { role } => {
                warn!(target: "agent.loop", role = role.as_str(), "history message with an unknown role");
            }
            Unsendable::OrphanToolResult { has_call_id } => {
                warn!(target: "agent.loop", has_call_id, "tool result without a call");
            }
        }
    }

    if request.is_continuation {
        if history.len() < messages.len() {
            wire.extend(messages.last().and_then(start_of));
        }
        // Tool results only lived inside the cut-off turn, so what was done is rebuilt from the steps that survived.
        let seed = request.seed.as_ref();
        let done: Vec<String> = [
            seed.and_then(|seed| build_resume_message(&seed.steps)),
            seed.and_then(|seed| tool_results_block(&seed.tool_results)),
        ]
        .into_iter()
        .flatten()
        .collect();
        if !done.is_empty() {
            wire.push(WireMessage::text("user", done.join("\n\n")));
        }
        let prefill = seed
            .filter(|seed| !seed.text_content.is_empty())
            .map(|seed| WireMessage::text("assistant", seed.text_content.as_str()));
        let ask = WireMessage::text("user", CONTINUE_PROMPT);
        // Hosted models refuse a request that ends on an assistant message, so there the partial reply goes first.
        if remote {
            wire.extend(prefill);
            wire.push(ask);
        } else {
            wire.push(ask);
            wire.extend(prefill);
        }
    }

    // The clock goes on the last user message. Earlier stamps are kept, so their text does not change between turns.
    let last_user = wire.iter().rposition(|entry| entry.role == "user");
    let stamp_tails = !remote;
    for (index, entry) in wire.iter_mut().enumerate() {
        if entry.role != "user" {
            continue;
        }
        let key = message_at
            .get(&index)
            .map_or_else(|| index.to_string(), |message| message_key(message, index));
        let mut tail = if stamp_tails {
            tail_notes.0.get(&key).cloned()
        } else {
            None
        };
        if tail.is_none() && last_user == Some(index) {
            let note = current_time_note(&request.now);
            let fresh = match skill_tail {
                Some(skill) => format!("\n\n{skill}\n\n{note}"),
                None => format!("\n\n{note}"),
            };
            if stamp_tails {
                tail_notes.0.insert(key, fresh.clone());
            }
            tail = Some(fresh);
        }
        if let Some(tail) = tail {
            entry.content.push_str(&tail);
        }
    }

    wire
}

/// The key a message's time note is kept under: its id, or its wire index when the id is empty.
fn message_key(message: &Message, index: usize) -> String {
    if message.id.is_empty() {
        index.to_string()
    } else {
        message.id.clone()
    }
}

/// A history entry the engine would skip. Only ids and roles are reported, never the text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Unsendable {
    UnknownRole { role: String },
    OrphanToolResult { has_call_id: bool },
}

/// Finds the history entries that cannot be sent as they are.
pub fn unsendable_notes(wire: &[WireMessage]) -> Vec<Unsendable> {
    let mut notes = Vec::new();
    let mut known_calls: Vec<&str> = Vec::new();
    for entry in wire {
        // An empty id is no id: the reference adds only truthy ones.
        known_calls.extend(
            entry
                .tool_calls
                .iter()
                .filter_map(|call| call.id.as_deref())
                .filter(|id| !id.is_empty()),
        );
        match entry.role.as_str() {
            "system" | "user" | "assistant" => {}
            "tool" => {
                let has_call_id = entry
                    .tool_call_id
                    .as_deref()
                    .is_some_and(|id| !id.is_empty());
                let answers_a_call = entry
                    .tool_call_id
                    .as_deref()
                    .is_some_and(|id| known_calls.contains(&id));
                if !answers_a_call {
                    notes.push(Unsendable::OrphanToolResult { has_call_id });
                }
            }
            other => notes.push(Unsendable::UnknownRole {
                role: other.to_string(),
            }),
        }
    }
    notes
}

// ---------------------------------------------------------------------------------------------------------------
// The turn
// ---------------------------------------------------------------------------------------------------------------

/// Runs one agent turn to its end: passes through the model until it answers, asks for nothing more, runs out of
/// passes, or is stopped. `tail_notes` is the conversation's own, kept across its turns.
pub fn run_turn(
    request: &TurnRequest,
    tail_notes: &mut TailNotes,
    ports: Ports<'_>,
) -> Result<AgentResult, TurnError> {
    let prepared = prepare_turn(request, tail_notes, &mut *ports.refs, &mut *ports.skills);
    let names: Vec<&str> = prepared
        .definitions
        .iter()
        .map(|definition| definition.function.name.as_str())
        .collect();
    let parser = ToolParser::new(&names).map_err(|error| TurnError::Model(error.to_string()))?;
    let mut turn = Turn::new(request, prepared, parser, ports);
    turn.run()
}

/// Per-pass state: the steps this pass owns and what has streamed in so far.
#[derive(Debug, Default)]
struct Pass {
    think_step_id: String,
    think_start: Option<f64>,
    thought_time: Option<f64>,
    first_token_at: Option<f64>,
    text_step_id: Option<String>,
    /// The row of a model load, which goes on to say that the engine reads the prompt.
    wait_step_id: Option<String>,
    retry_step_id: Option<String>,
    file_step_id: Option<String>,
    /// A file written as text is under way, so what has streamed in holds its arguments.
    file_in_text: bool,
    /// Arguments of the file being written that its card does not show yet.
    file_args: Option<String>,
    /// The file card is behind what has streamed in.
    file_behind: bool,
    /// One live row and one scanner per call index, so each chunk scans only the new text.
    live_calls: Vec<Option<(String, PartialArgsScanner)>>,
    raw: String,
    thinking_text: String,
    current_thought: String,
    /// Reasoning the provider counted. It is shown where the text of it never came.
    hidden_tokens: u64,
    text_content: String,
    tool_match: Option<String>,
    maybe_tool_call: bool,
    native_calls: Vec<ToolCall>,
    pass_chunks: u64,
    last_streaming_len: usize,
    final_counts: Option<FinalCounts>,
    /// The model stopped at a length limit, the window's or its own.
    hit_limit: bool,
    pass_state: Option<ProviderState>,
    request_start: f64,
    last_update: f64,
    last_emitted: Option<usize>,
}

impl Pass {
    /// The reasoning so far: what came in its own field, else what the reply holds between tags.
    fn read_thought(&mut self, thought_apart: bool) {
        if thought_apart {
            self.current_thought.clone_from(&self.thinking_text);
        } else if let Some(thought) = extract_thought(&self.raw) {
            self.current_thought = thought;
        }
    }

    /// The reasoning that goes back with its reply, asked for or not: a server that takes none drops it.
    fn kept_thinking(&self) -> Option<String> {
        (!trim_js(&self.thinking_text).is_empty()).then(|| self.thinking_text.clone())
    }
}

/// The state of one turn while it runs.
struct Turn<'a> {
    model: String,
    remote: bool,
    loop_limit: Option<usize>,
    base_limit: Option<usize>,
    max_context: Option<i64>,
    fixed_context: Option<FixedContext>,
    ports: Ports<'a>,
    parser: ToolParser,
    prepared: PreparedTurn,
    /// Set once reasoning arrives in a field of its own. From then on a tag in this reply is text the model wrote.
    thought_apart: bool,
    /// The mode the turn started in, and the one that holds for the call being checked.
    start_mode: PermissionMode,
    mode: PermissionMode,
    grants: Vec<Grant>,
    rules: Vec<PermissionRule>,
    host_commands: bool,
    rater: Option<crate::smart::SharedRater>,
    /// Where commands run as the turn started, which `TurnHost::command_places` updates before each command.
    command_sandbox: Option<CommandSandbox>,
    no_sandbox: bool,
    /// The project folder; an edit that names a path outside it is asked about even in Turbo.
    project_root: Option<PathBuf>,
    wire: Vec<WireMessage>,
    steps: Vec<SearchStep>,
    events: Batcher,
    is_continuation: bool,
    last_seen_plan: Option<Vec<PlanItem>>,
    tool_calls: BTreeMap<String, u32>,
    repairs_left: u32,
    checkpoint: Option<ContextBase>,
    finished_tokens: f64,
    tokens_per_chunk: f64,
    live_rate: f64,
    live_at: Option<f64>,
    num_ctx: i64,
    full_content: String,
    full_text: String,
    /// Pictures tools queued during the current pass.
    tool_images: Vec<String>,
    answer_asked: bool,
    action_asked: bool,
    tools_ran: bool,
    turn_state: Option<ProviderState>,
    /// How the last pass ended: with the window full, or at the most the model may write at once.
    out_of_context: bool,
    output_limit: bool,
    /// The last pass was stopped because it kept repeating itself.
    repeating: bool,
    /// Passes in a row whose every call had unreadable arguments.
    unreadable_passes: u32,
    metrics: Option<GenerationMetrics>,
    loop_count: usize,
    finished: bool,
    aborted: bool,
    patch_miss_logged: bool,
    /// Rows for calls the model is still writing. The first real step after them takes their place.
    live_ids: Vec<String>,
    /// With the window on automatic the prompt is held inside it: grown when it can be, else shrunk.
    auto_window: bool,
    /// Wire entries from here on are this turn's own work; the one before is the user's request.
    turn_start: usize,
    /// What the tools returned, kept on the reply so later turns see it and not only a recap.
    tool_results: Vec<String>,
    fit_retries: u32,
    fit_scale: f64,
    /// Characters per token: the engine's own count of the wire when it can give one, else the last real count.
    wire_ratio: f64,
    ratios: LearnedRatios,
    token_cache: TokenCache,
    /// The tool definitions as the request carries them, for the tokenizer.
    tools_text: String,
    constrained_tool_calls: bool,
    colibri: bool,
    out_of_context_info: Option<OutOfContextInfo>,
    subagent: SubagentConfig,
    /// Child runs this turn started, checked against the per-turn cap.
    subagents_started: usize,
    budget_stop: Option<String>,
    /// The chat's first user message, not a continuation: SessionStart hooks run.
    first_turn: bool,
    /// Stop hooks that sent the model back this turn, capped by `can_continue_stop`.
    stop_continues: u32,
}

/// What the PreToolUse hooks say about a call.
enum PreTool {
    /// Run it, with a note for its result when a hook failed.
    Run(Option<String>),
    /// It does not run: this is its result.
    Settled(String),
}

/// What the model reads for a call the turn was stopped before.
const CANCELLED_RESULT: &str = "Tool execution cancelled.";

/// A child run the parent waits on, and the card that shows it.
struct ChildCard {
    /// Its call's place among the ones asked for together.
    call: usize,
    step_id: String,
    model: String,
    state: SubagentStepState,
    ended: bool,
}

/// A call as the model asked for it and as it is checked: a command without a ready sandbox is checked as a request
/// to run outside it, with why the card names this computer.
struct PlacedCall<'a> {
    asked_name: &'a str,
    asked_args: &'a Value,
    name: &'a str,
    args: &'a Value,
    place: Option<CommandSandbox>,
    host_place: Option<CommandSandbox>,
    host_fallback: bool,
    left_yolo: bool,
}

/// The command line a call names, as the waiting step shows it.
fn command_line(args: &Value) -> String {
    match args.get("command") {
        Some(Value::String(text)) => text.clone(),
        Some(other) => other.to_string(),
        None => "undefined".to_string(),
    }
}

/// A call's verdict, with what its approval card shows and what "always" would remember.
struct Checked {
    verdict: Verdict,
    target: Option<String>,
    kind: Option<&'static str>,
    remembered: Vec<Grant>,
}

/// `path` with `.` and `..` worked out, or none when it climbs above a relative start. Nothing on disk is looked at.
fn lexical(path: &Path) -> Option<PathBuf> {
    let mut resolved = PathBuf::new();
    for part in path.components() {
        match part {
            Component::CurDir => {}
            Component::ParentDir if !resolved.pop() && !resolved.has_root() => return None,
            Component::ParentDir => {}
            other => resolved.push(other),
        }
    }
    Some(resolved)
}

/// `path` as a full path read from `root`, as "Never allow" path rules name it. One starting with "~" counts both
/// ways: the file tools read it as a folder name.
fn in_folder(root: &Path, path: String) -> Vec<String> {
    let full = lexical(&root.join(&path)).map(|full| full.to_string_lossy().into_owned());
    match full {
        Some(full) if path.starts_with('~') => vec![path, full],
        Some(full) => vec![full],
        None => vec![path],
    }
}

/// Whether `path`, read from `root`, stays inside it once `.` and `..` are worked out.
fn within(root: &Path, path: &str) -> bool {
    match (lexical(root), lexical(&root.join(path))) {
        (Some(root), Some(resolved)) => resolved.starts_with(root),
        _ => false,
    }
}

/// The arguments a tool says every call must have.
fn required_args<'a>(definitions: &'a [ToolDefinition], name: &str) -> Vec<&'a str> {
    definitions
        .iter()
        .find(|definition| definition.function.name == name)
        .and_then(|definition| definition.function.parameters.get("required"))
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect()
}

/// The arguments of a call that its tool declares; the permission check reads nothing else. A tool that declares
/// none, as a schema built on `$ref` or `allOf` does, has every argument read.
fn declared_args(definitions: &[ToolDefinition], name: &str, args: &Value) -> Value {
    let declared = definitions
        .iter()
        .find(|definition| definition.function.name == name)
        .and_then(|definition| definition.function.parameters.get("properties"))
        .and_then(Value::as_object);
    if declared.is_none_or(serde_json::Map::is_empty) {
        return args.clone();
    }
    let kept = args
        .as_object()
        .into_iter()
        .flatten()
        .filter(|(key, _)| declared.is_some_and(|known| known.contains_key(*key)));
    Value::Object(
        kept.map(|(key, value)| (key.clone(), value.clone()))
            .collect(),
    )
}

impl<'a> Turn<'a> {
    fn new(
        request: &TurnRequest,
        prepared: PreparedTurn,
        parser: ToolParser,
        ports: Ports<'a>,
    ) -> Self {
        let (mode, grants, rules, host_commands, rater) = match &request.permission {
            Some(permission) => (
                permission.mode,
                permission.grants.clone(),
                permission.rules.clone(),
                permission.host_commands,
                permission.rater.clone(),
            ),
            None => (PermissionMode::Auto, Vec::new(), Vec::new(), false, None),
        };
        let steps = request
            .seed
            .as_ref()
            .map_or_else(Vec::new, |seed| seed.steps.clone());
        let full_content = request
            .seed
            .as_ref()
            .map_or_else(String::new, |seed| seed.content.clone());
        let full_text = request
            .seed
            .as_ref()
            .map_or_else(String::new, |seed| seed.text_content.clone());
        let mut ratios = LearnedRatios::default();
        if let Some(checkpoint) = request.context_base {
            ratios.learn(&request.profile.model, checkpoint);
        }
        let remote = is_remote(&request.profile.model);
        let tools_text = if prepared.native_tools {
            serde_json::to_string(&prepared.definitions).unwrap_or_default()
        } else {
            String::new()
        };
        Self {
            auto_window: request.profile.fixed_context.is_none() && !remote,
            turn_start: prepared.wire.len(),
            tool_results: Vec::new(),
            fit_retries: 0,
            fit_scale: 1.0,
            wire_ratio: ratios.ratio_for(&request.profile.model),
            ratios,
            token_cache: TokenCache::default(),
            tools_text,
            constrained_tool_calls: request.profile.constrained_tool_calls,
            colibri: request.profile.colibri,
            out_of_context_info: None,
            subagent: request.subagent.clone(),
            subagents_started: 0,
            budget_stop: None,
            first_turn: !request.is_continuation
                && request
                    .messages
                    .iter()
                    .filter(|message| message.role == "user")
                    .count()
                    <= 1,
            stop_continues: 0,
            model: request.profile.model.clone(),
            remote,
            loop_limit: request.profile.loop_limit,
            base_limit: request.profile.loop_limit,
            max_context: request.profile.max_context,
            fixed_context: request.profile.fixed_context,
            wire: prepared.wire.clone(),
            prepared,
            thought_apart: false,
            ports,
            parser,
            start_mode: mode,
            mode,
            grants,
            rules,
            host_commands,
            rater,
            command_sandbox: request.environment.command_sandbox,
            no_sandbox: request.environment.no_sandbox,
            project_root: request
                .environment
                .project_root
                .as_deref()
                .filter(|root| !root.is_empty())
                .map(PathBuf::from),
            steps,
            events: Batcher::new(BATCH_INTERVAL_MS),
            is_continuation: request.is_continuation,
            last_seen_plan: None,
            tool_calls: BTreeMap::new(),
            repairs_left: 1,
            checkpoint: request.context_base,
            finished_tokens: 0.0,
            tokens_per_chunk: 1.0,
            live_rate: 0.0,
            live_at: None,
            num_ctx: 0,
            full_content,
            full_text,
            tool_images: Vec::new(),
            answer_asked: false,
            action_asked: false,
            tools_ran: false,
            turn_state: None,
            out_of_context: false,
            output_limit: false,
            repeating: false,
            unreadable_passes: 0,
            metrics: None,
            loop_count: 0,
            finished: false,
            aborted: false,
            patch_miss_logged: false,
            live_ids: Vec::new(),
        }
    }

    fn run(&mut self) -> Result<AgentResult, TurnError> {
        debug!(target: "agent.loop", model = self.model.as_str(), steps = self.steps.len(), "turn start");
        let outcome = self.body();
        // Whatever the observer still has queued, including the metrics, is delivered before the turn returns.
        let now = self.ports.clock.now_ms();
        if let Some(batch) = self.events.flush(now) {
            self.ports.observer.on_events(&batch);
        }
        outcome
    }

    fn body(&mut self) -> Result<AgentResult, TurnError> {
        let before = self.steps.len();
        self.ports.tools.start_turn(&mut self.steps);
        if self.steps.len() != before {
            self.sync_steps();
        }
        // A slash command's skill shows where it loaded, as one the model asked for does.
        if let Some(invoked) = self.prepared.invoked_skill.clone() {
            let id = self.next_id();
            let content = format!("{} **{}**", self.ports.host.text("usedSkill"), invoked.name);
            let mut entry = step(&id, "skill", &content, true);
            entry.extra.insert("skill".to_string(), json!(invoked.id));
            self.push_step(entry);
        }

        self.session_start();
        if let Err(error) = self.passes() {
            // A failed turn is not the user's choice: an open research run is let go as it stands, so it can be
            // resumed. A stop cancels it.
            if self.ports.cancel.is_aborted() {
                self.ports
                    .tools
                    .finish_turn(&self.full_text, true, &mut self.steps);
            } else {
                self.ports.tools.detach_turn(&mut self.steps);
            }
            self.sync_steps();
            return Err(error);
        }

        // The tools settle before the result is taken, so the steps they change reach it and the last patch.
        if self.aborted {
            self.ports
                .tools
                .finish_turn(&self.full_text, true, &mut self.steps);
        } else if self.budget_stop.is_some() {
            self.ports.tools.detach_turn(&mut self.steps);
        }
        if self.aborted || self.budget_stop.is_some() {
            self.finish_incomplete_steps();
            self.patch_now();
            return Ok(self.result(false));
        }

        let exhausted = !self.finished && !self.passes_left();
        // The reply is the report. A turn out of passes did not write one, so its run stays open to resume.
        if self.ports.cancel.is_aborted() {
            self.ports
                .tools
                .finish_turn(&self.full_text, true, &mut self.steps);
        } else if exhausted {
            self.ports.tools.detach_turn(&mut self.steps);
        } else {
            self.ports
                .tools
                .finish_turn(&self.full_text, false, &mut self.steps);
        }
        if exhausted {
            self.drop_live();
            for step in &mut self.steps {
                if step.is_complete != Some(true) {
                    step.is_complete = Some(true);
                }
            }
            if self.full_text.is_empty() {
                self.full_text = EXHAUSTED_MESSAGE.to_string();
            }
            self.sync_steps();
        }
        // The reasoning and the tool output are no answer, so a reply without one says so instead of showing them.
        let blank = trim_js(&self.full_text).is_empty() && !self.ports.cancel.is_aborted();
        let ending = if self.out_of_context {
            Some(ReplyEnding::ContextFull)
        } else if self.output_limit {
            Some(ReplyEnding::OutputLimit)
        } else if self.repeating {
            Some(ReplyEnding::Repeating)
        } else {
            blank.then_some(ReplyEnding::Nothing)
        };

        if !self.ports.cancel.is_aborted() {
            self.patch_now();
        }

        if let Some(metrics) = self.metrics.clone() {
            let gpu = self.ports.engine.gpu_percent(&self.model);
            // As the reference does, no conversation size is passed: an unmeasured turn reads as zero messages.
            let breakdown = measure_breakdown(
                &self.prepared.prompt_parts,
                (metrics.prompt_tokens + metrics.response_tokens) as i64,
                0,
                self.wire_ratio,
            );
            let metrics = GenerationMetrics {
                gpu_percent: gpu,
                breakdown: Some(breakdown),
                ..metrics
            };
            self.metrics = Some(metrics.clone());
            self.emit(TurnEvent::Metrics(metrics));
        }

        debug!(target: "agent.loop", loops = self.loop_count, exhausted, out_of_context = self.out_of_context, "turn complete");
        Ok(AgentResult {
            ending,
            ..self.result(exhausted)
        })
    }

    /// On the chat's first message, what SessionStart hooks print joins the model's context.
    fn session_start(&mut self) {
        if !self.first_turn || self.subagent.depth > 0 {
            return;
        }
        let decision = self
            .ports
            .host
            .run_lifecycle_hook(HookEvent::SessionStart, false);
        if let HookDecision::Continue {
            context: Some(context),
        } = decision
            && !context.is_empty()
        {
            self.wire.push(WireMessage::pinned(context.as_str()));
            self.emit(TurnEvent::StartContext(context));
        }
    }

    /// Background tasks that ended since the model last looked are reported once, before the next request.
    fn take_task_inbox(&mut self) {
        let ended = self.ports.host.take_task_inbox();
        if ended.is_empty() {
            return;
        }
        let host = &*self.ports.host;
        let text = |key: &str| {
            let said = host.text(key);
            match english_ended(key) {
                Some(english) if said == key => english.to_string(),
                _ => said,
            }
        };
        let note = describe_ended(&ended, &text);
        self.wire.push(WireMessage::text("user", note));
    }

    /// A Stop hook that blocks the finish sends the model back, at most `MAX_STOP_CONTINUES` times a turn. The draft
    /// stays on screen. Like SessionStart it belongs to the user's own turn, so a subagent's end runs none.
    fn stop_hook_sends_back(&mut self, pass: &mut Pass) -> bool {
        if self.subagent.depth > 0 {
            return false;
        }
        let decision = self
            .ports
            .host
            .run_lifecycle_hook(HookEvent::Stop, self.stop_continues > 0);
        let HookDecision::Deny { message } = decision else {
            return false;
        };
        if !can_continue_stop(self.stop_continues) {
            return false;
        }
        self.stop_continues += 1;
        if let Some(id) = pass.text_step_id.clone() {
            let text = pass.text_content.clone();
            self.patch_step(&id, "content,isComplete", |step| {
                step.content = Some(text);
                step.is_complete = Some(true);
            });
        }
        let kept = pass.kept_thinking();
        self.wire.push(WireMessage {
            role: "assistant".into(),
            content: if pass.raw.is_empty() {
                " ".into()
            } else {
                pass.raw.clone()
            },
            thinking: kept,
            provider_state: pass.pass_state.as_ref().map(|state| json!(state)),
            ..WireMessage::default()
        });
        self.wire.push(WireMessage::text("user", message));
        true
    }

    /// PreToolUse hooks, before the call is checked or run, at every depth. A deny, or a hook that never answered, keeps
    /// the call from running; a hook that failed lets it run and says so.
    fn pre_tool_hook(&mut self, name: &str, args: &Value) -> PreTool {
        // Every call starts here, so what is queued shows before the hook and the call are waited on.
        self.flush_events();
        // A call with no readable name matches no tool, so tool hooks skip it.
        if name.is_empty() {
            return PreTool::Run(None);
        }
        let decision = self
            .ports
            .host
            .run_tool_hook(HookEvent::PreToolUse, name, args, None);
        match decision {
            HookDecision::Deny { message } => PreTool::Settled(message),
            HookDecision::Unanswered { message, .. } => PreTool::Settled(format!(
                "This call was blocked because a PreToolUse hook gave no answer ({message}). Tell the user; it stays blocked until they fix or turn off the hook."
            )),
            // Stop pressed while the hook ran: the hook was cut short, so it has not allowed anything.
            _ if self.ports.cancel.is_aborted() => PreTool::Settled(CANCELLED_RESULT.to_string()),
            HookDecision::Error { message } => PreTool::Run(Some(format!(
                "\n\nA PreToolUse hook failed, so this call ran without it: {message}"
            ))),
            HookDecision::Continue { .. } => PreTool::Run(None),
        }
    }

    /// PostToolUse hooks, after a call ran. A deny adds the hook's words to the result.
    fn post_tool_hook(&mut self, name: &str, args: &Value, output: String) -> String {
        if name.is_empty() || self.ports.cancel.is_aborted() {
            return output;
        }
        match self
            .ports
            .host
            .run_tool_hook(HookEvent::PostToolUse, name, args, Some(&output))
        {
            HookDecision::Deny { message } => format!("{output}\n\n{message}"),
            _ => output,
        }
    }

    fn passes_left(&self) -> bool {
        self.loop_limit.is_none_or(|limit| self.loop_count < limit)
    }

    fn passes(&mut self) -> Result<(), TurnError> {
        while !self.finished && self.passes_left() {
            if self.ports.cancel.is_aborted() {
                self.aborted = true;
                return Ok(());
            }
            // A tool pass can spend the rest of a budget, so each later pass is priced before it is sent.
            if self.loop_count > 0
                && let Some(spent) = self.metrics.clone()
            {
                let stop = self.ports.host.pass_budget(&self.model, &[spent]);
                if self.ports.cancel.is_aborted() {
                    continue;
                }
                if stop.is_some() {
                    debug!(target: "agent.loop", loops = self.loop_count, "budget stop");
                    self.budget_stop = stop;
                    return Ok(());
                }
            }
            self.loop_count += 1;
            self.catch_up_on_plan();
            self.take_steering();
            self.take_task_inbox();
            self.ports.tools.prepare_wire(&mut self.wire);

            self.repeating = false;
            let mut pass = Pass {
                think_step_id: self.next_id(),
                ..Pass::default()
            };
            self.push_step(step(&pass.think_step_id, "thinking", "", false));

            let prior_ctx = self.size_window();
            self.emit_live(0, None, false);

            // The long silence before the first token is a load; it gets its own step so it is not mistaken for a stall.
            if !self.remote
                && self
                    .ports
                    .engine
                    .is_loaded_at(&self.model, self.num_ctx, self.window_is_fixed())
                    == Some(false)
            {
                let load_id = self.next_id();
                let content = self
                    .ports
                    .host
                    .text("loadingModel")
                    .replace("{model}", &self.model);
                let mut loading = step(&load_id, "loading", &content, false);
                loading
                    .extra
                    .insert("model".into(), json!(self.model.clone()));
                loading
                    .extra
                    .insert("startedAt".into(), json!(self.ports.clock.wall_ms()));
                self.push_step(loading);
                // The row has to be on screen before the load is awaited.
                self.flush_events();
                pass.wait_step_id = Some(load_id);
            }

            let result = self.pass(&mut pass, prior_ctx);
            self.done_loading(&mut pass);
            match result {
                Err(TurnError::ContextOverflow {
                    prompt_tokens,
                    memory,
                    ..
                }) if self.auto_window
                    && self.fit_retries < MAX_FIT_RETRIES
                    && !self.ports.cancel.is_aborted() =>
                {
                    self.recover_from_overflow(&pass, prompt_tokens, memory);
                    continue;
                }
                other => other?,
            }
            self.loop_limit = self
                .base_limit
                .map(|base| self.ports.tools.loop_limit(base));
            if self.aborted {
                return Ok(());
            }
        }
        Ok(())
    }

    /// Sizes the window for the wire as it stands and, on automatic, fits the wire inside it. Returns the window the
    /// model was held at before, which a start that fails falls back to.
    fn size_window(&mut self) -> i64 {
        // Sized from a real count: four characters a token ran short and overflowed.
        let texts = wire_texts(&self.wire, &self.tools_text);
        self.wire_ratio = chars_per_token_of(
            &mut self.token_cache,
            &mut *self.ports.engine,
            &self.ratios,
            &self.model,
            &texts,
            self.ports.cancel,
        );
        let prior = if self.auto_window {
            self.ports
                .engine
                .peek_context_size(&self.model, 0, self.max_context, None)
        } else {
            0
        };
        let tokens =
            (estimate_chars(&self.wire, self.tool_chars()) as f64 / self.wire_ratio).ceil();
        self.num_ctx = self.ports.engine.context_size_for_tokens(
            &self.model,
            tokens as i64,
            self.max_context,
            self.fixed_context,
        );
        if self.auto_window {
            let room = (self.num_ctx - REPLY_HEADROOM_TOKENS) as f64;
            let budget = (room * self.wire_ratio * self.fit_scale).floor() as i64;
            let tool_chars = self.tool_chars();
            let fitted = fit_wire(&mut self.wire, budget, tool_chars, self.turn_start);
            self.turn_start -= fitted.dropped;
            if fitted.changed {
                debug!(target: "agent.loop", num_ctx = self.num_ctx, budget, dropped = fitted.dropped, fits = fitted.fits, "context fit");
            }
        }
        prior
    }

    /// A pass the window refused or cut off is thrown away and asked again in a bigger or a fitted window; it does
    /// not count as a loop.
    fn recover_from_overflow(&mut self, pass: &Pass, prompt_tokens: Option<i64>, memory: bool) {
        self.fit_retries += 1;
        // The engine's count of the refused prompt calibrates the next estimate.
        if let Some(tokens) = prompt_tokens {
            self.checkpoint = Some(ContextBase {
                tokens: tokens as f64,
                chars: estimate_chars(&self.wire, self.tool_chars()),
            });
        }
        let grown = if memory {
            None
        } else {
            self.ports
                .engine
                .grow_context(&self.model, self.max_context, self.num_ctx)
        };
        if grown.is_none() && !memory {
            self.fit_scale = (self.fit_scale * 0.7).max(0.3);
        }
        debug!(target: "agent.loop", num_ctx = self.num_ctx, grown, fit_scale = self.fit_scale, attempt = self.fit_retries, memory, "context overflow");
        self.drop_step(&pass.think_step_id);
        for id in [&pass.text_step_id, &pass.file_step_id]
            .into_iter()
            .flatten()
        {
            self.drop_step(id);
        }
        self.drop_live();
        self.out_of_context = false;
        self.loop_count -= 1;
        self.sync_steps();
    }

    /// Starts the engine. On an automatic window, a bigger window that will not start falls back to the one that did,
    /// and an engine left running at a smaller one keeps it; either way the prompt is fitted again.
    fn start_engine(&mut self, prior_ctx: i64) -> Result<(), TurnError> {
        let exact = self.window_is_fixed();
        let started = match self
            .ports
            .engine
            .start_with_info(&self.model, self.num_ctx, exact)
        {
            Ok(started) => started,
            // A missing engine is not helped by a smaller window, and trying again downloads it again.
            Err(failure)
                if self.auto_window && self.num_ctx > prior_ctx && !failure.engine_missing =>
            {
                self.ports.engine.limit_context_size(&self.model, prior_ctx);
                return Err(TurnError::ContextOverflow {
                    message: failure.message,
                    prompt_tokens: None,
                    memory: true,
                });
            }
            Err(failure) => return Err(TurnError::Engine(failure.message)),
        };
        if let Some(served) = started
            .context_size
            .filter(|served| self.auto_window && *served > 0 && *served < self.num_ctx)
        {
            self.ports.engine.limit_context_size(&self.model, served);
            return Err(TurnError::ContextOverflow {
                message: self
                    .ports
                    .host
                    .text("engineWindowServed")
                    .replace("{n}", &served.to_string()),
                prompt_tokens: None,
                memory: true,
            });
        }
        Ok(())
    }

    /// Starts the generation. A grammar the engine refuses is dropped once, and only a retry that works blames it. On
    /// an automatic window a refusal as too long becomes an overflow, which the turn recovers from.
    fn open_stream(&mut self, request: ChatRequest) -> Result<ChunkStream, TurnError> {
        let plain = request.grammar.is_some().then(|| ChatRequest {
            grammar: None,
            ..request.clone()
        });
        let opened = match (self.ports.model.stream(request), plain) {
            (Err(TurnError::GrammarRefused(_)), Some(plain)) => {
                let opened = self.ports.model.stream(plain);
                if opened.is_ok() {
                    self.ports.engine.note_grammar_refused(&self.model);
                }
                opened
            }
            (opened, _) => opened,
        };
        opened.map_err(|error| match error {
            TurnError::Model(message) if self.auto_window => match read_overflow(&message) {
                Some(count) => TurnError::ContextOverflow {
                    message,
                    prompt_tokens: (count > 0).then_some(count),
                    memory: false,
                },
                None => TurnError::Model(message),
            },
            other => other,
        })
    }

    /// A text-channel reply is decoded against the tools' grammar; an engine that refused one gets the old parsing.
    fn grammar(&mut self) -> Option<String> {
        let wanted = !self.prepared.native_tools
            && !self.remote
            && !self.colibri
            && self.constrained_tool_calls
            && !self.ports.engine.grammar_refused(&self.model);
        wanted
            .then(|| tool_grammar(&self.prepared.definitions))
            .filter(|grammar| !grammar.is_empty())
    }

    fn pass(&mut self, pass: &mut Pass, prior_ctx: i64) -> Result<(), TurnError> {
        if !self.remote {
            self.start_engine(prior_ctx)?;
            self.show_loaded(pass);
        }

        let mut messages = scope_to_target(&self.wire, &self.model);
        if self.prepared.effective_effort == Effort::Off
            && self.prepared.can_think == Some(true)
            && !self.remote
            && !self.is_continuation
            && messages.last().map(|m| m.role.as_str()) != Some("assistant")
        {
            messages.push(WireMessage::text("assistant", "Answer:\n"));
        }

        // Auto says nothing about thinking.
        let level = Some(self.prepared.effective_effort)
            .filter(|level| *level != Effort::Auto && self.prepared.can_think != Some(false));
        let request = ChatRequest {
            model: self.model.clone(),
            num_ctx: self.num_ctx,
            messages,
            tools: self
                .prepared
                .native_tools
                .then(|| self.prepared.definitions.clone()),
            think: level.map(|_| self.prepared.native_thinking),
            thinking_level: level
                .filter(|_| self.remote)
                .map(|level| effort_on_wire(level, self.prepared.efforts.as_deref()).to_string()),
            thinking_budget: level
                .filter(|_| !self.remote)
                .and_then(|level| local_budget(level, self.num_ctx.max(0) as u64)),
            grammar: self.grammar(),
        };
        pass.request_start = self.ports.clock.now_ms();
        let mut stream = self.open_stream(request)?;
        self.read_stream(pass, stream.as_mut())?;
        drop(stream);
        if let Some(state) = pass.pass_state.clone() {
            self.turn_state = Some(state);
        }

        // A stopped pass still spent, so it is counted first, as `agentLoop.ts` counts it after catching the abort.
        self.account_for_pass(pass);
        self.note_limit(pass);
        if self.ports.cancel.is_aborted() {
            // The stop came mid-stream: keep what was written as the reply, or the saved turn is blank.
            pass.text_content = self.clean_text(&pass.raw, false);
            self.stop_mid_pass(pass);
            return Ok(());
        }

        // A pass the window cut off is done again in a bigger or a fitted window, not ended for the turn.
        if self.out_of_context
            && self.auto_window
            && self.fit_retries < MAX_FIT_RETRIES
            && !self.ports.cancel.is_aborted()
        {
            return Err(TurnError::ContextOverflow {
                message: self.ports.host.text("replyRanOutOfContext"),
                prompt_tokens: None,
                memory: false,
            });
        }
        self.fit_retries = 0;

        pass.read_thought(self.thought_apart);
        if !self.prepared.native_tools && pass.tool_match.is_none() {
            pass.tool_match = self.parser.detect(&pass.raw);
        }
        if let Some(looped) = find_repetition(&pass.raw) {
            self.repeating = true;
            pass.raw = looped.trimmed_text;
        }
        pass.text_content = self.clean_text(&pass.raw, false);

        // A reply that was trying to be a tool call and came out mangled gets one constrained retry.
        if !self.prepared.native_tools
            && !self.repeating
            && pass.tool_match.is_none()
            && looks_like_call(&pass.raw, &self.tool_names())
        {
            let repaired = self.repair_call(&pass.raw.clone());
            if let Some(name) = repaired.name {
                pass.tool_match = Some(
                    json!({"name": name, "args": repaired.args.unwrap_or_else(|| json!({}))})
                        .to_string(),
                );
            }
        }

        // A call a limit cut off mid-way arrives with its arguments lost, so it is not run.
        let has_tool_call = if self.prepared.native_tools {
            !pass.hit_limit && !pass.native_calls.is_empty()
        } else {
            pass.tool_match.is_some()
        };

        if self.ports.cancel.is_aborted() {
            self.stop_mid_pass(pass);
            return Ok(());
        }

        if let Some(started) = pass.think_start
            && pass.thought_time.is_none()
        {
            pass.thought_time = Some((self.ports.clock.now_ms() - started) / 1000.0);
        }
        self.finish_thinking_step(pass);
        self.out_of_context_info = self.out_of_context.then_some(OutOfContextInfo {
            loaded: self.num_ctx,
            model_max: self.max_context,
            used: self
                .checkpoint
                .map_or(0, |known| known.tokens.round() as i64),
            can_grow: false,
        });
        if let Some(info) = &mut self.out_of_context_info {
            info.can_grow = !matches!(self.fixed_context, Some(FixedContext::Tokens(_)))
                && self
                    .ports
                    .engine
                    .next_context_size(&self.model, self.max_context)
                    .is_some();
        }
        self.emit(TurnEvent::OutOfContext(self.out_of_context));

        if !has_tool_call {
            if self.drop_live() {
                self.sync_steps();
            }
            self.answer_without_tools(pass);
            return Ok(());
        }

        self.call_tools(pass);
        if self.ports.cancel.is_aborted() {
            if let Some(id) = pass.text_step_id.take() {
                self.drop_step(&id);
            }
            self.finish_incomplete_steps();
            self.patch_now();
            self.aborted = true;
            return Ok(());
        }
        if self.unreadable_passes >= MAX_UNREADABLE_PASSES {
            return Err(TurnError::Model(self.ports.host.text("toolArgsUnreadable")));
        }
        self.emit_live(0, None, false);
        Ok(())
    }

    /// Which limit, if any, ended the pass: a full window or the most the model may write at once.
    fn note_limit(&mut self, pass: &Pass) {
        let used = pass
            .final_counts
            .as_ref()
            .filter(|counts| counts.prompt_eval_count > 0.0)
            .map_or(0.0, |counts| counts.prompt_eval_count + counts.eval_count);
        // The request sets a local engine no output limit, so only its window can have cut the reply.
        self.out_of_context =
            pass.hit_limit && (!self.remote || window_filled(used, self.max_context));
        self.output_limit = pass.hit_limit && !self.out_of_context;
    }

    /// Reads the stream to its end, a loop, a call or a failure, and leaves the file card with all that came in.
    fn read_stream(
        &mut self,
        pass: &mut Pass,
        stream: &mut dyn Iterator<Item = Result<ModelChunk, TurnError>>,
    ) -> Result<(), TurnError> {
        let read = self.read_chunks(pass, stream);
        self.show_file_progress(pass);
        read
    }

    /// Reads chunks as they arrive: text, reasoning, tool data and the counts, stopping early on a loop or a call.
    fn read_chunks(
        &mut self,
        pass: &mut Pass,
        stream: &mut dyn Iterator<Item = Result<ModelChunk, TurnError>>,
    ) -> Result<(), TurnError> {
        let mut opened = false;
        for item in stream {
            if let Ok(chunk) = &item
                && let Some(progress) = chunk.prompt_progress
                && !self.ports.cancel.is_aborted()
            {
                self.show_prompt(pass, progress);
                continue;
            }
            // The text throttle starts once the reply's first chunk is in, as `agentLoop.ts` starts it. Words cut
            // inside it were never shown, so the turn can still be retried quietly.
            if !opened {
                opened = true;
                pass.last_update = self.ports.clock.now_ms();
            }
            if self.ports.cancel.is_aborted() {
                break;
            }
            let mut chunk = item?;
            if let Some(error) = chunk.error.as_ref() {
                return Err(TurnError::Model(error.clone()));
            }
            if let Some(retry) = chunk.retry {
                self.show_retry(pass, retry);
                continue;
            }
            self.done_loading(pass);

            let added = std::mem::take(&mut chunk.content);
            let thinking_added = std::mem::take(&mut chunk.thinking);
            let streaming_len: usize = chunk.streaming_calls.as_ref().map_or(0, |calls| {
                calls
                    .iter()
                    .map(|call| utf16_len(&call.args_string) + utf16_len(&call.name))
                    .sum()
            });
            let calls_added = streaming_len > pass.last_streaming_len;
            if calls_added {
                pass.last_streaming_len = streaming_len;
            }
            let tool_added = chunk.tool_call_deltas.iter().any(|delta| {
                non_empty(delta.arguments.as_deref())
                    || non_empty(delta.name.as_deref())
                    || non_empty(delta.id.as_deref())
            }) || calls_added;

            if !added.is_empty() || !thinking_added.is_empty() || tool_added {
                pass.pass_chunks += 1;
            }
            self.read_chunk(pass, &chunk);

            if (!added.is_empty() || !thinking_added.is_empty() || tool_added)
                && pass.first_token_at.is_none()
            {
                pass.first_token_at = Some(self.ports.clock.now_ms());
            }

            if !thinking_added.is_empty() {
                if pass.think_start.is_none() {
                    pass.think_start = Some(self.ports.clock.now_ms());
                }
                pass.thinking_text.push_str(&thinking_added);
                self.thought_apart |= !trim_js(&thinking_added).is_empty();
            }

            if !added.is_empty() {
                let marker = !self.prepared.native_tools
                    && !pass.maybe_tool_call
                    && has_tool_marker_across(&pass.raw, &added);
                pass.raw.push_str(&added);
                // Only the new text can complete a marker, with as much before it as a marker is long.
                let added_len = utf16_len(&added);
                pass.file_in_text = pass.file_in_text
                    || utf16_suffix(&pass.raw, added_len + FILE_TOOL.len() - 1).contains(FILE_TOOL);

                if !self.thought_apart {
                    let fresh = utf16_suffix(&pass.raw, added_len + "</think>".len() - 1);
                    let closes = has_think_closer(fresh);
                    if pass.think_start.is_none() && has_think_tag(fresh) {
                        // A closing tag alone ends reasoning that began with the reply.
                        let began = pass.first_token_at.filter(|_| closes);
                        pass.think_start = began.or_else(|| Some(self.ports.clock.now_ms()));
                    }
                    if pass.thought_time.is_none() && pass.think_start.is_some() && closes {
                        pass.thought_time = pass
                            .think_start
                            .map(|started| (self.ports.clock.now_ms() - started) / 1000.0);
                    }
                }
                if marker {
                    pass.maybe_tool_call = true;
                }

                // Runaway repetition is cut before it fills the reply.
                if let Some(looped) = find_repetition(&pass.raw) {
                    self.repeating = true;
                    pass.raw = looped.trimmed_text;
                    break;
                }
            }

            // A file being written shows up as it streams, so the user sees the file grow.
            if let Some(calls) = chunk.streaming_calls.as_mut() {
                let file = calls.iter_mut().find(|call| call.name == FILE_TOOL);
                if let Some(call) = file.filter(|call| !call.args_string.is_empty()) {
                    pass.file_args = Some(std::mem::take(&mut call.args_string));
                    pass.file_behind = true;
                }
            } else if pass.file_in_text {
                pass.file_args = None;
                pass.file_behind = true;
            }
            // Its card opens at once, and then grows as often as the screen is told about it.
            if pass.file_step_id.is_none() {
                self.show_file_progress(pass);
            }
            if let Some(calls) = chunk.streaming_calls.as_ref() {
                self.show_live_calls(pass, calls);
            } else if !self.prepared.native_tools
                && pass.maybe_tool_call
                && pass.file_step_id.is_none()
                && pass.live_calls.first().is_none_or(Option::is_none)
            {
                // A call written as text has no stream of its own to read, so it shows as pending.
                self.show_live_calls(pass, &[StreamingCall::default()]);
            }

            if !self.prepared.native_tools && pass.maybe_tool_call {
                pass.tool_match = self.parser.detect(&pass.raw);
                if pass.tool_match.is_some() {
                    break;
                }
            }

            let now = self.ports.clock.now_ms();
            if now - pass.last_update <= STREAM_UI_INTERVAL_MS {
                continue;
            }
            let emitted = utf16_len(&pass.raw) + utf16_len(&pass.thinking_text) + streaming_len;
            if pass.last_emitted != Some(emitted) {
                pass.last_update = now;
                pass.last_emitted = Some(emitted);
                pass.read_thought(self.thought_apart);
                pass.text_content = self.clean_text(&pass.raw, true);
                let thought_time = pass
                    .thought_time
                    .or_else(|| pass.think_start.map(|started| (now - started) / 1000.0));
                self.patch_thinking(pass, thought_time);
                let text = pass.text_content.clone();
                self.show_text(pass, &text);
                if pass.file_step_id.is_some() {
                    self.show_file_progress(pass);
                    self.sync_steps();
                }
                self.patch_now();
                self.emit_live(pass.pass_chunks, pass.first_token_at, false);
            }
        }
        Ok(())
    }

    fn read_chunk(&mut self, pass: &mut Pass, chunk: &ModelChunk) {
        pass.native_calls.extend(chunk.tool_calls.iter().cloned());
        // A state tagged for another instance could only be misdirected later, so it is not kept.
        if let Some(state) = &chunk.provider_state
            && Some(state.instance_id.as_str()) == provider_of(&self.model)
        {
            pass.pass_state = Some(state.clone());
        }
        if let Some(counts) = &chunk.done {
            if counts.done_reason.as_deref() == Some("length") {
                pass.hit_limit = true;
            }
            pass.final_counts = Some(counts.clone());
        }
    }

    /// Creates or updates the step for a file the model is writing, when more of it has come in.
    fn show_file_progress(&mut self, pass: &mut Pass) {
        if !std::mem::take(&mut pass.file_behind) {
            return;
        }
        let parsed = extract_file_streaming_args(pass.file_args.as_deref().unwrap_or(&pass.raw));
        if parsed.filename.is_none() && parsed.content.is_none() {
            return;
        }
        let display = parsed.filename.clone().unwrap_or_default();
        let content = format!("{} **{}**", self.ports.host.text("creatingFile"), display);
        match pass.file_step_id.clone() {
            None => {
                let id = self.next_id();
                pass.file_step_id = Some(id.clone());
                self.patch_step(&pass.think_step_id.clone(), "isComplete", |step| {
                    step.is_complete = Some(true);
                });
                let mut file = step(&id, "create_file", &content, false);
                file.filename = Some(parsed.filename.unwrap_or_default());
                file.filepath = Some(String::new());
                file.file_content = Some(parsed.content.unwrap_or_default());
                self.push_step(file);
            }
            Some(id) => {
                let filename = parsed.filename.unwrap_or_default();
                let file_content = parsed.content.unwrap_or_default();
                self.patch_step(&id, "filename,content,fileContent", |file| {
                    file.filename = Some(filename);
                    file.content = Some(content);
                    file.file_content = Some(file_content);
                });
            }
        }
    }

    /// Folds a finished pass's counts into the turn's metrics and the context checkpoint.
    fn account_for_pass(&mut self, pass: &mut Pass) {
        let now = self.ports.clock.now_ms();
        if let Some(counts) = pass.final_counts.clone() {
            let turn_metrics = read_metrics(
                &counts,
                &self.model,
                self.num_ctx as f64,
                pass.first_token_at.map(|at| at - pass.request_start),
            );
            if let Some(metrics) = &turn_metrics {
                debug!(target: "agent.loop", tokens = metrics.response_tokens, tps = metrics.tokens_per_second, "generation metrics");
            }
            pass.hidden_tokens = counts.usage.map_or(0, |usage| usage.reasoning);
            self.metrics = merge_metrics(self.metrics.take(), turn_metrics.clone());

            let written = counts.eval_count;
            let prompt = counts.prompt_eval_count;
            if pass.pass_chunks > 0 && written > 0.0 {
                self.tokens_per_chunk = (written / pass.pass_chunks as f64).clamp(1.0, 1.5);
            }
            let counted = if written > 0.0 {
                written
            } else {
                pass.pass_chunks as f64
            };
            self.finished_tokens += counted;
            match turn_metrics {
                Some(metrics) if metrics.tokens_per_second > 0.0 => {
                    self.live_rate = metrics.tokens_per_second;
                }
                _ => {
                    if let Some(first) = pass.first_token_at
                        && now > first
                        && counted > 0.0
                    {
                        let elapsed = (now - first) / 1000.0;
                        if elapsed > 0.0 {
                            self.live_rate = counted / elapsed;
                        }
                    }
                }
            }
            if prompt > 0.0 {
                let checkpoint = ContextBase {
                    tokens: prompt + written,
                    chars: estimate_chars(&self.wire, self.prepared.tool_chars)
                        + utf16_len(&pass.raw) as i64
                        + utf16_len(&pass.thinking_text) as i64,
                };
                self.checkpoint = Some(checkpoint);
                self.ratios.learn(&self.model, checkpoint);
            }
            self.emit_live(0, None, true);
        } else if pass.pass_chunks > 0 {
            // The stream ended without counts, as it does on a tool call: estimate the pass so later passes stay honest.
            let written = (pass.pass_chunks as f64 * self.tokens_per_chunk).round();
            self.finished_tokens += written;
            let duration_ms = pass.first_token_at.map_or(0.0, |at| now - at);
            let pass_rate = if duration_ms > 0.0 {
                written / duration_ms * 1000.0
            } else {
                0.0
            };
            if pass_rate > 0.0 {
                self.live_rate = pass_rate;
            }
            let wire_chars = estimate_chars(&self.wire, self.prepared.tool_chars)
                + utf16_len(&pass.raw) as i64
                + utf16_len(&pass.thinking_text) as i64;
            let checkpoint = match self.checkpoint {
                Some(known) => ContextBase {
                    tokens: known.tokens + written,
                    chars: wire_chars,
                },
                None => ContextBase {
                    tokens: (wire_chars as f64 / self.wire_ratio).round(),
                    chars: wire_chars,
                },
            };
            self.checkpoint = Some(checkpoint);
            let first_token_ms = pass.first_token_at.map(|at| at - pass.request_start);
            let passed = GenerationMetrics {
                prompt_tokens: checkpoint.tokens,
                response_tokens: written,
                prompt_ms: first_token_ms.unwrap_or(0.0).max(0.0),
                response_ms: duration_ms,
                load_ms: 0.0,
                total_ms: first_token_ms.unwrap_or(0.0).max(0.0) + duration_ms,
                tokens_per_second: pass_rate,
                time_to_first_token_ms: first_token_ms,
                context_window: self.num_ctx as f64,
                model: self.model.clone(),
                gpu_percent: None,
                breakdown: None,
                pass_usage: Vec::new(),
            };
            self.metrics = merge_metrics(self.metrics.take(), Some(passed));
            self.emit_live(0, None, false);
        }
    }

    /// A stop that landed during a pass: the text written so far is kept, and the turn ends.
    fn stop_mid_pass(&mut self, pass: &mut Pass) {
        if let Some(id) = pass.text_step_id.take() {
            self.drop_step(&id);
        }
        self.finish_incomplete_steps();
        self.full_content.push_str(&pass.raw);
        if !pass.text_content.is_empty() {
            self.full_text = join_continuation(&self.full_text, &pass.text_content);
        }
        self.patch_now();
        self.aborted = true;
    }

    /// The reply with no tool call: asked for an answer or an action once if it lacks them, else it is the reply.
    fn answer_without_tools(&mut self, pass: &mut Pass) {
        self.drop_file_step(pass);

        // A research run with empty sub-questions and time left is not over because the model stopped calling tools.
        if self.passes_left()
            && let Some(nudge) = self.ports.tools.gather_nudge()
        {
            if !trim_js(&pass.text_content).is_empty() {
                let text = pass.text_content.clone();
                self.show_text(pass, &text);
                if let Some(id) = pass.text_step_id.clone() {
                    self.patch_step(&id, "content,isComplete", |step| {
                        step.content = Some(text.clone());
                        step.is_complete = Some(true);
                    });
                }
                self.full_content.push_str(&pass.raw);
                self.full_content.push('\n');
                self.patch_now();
            }
            let kept = pass.kept_thinking();
            self.wire.push(WireMessage {
                role: "assistant".into(),
                content: if pass.raw.is_empty() {
                    " ".into()
                } else {
                    pass.raw.clone()
                },
                thinking: kept,
                provider_state: pass.pass_state.as_ref().map(|state| json!(state)),
                ..WireMessage::default()
            });
            self.wire.push(WireMessage::text("user", nudge));
            return;
        }

        if trim_js(&pass.text_content).is_empty()
            && !self.answer_asked
            && self.passes_left()
            && (!trim_js(&pass.thinking_text).is_empty()
                || self.tools_ran
                || self.wire.iter().any(|entry| entry.role == "tool"))
        {
            self.answer_asked = true;
            let kept = pass.kept_thinking();
            self.wire.push(WireMessage {
                role: "assistant".into(),
                content: if pass.raw.is_empty() {
                    " ".into()
                } else {
                    pass.raw.clone()
                },
                thinking: kept,
                provider_state: pass.pass_state.as_ref().map(|state| json!(state)),
                ..WireMessage::default()
            });
            self.wire
                .push(WireMessage::text("user", FINAL_ANSWER_PROMPT));
            return;
        }

        if !self.action_asked
            && !self.prepared.definitions.is_empty()
            && self.passes_left()
            && announces_action(&pass.text_content)
        {
            self.action_asked = true;
            let text = pass.text_content.clone();
            self.show_text(pass, &text);
            if let Some(id) = pass.text_step_id.clone() {
                self.patch_step(&id, "content,isComplete", |step| {
                    step.content = Some(text.clone());
                    step.is_complete = Some(true);
                });
            }
            self.full_content.push_str(&pass.raw);
            self.full_content.push('\n');
            self.patch_now();
            let kept = pass.kept_thinking();
            self.wire.push(WireMessage {
                role: "assistant".into(),
                content: pass.raw.clone(),
                thinking: kept,
                provider_state: pass.pass_state.as_ref().map(|state| json!(state)),
                ..WireMessage::default()
            });
            self.wire
                .push(WireMessage::text("user", ACT_ON_ANNOUNCEMENT));
            return;
        }

        // The Stop hook runs first, so a blocked reply keeps its streamed draft on screen.
        if self.stop_hook_sends_back(pass) {
            return;
        }

        // Nothing follows this, so it is the reply: it leaves the timeline for the message body.
        if let Some(id) = pass.text_step_id.take() {
            self.drop_step(&id);
        }
        self.finished = true;
        self.full_content.push_str(&pass.raw);
        if !pass.text_content.is_empty() {
            self.full_text = join_continuation(&self.full_text, &pass.text_content);
        }
        self.patch_now();
    }

    /// Runs the calls of a pass: native calls in order, or the one text call the model wrote.
    fn call_tools(&mut self, pass: &mut Pass) {
        self.show_text_final(pass);
        self.full_content.push_str(&pass.raw);
        self.full_content.push('\n');
        self.patch_now();

        let kept = pass.kept_thinking();
        if self.prepared.native_tools {
            let calls = pass.native_calls.clone();
            self.wire.push(WireMessage {
                role: "assistant".into(),
                content: pass.raw.clone(),
                thinking: kept,
                provider_state: pass.pass_state.as_ref().map(|state| json!(state)),
                tool_calls: calls.iter().map(sendable_call).collect(),
                ..WireMessage::default()
            });
            self.run_native_calls(&calls);
            self.flush_tool_images();
            self.unreadable_passes = if calls.iter().all(|call| call.arguments.is_string()) {
                self.unreadable_passes + 1
            } else {
                0
            };
            return;
        }

        self.wire.push(WireMessage {
            role: "assistant".into(),
            content: pass.raw.clone(),
            thinking: kept,
            provider_state: pass.pass_state.as_ref().map(|state| json!(state)),
            ..WireMessage::default()
        });
        let broken = pass.tool_match.clone().unwrap_or_default();
        let ParsedToolCall { name, args } = parse_tool_call(&broken);
        let mut name = name.as_ref().and_then(Value::as_str).map(str::to_string);
        let mut args = args;
        if name.is_none() && !self.ports.cancel.is_aborted() {
            let repaired = self.repair_call(&broken);
            name = repaired.name;
            args = repaired.args;
        }
        if !self.ports.cancel.is_aborted() {
            let call = ToolCall {
                id: None,
                name: name.unwrap_or_default(),
                arguments: args.unwrap_or_else(|| json!({})),
            };
            self.ports.observer.on_tool_call(&call);
            let result = self.run_guarded(&call.name, &call.arguments);
            self.ports.observer.on_tool_result(&call, &result);
            self.tools_ran = true;
            self.tool_results.push(without_footer(&result).to_string());
            if !self.ports.cancel.is_aborted() {
                self.ports.observer.on_result_kept(without_footer(&result));
            }
            // A text call's result is already a user message, so its pictures ride along on it.
            let images = std::mem::take(&mut self.tool_images);
            self.wire.push(WireMessage {
                images,
                ..WireMessage::text("user", result)
            });
        }
    }

    /// The prose written before a call stays where the model wrote it, as a step in the timeline.
    fn show_text_final(&mut self, pass: &mut Pass) {
        let text = pass.text_content.clone();
        self.show_text(pass, &text);
        if let Some(id) = pass.text_step_id.clone() {
            self.patch_step(&id, "content,isComplete", |step| {
                step.content = Some(text.clone());
                step.is_complete = Some(true);
            });
        }
    }

    /// Native calls in the order the model wrote them. Calls that only read and need no answer go out together;
    /// any other call waits for everything before it, so a write is never reordered past a read.
    fn run_native_calls(&mut self, calls: &[ToolCall]) {
        let groups = partition_calls(calls, |call| {
            if call.arguments.is_string() {
                return None;
            }
            call_lane(
                &call.name,
                self.ports.tools.annotations(&call.name),
                self.ports.tools.group(&call.name),
                &call.arguments,
            )
        });
        for group in groups {
            if self.ports.cancel.is_aborted() {
                return;
            }
            let indexes = match group {
                CallGroup::Serial(index) => {
                    if !self.run_native_call(&calls[index]) {
                        return;
                    }
                    continue;
                }
                CallGroup::Parallel(indexes) => indexes,
            };
            // A call that needs an answer or is refused holds back the ones after it, as a serial call would.
            let mut batch: Vec<(&ToolCall, Option<String>)> = Vec::new();
            for index in indexes {
                let call = &calls[index];
                if self.ports.cancel.is_aborted() {
                    return;
                }
                let note = match self.pre_tool_hook(&call.name, &call.arguments) {
                    PreTool::Run(note) => note,
                    PreTool::Settled(result) => {
                        if !self.run_batch(std::mem::take(&mut batch)) {
                            return;
                        }
                        self.ports.observer.on_tool_call(call);
                        if !self.take_native_result(call, result) {
                            return;
                        }
                        continue;
                    }
                };
                // Only calls that run no command go out together, so where commands run is not asked here.
                let place = self.command_sandbox;
                let checked = self.check_permission(&call.name, &call.arguments, place, false);
                if checked.verdict.decision == Decision::Allow {
                    batch.push((call, note));
                    continue;
                }
                if !self.run_batch(std::mem::take(&mut batch)) {
                    return;
                }
                self.ports.observer.on_tool_call(call);
                self.count_call(&call.name);
                let placed = PlacedCall {
                    asked_name: &call.name,
                    asked_args: &call.arguments,
                    name: &call.name,
                    args: &call.arguments,
                    place,
                    host_place: None,
                    host_fallback: false,
                    left_yolo: false,
                };
                let result = self.settle(&placed, checked);
                if !self.take_native_result(call, with_note(result, note)) {
                    return;
                }
            }
            if !self.run_batch(batch) {
                return;
            }
        }
    }

    /// One native call on its own. False once the turn was stopped.
    fn run_native_call(&mut self, call: &ToolCall) -> bool {
        self.ports.observer.on_tool_call(call);
        let result = match unreadable_arguments(&call.name, &call.arguments) {
            Some(unreadable) => {
                self.count_call(&call.name);
                unreadable
            }
            None => self.run_guarded(&call.name, &call.arguments),
        };
        self.take_native_result(call, result)
    }

    /// Tells the observer what the model reads back and puts it on the wire. False once the turn was stopped.
    fn take_native_result(&mut self, call: &ToolCall, result: String) -> bool {
        self.ports.observer.on_tool_result(call, &result);
        if self.ports.cancel.is_aborted() {
            return false;
        }
        self.tools_ran = true;
        self.tool_results.push(without_footer(&result).to_string());
        self.ports.observer.on_result_kept(without_footer(&result));
        self.wire.push(tool_message(call, result));
        true
    }

    /// Runs allowed calls together and reads their results back in the order written. False once the turn was
    /// stopped.
    fn run_batch(&mut self, batch: Vec<(&ToolCall, Option<String>)>) -> bool {
        if self.ports.cancel.is_aborted() {
            return false;
        }
        if let [(call, note)] = batch.as_slice() {
            self.ports.observer.on_tool_call(call);
            self.count_call(&call.name);
            let result = self.execute(&call.name, &call.arguments);
            return self.take_native_result(call, with_note(result, note.clone()));
        }
        if batch.is_empty() {
            return true;
        }
        for (call, _) in &batch {
            self.ports.observer.on_tool_call(call);
        }
        let pairs: Vec<(&str, &Value)> = batch
            .iter()
            .map(|(call, _)| (call.name.as_str(), &call.arguments))
            .collect();
        let results = if batch[0].0.name == RUN_SUBAGENT {
            let children: Vec<&Value> = pairs.iter().map(|(_, args)| *args).collect();
            self.run_subagents(&children)
                .into_iter()
                .map(Some)
                .collect()
        } else {
            self.with_tools(|tools, ctx| tools.run_parallel(&pairs, MAX_PARALLEL_TOOLS, ctx))
        };
        for ((call, _), result) in batch.iter().zip(&results) {
            if result.is_some() {
                self.count_call(&call.name);
            }
        }
        let mut stopped = false;
        for ((call, note), result) in batch.iter().zip(results) {
            let Some(result) = result else {
                stopped = true;
                continue;
            };
            let result = self.post_tool_hook(&call.name, &call.arguments, result);
            if !self.take_native_result(call, with_note(result, note.clone())) {
                stopped = true;
            }
        }
        !stopped
    }

    /// Every tool call goes through here. A forbidden call returns an ordinary result, because a refused model carries
    /// on and a model handed an error stops.
    fn run_guarded(&mut self, name: &str, args: &Value) -> String {
        if self.ports.cancel.is_aborted() {
            return CANCELLED_RESULT.to_string();
        }
        let note = match self.pre_tool_hook(name, args) {
            PreTool::Run(note) => note,
            PreTool::Settled(result) => return result,
        };
        let result = self.run_checked(name, args);
        with_note(result, note)
    }

    /// Where commands run now: the host's answer before each command, else the place the turn started with.
    fn command_place(&mut self) -> Result<Option<CommandSandbox>, Unanswered> {
        match self.ports.host.command_places() {
            Some(places) => places.place(),
            None => Ok(self.command_sandbox),
        }
    }

    /// Takes over a stricter mode the user switched to since the turn started, or the turn's own again.
    fn refresh_mode(&mut self) {
        let now = self.ports.host.permission_mode();
        self.mode = now.map_or(self.start_mode, |now| now.min(self.start_mode));
    }

    /// `runCheckedTool` of the web loop: where a command runs, then the verdict, then the call. Without a ready sandbox
    /// a command runs on this computer only after the user approves that one command.
    fn run_checked(&mut self, asked_name: &str, asked_args: &Value) -> String {
        self.refresh_mode();
        let command = asked_name == RUN_COMMAND || asked_name == REQUEST_OUTSIDE_SANDBOX;
        let mut read = if command {
            self.command_place()
        } else {
            Ok(self.command_sandbox)
        };
        if command
            && read == Ok(Some(CommandSandbox::SettingUp))
            && self.ports.host.command_places().is_some()
        {
            let id = self.next_id();
            let waiting = format!(
                "{} `{}`",
                self.ports.host.text("sandboxWaiting"),
                command_line(asked_args)
            );
            self.push_step(step(&id, "command", &waiting, false));
            self.flush_events();
            if let Some(places) = self.ports.host.command_places() {
                places.settled();
            }
            self.patch_step(&id, "isComplete", |step| step.is_complete = Some(true));
            self.sync_steps();
            if self.ports.cancel.is_aborted() {
                return CANCELLED_RESULT.to_string();
            }
            read = self.command_place();
        }
        if command && self.ports.cancel.is_aborted() {
            return CANCELLED_RESULT.to_string();
        }
        // Without an answer a command never runs on this computer on a guess: only a turn that began with the
        // sandbox keeps it, and any other is asked about one command at a time, or refused with nobody to ask.
        let guessed = read.is_err() && self.command_sandbox != Some(CommandSandbox::Vm);
        if guessed && !self.ports.host.can_ask() {
            return format!(
                "TOOL RESULT ({asked_name}): The app did not say where commands run, so the command was not run."
            );
        }
        let place = read.unwrap_or(self.command_sandbox);
        if command && place.is_none() && self.no_sandbox {
            return "TOOL RESULT (run_command): Commands cannot run here.".to_string();
        }
        let no_sandbox = command
            && matches!(
                place,
                Some(
                    CommandSandbox::NotSetUp | CommandSandbox::Failed | CommandSandbox::Unavailable
                )
            );
        let host_place = if self.mode == PermissionMode::Auto || !command {
            None
        } else if no_sandbox || place == Some(CommandSandbox::Mac) {
            place
        } else {
            None
        };
        // A direct request to leave a sandbox that is not ready gets the same per-command card.
        // A turn that started in YOLO runs its commands on this computer, so in a stricter mode each one is asked about.
        let left_yolo =
            command && self.start_mode == PermissionMode::Auto && self.mode != PermissionMode::Auto;
        let host_fallback = guessed
            || left_yolo
            || host_place.is_some()
            || (self.mode != PermissionMode::Auto
                && asked_name == REQUEST_OUTSIDE_SANDBOX
                && place != Some(CommandSandbox::Vm));
        let rerouted;
        let (name, args) = if no_sandbox && asked_name == RUN_COMMAND {
            let mut args = asked_args.clone();
            if let Some(fields) = args.as_object_mut() {
                fields.insert(
                    "reason".into(),
                    json!("The sandbox VM is not available on this computer."),
                );
            }
            rerouted = args;
            (REQUEST_OUTSIDE_SANDBOX, &rerouted)
        } else {
            (asked_name, asked_args)
        };
        self.count_call(name);
        let mut checked = self.check_permission(name, args, place, host_fallback);
        // With no answer the sandbox may have gone since the turn began, so the card offers this one command only.
        if read.is_err() {
            checked.remembered.clear();
        }
        let call = PlacedCall {
            asked_name,
            asked_args,
            name,
            args,
            place,
            host_place,
            host_fallback,
            left_yolo,
        };
        self.settle(&call, checked)
    }

    /// A call is counted once it starts; a call a stop held back never does.
    fn count_call(&mut self, name: &str) {
        *self.tool_calls.entry(name.to_string()).or_insert(0) += 1;
    }

    /// The verdict on a call, and what an approval would show and remember.
    fn check_permission(
        &mut self,
        name: &str,
        args: &Value,
        place: Option<CommandSandbox>,
        host_fallback: bool,
    ) -> Checked {
        let mut annotations = self.ports.tools.annotations(name);
        // A Mac has no sandbox: run_command runs on the computer there, so it asks like any outside command.
        annotations.outside_sandbox |= place == Some(CommandSandbox::Mac) && name == RUN_COMMAND;
        // The target comes only from arguments the tool declares, so a stray `path` or `command` cannot stand in for it.
        // A command tool runs `command`, so that alone is judged; a `path` beside it must not stand in for it.
        let declared = declared_args(&self.prepared.definitions, name, args);
        // Typing into a task is a command in all but name: the text itself is judged and shown.
        let typing = name == TASK_INPUT;
        let target = if typing {
            input_for(args).map(|text| text.strip_suffix('\r').unwrap_or(&text).to_string())
        } else if annotations.executes {
            let command = declared
                .get("command")
                .filter(|command| command.is_string());
            target_from_args(&json!({ "command": command }))
        } else {
            target_from_args(&declared)
        };
        // The line is read in the shell that runs it: bash in the sandbox unless the call names one. run_as_admin has the
        // system's own, which is not known here.
        let named = args.get("shell").and_then(|value| value.as_str());
        let sandboxed = !annotations.outside_sandbox && self.mode != PermissionMode::Auto;
        let shell = if typing || name == RUN_AS_ADMIN {
            None
        } else {
            named.or(sandboxed.then_some("bash"))
        };
        let is_command = typing || (annotations.executes && declared.get("command").is_some());
        let paths = if is_command {
            Vec::new()
        } else if annotations.server_hints {
            paths_sent(&self.ports.tools.sent_args(name, args))
        } else {
            paths_from_args(args)
        };
        let mut paths = match &self.project_root {
            // Without a path the whole project is compared.
            Some(root) if name == "git_diff" && paths.is_empty() => {
                vec![root.to_string_lossy().into_owned()]
            }
            Some(root) => paths
                .into_iter()
                .flat_map(|path| in_folder(root, path))
                .collect(),
            None => paths,
        };
        if !annotations.executes
            && !annotations.read_only
            && let Some(root) = &self.project_root
        {
            let mut named: Vec<&str> = paths.iter().map(String::as_str).collect();
            // A path found in a connected call does not stand in for what the call is about.
            if named.is_empty() || annotations.server_hints {
                named.extend(target.as_deref());
            }
            annotations.outside_sandbox |= named.iter().any(|path| !within(root, path));
        }
        let values = |effect: &str| -> Vec<String> {
            self.rules
                .iter()
                .filter(|rule| rule.effect == effect && rule.kind == "path")
                .map(|rule| rule.value.clone())
                .collect()
        };
        let (blocked, allowed) = (values("deny"), values("allow"));
        let led = if allowed.is_empty() || annotations.executes {
            Vec::new()
        } else {
            led_out(&paths, &allowed)
        };
        if !blocked.is_empty() && !paths.is_empty() {
            let root = self
                .project_root
                .as_ref()
                .map(|root| root.to_string_lossy());
            paths.extend(blocked_aliases(&paths, &blocked, root.as_deref()).concat());
        }
        paths.extend(led);
        // A path deep in the arguments, or under a name that only reads like one, may only refuse a call: "Always allow" for
        // its folder says nothing about the target.
        if annotations.server_hints
            && !paths.is_empty()
            && paths_from_args(&declared).is_empty()
            && let Some(target) = &target
        {
            paths.push(target.clone());
        }
        let mut in_command = CommandPaths::default();
        if let (true, Some(command)) = (is_command && !blocked.is_empty(), &target) {
            let root = self
                .project_root
                .as_ref()
                .map(|root| root.to_string_lossy().into_owned())
                // Where the whole project is blocked, a word such as "npm" names nothing in it.
                .filter(|root| !blocked.iter().any(|rule| path_covers(rule, root)));
            // A command starts in the folder the last one ended in.
            let last = self
                .ports
                .tools
                .command_folder()
                .map(|folder| folder.to_string_lossy().into_owned())
                .filter(|_| root.is_some());
            in_command = paths_in_command(command, root.as_deref(), last.as_deref(), typing);
            if root.is_none() {
                // Where the whole project is blocked, the sandbox still has its own path to it.
                let project = self
                    .project_root
                    .as_ref()
                    .map(|root| root.to_string_lossy());
                for names in [&mut in_command.named, &mut in_command.removed] {
                    *names = std::mem::take(names)
                        .into_iter()
                        .flat_map(|path| outside_sandbox(path, project.as_deref()))
                        .collect();
                }
            }
            in_command = on_disk_in_command(&in_command, &blocked, root.as_deref());
        }
        // Control characters can rewrite the line before it runs, so no saved rule covers a text that holds one.
        let rewrites = target
            .as_deref()
            .is_some_and(|text| text.contains(|c: char| c.is_ascii_control()));
        let typing_here = typing
            && self.mode != PermissionMode::Auto
            && (rewrites || self.command_sandbox != Some(CommandSandbox::Vm));
        // A host whose every command is asked about, as an editor's outside its sandbox.
        let host_fallback =
            host_fallback || typing_here || (self.host_commands && annotations.executes);
        let verdict = decide(&PermissionQuery {
            mode: self.mode,
            tool: name,
            annotations,
            target: target.as_deref(),
            grants: &self.grants,
            shell,
            rules: &self.rules,
            paths: &paths,
            named: &in_command,
            host_fallback,
            rater: self.rater.as_ref().map(|shared| &*shared.0),
        });
        // A command on this computer is agreed to one at a time, so no answer leaves a grant behind.
        let remembered = if typing || host_fallback {
            Vec::new()
        } else {
            grants_for(name, target.as_deref(), annotations, shell)
        };
        Checked {
            verdict,
            target,
            kind: annotations.executes.then_some("command"),
            remembered,
        }
    }

    /// Runs, refuses or asks about a checked call.
    fn settle(&mut self, call: &PlacedCall<'_>, checked: Checked) -> String {
        let name = call.name;
        let Checked {
            verdict,
            target,
            kind,
            remembered,
        } = checked;
        match verdict.decision {
            Decision::Allow => match self.ports.tools.destination(name, call.args) {
                Err(result) => result,
                // A stop that lands during the lookup keeps the post from going out.
                Ok(Some(_)) if self.ports.cancel.is_aborted() => CANCELLED_RESULT.to_string(),
                Ok(Some(place)) if place.others => {
                    self.ask_then_run(call, target, &asked_every_time(), kind, &[], Some(place))
                }
                Ok(_) => self.run_placed(call),
            },
            Decision::Deny => {
                let id = self.next_id();
                let mut refused = step(&id, "approval", &self.ports.host.text("toolRefused"), true);
                refused.answer = Some("no".into());
                refused.approval = Some(step_approval(
                    &id,
                    name,
                    target.as_deref(),
                    &verdict,
                    kind,
                    None,
                ));
                self.push_step(refused);
                refusal_for(name, &verdict)
            }
            Decision::Ask => self.ask_then_run(call, target, &verdict, kind, &remembered, None),
        }
    }

    fn ask_then_run(
        &mut self,
        call: &PlacedCall<'_>,
        target: Option<String>,
        verdict: &Verdict,
        kind: Option<&'static str>,
        remembered: &[Grant],
        destination: Option<Destination>,
    ) -> String {
        let name = call.name;
        // A command tool the turn was not offered has no schema here, and still needs its command.
        let required = if matches!(name, RUN_COMMAND | REQUEST_OUTSIDE_SANDBOX | RUN_AS_ADMIN) {
            vec!["command"]
        } else {
            required_args(&self.prepared.definitions, name)
        };
        let executes = self.ports.tools.annotations(name).executes;
        if let Some(missing) = missing_target(call.args, &required, executes) {
            return format!("TOOL ERROR ({name}): missing required argument(s): {missing}.");
        }
        // Nobody to ask, or the user has already stopped the turn: the call is refused rather than run unasked.
        if !self.ports.host.can_ask() || self.ports.cancel.is_aborted() {
            tracing::warn!(target: "agent.loop", tool = name, "no one to ask, call refused");
            if self.ports.cancel.is_aborted() {
                return refusal_for(name, verdict);
            }
            return nobody_to_ask(name);
        }
        let destination = match destination {
            Some(found) => Some(found),
            None => match self.ports.tools.destination(name, call.args) {
                Ok(destination) => destination,
                Err(result) => return result,
            },
        };
        // No answer covers a later post to somebody else's place, so none is remembered or offered as lasting.
        let others = destination.as_ref().is_some_and(|place| place.others);
        let (verdict, remembered) = if others {
            (&asked_every_time(), &[][..])
        } else {
            (verdict, remembered)
        };
        let destination = destination.map(|place| place.target);
        if self.ports.cancel.is_aborted() {
            return refusal_for(name, verdict);
        }

        let id = self.next_id();
        let allows: Vec<String> = remembered
            .iter()
            .map(|grant| grant.target.clone().unwrap_or_default())
            .collect();
        let mut pending = step(
            &id,
            "approval",
            &self.ports.host.text("approvalNeeded"),
            false,
        );
        let mut approval = step_approval(
            &id,
            name,
            destination.as_deref().or(target.as_deref()),
            verdict,
            kind,
            (kind.is_some() || others).then(|| allows.clone()),
        );
        // Why a command would run on this computer, so the card offers that one command and the setup instead.
        if let Some(place) = call.host_place {
            approval.extra.insert("sandbox".into(), json!(place));
            if call.asked_name == RUN_COMMAND {
                approval.extra.insert("rerouted".into(), json!(true));
            }
        } else if call.left_yolo {
            approval.extra.insert("outside".into(), json!(true));
        }
        if let Some(change) = self.ports.tools.file_change(name, call.args) {
            approval.extra.insert("change".into(), change);
        } else if name != TASK_INPUT && (kind.is_none() || target.is_none()) {
            // A command line says it all. A commit counts as a command too, and has only its arguments to show.
            if let Some(given) = given_beside(call.args, target.as_deref()) {
                approval.extra.insert("given".into(), json!(given));
            }
        }
        pending.approval = Some(approval);
        self.push_step(pending);
        // The card has to be on screen before the answer is awaited.
        self.flush_events();

        let request = ApprovalRequest {
            id: id.clone(),
            tool: name.to_string(),
            target: target.clone(),
            destination,
            reason: verdict.reason.clone(),
        };
        let Some(answer) = self.ports.host.request_approval(&request) else {
            tracing::warn!(target: "agent.loop", tool = name, "approval unavailable, call refused");
            return nobody_to_ask(name);
        };
        self.patch_step(&id, "answer,isComplete,approval", |step| {
            step.answer = Some(answer.as_str().into());
            step.is_complete = Some(true);
            // The edit's own step keeps what changed, so the chat does not store it twice.
            if let Some(approval) = step.approval.as_mut() {
                approval.extra.remove("change");
                approval.extra.remove("given");
            }
        });
        self.sync_steps();

        // A stop that lands while the user is deciding wins over a late "yes".
        if answer == ApprovalAnswer::No || self.ports.cancel.is_aborted() {
            tracing::info!(target: "agent.loop", tool = name, "tool call declined by user");
            return denied_by_user(name);
        }
        // The card's setup button: the command runs in the sandbox once it is ready, else the card asks again.
        if answer == ApprovalAnswer::Sandbox {
            if let Some(places) = self.ports.host.command_places() {
                places.set_up();
            }
            if self.ports.cancel.is_aborted() {
                return CANCELLED_RESULT.to_string();
            }
            let ready = match self.ports.host.command_places() {
                Some(places) => places.place(),
                None => Ok(call.place),
            };
            if ready != Ok(Some(CommandSandbox::Vm)) {
                return self.run_checked(call.asked_name, call.asked_args);
            }
            return self.execute(RUN_COMMAND, call.asked_args);
        }
        // "once" leaves nothing behind: the next call of the same tool asks again.
        if matches!(answer, ApprovalAnswer::Task | ApprovalAnswer::Workspace) {
            for grant in remembered {
                self.grants = add_grant(&self.grants, grant.clone());
            }
        }
        // What a child is granted stays in the child: the parent still asks, and the workspace keeps nothing.
        if answer == ApprovalAnswer::Workspace && self.subagent.depth == 0 {
            for grant in remembered {
                self.ports.host.on_grant(grant);
            }
        }
        if call.host_fallback {
            // A command meant for the sandbox runs there if it became ready while the card waited.
            let ready = call.asked_name == RUN_COMMAND
                && self.command_place() == Ok(Some(CommandSandbox::Vm));
            if self.ports.cancel.is_aborted() {
                return CANCELLED_RESULT.to_string();
            }
            if ready {
                return self.execute(RUN_COMMAND, call.asked_args);
            }
        }
        self.run_placed(call)
    }

    /// `available` in commands.ts, checked where `runTool` checks it: a request to leave the sandbox is there while the
    /// sandbox this call found is ready or not read yet, and run_as_admin when the turn offers it. The one command a
    /// card asked about without a sandbox runs either way.
    fn run_placed(&mut self, call: &PlacedCall<'_>) -> String {
        let enabled = call.host_fallback
            || match call.name {
                REQUEST_OUTSIDE_SANDBOX => matches!(call.place, Some(CommandSandbox::Vm) | None),
                RUN_AS_ADMIN => self
                    .prepared
                    .definitions
                    .iter()
                    .any(|definition| definition.function.name == RUN_AS_ADMIN),
                _ => true,
            };
        if !enabled {
            return format!(
                "TOOL RESULT ({}): This tool is not enabled right now.",
                call.name
            );
        }
        self.execute(call.name, call.args)
    }

    /// Runs a tool the turn is allowed to run, takes any plan it wrote, then runs the PostToolUse hooks.
    fn execute(&mut self, name: &str, args: &Value) -> String {
        let output = self.run_allowed(name, args);
        self.post_tool_hook(name, args, output)
    }

    fn run_allowed(&mut self, name: &str, args: &Value) -> String {
        // Stop pressed while the call was being checked: it has not started, so it never does.
        if self.ports.cancel.is_aborted() {
            return CANCELLED_RESULT.to_string();
        }
        if name == RUN_SUBAGENT {
            return self.run_subagents(&[args]).remove(0);
        }
        if name == UPDATE_PLAN {
            return self.run_update_plan(args);
        }
        let output = self.with_tools(|tools, ctx| tools.run(name, args, ctx));
        match &self.project_root {
            Some(root) if matches!(name, "code_search" | "repo_map") => {
                without_blocked_files(output, &self.rules, |path, blocked| {
                    let mut names = in_folder(root, path.to_owned());
                    let root = root.to_string_lossy();
                    names.extend(blocked_aliases(&names, blocked, Some(&root)).concat());
                    names
                })
            }
            _ => output,
        }
    }

    /// A plan is first held against the user's changes, which it may be too old to know.
    fn run_update_plan(&mut self, args: &Value) -> String {
        let live = self.ports.host.get_plan();
        let steps = args["steps"].as_str().unwrap_or_default();
        match settle_plan(steps, self.last_seen_plan.as_deref(), live.as_deref()) {
            SettledPlan::Refused(answer) => answer,
            SettledPlan::Taken { steps: _, note } if note.is_empty() => {
                self.with_tools(|tools, ctx| tools.run(UPDATE_PLAN, args, ctx))
            }
            SettledPlan::Taken { steps, note } => {
                let mut args = args.clone();
                args["steps"] = steps.into();
                self.with_tools(|tools, ctx| tools.run(UPDATE_PLAN, &args, ctx)) + &note
            }
        }
    }

    /// Runs `work` over the turn's tools. The rows they push reach the screen when a tool shows them and get the times
    /// the web loop gives them; their pictures and any plan they wrote are taken afterwards.
    fn with_tools<R>(
        &mut self,
        work: impl FnOnce(&mut dyn ToolRuntime, &mut ToolContext<'_>) -> R,
    ) -> R {
        let room = MAX_TURN_IMAGES.saturating_sub(self.tool_images.len());
        let clock = self.ports.clock;
        let mut timing = ToolSteps::new(&self.steps, clock.wall_ms());
        let mut shown = Shown {
            timing: &mut timing,
            live_ids: &mut self.live_ids,
            events: &mut self.events,
            observer: &mut *self.ports.observer,
            clock,
        };
        let mut show = |steps: &mut Vec<SearchStep>| shown.show(steps);
        let mut ctx = ToolContext {
            steps: &mut self.steps,
            ids: &mut *self.ports.ids,
            cancel: self.ports.cancel,
            plan: None,
            images: Vec::with_capacity(room),
            show: Some(&mut show),
        };
        let output = work(&mut *self.ports.tools, &mut ctx);
        let images = std::mem::take(&mut ctx.images);
        let plan = ctx.plan.take();
        self.take_plan(plan);
        timing.settle(&mut self.steps, &mut self.live_ids, None, clock.wall_ms());
        self.sync_steps();
        self.tool_images.extend(images.into_iter().take(room));
        output
    }

    /// `spawnChild`: children with a fresh context run on the host while their cards show their progress. The parent
    /// reads only each one's summary, in the order asked; their tool calls and spend count as this turn's.
    fn run_subagents(&mut self, calls: &[&Value]) -> Vec<String> {
        let mut results = vec![String::new(); calls.len()];
        let spent = ParentSpend::new(self.metrics.clone());
        let mut specs = Vec::new();
        let mut cards = Vec::new();
        for (call, args) in calls.iter().enumerate() {
            match self.queue_child(args, &spent) {
                Ok((spec, state)) => {
                    cards.push(ChildCard {
                        call,
                        step_id: spec.step_id.clone(),
                        model: spec.model.clone(),
                        state,
                        ended: false,
                    });
                    specs.push(spec);
                }
                Err(refusal) => results[call] = refusal,
            }
        }
        if !specs.is_empty()
            && let Some(host) = self.ports.subagents.take()
        {
            host.run(specs, &mut |child, update| {
                self.update_child(&mut cards[child], update, &mut results);
            });
            self.ports.subagents = Some(host);
        }
        for card in cards.iter_mut().filter(|card| !card.ended) {
            let broken = SubagentUpdate::Ended(Box::new(ChildRunResult::broken()));
            self.update_child(card, broken, &mut results);
        }
        results
    }

    /// Checks one `run_subagent` call and shows its queued card. The error is what the model reads.
    fn queue_child(
        &mut self,
        args: &Value,
        spent: &ParentSpend,
    ) -> Result<(ChildRunSpec, SubagentStepState), String> {
        let hosted = self.ports.subagents.is_some().then_some(());
        let (mut request, ()) = read_spawn(args, &self.subagent, hosted)?;
        let plan_mode = self.mode == PermissionMode::Plan;
        if plan_mode {
            request.allow_edits = false;
            request.worktree = false;
        }
        let budget = &mut *self.ports.host;
        let (groups, model) = admit_child(
            &request,
            &self.subagent,
            plan_mode,
            &self.model,
            &mut self.subagents_started,
            &mut |model| budget.check_budget(model),
        )
        .map_err(|summary| tool_result(SubagentStatus::Failed, 0, &summary))?;
        // The step appears at once as queued, so the user sees a waiting child and can stop it.
        self.refresh_mode();
        let step_id = self.next_id();
        let state = SubagentStepState {
            task: request.task.clone(),
            label: request.label.clone(),
            read_only: !request.allow_edits,
            ..SubagentStepState::default()
        };
        let mut card = step(&step_id, "subagent", &request.label, false);
        card.set_subagent(&state);
        self.push_step(card);
        self.flush_events();
        let spec = ChildRunSpec {
            step_id,
            task: request.task,
            label: request.label,
            groups,
            read_only: !request.allow_edits,
            read_only_tools: !request.allow_edits,
            slots: subagent_slots(is_remote(&model), self.subagent.settings.concurrency),
            loop_limit: if model == self.model {
                self.base_limit
                    .map_or(MAX_SUBAGENT_LOOPS, |limit| limit.min(MAX_SUBAGENT_LOOPS))
            } else {
                MAX_SUBAGENT_LOOPS
            },
            parent_model: self.model.clone(),
            model,
            permission: Permission {
                mode: self.mode,
                grants: self.grants.clone(),
                rules: self.rules.clone(),
                host_commands: self.host_commands,
                rater: self.rater.clone(),
            },
            cancel: self.ports.cancel.child(),
            parent_spent: spent.clone(),
            worktree: request.worktree,
        };
        Ok((spec, state))
    }

    /// Shows one child's progress, and once it ends counts what it did as this turn's.
    fn update_child(
        &mut self,
        card: &mut ChildCard,
        update: SubagentUpdate,
        results: &mut [String],
    ) {
        let ended = match update {
            SubagentUpdate::Started => {
                card.state.status = SubagentStatus::Running;
                return self.show_subagent(&card.step_id, &card.state, false);
            }
            SubagentUpdate::Steps(steps) => {
                card.state.steps = steps;
                return self.show_subagent(&card.step_id, &card.state, false);
            }
            SubagentUpdate::Ended(ended) => *ended,
        };
        for (tool, count) in &ended.tool_calls {
            *self.tool_calls.entry(tool.clone()).or_insert(0) += count;
        }
        // Its tokens count toward usage and the budget: in this turn's on the same model, as their own on another.
        for metrics in &ended.metrics {
            if card.model == self.model {
                self.metrics = add_child_metrics(self.metrics.take(), metrics);
            } else {
                self.ports.host.on_child_metrics(metrics);
            }
        }
        results[card.call] = tool_result(ended.status, ended.tool_count, &ended.summary);
        card.ended = true;
        card.state.status = ended.status;
        card.state.tool_count = ended.tool_count;
        card.state.summary = Some(ended.summary);
        card.state.reply = ended.reply;
        card.state.steps = ended.steps;
        self.show_subagent(&card.step_id, &card.state, true);
    }

    /// Puts a child's progress on its card and on screen at once, since the parent does nothing else meanwhile.
    fn show_subagent(&mut self, id: &str, state: &SubagentStepState, complete: bool) {
        self.patch_step(id, "subagent", |entry| {
            entry.set_subagent(state);
            if complete {
                entry.is_complete = Some(true);
            }
        });
        self.sync_steps();
        self.flush_events();
    }

    /// A note typed mid-turn reaches the model at the next request, not after the whole task.
    fn take_steering(&mut self) {
        // Rows the batch interval holds show before a note is taken, and the note shows at once, as on the web loop.
        self.flush_events();
        let notes = self.ports.host.take_steering();
        if notes.is_empty() {
            return;
        }
        for note in notes {
            let id = self.next_id();
            self.push_step(step(&id, "steer", &note, true));
            self.wire.push(WireMessage::text("user", note));
        }
        self.flush_events();
    }

    /// Hands the observer whatever is queued now, for a card that must be on screen before the turn waits.
    fn flush_events(&mut self) {
        let now = self.ports.clock.now_ms();
        if let Some(batch) = self.events.flush(now) {
            self.ports.observer.on_events(&batch);
        }
    }

    /// A plan a tool wrote goes to the host. The model's own update is not the user's edit, so it is remembered as seen.
    fn take_plan(&mut self, plan: Option<Vec<PlanItem>>) {
        if let Some(items) = plan {
            self.last_seen_plan = Some(items.clone());
            self.ports.host.on_plan(&items);
        }
    }

    /// Sends the pictures tools queued in this pass after their results, the way the Windows loop does.
    fn flush_tool_images(&mut self) {
        if self.tool_images.is_empty() {
            return;
        }
        let images = std::mem::take(&mut self.tool_images);
        self.wire.push(WireMessage {
            role: "user".into(),
            content: TOOL_IMAGES_TEXT.into(),
            images,
            ..WireMessage::default()
        });
    }

    /// One repair per turn for a malformed call, asked again with a schema so the sampler can only produce a valid
    /// call. A provider's model is never repaired: a repair would send the whole turn again.
    fn repair_call(&mut self, broken: &str) -> RepairedCall {
        if self.repairs_left == 0 || self.remote {
            return RepairedCall::default();
        }
        self.repairs_left -= 1;

        let mut messages = scope_to_target(&self.wire, &self.model);
        messages.push(WireMessage::text("user", repair_prompt(broken)));
        let request = RepairRequest {
            model: self.model.clone(),
            schema: repair_schema(&self.prepared.definitions),
            messages,
        };
        match self.ports.model.repair(request) {
            Some(text) => read_repair(&text),
            None => RepairedCall::default(),
        }
    }

    /// The text as the user sees it: tool syntax and reasoning removed, a runaway loop cut. A continued reply keeps
    /// its leading space, which is the only thing keeping the joined words apart.
    fn clean_text(&mut self, raw: &str, streaming: bool) -> String {
        let looped = find_repetition(raw);
        let trimmed = strip_work_recap(looped.as_ref().map_or(raw, |found| &found.trimmed_text));
        let cleaned = if !self.prepared.clean_stream {
            self.parser.strip(&trimmed, self.thought_apart)
        } else if self.thought_apart {
            trim_js(&trimmed).to_string()
        } else {
            trim_js(&strip_thought(&trimmed)).to_string()
        };
        let tools = &mut self.ports.tools;
        let checked = tools.check_marks(&cleaned, streaming, &mut self.steps);
        let cleaned = checked.unwrap_or(cleaned);
        if cleaned.is_empty() || !self.is_continuation {
            return cleaned;
        }
        if raw.chars().next().is_some_and(is_js_space) {
            format!(" {cleaned}")
        } else {
            cleaned
        }
    }

    fn tool_chars(&self) -> i64 {
        self.prepared.tool_chars
    }

    fn tool_names(&self) -> Vec<&str> {
        self.prepared
            .definitions
            .iter()
            .map(|definition| definition.function.name.as_str())
            .collect()
    }

    /// `maybeCatchUpOnPlan`: the first pass tells the model the plan it has; later passes tell it only the user's edits.
    fn catch_up_on_plan(&mut self) {
        let Some(live) = self.ports.host.get_plan() else {
            return;
        };
        let seen = self.last_seen_plan.clone();
        if same_plan(seen.as_deref().unwrap_or_default(), &live) {
            return;
        }
        let text = match seen {
            None => describe_plan(&live),
            Some(_) => describe_edit(&live),
        };
        self.wire.push(WireMessage::text("user", text));
        self.last_seen_plan = Some(live);
    }

    fn show_retry(&mut self, pass: &mut Pass, retry: Retry) {
        let until = self.ports.clock.wall_ms() + retry.retry_after_ms;
        let info = json!({"attempt": retry.attempt, "of": retry.of, "until": until});
        // What the wait was for is gone.
        self.end_wait(pass);
        match pass.retry_step_id.clone() {
            Some(id) => {
                self.patch_step(&id, "retry", |step| {
                    step.extra.insert("retry".into(), info.clone());
                });
            }
            None => {
                let id = self.next_id();
                let mut waiting = step(&id, "loading", "", false);
                waiting.extra.insert("retry".into(), info);
                pass.retry_step_id = Some(id);
                self.push_step(waiting);
            }
        }
        self.sync_steps();
        self.flush_events();
    }

    /// The user fixed the window to a number of tokens, so the engine loads exactly that.
    fn window_is_fixed(&self) -> bool {
        matches!(self.fixed_context, Some(FixedContext::Tokens(_)))
    }

    /// The model is loaded, so the wait is no longer a load: the request waits for the engine to take it.
    fn show_loaded(&mut self, pass: &Pass) {
        let Some(id) = pass.wait_step_id.clone() else {
            return;
        };
        self.patch_step(&id, "loaded", |step| {
            step.extra.insert("loaded".into(), json!(true));
        });
        self.sync_steps();
        self.flush_events();
    }

    /// The engine reads the prompt: the load's row goes on to say so, or a row of its own does.
    fn show_prompt(&mut self, pass: &mut Pass, progress: PromptProgress) {
        let info = json!(progress);
        self.end_retry(pass);
        match pass.wait_step_id.clone() {
            Some(id) => self.patch_step(&id, "prompt", |step| {
                step.extra.insert("prompt".into(), info.clone());
            }),
            None => {
                let id = self.next_id();
                let content = self.ports.host.text("readingPrompt");
                let mut reading = step(&id, "loading", &content, false);
                reading.extra.insert("prompt".into(), info);
                pass.wait_step_id = Some(id);
                self.push_step(reading);
            }
        }
        self.sync_steps();
        self.flush_events();
    }

    /// Ends the load and retry waits, which last only until the first real output.
    fn done_loading(&mut self, pass: &mut Pass) {
        self.end_retry(pass);
        self.end_wait(pass);
    }

    fn end_retry(&mut self, pass: &mut Pass) {
        if let Some(id) = pass.retry_step_id.take() {
            self.drop_step(&id);
            self.sync_steps();
        }
    }

    fn end_wait(&mut self, pass: &mut Pass) {
        if let Some(id) = pass.wait_step_id.take() {
            self.drop_step(&id);
            self.sync_steps();
        }
    }

    fn finish_thinking_step(&mut self, pass: &Pass) {
        let Some(index) = self
            .steps
            .iter()
            .position(|entry| entry.id.as_deref() == Some(pass.think_step_id.as_str()))
        else {
            return;
        };
        if trim_js(&pass.current_thought).is_empty() {
            if pass.hidden_tokens == 0 {
                self.steps.remove(index);
                return;
            }
            let entry = &mut self.steps[index];
            entry
                .extra
                .insert("hiddenTokens".into(), json!(pass.hidden_tokens));
            entry.is_complete = Some(true);
            return;
        }
        let entry = &mut self.steps[index];
        entry.content = Some(pass.current_thought.clone());
        entry.is_complete = Some(true);
        entry.extra.insert(
            "thoughtTime".into(),
            json!(pass.thought_time.unwrap_or(0.0)),
        );
    }

    fn patch_thinking(&mut self, pass: &Pass, thought_time: Option<f64>) {
        self.patch_step(&pass.think_step_id, "content,thoughtTime", |step| {
            step.content = Some(pass.current_thought.clone());
            if let Some(time) = thought_time {
                step.extra.insert("thoughtTime".into(), json!(time));
            }
        });
    }

    fn drop_file_step(&mut self, pass: &mut Pass) {
        if let Some(id) = pass.file_step_id.take() {
            self.drop_step(&id);
            self.sync_steps();
        }
    }

    fn show_text(&mut self, pass: &mut Pass, value: &str) {
        if trim_js(value).is_empty() {
            return;
        }
        match pass.text_step_id.clone() {
            None => {
                let id = self.next_id();
                pass.text_step_id = Some(id.clone());
                self.push_step(step(&id, "text", value, false));
            }
            Some(id) => {
                self.patch_step(&id, "content", |step| {
                    step.content = Some(value.to_string())
                });
            }
        }
    }

    /// Marks any step still running as done, and drops the loading ones, which can no longer finish.
    fn finish_incomplete_steps(&mut self) {
        let mut changed = self.drop_live();
        let mut index = self.steps.len();
        while index > 0 {
            index -= 1;
            if self.steps[index].is_complete == Some(true) {
                continue;
            }
            if self.steps[index].kind == "loading" {
                self.steps.remove(index);
            } else {
                self.steps[index].is_complete = Some(true);
            }
            changed = true;
        }
        if changed {
            self.sync_steps();
        }
    }

    fn emit_live(&mut self, pass_chunks: u64, pass_started: Option<f64>, exact: bool) {
        let now = self.ports.clock.now_ms();
        if !exact
            && let Some(last) = self.live_at
            && now - last < LIVE_INTERVAL_MS
        {
            return;
        }
        self.live_at = Some(now);

        let streamed = pass_chunks as f64 * self.tokens_per_chunk;
        if let Some(started) = pass_started
            && pass_chunks > 1
            && now > started
        {
            self.live_rate = streamed / ((now - started) / 1000.0);
        }

        let wire_chars = estimate_chars(&self.wire, self.prepared.tool_chars);
        let unchanged =
            matches!(self.checkpoint, Some(known) if pass_chunks == 0 && wire_chars == known.chars);
        let ratio = self.wire_ratio;
        let known_tokens = match self.checkpoint {
            Some(known) => known.tokens + (wire_chars - known.chars).max(0) as f64 / ratio,
            None => wire_chars as f64 / ratio,
        };
        let has_checkpoint = self.checkpoint.is_some();
        let from_model = (exact || unchanged) && has_checkpoint;
        let context_tokens = match self.checkpoint {
            Some(known) if from_model => known.tokens,
            _ => known_tokens + streamed,
        };
        let live = LiveTurn {
            response_tokens: (self.finished_tokens + streamed).round(),
            tokens_per_second: self.live_rate,
            context_tokens: context_tokens.round(),
            context_exact: from_model,
            context_window: self.num_ctx as f64,
            parts: Some(self.prepared.prompt_parts.clone()),
        };
        self.emit(TurnEvent::Live(live));
    }

    // -- steps and the observer --------------------------------------------------------------------------------

    fn next_id(&mut self) -> String {
        self.ports.ids.next_id()
    }

    fn push_step(&mut self, mut step: SearchStep) {
        replace_live(&mut self.steps, &mut self.live_ids, &step.kind);
        if !step.extra.contains_key(STARTED_AT) {
            step.extra
                .insert(STARTED_AT.into(), json!(self.ports.clock.wall_ms()));
        }
        self.steps.push(step);
        self.sync_steps();
    }

    /// Removes every live call row. True when there was one.
    fn drop_live(&mut self) -> bool {
        drop_live(&mut self.steps, &mut self.live_ids)
    }

    /// Shows the calls the model is still writing as rows with their arguments so far. Display only.
    fn show_live_calls(&mut self, pass: &mut Pass, calls: &[crate::agent_loop::StreamingCall]) {
        for (index, call) in calls.iter().enumerate() {
            if call.name == FILE_TOOL {
                continue;
            }
            if pass.live_calls.len() <= index {
                pass.live_calls.resize_with(index + 1, || None);
            }
            let known = pass.live_calls[index]
                .as_ref()
                .map(|(id, _)| id.clone())
                .filter(|id| self.live_ids.contains(id));
            let (id, mut scanner) = match (known, pass.live_calls[index].take()) {
                (Some(_), Some(entry)) => entry,
                (_, previous) => {
                    // A step pushed meanwhile (prose) cleared the rows; the row comes back with the next chunk.
                    let scanner =
                        previous.map_or_else(PartialArgsScanner::new, |(_, scanner)| scanner);
                    let id = self.next_id();
                    self.live_ids.push(id.clone());
                    let think = pass.think_step_id.clone();
                    self.patch_step(&think, "isComplete", |step| step.is_complete = Some(true));
                    self.steps.push(step(&id, "tool_call", "", false));
                    self.sync_steps();
                    (id, scanner)
                }
            };
            let parsed = (!call.args_string.is_empty()).then(|| scanner.update(&call.args_string));
            let name = call.name.clone();
            self.patch_step(&id, "tool,liveArgs", |entry| {
                if !name.is_empty() {
                    entry.extra.insert("tool".into(), json!(name));
                }
                if let Some(parsed) = &parsed {
                    entry
                        .extra
                        .insert("liveArgs".into(), live_args_json(parsed));
                }
            });
            self.sync_steps();
            pass.live_calls[index] = Some((id, scanner));
        }
    }

    fn drop_step(&mut self, id: &str) {
        if let Some(index) = self
            .steps
            .iter()
            .position(|entry| entry.id.as_deref() == Some(id))
        {
            self.steps.remove(index);
        }
    }

    /// Settles a step by id. `fields` names what the patch sets, for the log, as the reference logs the keys it patches.
    fn patch_step(&mut self, id: &str, fields: &str, patch: impl FnOnce(&mut SearchStep)) {
        let clock = self.ports.clock;
        match self
            .steps
            .iter_mut()
            .find(|entry| entry.id.as_deref() == Some(id))
        {
            Some(entry) => {
                let running = entry.is_complete != Some(true);
                patch(entry);
                // The verbose view shows how long each step took.
                if running && entry.is_complete == Some(true) {
                    stamp_took(entry, clock.wall_ms());
                }
            }
            None if !self.patch_miss_logged => {
                // Logged once per turn, as the reference logs it once per app.
                self.patch_miss_logged = true;
                warn!(target: "agent.loop", step_id = id, fields, "step patch target missing");
            }
            None => {}
        }
    }

    /// Queues one event for the observer, delivering a batch once the interval has passed.
    fn emit(&mut self, event: TurnEvent) {
        let now = self.ports.clock.now_ms();
        if let Some(batch) = self.events.push(event, now) {
            self.ports.observer.on_events(&batch);
        }
    }

    fn sync_steps(&mut self) {
        self.emit(TurnEvent::Steps(self.steps.clone()));
    }

    fn patch_now(&mut self) {
        let patch = AgentPatch {
            content: self.full_content.clone(),
            text_content: join_continuation(&self.full_text, ""),
            steps: self.steps.clone(),
        };
        self.emit(TurnEvent::Patch(patch));
    }

    fn result(&mut self, exhausted: bool) -> AgentResult {
        AgentResult {
            content: self.full_content.clone(),
            text_content: self.full_text.clone(),
            steps: self.steps.clone(),
            metrics: self.metrics.clone(),
            out_of_context: self.out_of_context,
            loops: self.loop_count,
            exhausted,
            aborted: self.aborted,
            tool_calls: self.tool_calls.clone(),
            ending: None,
            provider_state: self.turn_state.clone(),
            tool_results: keep_tool_results(&self.tool_results),
            out_of_context_info: self.out_of_context_info,
            budget_stop: self.budget_stop.clone(),
        }
    }
}

/// Removes every live call row. True when there was one.
fn drop_live(steps: &mut Vec<SearchStep>, live_ids: &mut Vec<String>) -> bool {
    if live_ids.is_empty() {
        return false;
    }
    let ids = std::mem::take(live_ids);
    steps.retain(|entry| {
        !entry
            .id
            .as_deref()
            .is_some_and(|id| ids.iter().any(|live| live == id))
    });
    true
}

/// A real step of `kind` replaces the oldest live row, so a call never shows two rows. Prose and reasoning clear all.
fn replace_live(steps: &mut Vec<SearchStep>, live_ids: &mut Vec<String>, kind: &str) {
    if CLEARS_ALL_LIVE.contains(&kind) {
        drop_live(steps, live_ids);
    } else if !live_ids.is_empty() {
        let id = live_ids.remove(0);
        steps.retain(|entry| entry.id.as_deref() != Some(id.as_str()));
    }
}

/// `patchStep` in the web loop: a step that completes took the time since it started.
fn stamp_took(step: &mut SearchStep, now: f64) {
    if let Some(started) = step.extra.get(STARTED_AT).and_then(Value::as_f64) {
        step.extra.insert("tookMs".into(), json!(now - started));
    }
}

/// The steps as the loop last saw them while a tool runs. A tool pushes and patches its rows straight into the list, so
/// the loop gives them what `pushStep` and `patchStep` give in the web loop each time it looks.
struct ToolSteps {
    /// Ids from before the tool ran; only newer steps get a start.
    known: HashSet<String>,
    /// Ids last seen incomplete.
    running: HashSet<String>,
    /// Where the steps not yet put in place of live rows begin.
    from: usize,
    started: f64,
}

impl ToolSteps {
    fn new(steps: &[SearchStep], now: f64) -> Self {
        let ids = |done: bool| {
            steps
                .iter()
                .filter(move |step| done || step.is_complete != Some(true))
                .filter_map(|step| step.id.clone())
                .collect()
        };
        Self {
            known: ids(true),
            running: ids(false),
            from: steps.len(),
            started: now,
        }
    }

    /// New steps start at `at`, or when the tool started; a step seen running and now complete took until `now`. Each
    /// new step then replaces a live row, as it would have when pushed.
    fn settle(
        &mut self,
        steps: &mut Vec<SearchStep>,
        live_ids: &mut Vec<String>,
        at: Option<f64>,
        now: f64,
    ) {
        for step in steps.iter_mut() {
            let Some(id) = step.id.clone() else { continue };
            if !self.known.contains(&id) && !step.extra.contains_key(STARTED_AT) {
                step.extra
                    .insert(STARTED_AT.into(), json!(at.unwrap_or(self.started)));
            }
            if step.is_complete != Some(true) {
                self.running.insert(id);
            } else if self.running.remove(&id) {
                stamp_took(step, now);
            }
        }
        let kinds: Vec<String> = steps[self.from.min(steps.len())..]
            .iter()
            .map(|step| step.kind.clone())
            .collect();
        for kind in kinds {
            replace_live(steps, live_ids, &kind);
        }
        self.from = steps.len();
    }
}

/// What a tool's `show_steps` reaches: the turn's live rows and the observer, past the batch interval.
struct Shown<'s> {
    timing: &'s mut ToolSteps,
    live_ids: &'s mut Vec<String>,
    events: &'s mut Batcher,
    observer: &'s mut dyn TurnObserver,
    clock: &'s dyn Clock,
}

impl Shown<'_> {
    /// As a card the turn waits on: settled, synced and handed over at once.
    fn show(&mut self, steps: &mut Vec<SearchStep>) {
        let wall = self.clock.wall_ms();
        self.timing.settle(steps, self.live_ids, Some(wall), wall);
        let now = self.clock.now_ms();
        let due = self.events.push(TurnEvent::Steps(steps.clone()), now);
        if let Some(batch) = due.or_else(|| self.events.flush(now)) {
            self.observer.on_events(&batch);
        }
    }
}

/// A result with the note a failed PreToolUse hook left, if any.
fn with_note(result: String, note: Option<String>) -> String {
    match note {
        Some(note) => result + &note,
        None => result,
    }
}

/// A research result without the run state it ends with; only the newest copy of that is current.
fn without_footer(text: &str) -> &str {
    text.rfind("\n\nRESEARCH: ").map_or(text, |at| &text[..at])
}

/// The last 4 KB of a value, cut on a character boundary, so a long write stays cheap to hand to a host.
fn tail_of(value: &str) -> &str {
    const LIMIT: usize = 4096;
    if value.len() <= LIMIT {
        return value;
    }
    let mut start = value.len() - LIMIT;
    while !value.is_char_boundary(start) {
        start += 1;
    }
    &value[start..]
}

/// The arguments so far as the shape hosts read: pairs, whether the text broke, whether it closed.
fn live_args_json(parsed: &crate::partial_args::PartialArgs) -> Value {
    json!({
        "entries": parsed.entries.iter().map(|entry| json!({
            "key": entry.key,
            "value": tail_of(&entry.value),
            "length": entry.value.len(),
            "kind": if entry.is_string { "string" } else { "json" },
            "open": entry.open,
        })).collect::<Vec<_>>(),
        "invalid": parsed.invalid,
        "complete": parsed.complete,
    })
}

fn step(id: &str, kind: &str, content: &str, complete: bool) -> SearchStep {
    SearchStep {
        id: Some(id.to_string()),
        kind: kind.to_string(),
        content: Some(content.to_string()),
        is_complete: Some(complete),
        ..SearchStep::default()
    }
}

fn step_approval(
    id: &str,
    tool: &str,
    target: Option<&str>,
    verdict: &Verdict,
    kind: Option<&str>,
    allows: Option<Vec<String>>,
) -> StepApproval {
    let extra = json!({
        "id": id,
        "reason": verdict.reason,
        "kind": kind,
        "allows": allows,
    });
    StepApproval {
        tool: tool.to_string(),
        target: target.map(str::to_string),
        extra: extra.as_object().cloned().unwrap_or_default(),
    }
}

fn non_empty(value: Option<&str>) -> bool {
    value.is_some_and(|text| !text.is_empty())
}

/// The first `units` UTF-16 code units, with a surrogate pair cut by the window left out.
// TS quirk: slice keeps a lone high surrogate at the window's end. A Rust string cannot hold one, so a pair
// that straddles the window is cut and the window stops one unit short.
pub(crate) fn prefix_units(text: &str, units: usize) -> &str {
    let mut used = 0;
    let mut end = 0;
    for (index, c) in text.char_indices() {
        let width = c.len_utf16();
        if used + width > units {
            break;
        }
        used += width;
        end = index + c.len_utf8();
    }
    &text[..end]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_long_value_keeps_its_last_4_kb_on_a_character_boundary() {
        let long = "é".repeat(3000);
        let tail = tail_of(&long);
        assert!(tail.len() <= 4096 && tail.len() > 4000);
        assert!(long.ends_with(tail));
        assert_eq!(tail_of("short"), "short");
    }

    #[test]
    fn a_list_item_without_brackets_is_a_todo() {
        let items = parse_plan("- Read it\n2) Fix it");
        assert_eq!(items[0].status, PlanStatus::Todo);
        assert_eq!(items[1].text, "Fix it");
    }

    #[test]
    fn the_second_doing_step_is_put_back_to_todo() {
        let items = parse_plan("[>] One\n[>] Two");
        assert_eq!(items[0].status, PlanStatus::Doing);
        assert_eq!(items[1].status, PlanStatus::Todo);
    }

    #[test]
    fn a_batch_keeps_the_latest_snapshot_of_each_kind() {
        let mut batcher = Batcher::new(BATCH_INTERVAL_MS);
        assert!(batcher.push(TurnEvent::OutOfContext(false), 0.0).is_some());
        assert!(batcher.push(TurnEvent::OutOfContext(true), 4.0).is_none());
        let batch = batcher.flush(5.0).unwrap_or_default();
        assert_eq!(batch, vec![TurnEvent::OutOfContext(true)]);
    }
}
