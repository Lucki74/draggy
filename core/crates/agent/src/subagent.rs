//! `run_subagent`, ported from `app/src/tools/subagent.ts` and `agentLoop.ts`: a child agent whose summary alone reaches
//! the parent. Pure: [`SubagentHost`] and [`ChildTurns`] run it in process under test or on a thread in the app.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, PoisonError};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::agent_loop::{
    AUX_PREFIX, AgentResult, GenerationMetrics, Permission, TurnError, is_aux, is_remote,
    merge_metrics,
};
use crate::compaction::utf16_prefix;
use crate::js::{is_js_space, trim_js, utf16_len, utf16_suffix};
use crate::resume::SearchStep;
use crate::task_manager::{CancelSignal, Message};
use crate::tool_channel::ToolDefinition;

mod slots;

pub use slots::{CancelOutcome, SlotScheduler, SlotWaiter, SubagentInbox};

/// The tool's name, as the model calls it and the shared spec in `shared/tools/agent.json` declares it.
pub const RUN_SUBAGENT: &str = "run_subagent";
/// The most passes one child turn may make; a parent turn runs until it ends or is stopped.
pub const MAX_SUBAGENT_LOOPS: usize = 75;
/// How much of a child's answer the parent reads, in UTF-16 units.
pub const MAX_SUMMARY_UNITS: usize = 4000;
/// Same cut as the live shell output display, so a finished child keeps no more than a live one showed.
pub const NESTED_OUTPUT_UNITS: usize = 20_000;
/// Groups a child may be given. Never agent (no nesting), plan, ask, browser or image.
pub const SUBAGENT_GROUPS: [&str; 7] = [
    "files", "git", "shell", "library", "skill", "web", "external",
];
pub const DEFAULT_GROUPS: [&str; 1] = ["files"];

const SUMMARY_CUT: &str = "\n[summary cut]";
const STOPPED: &str = "The subagent was stopped.";
const LABEL_UNITS: usize = 60;
/// The group `run_subagent` belongs to, which an `allowed_groups` list has to name.
const AGENT_GROUP: &str = "agent";

/// Where a child run stands, as its card shows it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SubagentStatus {
    #[default]
    Queued,
    Running,
    Done,
    Stopped,
    Failed,
}

impl SubagentStatus {
    pub fn name(self) -> &'static str {
        match self {
            Self::Queued => "queued",
            Self::Running => "running",
            Self::Done => "done",
            Self::Stopped => "stopped",
            Self::Failed => "failed",
        }
    }
}

/// What a `subagent` step carries: the child's task, status, nested steps and, once it ends, its summary.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SubagentStepState {
    pub task: String,
    pub label: String,
    pub status: SubagentStatus,
    pub read_only: bool,
    pub tool_count: usize,
    pub steps: Vec<SearchStep>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub summary: Option<String>,
    /// The child's whole answer, kept only when the summary the parent got had to cut it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reply: Option<String>,
}

/// Which model a child runs, as the model asks for it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SubagentTier {
    Weak,
    Medium,
    Strong,
}

pub const SUBAGENT_TIERS: [SubagentTier; 3] = [
    SubagentTier::Weak,
    SubagentTier::Medium,
    SubagentTier::Strong,
];

impl SubagentTier {
    pub fn name(self) -> &'static str {
        match self {
            Self::Weak => "weak",
            Self::Medium => "medium",
            Self::Strong => "strong",
        }
    }
}

/// The model each tier runs. Blank or unset runs the parent's model.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct TierModels {
    pub weak: Option<String>,
    pub medium: Option<String>,
    pub strong: Option<String>,
}

impl TierModels {
    fn of(&self, tier: SubagentTier) -> Option<&str> {
        match tier {
            SubagentTier::Weak => self.weak.as_deref(),
            SubagentTier::Medium => self.medium.as_deref(),
            SubagentTier::Strong => self.strong.as_deref(),
        }
    }
}

/// The user's subagent settings.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct SubagentSettings {
    pub enabled: bool,
    /// Most child runs at once, kept between 1 and 4. Children that may edit always run alone.
    pub concurrency: usize,
    /// Most child runs one parent turn may start, kept between 4 and 32. None means no limit.
    pub turn_limit: Option<usize>,
    pub tier_models: TierModels,
    /// A child that may edit can ask for a git worktree of its own.
    pub worktrees: bool,
}

