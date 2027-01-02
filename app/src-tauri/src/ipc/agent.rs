//! The channels of the agent loop the app hosts: the window starts a turn, stops it and answers what it asks. What
//! the turn does comes back on `agent:event`. The window must be the main one; `ipc_invoke` refuses any other.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use draggy_agent::agent_loop::{
    ApprovalAnswer, ContextBase, FixedContext, ModelProfile, Permission, PlanItem, ToolAccess,
    TurnRequest, Unanswered,
};
use draggy_agent::auto_memory::{AutoMemoryOptions, Memory, render_auto_memory};
use draggy_agent::commands::runs_on_host;
use draggy_agent::compaction::CompactionState;
use draggy_agent::effort::Effort;
use draggy_agent::hook_runner::HookSet;
use draggy_agent::permissions::{Grant, PermissionMode, PermissionRule};
use draggy_agent::project_files::ProjectFiles;
use draggy_agent::prompts::{
    BrowserAbsence, CommandSandbox, ProjectMemory, PromptEnvironment, PromptProfile,
    PromptSettings, PromptTool, WebMode,
};
use draggy_agent::skills::{InstalledSkill, Surface};
use draggy_agent::subagent::{SubagentConfig, SubagentSettings, TierModels};
use draggy_agent::task_manager::{Message, Seed};
use draggy_research::types::{Depth, ResearchPlan};
use draggy_research::web_marks::pages_read;
use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::{Map, Value, json};
use tauri::{AppHandle, Manager};

use super::{IpcError, Registry};
use crate::AppState;
use crate::agent::commands::{CommandPlace, Commands};
use crate::agent::hooks::HookSetup;
use crate::agent::host::AppText;
use crate::agent::prompts::{PromptBroker, UserReply};
use crate::agent::tools::{self, ToolSetup};
use crate::agent::{HostOptions, media};
use crate::browser::chrome_install::{ChromeInstaller, DriverStatus, Unavailable};

pub fn register_all(registry: &mut Registry) {
    register!(registry, "agent:abort" => abort);
    register!(registry, "agent:approve" => approve);
    register!(registry, "agent:answer" => answer);
    register!(registry, "agent:sandbox" => sandbox);
    register!(registry, "agent:subagent-stop" => subagent_stop);
    register!(registry, "agent:subagent-message" => subagent_message);
}

const SAVE_MEMORY: &str = "save_memory";

/// What the window still works out for a turn: the model as it probed it, the settings, the environment and the
/// permission, the project's memory, the skills and the user's words. Rust holds the rest of the chat.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct TurnSetup {
    #[serde(default)]
    workspace_id: String,
    correlation_id: Option<String>,
    model: String,
    profile: ProfilePayload,
    settings: SettingsPayload,
    environment: EnvironmentPayload,
    permission: Option<PermissionPayload>,
    context_base: Option<ContextBasePayload>,
    memory: Option<MemoryPayload>,
    #[serde(default)]
    skills: Vec<SkillPayload>,
    #[serde(default)]
    unattended: bool,
    /// The words of the user's language, by key.
    #[serde(default)]
    strings: HashMap<String, String>,
    /// The docs' error page in the user's language.
    #[serde(default)]
    error_page: String,
    date: String,
    now: String,
    /// The probe of each subagent tier model other than `model`, by name.
    #[serde(default)]
    subagent_profiles: HashMap<String, ProfilePayload>,
    /// The user's hooks and the trusted project's, as the window read them. A setup without them is refused.
    hooks: HookSet,
    /// The saved memories the prompt shows, or null with memory off, which also hides `save_memory`. Must be there.
    #[serde(deserialize_with = "Option::deserialize")]
    auto_memory: Option<TurnMemories>,
    /// The files kept with the chat's project, when it is in one that has any.
    #[serde(default)]
    project_files: Option<ProjectFiles>,
}

/// Both scopes' memories as the window read them, build 19's notes carried over.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct TurnMemories {
    user: Vec<Memory>,
    project: Vec<Memory>,
    /// The model saves what it learns about the user without being asked.
    proactive: bool,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ProfilePayload {
    tool_access: Access,
    /// Null while nobody knows.
    can_think: Option<bool>,
    efforts: Option<Vec<String>>,
    thinking_allowed: bool,
    native_vision: bool,
    prompt_profile: Profile,
    scene_example: bool,
    loop_limit: Option<usize>,
    max_context: Option<i64>,
    /// A size in tokens, or `"max"`.
    fixed_context: Option<Value>,
    constrained_tool_calls: bool,
    colibri: bool,
}

#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(rename_all = "camelCase")]
enum Access {
    Native,
    Text,
    Unavailable,
}