impl Default for SubagentSettings {
    fn default() -> Self {
        Self {
            enabled: true,
            concurrency: 2,
            turn_limit: None,
            tier_models: TierModels::default(),
            worktrees: false,
        }
    }
}

/// Where a turn sits among subagents, and what a child it starts may be given.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct SubagentConfig {
    /// 0 for a parent turn, 1 for a child, which cannot start another.
    pub depth: u8,
    /// The turn runs read-only tools only, so it cannot start a child either.
    pub read_only_tools: bool,
    /// The tool groups this turn was given; a child gets no group outside them.
    pub allowed_groups: Option<Vec<String>>,
    /// The groups the chat has open right now. A child asking for shell or external tools needs them here.
    pub open_groups: Vec<String>,
    pub settings: SubagentSettings,
}

/// Reads the group list the model sent. None when a name is not a group a child may have.
pub fn parse_subagent_groups(raw: Option<&Value>) -> Option<Vec<String>> {
    let Some(text) = raw
        .and_then(Value::as_str)
        .filter(|text| !trim_js(text).is_empty())
    else {
        return Some(DEFAULT_GROUPS.map(String::from).to_vec());
    };
    let mut groups: Vec<String> = Vec::new();
    for name in text.split(',').map(|name| trim_js(name).to_lowercase()) {
        if name.is_empty() {
            continue;
        }
        // Models often ask for "code", which no tool is in: reading and searching code is what files does.
        let name = if name == "code" {
            "files".to_string()
        } else {
            name
        };
        if !SUBAGENT_GROUPS.contains(&name.as_str()) {
            return None;
        }
        if !groups.contains(&name) {
            groups.push(name);
        }
    }
    Some(groups)
}

/// Reads the tier the model sent: none when it gave none, the refusal it reads when it names no tier.
pub fn parse_subagent_tier(raw: Option<&Value>) -> Result<Option<SubagentTier>, String> {
    let name = match raw {
        None | Some(Value::Null) => return Ok(None),
        Some(Value::String(text)) if text.is_empty() => return Ok(None),
        Some(value) => trim_js(&arg_text(Some(value))).to_lowercase(),
    };
    SUBAGENT_TIERS
        .into_iter()
        .find(|tier| tier.name() == name)
        .map(Some)
        .ok_or_else(|| {
            let names: Vec<&str> = SUBAGENT_TIERS.map(SubagentTier::name).to_vec();
            format!(
                "TOOL ERROR ({RUN_SUBAGENT}): tier must be one of {}.",
                names.join(", ")
            )
        })
}

/// The model a child runs. A local model other than the parent's would swap the one engine out under the parent turn,
/// so it falls back. The auxiliary engine runs beside the main one, so its model stays.
pub fn subagent_model(tiers: &TierModels, tier: Option<SubagentTier>, parent: &str) -> String {
    let chosen = tier
        .and_then(|tier| tiers.of(tier))
        .map(trim_js)
        .unwrap_or_default();
    if chosen.is_empty() || (!is_remote(chosen) && !is_aux(chosen) && chosen != parent) {
        return parent.to_string();
    }
    chosen.to_string()
}

/// The model auxiliary jobs run on: the auxiliary engine when it fits on the GPU or CPU, else the weak cloud
/// tier when it fits nowhere, else none and the jobs stay on the main model. Mirrors `auxJobModel` in ai/aux.ts.
pub fn aux_job_model(
    aux_model: &str,
    placement: Option<&str>,
    weak_tier: &str,
    active: &str,
) -> Option<String> {
    fn bare(model: &str) -> &str {
        match model.get(..5) {
            Some(head) if head.eq_ignore_ascii_case("gguf:") => &model[5..],
            _ => model,
        }
    }
    let file = trim_js(aux_model);
    if file.is_empty() || bare(file) == bare(active) {
        return None;
    }
    match placement {
        Some("gpu" | "cpu") => Some(format!("{AUX_PREFIX}{file}")),
        Some("cloud") if is_remote(trim_js(weak_tier)) => Some(trim_js(weak_tier).to_string()),
        _ => None,
    }
}

/// The most child runs at once, kept between 1 and 4.
pub fn subagent_limit(raw: usize) -> usize {
    raw.clamp(1, 4)
}

/// A local model has one llama-server slot, so its children run one at a time whatever the setting says.
pub fn subagent_slots(remote: bool, raw: usize) -> usize {
    if remote { subagent_limit(raw) } else { 1 }
}

/// The most child runs one parent turn may start, kept between 4 and 32. None means no limit.
pub fn subagent_turn_cap(raw: Option<usize>) -> Option<usize> {
    raw.map(|limit| limit.clamp(4, 32))
}

/// The one-line title for a run: the label, or the start of the task when there is none.
pub fn run_label(label: Option<&Value>, task: &str) -> String {
    let flat = |text: &str| {
        text.split(is_js_space)
            .filter(|word| !word.is_empty())
            .collect::<Vec<_>>()
            .join(" ")
    };
    let named = flat(&arg_text(label));
    if !named.is_empty() {
        return named;
    }
    utf16_prefix(&flat(task), LABEL_UNITS).to_string()
}

/// Trims a child's answer to the summary cap, keeping the start.
pub fn cap_summary(text: &str) -> String {
    let trimmed = trim_js(text);
    if utf16_len(trimmed) <= MAX_SUMMARY_UNITS {
        return trimmed.to_string();
    }
    format!("{}{SUMMARY_CUT}", utf16_prefix(trimmed, MAX_SUMMARY_UNITS))
}

/// Keeps the tail of each long output a child step carries, so a saved chat does not hold a whole large read.
pub fn cap_nested_steps(steps: Vec<SearchStep>) -> Vec<SearchStep> {
    let cut = |value: &mut Option<String>| {
        if let Some(text) = value.as_mut()
            && utf16_len(text) > NESTED_OUTPUT_UNITS
        {
            *text = utf16_suffix(text, NESTED_OUTPUT_UNITS).to_string();
        }
    };
    steps
        .into_iter()
        .map(|mut step| {
            cut(&mut step.stdout);
            cut(&mut step.stderr);
            cut(&mut step.file_content);
            cut(&mut step.content);
            step
        })
        .collect()
}

/// Offers `tier` only when some tier runs another model: a fifth key loosens the call's grammar for nothing.
pub fn offer_tier(
    mut definition: ToolDefinition,
    tiers: &TierModels,
    parent: &str,
) -> ToolDefinition {
    let all_parent = SUBAGENT_TIERS
        .into_iter()
        .all(|tier| subagent_model(tiers, Some(tier), parent) == parent);
    if definition.function.name != RUN_SUBAGENT || all_parent {
        return definition;
    }
    if let Some(properties) = definition
        .function
        .parameters
        .get_mut("properties")
        .and_then(Value::as_object_mut)
    {
        properties.insert(
            "tier".to_string(),
            json!({
                "type": "string",
                "enum": SUBAGENT_TIERS.map(SubagentTier::name),
                "description": "Which model runs the child: weak for simple lookups, medium, or strong for hard reasoning. Default: your own model.",
            }),
        );
    }
    definition
}

/// Offers `worktree` only when the setting is on, so the call's grammar stays as it was otherwise.
pub fn offer_worktree(mut definition: ToolDefinition, enabled: bool) -> ToolDefinition {
    if definition.function.name != RUN_SUBAGENT || !enabled {
        return definition;
    }
    if let Some(properties) = definition
        .function
        .parameters
        .get_mut("properties")
        .and_then(Value::as_object_mut)
    {
        properties.insert(
            "worktree".to_string(),
            json!({
                "type": "boolean",
                "description": "With allow_edits, run the child in a git worktree of its own on a new branch, which the user merges back. Default false.",
            }),
        );
    }
    definition
}

/// The line a child's summary ends with when it worked in a worktree of its own.
pub fn worktree_note(branch: &str) -> String {
    format!(
        "Its changes are on branch {branch} in a worktree of their own. The user reviews them and merges them back."
    )
}

/// Whether a child runs in its own worktree: it asked, it may edit and the setting is on.
pub fn wants_worktree(args: &Value, enabled: bool) -> bool {
    let flag = |key: &str| match args.get(key) {
        Some(Value::Bool(flag)) => *flag,
        Some(Value::String(text)) => text == "true",
        _ => false,
    };
    enabled && flag("allow_edits") && flag("worktree")
}

/// `String(value ?? "")`, as the reference reads an argument.
fn arg_text(value: Option<&Value>) -> String {
    match value {
        None | Some(Value::Null) => String::new(),
        Some(Value::String(text)) => text.clone(),
        Some(other) => other.to_string(),
    }
}