#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(rename_all = "camelCase")]
enum Profile {
    Compact,
    Full,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SettingsPayload {
    effort: String,
    #[serde(default)]
    allow_max_in_chat: bool,
    web_mode: Web,
    #[serde(default)]
    custom_instructions: Vec<String>,
    /// The instructions of the Chat project the chat is in.
    project_instructions: Option<String>,
    browser_actions: Option<bool>,
    /// The chat has No limits on.
    #[serde(default)]
    no_limits: bool,
    /// The chat's sampling preset, sent as top-level request fields.
    #[serde(default)]
    sampling: Map<String, Value>,
    /// Off stops the model from starting child runs. Unset means on.
    subagents: Option<bool>,
    subagent_concurrency: Option<usize>,
    subagent_turn_limit: Option<usize>,
    subagent_model_weak: Option<String>,
    subagent_model_medium: Option<String>,
    subagent_model_strong: Option<String>,
    /// A child that may edit can ask for a git worktree of its own.
    #[serde(default)]
    subagent_worktrees: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
enum Web {
    On,
    Off,
    Auto,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct EnvironmentPayload {
    has_folder: bool,
    project_root: Option<String>,
    can_run_commands: bool,
    read_only_tools: bool,
    code_execution: bool,
    library_ready: bool,
    has_skills: bool,
    command_sandbox: Option<CommandSandbox>,
    sandbox_network: bool,
    /// The scripts of a drawing in the chat run, which only the window knows.
    #[serde(default)]
    drawing_scripts: bool,
    /// YOLO: a command may ask for administrator rights, which the user confirms in a dialog and then to the system.
    can_elevate: bool,
    sandbox_tools: Vec<String>,
    chat_folder: bool,
    image_ready: bool,
    research_model_start: Option<bool>,
    research_max_depth: Option<String>,
    /// The only tool groups the turn may use, as the local API limits a turn.
    allowed_groups: Option<Vec<String>>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct PermissionPayload {
    mode: Mode,
    #[serde(default)]
    grants: Vec<GrantPayload>,
    #[serde(default)]
    rules: Vec<PermissionRule>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
enum Mode {
    Plan,
    Ask,
    AcceptEdits,
    Smart,
    Turbo,
    Auto,
}

impl Mode {
    /// The mode as a hook reads it in `permission_mode`.
    fn name(self) -> &'static str {
        match self {
            Self::Plan => "plan",
            Self::Ask => "ask",
            Self::AcceptEdits => "acceptEdits",
            Self::Smart => "smart",
            Self::Turbo => "turbo",
            Self::Auto => "auto",
        }
    }
}

#[derive(Debug, Deserialize)]
struct GrantPayload {
    tool: String,
    target: Option<String>,
}

#[derive(Debug, Deserialize)]
struct ContextBasePayload {
    tokens: f64,
    chars: i64,
}

#[derive(Debug, Deserialize)]
struct MemoryPayload {
    path: String,
    text: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SkillPayload {
    id: String,
    name: String,
    #[serde(default)]
    description: String,
    surface: Option<SkillSurface>,
    enabled: Option<bool>,
    model_invocable: Option<bool>,
}

#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(rename_all = "camelCase")]
enum SkillSurface {
    Chat,
    Code,
    Both,
}

/// What a run is handed: the request, the run's options and its ids.
pub(crate) struct Turn {
    pub run_id: String,
    pub chat_id: String,
    pub request: TurnRequest,
    pub options: HostOptions,
    /// The prompt's memories, written once the turn's tools are known.
    pub memories: Option<TurnMemories>,
}

/// What a turn starts from that Rust holds: the chat, its messages and the reply it carries on.
pub(crate) struct TurnBasis {
    pub run_id: String,
    pub chat_id: String,
    pub messages: Vec<Message>,
    pub is_continuation: bool,
    pub seed: Option<Seed>,
    pub compaction: Option<CompactionState>,
    pub plan: Option<Vec<PlanItem>>,
}

impl TurnSetup {
    /// The turn, without its tools: the registry that lists them needs the app.
    pub(crate) fn into_turn(
        self,
        basis: TurnBasis,
        browser_absence: Option<BrowserAbsence>,
    ) -> Result<Turn, String> {
        if basis.chat_id.trim().is_empty() {
            return Err("A turn needs a chat.".to_owned());
        }
        if self.model.trim().is_empty() {
            return Err("A turn needs a model.".to_owned());
        }
        let effort = Effort::from_name(&self.settings.effort)
            .ok_or_else(|| format!("Unknown effort {:?}.", self.settings.effort))?;
        let tier_profiles = self
            .subagent_profiles
            .iter()
            .map(|(model, profile)| Ok((model.clone(), profile.read(model)?)))
            .collect::<Result<HashMap<_, _>, String>>()?;
        let environment = &self.environment;
        let project_root = environment
            .project_root
            .clone()
            .filter(|root| environment.has_folder && !root.trim().is_empty());
        let access = self.profile.tool_access;
        let web = self.settings.web_mode != Web::Off && !matches!(access, Access::Unavailable);
        let mode = self.permission.as_ref().map(|permission| permission.mode);
        let sandbox = environment.command_sandbox;
        let commands_allowed = ((environment.has_folder && environment.can_run_commands)
            || environment.chat_folder)
            && !environment.read_only_tools
            && !(cfg!(target_os = "macos") && sandbox.is_none());
        // A chat without a project always gets a VM without the network, whatever the setting says.
        let network = environment.sandbox_network && project_root.is_some();
        let commands = Commands {
            place: command_place(sandbox, mode.map(permission_mode), network),
            offer_outside: matches!(sandbox, Some(CommandSandbox::Vm) | None),
            elevate: environment.has_folder && environment.can_elevate,
        };
        let research_max_depth = environment
            .research_max_depth
            .as_deref()
            .and_then(Depth::parse);
        let seeded = basis.seed.iter().flat_map(|seed| &seed.steps);
        let steps = basis.messages.iter().flat_map(|message| &message.steps);
        let steps = steps.flatten().chain(seeded);
        let tools = ToolSetup {
            workspace_id: self.workspace_id.clone(),
            project_root: project_root.as_ref().map(PathBuf::from),
            web,
            browser_actions: self.settings.browser_actions.unwrap_or(true),
            vision: self.profile.native_vision,
            commands,
            can_run_commands: Some(commands_allowed),
            chat_folder: environment.chat_folder,
            research_model_start: environment.research_model_start,
            research_max_depth,
            image_ready: environment.image_ready,
            library_ready: environment.library_ready,
            images: media::chat_images(&basis.messages),
            videos: media::chat_videos(&basis.messages),
            cited_pages: pages_read(steps.map(|step| &step.extra)),
            unattended: self.unattended,
            subagents_enabled: self.settings.subagents != Some(false)
                && !environment.read_only_tools,
            allowed_groups: environment.allowed_groups.clone(),
            save_memory: self.auto_memory.is_some(),
            plan_mode: mode == Some(Mode::Plan),
        };
        let subagent = SubagentConfig {
            depth: 0,
            read_only_tools: environment.read_only_tools,
            allowed_groups: environment.allowed_groups.clone(),
            // The registry that lists the turn's tools fills these in.
            open_groups: Vec::new(),
            settings: SubagentSettings {
                enabled: self.settings.subagents != Some(false),
                concurrency: self.settings.subagent_concurrency.unwrap_or(2),
                turn_limit: self.settings.subagent_turn_limit,
                tier_models: TierModels {
                    weak: self.settings.subagent_model_weak.clone(),
                    medium: self.settings.subagent_model_medium.clone(),
                    strong: self.settings.subagent_model_strong.clone(),
                },
                worktrees: self.settings.subagent_worktrees,
            },
        };
        let hooks = HookSetup {
            set: self.hooks,
            workspace_id: self.workspace_id.clone(),
            cwd: environment.project_root.clone().unwrap_or_default(),
            permission_mode: mode.unwrap_or(Mode::Auto).name().to_owned(),
        };
        let request = TurnRequest {
            auto_memory: None,
            project_files: self.project_files,
            resume_research_prompt: None,
            no_limits: self.settings.no_limits,
            profile: self.profile.read(&self.model)?,
            workspace_id: self.workspace_id,
            settings: PromptSettings {
                effort,
                allow_max_in_chat: self.settings.allow_max_in_chat,
                web_mode: match self.settings.web_mode {
                    Web::On => WebMode::On,
                    Web::Off => WebMode::Off,
                    Web::Auto => WebMode::Auto,
                },
                custom_instructions: self.settings.custom_instructions,
                project_instructions: self.settings.project_instructions,
            },
            environment: PromptEnvironment {
                has_folder: environment.has_folder,
                project_root,
                code_execution: environment.code_execution,
                library_ready: environment.library_ready,
                has_skills: environment.has_skills,
                command_sandbox: sandbox,
                no_sandbox: cfg!(target_os = "macos"),
                sandbox_network: environment.sandbox_network,
                sandbox_tools: environment.sandbox_tools.clone(),
                browser_absence: browser_absence.filter(|_| web),
                drawing_scripts: environment.drawing_scripts,
            },
            tools: Vec::new(),
            prompt_tools: Vec::new(),
            memory: self.memory.map(|memory| ProjectMemory {
                path: memory.path,
                text: memory.text,
            }),
            skills: self.skills.into_iter().map(installed_skill).collect(),
            date: self.date,
            now: self.now,
            messages: basis.messages,
            is_continuation: basis.is_continuation,
            seed: basis.seed,
            compaction: basis.compaction,
            permission: self.permission.map(|permission| Permission {
                mode: permission_mode(permission.mode),
                grants: permission
                    .grants
                    .into_iter()
                    .map(|grant| Grant {
                        tool: grant.tool,
                        target: grant.target,
                    })
                    .collect(),
                rules: permission.rules,
                // The loop asks about each command on this computer itself, from `command_sandbox`.
                host_commands: false,
                // Set by the launcher, which can reach the model.
                rater: None,
            }),
            context_base: self.context_base.map(|base| ContextBase {
                tokens: base.tokens,
                chars: base.chars,
            }),
            subagent,
        };
        if let Some(correlation_id) = &self.correlation_id {
            tracing::info!(target: "agent", chat_id = %basis.chat_id, %correlation_id, "turn requested");
        }
        Ok(Turn {
            run_id: basis.run_id,
            chat_id: basis.chat_id,
            memories: self.auto_memory,
            request,
            options: HostOptions {
                tools,
                text: AppText(Arc::new(self.strings)),
                error_page: self.error_page,
                sampling: self.settings.sampling,
                plan: basis.plan,
                tier_profiles,
                steering: None,
                hooks: Some(hooks),
                research: None,
                spend: None,
            },
        })
    }
}

impl ProfilePayload {
    /// `model` as the window probed it.
    fn read(&self, model: &str) -> Result<ModelProfile, String> {
        let fixed_context = match &self.fixed_context {
            None | Some(Value::Null) => None,
            Some(Value::String(word)) if word == "max" => Some(FixedContext::Max),
            Some(size) => Some(FixedContext::Tokens(
                size.as_i64()
                    .ok_or_else(|| format!("Unknown fixed context {size}."))?,
            )),
        };
        Ok(ModelProfile {
            model: model.to_owned(),
            tool_access: match self.tool_access {
                Access::Native => ToolAccess::Native,
                Access::Text => ToolAccess::Text,
                Access::Unavailable => ToolAccess::Unavailable,
            },
            can_think: self.can_think,
            efforts: self.efforts.clone(),
            thinking_allowed: self.thinking_allowed,
            native_vision: self.native_vision,
            prompt_profile: match self.prompt_profile {
                Profile::Compact => PromptProfile::Compact,
                Profile::Full => PromptProfile::Full,
            },
            scene_example: self.scene_example,
            loop_limit: self.loop_limit,
            max_context: self.max_context,
            fixed_context,
            constrained_tool_calls: self.constrained_tool_calls,
            colibri: self.colibri,
        })
    }
}

/// Where `run_command` runs, as `sandboxOptions` in commands.ts decides it. Without a ready sandbox it still goes to
/// the VM: the loop asks to run each command on this computer instead, and runs it there only after a yes.
fn command_place(
    sandbox: Option<CommandSandbox>,
    mode: Option<PermissionMode>,
    network: bool,
) -> CommandPlace {
    if runs_on_host(mode.unwrap_or(PermissionMode::Auto), sandbox, false) {
        CommandPlace::Host
    } else if network {
        CommandPlace::VmOnline
    } else {
        CommandPlace::Vm
    }
}

fn permission_mode(mode: Mode) -> PermissionMode {
    match mode {
        Mode::Plan => PermissionMode::Plan,
        Mode::Ask => PermissionMode::Ask,
        Mode::AcceptEdits => PermissionMode::AcceptEdits,
        Mode::Smart => PermissionMode::Smart,
        Mode::Turbo => PermissionMode::Turbo,
        Mode::Auto => PermissionMode::Auto,
    }
}

fn installed_skill(skill: SkillPayload) -> InstalledSkill {
    InstalledSkill {
        id: skill.id,
        name: skill.name,
        description: skill.description,
        surface: skill.surface.map(|surface| match surface {
            SkillSurface::Chat => Surface::Chat,
            SkillSurface::Code => Surface::Code,
            SkillSurface::Both => Surface::Both,
        }),
        enabled: skill.enabled,
        model_invocable: skill.model_invocable,
    }
}

/// The first argument as `T`. A shape the channel does not take is refused, never guessed at.
pub(super) fn payload<T: DeserializeOwned>(args: Vec<Value>) -> Result<T, String> {
    let first = args.into_iter().next().unwrap_or(Value::Null);
    serde_json::from_value(first).map_err(|error| format!("Invalid request: {error}"))
}

pub(super) fn refused(error: String) -> Value {
    json!({ "success": false, "error": error })
}

/// Lists the turn's tools the way its model calls them.
pub(crate) fn offer_tools(
    app: &AppHandle,
    request: &mut TurnRequest,
    options: &HostOptions,
    run_id: &str,
    chat_id: &str,
    memories: Option<&TurnMemories>,
) {
    let (definitions, listed, groups) =
        tools::offered(app, &options.tools, options.text.clone(), run_id, chat_id);
    request.subagent.open_groups = groups;
    request.auto_memory =
        memories.and_then(|memories| memory_prompt(memories, request.profile.tool_access, &listed));
    match request.profile.tool_access {
        ToolAccess::Native => request.tools = definitions,
        ToolAccess::Text => request.prompt_tools = listed,
        ToolAccess::Unavailable => {}
    }
}

/// The prompt's saved memories. Its guide names save_memory only when the model can call it.
fn memory_prompt(
    memories: &TurnMemories,
    access: ToolAccess,
    listed: &[PromptTool],
) -> Option<String> {
    let can_save = !matches!(access, ToolAccess::Unavailable)
        && listed.iter().any(|tool| tool.name == SAVE_MEMORY);
    let options = AutoMemoryOptions {
        proactive: memories.proactive,
        can_save,
    };
    render_auto_memory(&memories.user, &memories.project, options)
}

/// What the model hears about a browser it cannot use. An Intel Mac, with no build at all, hears nothing.
fn browser_absence(status: &DriverStatus) -> Option<BrowserAbsence> {
    match status {
        DriverStatus::Missing(_) | DriverStatus::Installing(_) => Some(BrowserAbsence::NotSetUp),
        DriverStatus::Unavailable(Unavailable::Sandbox { .. }) => Some(BrowserAbsence::Unavailable),
        DriverStatus::Ready { .. } | DriverStatus::Unavailable(Unavailable::Arch) => None,
    }
}

/// What the model hears this turn, after probing the sandbox again so a system fixed since the last turn shows.
pub(crate) async fn turn_browser_absence(
    installer: &ChromeInstaller,
    data_dir: &Path,
) -> Option<BrowserAbsence> {
    browser_absence(&installer.checked_status(data_dir).await)
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct AbortPayload {
    run_id: Option<String>,
    chat_id: Option<String>,
}

impl AbortPayload {
    /// The run when the window names one, else the chat's.
    fn target(self) -> Option<String> {
        self.run_id.or(self.chat_id)
    }
}

async fn abort(app: AppHandle, args: Vec<Value>) -> Result<Value, IpcError> {
    let target = match payload::<AbortPayload>(args) {
        Ok(stop) => stop.target(),
        Err(error) => return Ok(refused(error)),
    };
    let aborted = target.is_some_and(|target| app.state::<AppState>().agent.abort(&target));
    Ok(json!({ "success": true, "aborted": aborted }))
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", tag = "kind")]
enum ApprovePayload {
    #[serde(rename = "tool", rename_all = "camelCase")]
    Tool {
        approval_id: String,
        answer: ApprovalAnswer,
    },
    #[serde(rename = "research", rename_all = "camelCase")]
    Research {
        approval_id: String,
        plan: Option<ResearchPlan>,
    },
}

/// `kind` is left out for a tool's approval.
fn approval(args: Vec<Value>) -> Result<ApprovePayload, String> {
    let mut first = args.into_iter().next().unwrap_or(Value::Null);
    if let Some(fields) = first.as_object_mut() {
        fields.entry("kind").or_insert_with(|| json!("tool"));
    }
    payload(vec![first])
}

impl ApprovePayload {
    /// Hands the answer to the turn waiting on it. False when nothing waits on that id.
    fn resolve(self, prompts: &PromptBroker) -> bool {
        match self {
            Self::Tool {
                approval_id,
                answer,
            } => prompts.resolve_approval(&approval_id, answer),
            Self::Research { approval_id, plan } => {
                prompts.resolve_research_approval(&approval_id, plan)
            }
        }
    }
}

async fn approve(app: AppHandle, args: Vec<Value>) -> Result<Value, IpcError> {
    let resolved = match approval(args) {
        Ok(answer) => answer.resolve(app.state::<AppState>().agent.prompts()),
        Err(error) => return Ok(refused(error)),
    };
    Ok(json!({ "success": true, "resolved": resolved }))
}

/// Names a subagent by the id of the step that shows it.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SubagentStopPayload {
    step_id: String,
}

async fn subagent_stop(app: AppHandle, args: Vec<Value>) -> Result<Value, IpcError> {
    let stopped = match payload::<SubagentStopPayload>(args) {
        Ok(stop) => app.state::<AppState>().agent.stop_subagent(&stop.step_id),
        Err(error) => return Ok(refused(error)),
    };
    Ok(json!({ "success": true, "stopped": stopped }))
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SubagentMessagePayload {
    step_id: String,
    text: String,
}

async fn subagent_message(app: AppHandle, args: Vec<Value>) -> Result<Value, IpcError> {
    let queued = match payload::<SubagentMessagePayload>(args) {
        Ok(message) => app
            .state::<AppState>()
            .agent
            .message_subagent(&message.step_id, &message.text),
        Err(error) => return Ok(refused(error)),
    };
    Ok(json!({ "success": true, "queued": queued }))
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct AnswerPayload {
    question_id: String,
    reply: Option<UserReply>,
}

impl AnswerPayload {
    fn resolve(self, prompts: &PromptBroker) -> bool {
        prompts.resolve_answer(&self.question_id, self.reply)
    }
}

/// Where commands run, as the window read it for a waiting turn.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SandboxPayload {
    request_id: String,
    place: Option<CommandSandbox>,
    /// The window could not read the place.
    #[serde(default)]
    failed: bool,
}

async fn sandbox(app: AppHandle, args: Vec<Value>) -> Result<Value, IpcError> {
    Ok(resolve_sandbox(
        app.state::<AppState>().agent.prompts(),
        args,
    ))
}

/// Hands the window's answer to the waiting turn. An answer that cannot be read still ends the wait, as no answer.
fn resolve_sandbox(prompts: &PromptBroker, args: Vec<Value>) -> Value {
    let id = args
        .first()
        .and_then(|answer| answer["requestId"].as_str())
        .map(str::to_owned);
    match payload::<SandboxPayload>(args) {
        Ok(answer) => {
            let place = if answer.failed {
                Err(Unanswered)
            } else {
                Ok(answer.place)
            };
            let resolved = prompts.resolve_sandbox(&answer.request_id, place);
            json!({ "success": true, "resolved": resolved })
        }
        Err(error) => {
            if let Some(id) = id {
                prompts.resolve_sandbox(&id, Err(Unanswered));
            }
            refused(error)
        }
    }
}

async fn answer(app: AppHandle, args: Vec<Value>) -> Result<Value, IpcError> {
    let resolved = match payload::<AnswerPayload>(args) {
        Ok(answer) => answer.resolve(app.state::<AppState>().agent.prompts()),
        Err(error) => return Ok(refused(error)),
    };
    Ok(json!({ "success": true, "resolved": resolved }))
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use draggy_agent::task_manager::CancelSignal;

    use super::*;
    use crate::agent::host::AppClock;
    use crate::agent::prompts::Deadline;
    use crate::browser::chrome_install::Setup;
    use crate::browser::chrome_sandbox::Blocked;

    fn turn_json() -> Value {
        json!({
            "chatId": "chat-1",
            "workspaceId": "ws",
            "runId": "run-7",
            "correlationId": "c-1",
            "model": "@p/model",
            "profile": {
                "toolAccess": "native", "canThink": true, "efforts": ["low", "high"], "thinkingAllowed": true,
                "nativeVision": false, "promptProfile": "full", "sceneExample": true, "loopLimit": null, "maxContext": 32768,
                "fixedContext": "max", "constrainedToolCalls": true, "colibri": false
            },
            "messages": [{"id": "u1", "role": "user", "content": "Hello"}],
            "settings": {"effort": "medium", "allowMaxInChat": true, "webMode": "on", "customInstructions": ["Be brief."], "projectInstructions": "Cite in APA style."},
            "environment": {
                "webMode": "on", "hasFolder": true, "projectRoot": "/work/app", "codeExecution": true,
                "libraryReady": false, "hasSkills": true, "commandSandbox": "notSetUp", "sandboxNetwork": false
            },
            "permission": {"mode": "ask", "grants": [{"tool": "write_file", "target": "/work/app/a.txt"}], "rules": []},
            "isContinuation": false,
            "seed": null,
            "compaction": null,
            "contextBase": {"tokens": 1200.0, "chars": 4000},
            "plan": [{"id": "p1", "text": "Read", "status": "doing"}],
            "memory": {"path": "AGENTS.md", "text": "Use tabs."},
            "skills": [{"id": "s1", "name": "Review", "description": "Reviews", "surface": "code", "path": "/x", "source": "user"}],
            "unattended": false,
            "strings": {"approvalNeeded": "Besoin"},
            "errorPage": "https://docs.draggy.org/fr/error",
            "date": "Saturday, December 12, 2026",
            "now": "10:00",
            "hooks": {"user": [], "project": [], "untrusted": false, "unreadable": null, "loadError": null},
            "autoMemory": null
        })
    }

    #[test]
    fn the_hooks_and_memories_the_window_sends_read_as_the_turn_setup() {
        let path = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../shared/fixtures/turnsetup/hooksAndMemory.json"
        );
        let fixture: Value =
            serde_json::from_str(&std::fs::read_to_string(path).expect("fixture")).expect("json");
        for case in fixture["cases"].as_array().expect("cases") {
            let name = case["name"].as_str().unwrap_or_default();
            let sent = &case["expected"];
            let mut json = turn_json();
            json["hooks"] = sent["hooks"].clone();
            json["autoMemory"] = sent["autoMemory"].clone();
            let turn = read_turn(json.clone()).unwrap_or_else(|error| panic!("{name}: {error}"));
            let set = &turn.options.hooks.as_ref().expect("hooks").set;
            let commands = |entries: &[draggy_agent::hooks::HookEntry]| -> Vec<String> {
                entries.iter().map(|entry| entry.command.clone()).collect()
            };
            let sent_commands = |field: &str| -> Vec<String> {
                sent["hooks"][field]
                    .as_array()
                    .expect("entries")
                    .iter()
                    .map(|entry| entry["command"].as_str().expect("command").to_owned())
                    .collect()
            };
            assert_eq!(commands(&set.user), sent_commands("user"), "{name}");
            assert_eq!(commands(&set.project), sent_commands("project"), "{name}");
            assert_eq!(json!(set.untrusted), sent["hooks"]["untrusted"], "{name}");
            assert_eq!(json!(set.unreadable), sent["hooks"]["unreadable"], "{name}");
            assert_eq!(json!(set.load_error), sent["hooks"]["loadError"], "{name}");
            let titles: Option<Vec<String>> = turn.memories.as_ref().map(|memories| {
                memories
                    .user
                    .iter()
                    .map(|memory| memory.title.clone())
                    .collect()
            });
            let sent_titles: Option<Vec<String>> =
                sent["autoMemory"]["user"].as_array().map(|user| {
                    user.iter()
                        .map(|memory| memory["title"].as_str().expect("title").to_owned())
                        .collect()
                });
            assert_eq!(titles, sent_titles, "{name}");
            assert_eq!(
                turn.memories.as_ref().map(|memories| memories.proactive),
                sent["autoMemory"]["proactive"].as_bool(),
                "{name}"
            );

            // A setup that leaves either out, or names a hooks field otherwise, is refused rather than run without.
            let mut broken = json.clone();
            broken.as_object_mut().expect("setup").remove("hooks");
            assert!(read_turn(broken).is_err(), "{name}: no hooks");
            let mut broken = json.clone();
            broken.as_object_mut().expect("setup").remove("autoMemory");
            assert!(read_turn(broken).is_err(), "{name}: no memories");
            let mut broken = json.clone();
            let unreadable = broken["hooks"]
                .as_object_mut()
                .expect("hooks")
                .remove("unreadable")
                .expect("unreadable");
            broken["hooks"]["unreadableError"] = unreadable;
            assert!(read_turn(broken).is_err(), "{name}: a renamed field");
        }
    }

    fn read_setup(value: Value, browser_absence: Option<BrowserAbsence>) -> Result<Turn, String> {
        let basis = TurnBasis {
            run_id: "run-7".to_owned(),
            chat_id: value["chatId"].as_str().unwrap_or_default().to_owned(),
            messages: serde_json::from_value(value["messages"].clone()).unwrap_or_default(),
            is_continuation: false,
            seed: None,
            compaction: None,
            plan: serde_json::from_value(value["plan"].clone()).ok(),
        };
        payload::<TurnSetup>(vec![value]).and_then(|setup| setup.into_turn(basis, browser_absence))
    }

    fn read_turn(value: Value) -> Result<Turn, String> {
        read_setup(value, None)
    }

    #[test]
    fn a_turn_with_the_web_hears_why_the_browser_is_missing() {
        let heard = |value: Value, absence| {
            read_setup(value, absence)
                .expect("turn")
                .request
                .environment
                .browser_absence
        };
        for absence in [BrowserAbsence::NotSetUp, BrowserAbsence::Unavailable] {
            assert_eq!(heard(turn_json(), Some(absence)), Some(absence));
            let mut value = turn_json();
            value["settings"]["webMode"] = json!("off");
            assert_eq!(heard(value, Some(absence)), None);
        }
        assert_eq!(heard(turn_json(), None), None);
    }

    #[tokio::test]
    async fn each_turn_probes_the_sandbox_while_chrome_is_missing() {
        let dir = tempfile::tempdir().unwrap();
        let installer = ChromeInstaller::default();
        if !matches!(installer.status(dir.path()), DriverStatus::Missing(_)) {
            return;
        }
        turn_browser_absence(&installer, dir.path()).await;
        assert_eq!(installer.probes_run(), 1);
    }

    #[test]
    fn the_browser_status_decides_what_the_model_hears() {
        let setup = Setup {
            version: "1".to_owned(),
            bytes: 2,
            disk_bytes: 3,
            platform: "linux64".to_owned(),
            sha256: "ab".to_owned(),
            folder: PathBuf::from("/data"),
        };
        let blocked = Unavailable::Sandbox {
            cause: Blocked::AppArmor,
            installed: true,
        };
        let ready = DriverStatus::Ready {
            engine: "chrome-for-testing",
            version: None,
        };
        let heard: Vec<_> = [
            DriverStatus::Missing(setup.clone()),
            DriverStatus::Installing(setup),
            DriverStatus::Unavailable(blocked),
            DriverStatus::Unavailable(Unavailable::Arch),
            ready,
        ]
        .iter()
        .map(browser_absence)
        .collect();
        assert_eq!(
            heard,
            [
                Some(BrowserAbsence::NotSetUp),
                Some(BrowserAbsence::NotSetUp),
                Some(BrowserAbsence::Unavailable),
                None,
                None
            ]
        );
    }

    #[test]
    fn memory_on_offers_save_memory_and_the_prompt_names_it_only_when_offered() {
        let mut json = turn_json();
        json["permission"]["mode"] = json!("plan");
        json["autoMemory"] = json!({
            "user": [{"id": "m1", "title": "Lives in Lyon", "body": "Since 2020.", "updated": 1}],
            "project": [],
            "proactive": true
        });
        let turn = read_turn(json).expect("turn");
        assert!(turn.options.tools.save_memory && turn.options.tools.plan_mode);
        let memories = turn.memories.as_ref().expect("memories");
        let save = PromptTool {
            name: "save_memory".to_owned(),
            group: "memory".to_owned(),
            usage: String::new(),
            required: Vec::new(),
        };
        let offered = memory_prompt(memories, ToolAccess::Native, std::slice::from_ref(&save))
            .expect("a memory section");
        assert!(
            offered.contains("Lives in Lyon") && offered.contains("save_memory"),
            "{offered}"
        );
        for (access, listed) in [
            (ToolAccess::Native, &[][..]),
            (ToolAccess::Unavailable, std::slice::from_ref(&save)),
        ] {
            let prompt = memory_prompt(memories, access, listed).expect("a memory section");
            assert!(
                prompt.contains("Lives in Lyon") && !prompt.contains("save_memory"),
                "{prompt}"
            );
        }

        let off = read_turn(turn_json()).expect("turn");
        assert!(!off.options.tools.save_memory && off.memories.is_none());
    }

    #[test]
    fn a_run_payload_becomes_the_turn_its_tools_and_its_permission() {
        let turn = read_turn(turn_json()).expect("turn");
        assert_eq!(turn.run_id, "run-7");
        assert_eq!(turn.chat_id, "chat-1");
        let request = &turn.request;
        assert_eq!(request.profile.model, "@p/model");
        assert_eq!(request.profile.tool_access, ToolAccess::Native);
        assert_eq!(request.profile.prompt_profile, PromptProfile::Full);
        assert!(request.profile.scene_example);
        assert_eq!(request.profile.fixed_context, Some(FixedContext::Max));
        assert_eq!(request.settings.effort, Effort::Medium);
        assert_eq!(request.settings.web_mode, WebMode::On);
        assert_eq!(request.settings.custom_instructions, ["Be brief."]);
        assert_eq!(
            request.settings.project_instructions.as_deref(),
            Some("Cite in APA style.")
        );
        assert_eq!(
            request.environment.project_root.as_deref(),
            Some("/work/app")
        );
        assert_eq!(
            request.environment.command_sandbox,
            Some(CommandSandbox::NotSetUp)
        );
        assert_eq!(request.messages[0].content, "Hello");
        assert_eq!(
            request.memory.as_ref().map(|memory| memory.text.as_str()),
            Some("Use tabs.")
        );
        assert_eq!(request.skills[0].surface, Some(Surface::Code));
        assert_eq!(request.context_base.map(|base| base.chars), Some(4000));
        let permission = request.permission.as_ref().expect("permission");
        assert_eq!(permission.mode, PermissionMode::Ask);
        assert_eq!(
            permission.grants[0].target.as_deref(),
            Some("/work/app/a.txt")
        );
        // The loop asks about each command on this computer itself, from the place it is handed.
        assert!(!permission.host_commands);

        let setup = &turn.options.tools;
        assert_eq!(setup.workspace_id, "ws");
        assert_eq!(setup.project_root, Some(PathBuf::from("/work/app")));
        assert!(setup.web);
        assert!(setup.browser_actions);
        // No sandbox is set up: run_command still goes to the VM, and the loop asks to run each one here instead.
        assert_eq!(
            setup.commands,
            Commands {
                place: CommandPlace::Vm,
                offer_outside: false,
                elevate: false
            }
        );
        assert_eq!(turn.options.plan.as_ref().map(Vec::len), Some(1));
        assert_eq!(
            draggy_agent_tools::TextLookup::text(&turn.options.text, "approvalNeeded"),
            "Besoin"
        );
        // Read with a default, so a setup without it would only show as a link to nowhere.
        assert_eq!(turn.options.error_page, "https://docs.draggy.org/fr/error");
        // Every turn the chat owner starts is read here, so a Mac's turns hear that commands have no sandbox.
        assert_eq!(request.environment.no_sandbox, cfg!(target_os = "macos"));
    }

    #[test]
    fn yolo_runs_commands_here_and_a_ready_sandbox_takes_them_with_a_way_out() {
        let mut value = turn_json();
        value["permission"]["mode"] = json!("auto");
        value["environment"]["commandSandbox"] = json!("host");
        value["environment"]["canElevate"] = json!(true);
        let yolo = read_turn(value).expect("turn");
        assert_eq!(
            yolo.options.tools.commands,
            Commands {
                place: CommandPlace::Host,
                offer_outside: false,
                elevate: true
            }
        );
        let mut value = turn_json();
        value["environment"]["commandSandbox"] = json!("vm");
        value["environment"]["sandboxNetwork"] = json!(true);
        let turn = read_turn(value).expect("turn");
        assert_eq!(
            turn.options.tools.commands,
            Commands {
                place: CommandPlace::VmOnline,
                offer_outside: true,
                elevate: false
            }
        );
    }

    #[test]
    fn a_model_without_tools_gets_no_web_and_a_plain_chat_no_folder() {
        let mut value = turn_json();
        value["profile"]["toolAccess"] = json!("unavailable");
        value["environment"]["hasFolder"] = json!(false);
        let turn = read_turn(value).expect("turn");
        assert!(!turn.options.tools.web);
        assert_eq!(turn.options.tools.project_root, None);
        assert_eq!(turn.request.environment.project_root, None);
    }

    #[test]
    fn a_payload_the_channel_does_not_take_is_refused() {
        for (field, bad) in [("chatId", json!("")), ("model", json!(" "))] {
            let mut value = turn_json();
            value[field] = bad;
            assert!(read_turn(value).is_err(), "{field}");
        }
        for (path, bad) in [
            (["settings", "effort"], json!("extreme")),
            (["profile", "toolAccess"], json!("psychic")),
            (["profile", "fixedContext"], json!("huge")),
            (["permission", "mode"], json!("yolo")),
            (["environment", "commandSandbox"], json!("cloud")),
        ] {
            let mut value = turn_json();
            value[path[0]][path[1]] = bad;
            assert!(read_turn(value).is_err(), "{path:?}");
        }
        let mut value = turn_json();
        value.as_object_mut().expect("object").remove("profile");
        assert!(read_turn(value).is_err());
        assert!(read_turn(Value::Null).is_err());
    }

    #[test]
    fn subagent_settings_reach_the_turn_and_its_tools() {
        let defaults = read_turn(turn_json()).expect("turn");
        let config = &defaults.request.subagent;
        assert_eq!(config.depth, 0);
        assert!(config.settings.enabled);
        assert_eq!(config.settings.concurrency, 2);
        assert_eq!(config.settings.turn_limit, None);
        assert_eq!(config.allowed_groups, None);
        assert!(defaults.options.tools.subagents_enabled);
        assert!(defaults.options.tier_profiles.is_empty());

        let mut value = turn_json();
        value["settings"]["subagents"] = json!(true);
        value["settings"]["subagentConcurrency"] = json!(3);
        value["settings"]["subagentTurnLimit"] = json!(6);
        value["settings"]["subagentModelStrong"] = json!("@p/big");
        value["environment"]["allowedGroups"] = json!(["files", "agent"]);
        let mut strong = value["profile"].clone();
        strong["loopLimit"] = json!(12);
        strong["fixedContext"] = Value::Null;
        value["subagentProfiles"] = json!({ "@p/big": strong });
        let turn = read_turn(value).expect("turn");
        let config = &turn.request.subagent;
        assert_eq!(config.settings.concurrency, 3);
        assert_eq!(config.settings.turn_limit, Some(6));
        assert_eq!(
            config.settings.tier_models.strong.as_deref(),
            Some("@p/big")
        );
        assert_eq!(
            config.allowed_groups.as_deref(),
            Some(["files".to_owned(), "agent".to_owned()].as_slice())
        );
        assert_eq!(turn.options.tools.allowed_groups, config.allowed_groups);
        let profile = &turn.options.tier_profiles["@p/big"];
        assert_eq!(profile.model, "@p/big");
        assert_eq!(profile.loop_limit, Some(12));
        assert_eq!(profile.fixed_context, None);

        let mut off = turn_json();
        off["settings"]["subagents"] = json!(false);
        let off = read_turn(off).expect("turn");
        assert!(!off.request.subagent.settings.enabled);
        assert!(!off.options.tools.subagents_enabled);
        // A turn held to read-only tools cannot start a child, so the tool is not offered.
        let mut held = turn_json();
        held["environment"]["readOnlyTools"] = json!(true);
        let held = read_turn(held).expect("turn");
        assert!(held.request.subagent.read_only_tools);
        assert!(!held.options.tools.subagents_enabled);
        let mut broken = turn_json();
        broken["subagentProfiles"] = json!({ "@p/big": {"toolAccess": "psychic"} });
        assert!(read_turn(broken).is_err());
    }

    #[test]
    fn a_subagent_stop_and_message_name_their_step() {
        let stop: SubagentStopPayload = payload(vec![json!({"stepId": "run-1-3"})]).expect("stop");
        assert_eq!(stop.step_id, "run-1-3");
        let message: SubagentMessagePayload =
            payload(vec![json!({"stepId": "run-1-3", "text": "Also the host."})]).expect("message");
        assert_eq!(
            (message.step_id.as_str(), message.text.as_str()),
            ("run-1-3", "Also the host.")
        );
        assert!(payload::<SubagentStopPayload>(vec![json!({})]).is_err());
        assert!(payload::<SubagentMessagePayload>(vec![json!({"stepId": "s"})]).is_err());
    }

    #[test]
    fn a_stop_names_the_run_before_the_chat() {
        let both: AbortPayload =
            payload(vec![json!({"runId": "run-1", "chatId": "chat-1"})]).expect("abort");
        assert_eq!(both.target().as_deref(), Some("run-1"));
        let chat: AbortPayload = payload(vec![json!({"chatId": "chat-1"})]).expect("abort");
        assert_eq!(chat.target().as_deref(), Some("chat-1"));
        let none: AbortPayload = payload(vec![json!({})]).expect("abort");
        assert_eq!(none.target(), None);
    }

    /// Opens question `id` on a worker, as a turn does, and returns its answer once `answer` has run.
    fn waited<T: Send + 'static>(
        ask: impl FnOnce(&PromptBroker, &CancelSignal, &dyn Fn()) -> T + Send + 'static,
        answer: impl FnOnce(&PromptBroker) -> bool,
    ) -> (bool, T) {
        let broker = Arc::new(PromptBroker::default());
        let (shown, showing) = std::sync::mpsc::sync_channel(1);
        let worker = {
            let broker = Arc::clone(&broker);
            std::thread::spawn(move || {
                ask(&broker, &CancelSignal::new(), &|| {
                    shown.send(()).expect("shown")
                })
            })
        };
        showing.recv().expect("question shown");
        let resolved = answer(&broker);
        (resolved, worker.join().expect("worker"))
    }

    /// A command approved without a sandbox reaches this computer in a chat, a project and on an Intel Mac, and
    /// never the VM that is not there.
    #[test]
    fn an_approved_command_without_a_sandbox_runs_on_this_computer() {
        let reached = |chat: bool, sandbox: &str, name: &str| {
            let mut value = turn_json();
            value["permission"]["mode"] = json!("turbo");
            value["environment"]["commandSandbox"] = json!(sandbox);
            if chat {
                value["environment"]["hasFolder"] = json!(false);
                value["environment"]["projectRoot"] = Value::Null;
                value["environment"]["chatFolder"] = json!(true);
            }
            let commands = read_turn(value).expect("turn").options.tools.commands;
            crate::agent::commands::tests::ran(commands, name).0
        };
        for (chat, sandbox) in [(true, "notSetUp"), (false, "notSetUp"), (false, "mac")] {
            let case = format!("chat {chat} in {sandbox}");
            assert_eq!(
                reached(chat, sandbox, "request_outside_sandbox"),
                "here",
                "{case}"
            );
        }
        // The loop asks to run a command here instead; one that reaches the tools unasked stays in the VM.
        assert_eq!(reached(true, "notSetUp", "run_command"), "vm");
        assert_eq!(reached(false, "mac", "run_command"), "here");
    }

    #[test]
    fn where_commands_run_and_the_cards_setup_reach_the_waiting_turn() {
        let place = |id: &'static str| {
            move |broker: &PromptBroker, cancel: &CancelSignal, show: &dyn Fn()| {
                let deadline = Deadline {
                    clock: &AppClock(Instant::now()),
                    limit: Duration::from_secs(5),
                };
                broker.sandbox("run", id, cancel, deadline, show)
            }
        };
        let (resolved, got) = waited(place("x1"), |broker| {
            resolve_sandbox(
                broker,
                vec![json!({"requestId": "x1", "place": "notSetUp"})],
            ) == json!({"success": true, "resolved": true})
        });
        assert!(resolved);
        assert_eq!(got, Ok(Some(CommandSandbox::NotSetUp)));
        let unread = payload::<SandboxPayload>(vec![json!({"requestId": "x2", "place": null})]);
        assert_eq!(unread.expect("no place yet").place, None);
        // An answer the app cannot read ends the wait at once, as no answer.
        let (ended, got) = waited(place("x3"), |broker| {
            let refused = resolve_sandbox(
                broker,
                vec![json!({"requestId": "x3", "place": "elsewhere"})],
            );
            refused["success"] == false && broker.is_empty()
        });
        assert!(ended);
        assert_eq!(got, Err(Unanswered));
        // A read the window could not make is no answer too.
        let (resolved, got) = waited(place("x4"), |broker| {
            resolve_sandbox(
                broker,
                vec![json!({"requestId": "x4", "place": null, "failed": true})],
            ) == json!({"success": true, "resolved": true})
        });
        assert!(resolved);
        assert_eq!(got, Err(Unanswered));

        let (resolved, got) = waited(
            |broker, cancel, show| broker.approval("run", "a1", cancel, show),
            |broker| {
                approval(vec![json!({"approvalId": "a1", "answer": "sandbox"})])
                    .expect("the setup button")
                    .resolve(broker)
            },
        );
        assert!(resolved);
        assert_eq!(got, Some(ApprovalAnswer::Sandbox));
    }

    #[test]
    fn an_approval_reaches_the_waiting_turn() {
        let (resolved, got) = waited(
            |broker, cancel, show| broker.approval("run", "a1", cancel, show),
            |broker| {
                let stale = approval(vec![json!({"approvalId": "gone", "answer": "once"})]);
                assert!(!stale.expect("tool").resolve(broker));
                approval(vec![json!({"approvalId": "a1", "answer": "workspace"})])
                    .expect("tool")
                    .resolve(broker)
            },
        );
        assert!(resolved);
        assert_eq!(got, Some(ApprovalAnswer::Workspace));
        assert!(approval(vec![json!({"approvalId": "a1", "answer": "maybe"})]).is_err());
        assert!(
            approval(vec![
                json!({"approvalId": "a1", "kind": "vote", "answer": "no"})
            ])
            .is_err()
        );
    }

    #[test]
    fn a_research_plan_comes_back_edited_or_cancelled() {
        let (resolved, got) = waited(
            |broker, cancel, show| broker.research_plan("run", "p1", cancel, show),
            |broker| {
                approval(vec![json!({
                    "approvalId": "p1", "kind": "research",
                    "plan": {"question": "Which?", "subQuestions": ["A"], "depth": "quick", "sources": ["web"]}
                })])
                .expect("research")
                .resolve(broker)
            },
        );
        assert!(resolved);
        assert_eq!(
            got.map(|plan| plan.sub_questions),
            Some(vec!["A".to_owned()])
        );
        let (resolved, got) = waited(
            |broker, cancel, show| broker.research_plan("run", "p2", cancel, show),
            |broker| {
                approval(vec![
                    json!({"approvalId": "p2", "kind": "research", "plan": null}),
                ])
                .expect("cancelled")
                .resolve(broker)
            },
        );
        assert!(resolved);
        assert_eq!(got, None);
    }

    #[test]
    fn an_answer_carries_a_reply_or_a_dismissal() {
        let (resolved, got) = waited(
            |broker, cancel, show| broker.question("run", "q1", cancel, show),
            |broker| {
                payload::<AnswerPayload>(vec![json!({
                    "questionId": "q1", "reply": {"choices": ["Blue"], "text": ""}
                })])
                .expect("reply")
                .resolve(broker)
            },
        );
        assert!(resolved);
        assert_eq!(
            got.map(|reply| reply.choices),
            Some(vec!["Blue".to_owned()])
        );
        let (resolved, got) = waited(
            |broker, cancel, show| broker.question("run", "q2", cancel, show),
            |broker| {
                payload::<AnswerPayload>(vec![json!({"questionId": "q2", "reply": null})])
                    .expect("dismissed")
                    .resolve(broker)
            },
        );
        assert!(resolved);
        assert_eq!(got, None);
        assert!(payload::<AnswerPayload>(vec![json!({"reply": null})]).is_err());
    }

    /// `shared/fixtures/tools/file-tools-place.json`: from the environment the window sends, the file tools a turn gets
    /// and the workspace the app's file channels act for.
    #[test]
    fn the_file_tools_act_where_the_web_loop_s_do() {
        use draggy_agent_tools::ToolGroup;

        use crate::ipc::files::{ChatFiles, Quiet};

        let fixture: Value = serde_json::from_str(include_str!(
            "../../../../shared/fixtures/tools/file-tools-place.json"
        ))
        .unwrap();
        let data = tempfile::tempdir().unwrap();
        let runtime = tauri::async_runtime::handle().inner().clone();
        for case in fixture["cases"].as_array().unwrap() {
            let input = &case["input"];
            let mut value = turn_json();
            for key in ["environment", "workspaceId", "chatId"] {
                value[key] = input[key].clone();
            }
            let turn = read_turn(value).expect("turn");
            let mut workspace = Value::Null;
            let group = tools::files_group(
                &turn.options.tools,
                &turn.chat_id,
                &runtime,
                |place, chat| {
                    workspace = json!(place);
                    ChatFiles::at(data.path(), place, chat, Box::new(Quiet))
                },
            );
            let mut offered: Vec<String> = group
                .iter()
                .flat_map(|group| group.specs())
                .map(|spec| spec.name().to_owned())
                .collect();
            // `repo_map` and `code_search` mount wherever the file tools do, in their own group.
            if group.is_some() {
                offered.extend(
                    draggy_agent_tools::parse_specs(include_str!(
                        "../../../../shared/tools/repomap.json"
                    ))
                    .iter()
                    .map(|spec| spec.name().to_owned()),
                );
            }
            offered.sort();
            let expected = &case["expected"];
            assert_eq!(
                json!({"tools": offered, "workspace": workspace}),
                json!({"tools": expected["tools"], "workspace": expected["workspace"]}),
                "{}",
                case["name"]
            );
        }
    }

    #[test]
    fn tool_setup_carries_command_gating_chat_folder_and_research_limits() {
        let chat_in_folder = read_turn(turn_json()).expect("chat in folder");
        assert_eq!(chat_in_folder.options.tools.can_run_commands, Some(false));
        // `canRunCommands` in commands.ts: a turn without a folder for commands, or held to read-only tools, gets no
        // command tools at all, so a request to leave the sandbox it names anyway has nothing to run on.
        for (key, value) in [("hasFolder", json!(false)), ("readOnlyTools", json!(true))] {
            let mut held = turn_json();
            held["environment"]["canRunCommands"] = json!(true);
            held["environment"]["commandSandbox"] = json!("vm");
            held["environment"][key] = value;
            let held = read_turn(held).expect("turn");
            assert_eq!(held.options.tools.can_run_commands, Some(false), "{key}");
        }

        let mut code_turn = turn_json();
        code_turn["environment"]["canRunCommands"] = json!(true);
        code_turn["environment"]["researchModelStart"] = json!(false);
        code_turn["environment"]["researchMaxDepth"] = json!("quick");
        let code = read_turn(code_turn).expect("code turn");
        assert_eq!(code.options.tools.can_run_commands, Some(true));
        assert_eq!(code.options.tools.research_model_start, Some(false));
        assert_eq!(code.options.tools.research_max_depth, Some(Depth::Quick));

        let mut scratch = turn_json();
        scratch["environment"]["hasFolder"] = json!(false);
        scratch["environment"]["projectRoot"] = Value::Null;
        scratch["environment"]["chatFolder"] = json!(true);
        scratch["environment"]["commandSandbox"] = json!("vm");
        scratch["environment"]["sandboxNetwork"] = json!(true);
        let scratch_turn = read_turn(scratch).expect("chat folder turn");
        assert_eq!(scratch_turn.options.tools.can_run_commands, Some(true));
        assert!(scratch_turn.options.tools.chat_folder);
        assert_eq!(scratch_turn.options.tools.commands.place, CommandPlace::Vm);

        // Without a sandbox a chat's command is asked about and run here like a project's, not sent to a missing VM.
        let mut unready = turn_json();
        unready["environment"]["hasFolder"] = json!(false);
        unready["environment"]["projectRoot"] = Value::Null;
        unready["environment"]["chatFolder"] = json!(true);
        unready["permission"]["mode"] = json!("turbo");
        let unready = read_turn(unready).expect("chat folder turn");
        assert_eq!(
            unready.request.environment.command_sandbox,
            Some(CommandSandbox::NotSetUp)
        );
        assert_eq!(unready.options.tools.commands.place, CommandPlace::Vm);
        assert!(!unready.options.tools.commands.offer_outside);
    }

    #[test]
    fn research_approver_adds_and_emits_a_plan_step_before_waiting() {
        use std::sync::mpsc;

        use draggy_agent::agent_loop::{IdSource, ToolContext};
        use draggy_agent_tools::research::ResearchApprover;
        use draggy_research::types::{ResearchPlan, SourceKind};

        use crate::agent::RunContext;
        use crate::agent::events::{EventBody, EventEmitter, KeptEvents};
        use crate::agent::tools::AppResearchApprover;

        struct FixedIds(u32);
        impl IdSource for FixedIds {
            fn next_id(&mut self) -> String {
                self.0 += 1;
                format!("step-{}", self.0)
            }
        }

        let kept = Arc::new(KeptEvents::default());
        let prompts = Arc::new(PromptBroker::default());
        let run = RunContext {
            run_id: "run-r".to_owned(),
            chat_id: "chat-r".to_owned(),
            cancel: CancelSignal::new(),
            prompts: Arc::clone(&prompts),
            events: EventEmitter {
                run_id: "run-r".to_owned(),
                chat_id: "chat-r".to_owned(),
                sink: Arc::clone(&kept) as Arc<dyn crate::agent::events::EventSink>,
            },
            windows: Arc::default(),
            browser_used: Arc::default(),
        };
        let approver = AppResearchApprover {
            run,
            max_depth: Some(Depth::Standard),
        };
        let plan = ResearchPlan {
            question: "Which engine is faster?".to_owned(),
            sub_questions: vec!["Latency | How fast is it?".to_owned()],
            topics: vec!["Latency".to_owned()],
            depth: Depth::Quick,
            sources: vec![SourceKind::Web],
        };
        let (done_tx, done_rx) = mpsc::channel();
        let kept_for_thread = Arc::clone(&kept);
        let worker = std::thread::spawn(move || {
            let mut steps = Vec::new();
            let mut ids = FixedIds(0);
            let cancel = CancelSignal::new();
            let mut ctx = ToolContext {
                steps: &mut steps,
                ids: &mut ids,
                cancel: &cancel,
                plan: None,
                images: Vec::new(),
                show: None,
            };
            let text = AppText(Arc::new(HashMap::from([(
                "researchPlanTitle".to_owned(),
                "Research plan".to_owned(),
            )])));
            let approved = approver.approve_in(&plan, &mut ctx, &text);
            let _ = done_tx.send((approved, steps));
        });
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
        loop {
            let events = kept_for_thread.0.lock().expect("kept").clone();
            if let Some(id) = events.iter().find_map(|event| match &event.body {
                EventBody::ResearchPlan { id, .. } => Some(id.clone()),
                _ => None,
            }) {
                let has_step = events.iter().any(|event| match &event.body {
                    EventBody::Steps { steps } => steps.iter().any(|step| {
                        step.kind == "research_plan"
                            && step.id.as_deref() == Some(id.as_str())
                            && step.is_complete == Some(false)
                            && step.extra.contains_key("researchPlan")
                            && step.extra.get("researchMaxDepth") == Some(&json!("standard"))
                    }),
                    _ => false,
                });
                assert!(has_step, "research_plan step must be emitted while waiting");
                assert!(prompts.resolve_research_approval(&id, None));
                break;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "timed out waiting for researchPlan event"
            );
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        worker.join().expect("worker");
        let (approved, steps) = done_rx.recv().expect("result");
        assert!(approved.is_none());
        assert_eq!(steps.len(), 1);
        assert_eq!(steps[0].kind, "research_plan");
        assert_eq!(steps[0].is_complete, Some(true));
        assert_eq!(steps[0].reply, Some(json!("cancelled")));
    }
}