/// What the model asked a child to do, once its arguments read cleanly.
#[derive(Debug, Clone, PartialEq)]
pub struct SpawnRequest {
    pub task: String,
    pub label: String,
    pub groups: Vec<String>,
    pub allow_edits: bool,
    pub tier: Option<SubagentTier>,
    /// The child works in a git worktree of its own.
    pub worktree: bool,
}

/// Reads a `run_subagent` call the way the registry and the tool read it, handing the host back with it. The error is
/// what the model reads.
pub fn read_spawn<H>(
    args: &Value,
    config: &SubagentConfig,
    host: Option<H>,
) -> Result<(SpawnRequest, H), String> {
    let closed = config
        .allowed_groups
        .as_ref()
        .is_some_and(|groups| !groups.iter().any(|group| group == AGENT_GROUP));
    if closed {
        return Err(format!(
            "TOOL RESULT ({RUN_SUBAGENT}): This tool is not available here."
        ));
    }
    if config.depth >= 1 || config.read_only_tools {
        return Err(format!(
            "TOOL RESULT ({RUN_SUBAGENT}): This tool is not enabled right now."
        ));
    }
    if matches!(args.get("task"), None | Some(Value::Null)) || args["task"] == "" {
        return Err(format!(
            "TOOL ERROR ({RUN_SUBAGENT}): missing required argument(s): task."
        ));
    }
    let task = trim_js(&arg_text(args.get("task"))).to_string();
    let label = run_label(args.get("label"), &task);
    let Some(groups) = parse_subagent_groups(args.get("tools")) else {
        return Err(format!(
            "TOOL ERROR ({RUN_SUBAGENT}): tools must be a comma list of {}.",
            SUBAGENT_GROUPS.join(", ")
        ));
    };
    let Some(host) = host else {
        return Err(format!(
            "TOOL RESULT ({RUN_SUBAGENT}): Subagents are not available in this turn."
        ));
    };
    if !config.settings.enabled {
        return Err(format!(
            "TOOL RESULT ({RUN_SUBAGENT}): Subagents are turned off in settings."
        ));
    }
    let tier = parse_subagent_tier(args.get("tier"))?;
    let allow_edits = match args.get("allow_edits") {
        Some(Value::Bool(flag)) => *flag,
        Some(Value::String(text)) => text == "true",
        _ => false,
    };
    let request = SpawnRequest {
        task,
        label,
        groups,
        allow_edits,
        tier,
        worktree: wants_worktree(args, config.settings.worktrees),
    };
    Ok((request, host))
}

/// The checks a child passes before its card appears: the per-turn cap, the chat's open groups and the budget. Returns
/// the groups it gets and the model it runs, or why it failed. Only a child that passed them all counts toward the cap.
pub fn admit_child(
    request: &SpawnRequest,
    config: &SubagentConfig,
    plan_mode: bool,
    parent_model: &str,
    started: &mut usize,
    check_budget: &mut dyn FnMut(&str) -> Option<String>,
) -> Result<(Vec<String>, String), String> {
    if let Some(cap) = subagent_turn_cap(config.settings.turn_limit)
        && *started >= cap
    {
        return Err(format!(
            "TOOL ERROR ({RUN_SUBAGENT}): this turn already started {cap} subagents, so this one was not started."
        ));
    }
    // A child never gets tools the parent chat lacks right now. The request is refused, so the model knows it.
    let lacking: Vec<&str> = request
        .groups
        .iter()
        .filter(|group| !config.open_groups.contains(group))
        .map(String::as_str)
        .collect();
    if !lacking.is_empty() {
        return Err(format!(
            "TOOL ERROR ({RUN_SUBAGENT}): this chat has no {} tools enabled right now, so the subagent was not started. Ask again without them.",
            lacking.join(" or ")
        ));
    }
    // Every shell tool can change files, so a read-only child would run without the commands its task needs.
    if !request.allow_edits && request.groups.iter().any(|group| group == "shell") {
        let advice = if plan_mode {
            "plan mode runs no commands, so the subagent was not started. Ask again without shell."
        } else {
            "shell needs allow_edits: true, so the subagent was not started. Ask again with it, or without shell."
        };
        return Err(format!("TOOL ERROR ({RUN_SUBAGENT}): {advice}"));
    }
    let model = subagent_model(&config.settings.tier_models, request.tier, parent_model);
    if let Some(over) = check_budget(&model) {
        return Err(format!(
            "TOOL ERROR ({RUN_SUBAGENT}): {over} The subagent was not started."
        ));
    }
    let groups: Vec<String> = request
        .groups
        .iter()
        .filter(|group| {
            config
                .allowed_groups
                .as_ref()
                .is_none_or(|allowed| allowed.contains(group))
        })
        .cloned()
        .collect();
    if groups.is_empty() {
        return Err(
            "None of the tool groups asked for are open in this turn, so the subagent did not run."
                .to_string(),
        );
    }
    *started += 1;
    Ok((groups, model))
}

/// What the parent model reads back for a child run.
pub fn tool_result(status: SubagentStatus, tool_count: usize, summary: &str) -> String {
    let plural = if tool_count == 1 { "" } else { "s" };
    format!(
        "TOOL RESULT ({RUN_SUBAGENT}): Subagent {} after {tool_count} tool call{plural}.\n{summary}",
        status.name()
    )
}

/// Adds a child turn's spend on the parent's model to the parent's own, as one more pass of the parent turn.
pub fn add_child_metrics(
    parent: Option<GenerationMetrics>,
    child: &GenerationMetrics,
) -> Option<GenerationMetrics> {
    let prompt_tokens =
        parent.as_ref().map_or(0.0, |known| known.prompt_tokens) + child.prompt_tokens;
    merge_metrics(parent, Some(child.clone())).map(|merged| GenerationMetrics {
        prompt_tokens,
        ..merged
    })
}

/// What the parent turn has spent and not saved yet, on its own model. Children that run side by side share it, so each
/// one's budget checks count what its siblings spent.
#[derive(Debug, Clone, Default)]
pub struct ParentSpend(Arc<Mutex<Option<GenerationMetrics>>>);

impl ParentSpend {
    pub fn new(spent: Option<GenerationMetrics>) -> Self {
        Self(Arc::new(Mutex::new(spent)))
    }

    pub fn get(&self) -> Option<GenerationMetrics> {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    fn add(&self, child: &GenerationMetrics) {
        let mut spent = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        *spent = add_child_metrics(spent.take(), child);
    }
}

/// One child run, as the parent hands it to the host.
#[derive(Debug, Clone)]
pub struct ChildRunSpec {
    /// The id of the parent's `subagent` step, which the user stops and messages the child through.
    pub step_id: String,
    pub task: String,
    pub label: String,
    /// The tool groups the child gets, already narrowed to the parent's.
    pub groups: Vec<String>,
    /// The child may not edit, so it may overlap other read-only children in the queue.
    pub read_only: bool,
    /// The child gets read-only tools only.
    pub read_only_tools: bool,
    pub model: String,
    pub parent_model: String,
    /// The most children that may run at once on this model, frozen when the child queues.
    pub slots: usize,
    pub loop_limit: usize,
    /// The parent's permission as it stood when the child started. What the child is granted stays in the child.
    pub permission: Permission,
    /// Stops with the parent turn; stopping it leaves the parent running.
    pub cancel: CancelSignal,
    /// The child's budget checks count this too.
    pub parent_spent: ParentSpend,
    /// The host runs the child in a git worktree of its own.
    pub worktree: bool,
}

impl ChildRunSpec {
    /// The child turn's own place: one level down, so it cannot start another child, and only its groups.
    pub fn child_config(&self) -> SubagentConfig {
        SubagentConfig {
            depth: 1,
            read_only_tools: self.read_only_tools,
            allowed_groups: Some(self.groups.clone()),
            ..SubagentConfig::default()
        }
    }
}

/// Progress a child run shows on the parent's card while it runs.
#[derive(Debug, Clone, PartialEq)]
pub enum SubagentUpdate {
    /// It got a slot and its first turn starts.
    Started,
    /// Its steps so far, every finished turn's included.
    Steps(Vec<SearchStep>),
    /// It ended. Nothing follows for this child.
    Ended(Box<ChildRunResult>),
}

/// How a child run ended.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct ChildRunResult {
    pub status: SubagentStatus,
    /// What the parent reads: the answer cut to the summary cap, or why there is none.
    pub summary: String,
    /// The whole answer, kept only when it is not the summary.
    pub reply: Option<String>,
    pub tool_count: usize,
    /// Every turn's steps, long outputs cut once.
    pub steps: Vec<SearchStep>,
    pub tool_calls: BTreeMap<String, u32>,
    /// One entry per child turn that reported any, on the child's model.
    pub metrics: Vec<GenerationMetrics>,
}

impl ChildRunResult {
    /// A child stopped while it waited for a slot.
    pub fn stopped_before_start() -> Self {
        Self {
            status: SubagentStatus::Stopped,
            summary: "The subagent was stopped before it started.".to_string(),
            ..Self::default()
        }
    }

    /// A child whose worktree could not be made, so it never ran.
    pub fn no_worktree(reason: &str) -> Self {
        Self {
            status: SubagentStatus::Failed,
            summary: format!(
                "TOOL ERROR ({RUN_SUBAGENT}): the subagent's worktree could not be made: {reason}"
            ),
            ..Self::default()
        }
    }

    /// A child that ended without a result of its own.
    pub fn broken() -> Self {
        Self {
            status: SubagentStatus::Failed,
            summary: "The subagent failed: it stopped on an internal error.".to_string(),
            ..Self::default()
        }
    }

    /// Tells the parent where a finished child's changes are.
    pub fn with_worktree_note(mut self, branch: &str) -> Self {
        if self.status == SubagentStatus::Done {
            self.summary = format!("{}\n\n{}", self.summary, worktree_note(branch));
        }
        self
    }
}

/// Runs child agents for a parent turn. The parent waits on `run`, which shows progress through `on_update`.
pub trait SubagentHost {
    /// Queues the children in the order given and runs each to its end once it has a slot, usually through
    /// [`run_child_loop`]. `on_update` gets a child's place in `specs`, and [`SubagentUpdate::Ended`] as its last call.
    fn run(&mut self, specs: Vec<ChildRunSpec>, on_update: &mut dyn FnMut(usize, SubagentUpdate));
}

/// One turn of a child, as [`run_child_loop`] asks the host to run it.
pub struct ChildTurn<'a> {
    pub spec: &'a ChildRunSpec,
    /// The task, then every finished turn and the messages the user sent after it.
    pub conversation: &'a [Message],
}

/// The host side of one child run: its turns, its inbox and its budget.
pub trait ChildTurns {
    /// Runs one child turn with `spec.child_config()`, the spec's permission and loop limit, and a turn host that runs
    /// the parent's tool hooks and whose `take_steering` reads this child's inbox. When `spec.model !=
    /// spec.parent_model`, the host lowers the loop limit further if the child's own model is in slow mode. The child's
    /// tool registry must not share stateful groups (such as a parent research session) with the parent. `on_steps`
    /// gets the turn's steps as they change.
    fn run_turn(
        &mut self,
        turn: ChildTurn<'_>,
        on_steps: &mut dyn FnMut(&[SearchStep]),
    ) -> Result<AgentResult, TurnError>;
    /// The messages the user sent this child that no turn took yet.
    fn take_messages(&mut self) -> Vec<String>;
    fn check_budget(&mut self, model: &str) -> Option<String>;
    fn pass_budget(&mut self, model: &str, spent: &[GenerationMetrics]) -> Option<String>;
    fn next_id(&mut self) -> String;
}

/// The child's first message: its task, then what it cannot know about its own place.
fn child_task(spec: &ChildRunSpec) -> String {
    let read_only = if spec.read_only_tools {
        " You cannot change files or run commands."
    } else {
        ""
    };
    format!(
        "{}\n\n(You are a subagent and cannot ask questions.{read_only} The agent that started you reads only your last message, up to {MAX_SUMMARY_UNITS} characters, so put your whole answer there.)",
        spec.task
    )
}

/// `runChild`: runs a child's turns until it answers with no message waiting, is stopped, fails or runs out of budget.
/// A message sent during its last pass arrives after its answer, so the child answers it in one more turn.
pub fn run_child_loop(
    spec: &ChildRunSpec,
    turns: &mut dyn ChildTurns,
    on_update: &mut dyn FnMut(SubagentUpdate),
) -> ChildRunResult {
    on_update(SubagentUpdate::Started);
    let mut conversation = vec![Message {
        id: turns.next_id(),
        role: "user".to_string(),
        content: child_task(spec),
        ..Message::default()
    }];
    // Steps of the child's finished turns, kept above the one running now.
    let mut earlier: Vec<SearchStep> = Vec::new();
    let mut shown: Vec<SearchStep> = Vec::new();
    let mut run = ChildRunResult::default();
    let mut reply = String::new();
    // Set when the budget runs out before the child could answer a message sent to it.
    let mut over_budget: Option<String> = None;
    let ended = loop {
        let turn = ChildTurn {
            spec,
            conversation: &conversation,
        };
        let outcome = turns.run_turn(turn, &mut |steps| {
            shown = [earlier.as_slice(), steps].concat();
            on_update(SubagentUpdate::Steps(shown.clone()));
        });
        let result = match outcome {
            Ok(result) => result,
            Err(error) => break Err(error),
        };
        for (name, count) in &result.tool_calls {
            run.tool_count += *count as usize;
            *run.tool_calls.entry(name.clone()).or_insert(0) += count;
        }
        if let Some(metrics) = &result.metrics {
            let metrics = GenerationMetrics {
                model: spec.model.clone(),
                ..metrics.clone()
            };
            if spec.model == spec.parent_model {
                spec.parent_spent.add(&metrics);
            }
            run.metrics.push(metrics);
        }
        reply = non_empty_text(&result).to_string();
        // The turn's final steps come back on its result, not through `on_steps`.
        shown = [earlier.as_slice(), &result.steps].concat();
        on_update(SubagentUpdate::Steps(shown.clone()));
        let late = if result.aborted || result.budget_stop.is_some() {
            Vec::new()
        } else {
            turns.take_messages()
        };
        if late.is_empty() {
            break Ok(result);
        }
        earlier.extend(result.steps.iter().cloned());
        if !reply.is_empty() {
            earlier.push(settled_step(turns.next_id(), "text", &reply));
        }
        for note in &late {
            earlier.push(settled_step(turns.next_id(), "steer", note));
        }
        shown = earlier.clone();
        on_update(SubagentUpdate::Steps(shown.clone()));
        // Each extra turn spends on the same account, and spend not saved yet counts, since a new turn does not price
        // its first pass.
        over_budget = turns.check_budget(&spec.model).or_else(|| {
            let spent = spec.parent_spent.get()?;
            turns.pass_budget(&spec.model, &[spent])
        });
        if over_budget.is_some() {
            break Ok(result);
        }
        conversation.push(Message {
            id: turns.next_id(),
            role: "assistant".to_string(),
            content: result.content.clone(),
            text_content: Some(reply.clone()),
            steps: Some(result.steps.clone()),
            tool_results: Some(result.tool_results.clone()),
            ..Message::default()
        });
        conversation.push(Message {
            id: turns.next_id(),
            role: "user".to_string(),
            content: late.join("\n\n"),
            ..Message::default()
        });
    };
    match ended {
        Ok(result) => {
            let answer = match &over_budget {
                Some(over) => trim_js(&format!(
                    "{reply}\n\n{over} The subagent did not answer the message sent to it."
                ))
                .to_string(),
                None => reply.clone(),
            };
            let text = cap_summary(&answer);
            run.status = if result.aborted {
                SubagentStatus::Stopped
            } else if !text.is_empty() && result.budget_stop.is_none() {
                SubagentStatus::Done
            } else {
                SubagentStatus::Failed
            };
            run.summary = match &result.budget_stop {
                Some(stop) if text.is_empty() => {
                    format!("The subagent stopped before it finished. {stop}")
                }
                Some(stop) => format!("The subagent stopped before it finished. {stop}\n\n{text}"),
                None if text.is_empty() && result.aborted => STOPPED.to_string(),
                None if text.is_empty() => "The subagent gave no answer.".to_string(),
                None => text,
            };
        }
        // A stop mid-request surfaces as the request's error, which is a stop, not a failure.
        Err(_) if spec.cancel.is_aborted() => {
            run.status = SubagentStatus::Stopped;
            run.summary = STOPPED.to_string();
        }
        Err(error) => {
            run.status = SubagentStatus::Failed;
            run.summary = format!("The subagent failed: {error}");
        }
    }
    // The parent gets the capped summary; the step keeps the whole answer for the child's own view.
    run.reply = (run.status == SubagentStatus::Done && reply != run.summary).then_some(reply);
    run.steps = cap_nested_steps(shown);
    run
}

/// The answer a turn wrote, or its raw content when it wrote no plain text.
fn non_empty_text(result: &AgentResult) -> &str {
    let text = if result.text_content.is_empty() {
        &result.content
    } else {
        &result.text_content
    };
    trim_js(text)
}

fn settled_step(id: String, kind: &str, content: &str) -> SearchStep {
    SearchStep {
        id: Some(id),
        kind: kind.to_string(),
        content: Some(content.to_string()),
        is_complete: Some(true),
        ..SearchStep::default()
    }
}

#[cfg(test)]
mod tests;
