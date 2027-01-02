//! The tools a turn in the app may call: the shared groups of `draggy-agent-tools`, over the app's own services where
//! the window uses them too, and the groups only the app has, which reach the user or the app's panes.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};

use draggy_agent::agent_loop::{ToolContext, ToolRuntime};
use draggy_agent::prompts::PromptTool;
use draggy_agent::resume::{SearchStep, StepQuestion};
use draggy_agent::task_manager::CancelSignal;
use draggy_agent::tool_channel::{FunctionDefinition, ToolDefinition};
use draggy_agent_tools::files::FilesGroup;
use draggy_agent_tools::git::GitGroup;
use draggy_agent_tools::mcp_schema::short_form;
use draggy_agent_tools::memory::{MemoryGroup, SaveMemory, StorageChatSearch, StorageMemoryStore};
use draggy_agent_tools::plan::PlanGroup;
use draggy_agent_tools::repomap::RepoMapGroup;
use draggy_agent_tools::research::ResearchGroup;
use draggy_agent_tools::skills::{FsSkillSource, SkillsGroup};
use draggy_agent_tools::video::{ChatVideo, VideoGroup};
use draggy_agent_tools::web::{KeylessSearch, WebGroup};
use draggy_agent_tools::{
    TextLookup, ToolGroup, ToolRegistry, ToolSpec, WorkspaceContext, parse_specs,
};
use draggy_research::store::{OwnedSqliteResearchStore, SqliteResearchStore};
use draggy_research::types::{Depth, ResearchPlan};
use draggy_tools::fs_guard::Guard;
use draggy_web::page::PageCache;
use serde_json::{Value, json};
use tauri::{AppHandle, Manager};

use super::events::{EventBody, EventEmitter, KeptEvents};
use super::host::AppText;
use super::prompts::{QuestionItem, UserQuestion, UserReply};
use super::{RunContext, media};
use crate::AppState;
use crate::ipc::files::ChatFiles;
use crate::ipc::research::LiveSlot;
use crate::run_clock::RunClock;

type AppResearch = ResearchGroup<OwnedSqliteResearchStore, RunClock>;

/// What decides a turn's tools and where they work.
#[derive(Debug, Clone, Default)]
pub struct ToolSetup {
    pub workspace_id: String,
    /// The project folder of a Code chat; without one there are no file, command or git tools.
    pub project_root: Option<PathBuf>,
    /// Web access is on.
    pub web: bool,
    /// The user's Browser actions switch: the extra browser tools beyond the snapshot refs.
    pub browser_actions: bool,
    /// The model can read pictures.
    pub vision: bool,
    /// Where commands run and which command tools are offered.
    pub commands: super::commands::Commands,
    /// Whether `run_command` and the task tools are offered. `None` matches `project_root.is_some()`.
    pub can_run_commands: Option<bool>,
    /// The chat has a folder of its own, where created files go.
    pub chat_folder: bool,
    /// Whether the model may call `start_research` itself. `None` allows it.
    pub research_model_start: Option<bool>,
    /// The deepest research the user allows.
    pub research_max_depth: Option<Depth>,
    pub image_ready: bool,
    pub library_ready: bool,
    /// The chat's pictures and videos, from `media::chat_images` and `media::chat_videos` of its messages.
    pub images: Vec<media::ChatImage>,
    pub videos: Vec<ChatVideo>,
    /// How many pages the chat's earlier replies read, which this turn's marks number on from.
    pub cited_pages: usize,
    /// Nobody is there to answer questions.
    pub unattended: bool,
    /// Whether `run_subagent` is offered: subagents are on and the turn may change files.
    pub subagents_enabled: bool,
    /// The only tool groups the turn may use, when the window limits them.
    pub allowed_groups: Option<Vec<String>>,
    /// Memory is on, so the model may save memories.
    pub save_memory: bool,
    /// Plan mode, where `save_memory` saves nothing.
    pub plan_mode: bool,
}

/// Pages read by the app's turns, kept across them.
fn page_cache() -> Arc<Mutex<PageCache>> {
    static CACHE: OnceLock<Arc<Mutex<PageCache>>> = OnceLock::new();
    Arc::clone(CACHE.get_or_init(|| Arc::new(Mutex::new(PageCache::new()))))
}

/// The registry of one turn in the app. `research` is the turn's research run, which the app's research channels
/// share; a registry built only to list the tools leaves it out.
pub fn app_registry(
    app: &AppHandle,
    setup: &ToolSetup,
    run: &RunContext,
    text: AppText,
    research: Option<LiveSlot>,
) -> ToolRegistry {
    let registry = registry_for(app, setup, run, text, true, research);
    match &setup.allowed_groups {
        Some(groups) => registry.with_allowed_groups(groups.clone()),
        None => registry,
    }
}

/// A fresh registry for a subagent, of the groups a child may get only. It shares no state with its parent's, such as
/// the chat's research session; the host narrows it to the child's groups.
pub fn app_registry_for_child(
    app: &AppHandle,
    setup: &ToolSetup,
    run: &RunContext,
    text: AppText,
) -> ToolRegistry {
    registry_for(app, setup, run, text, false, None)
}

/// The app's groups. A child's leaves out every group a subagent may not have, with `run_subagent` among them.
fn registry_for(
    app: &AppHandle,
    setup: &ToolSetup,
    run: &RunContext,
    text: AppText,
    parent: bool,
    research_slot: Option<LiveSlot>,
) -> ToolRegistry {
    let state = app.state::<AppState>();
    let runtime = tauri::async_runtime::handle().inner().clone();
    let mut registry = ToolRegistry::new();
    if parent {
        registry = registry
            .with_group(PlanGroup::new())
            .with_group(AskUserGroup::new(run.clone(), setup.unattended));
    }
    registry = registry.with_group(SkillsGroup::new(
        Box::new(skill_source(app, setup.project_root.clone())),
        setup.workspace_id.clone(),
    ));
    if parent && setup.subagents_enabled {
        registry = registry.with_group(SubagentSpecGroup::default());
    }
    if let Some(storage) = state.storage.handle() {
        if parent {
            let memory = MemoryGroup::new(
                Box::new(StorageChatSearch(Arc::clone(&storage))),
                Some(run.chat_id.clone()),
            );
            registry = registry.with_group(if setup.save_memory {
                memory.with_save_memory(SaveMemory {
                    store: Box::new(StorageMemoryStore(Arc::clone(&storage))),
                    workspace_id: Some(setup.workspace_id.clone()),
                    project_root: setup.project_root.clone(),
                    plan_mode: setup.plan_mode,
                })
            } else {
                memory
            });
        }
        if setup.web {
            let mut research =
                ResearchGroup::new(SqliteResearchStore::new(Arc::clone(&storage)), RunClock)
                    .with_workspace(setup.workspace_id.clone())
                    .with_chat(run.chat_id.clone())
                    .with_model_start(setup.research_model_start != Some(false))
                    .with_approver(Arc::new(AppResearchApprover {
                        run: run.clone(),
                        max_depth: setup.research_max_depth,
                    }))
                    .with_prior_search(storage);
            if let Some(depth) = setup.research_max_depth {
                research = research.with_max_depth(depth);
            }
            if let Some(slot) = research_slot {
                research = shared_research(app, research, slot);
            }
            if let Some(source) = crate::ipc::web::page_source() {
                let mut web =
                    WebGroup::new(source, runtime.clone()).with_shared_cache(page_cache());
                if parent {
                    web = web
                        .with_research(research.web_hook())
                        .with_marks(setup.cited_pages);
                }
                if let (Some(engine), Some(http)) =
                    (crate::ipc::web::engine(app), crate::ipc::web::http())
                {
                    let version = app.package_info().version.to_string();
                    web = web.with_search(Arc::new(KeylessSearch::new(
                        engine,
                        http.clone(),
                        version,
                    )));
                }
                registry = registry.with_group(web);
            }
            if parent {
                registry = registry.with_group(research);
            }
        }
    }
    if parent && setup.web && crate::ipc::browser::driver_available(app) {
        registry = registry.with_group(super::browser::BrowserGroup::new(
            app.clone(),
            run.clone(),
            setup.browser_actions,
            setup.vision,
        ));
    }
    if let Some(mut files) = files_group(setup, &run.chat_id, &runtime, |workspace, chat| {
        ChatFiles::new(app, workspace, chat)
    }) {
        // As `lspCheck` in files.ts: a project's language servers, held off this computer's project code in the sandbox.
        if let Some(root) = setup.project_root.as_ref().filter(|_| !setup.chat_folder) {
            let sandboxed = setup.commands.place != super::commands::CommandPlace::Host;
            files = files
                .with_diagnostics(crate::ipc::lsp::diagnostics(app, root, &runtime, sandboxed));
        }
        registry = registry.with_group(files);
    }
    if let Some(root) = &setup.project_root {
        let project = project_context(root, state.storage.data_dir(), runtime.clone());
        registry = registry.with_group(GitGroup::new(project));
        registry = registry.with_group(draggy_agent_tools::github::GithubGroup::for_project(
            root.clone(),
            runtime.clone(),
            crate::ipc::github::token_source(app),
        ));
    }
    // `repo_map` and `code_search`, as files.ts offers them: a project's folder or a chat's own.
    let place = if setup.chat_folder {
        let workspace = format!("chat:{}", run.chat_id);
        ChatFiles::new(app, &workspace, &run.chat_id)
            .folder()
            .map(|root| (workspace, root))
    } else {
        setup
            .project_root
            .clone()
            .map(|root| (setup.workspace_id.clone(), root))
    };
    if let Some((workspace, root)) = place
        && let Some(index) = crate::ipc::repomap::index(app, &workspace, &root)
    {
        registry = registry.with_group(
            RepoMapGroup::new(index)
                .with_embedder(crate::ipc::library::code_embedder(app, runtime.clone())),
        );
    }
    let output = media::Output::of(
        setup.project_root.is_some(),
        setup.chat_folder,
        &setup.workspace_id,
        &run.chat_id,
    );
    if parent {
        registry = registry.with_group(media::ImageGroup::new(
            app,
            run,
            output.clone(),
            setup.images.clone(),
            setup.image_ready,
            setup.vision,
        ));
    }
    if setup.library_ready {
        registry = registry.with_group(media::LibraryGroup::new(app, &setup.workspace_id));
    }
    if let Some(documents) = media::documents_group(app, &output) {
        registry = registry.with_group(documents);
    }
    if parent && setup.vision && !setup.videos.is_empty() {
        let mut video = VideoGroup::new(
            Box::new(media::AppVideo::new(app)),
            setup.videos.clone(),
            true,
        );
        if let Some(root) = &setup.project_root {
            let project = project_context(root, state.storage.data_dir(), runtime.clone());
            video = video.with_project(project.root, project.guard);
        }
        registry = registry.with_group(video);
    }
    let command_root = if setup
        .can_run_commands
        .unwrap_or(setup.project_root.is_some())
    {
        setup.project_root.clone().or_else(|| {
            setup
                .chat_folder
                .then(|| {
                    let dir = state.storage.chat_dir(&run.chat_id)?;
                    let _ = std::fs::create_dir_all(&dir);
                    Some(dir)
                })
                .flatten()
        })
    } else {
        None
    };
    // Last, so MCP tool names are chosen around every built-in one.
    super::commands::with_command_tools(
        registry,
        app,
        run,
        command_root.as_deref(),
        setup.commands,
        &setup.workspace_id,
    )
    .with_text(text)
}

/// Puts the turn's run in `slot`, which the research channels find by the run's id once it shows, so the card's Stop
/// and the library act on the session the turn holds. Every change to the run reaches the windows.
fn shared_research(app: &AppHandle, research: AppResearch, slot: LiveSlot) -> AppResearch {
    let app = app.clone();
    let listened = Arc::clone(&slot);
    research
        .with_session(slot)
        .with_on_update(Box::new(move |step| {
            if let Some(run_id) = step.id.as_deref() {
                crate::ipc::research::SESSIONS.adopt(run_id, &listened);
            }
            crate::ipc::research::push_run(&app, &listened);
        }))
}

/// What run `run_id` of `chat_id` offers the model: native definitions, the text-mode prompt's tools and their groups.
/// Read from a registry built before the run's own; it waits on the MCP host, so never on the async runtime.
pub fn offered(
    app: &AppHandle,
    setup: &ToolSetup,
    text: AppText,
    run_id: &str,
    chat_id: &str,
) -> (Vec<ToolDefinition>, Vec<PromptTool>, Vec<String>) {
    let detached = RunContext {
        run_id: run_id.to_owned(),
        chat_id: chat_id.to_owned(),
        cancel: CancelSignal::new(),
        prompts: Arc::default(),
        events: EventEmitter {
            run_id: run_id.to_owned(),
            chat_id: chat_id.to_owned(),
            sink: Arc::new(KeptEvents::default()),
        },
        windows: Arc::default(),
        browser_used: Arc::default(),
    };
    let registry = app_registry(app, setup, &detached, text, None);
    let (definitions, prompt_tools) = listed(&registry);
    let mut groups: Vec<String> = Vec::new();
    for tool in &prompt_tools {
        if !groups.contains(&tool.group) {
            groups.push(tool.group.clone());
        }
    }
    (definitions, prompt_tools, groups)
}

/// A registry's tools as native definitions, and as a text-mode prompt lists them.
pub fn listed(registry: &ToolRegistry) -> (Vec<ToolDefinition>, Vec<PromptTool>) {
    let prompt_tools = registry
        .specs()
        .into_iter()
        .map(|spec| PromptTool {
            name: spec.name().to_owned(),
            group: registry.group(spec.name()).unwrap_or_default().to_owned(),
            usage: usage(registry, spec),
            required: spec
                .required_args()
                .into_iter()
                .map(str::to_owned)
                .collect(),
        })
        .collect();
    (registry.definitions(), prompt_tools)
}

/// What a text-mode prompt says of a tool. No list shows a connected tool's arguments there, so they come first.
fn usage(registry: &ToolRegistry, spec: &ToolSpec) -> String {
    let FunctionDefinition {
        description,
        parameters,
        ..
    } = &spec.definition.function;
    if registry.group(spec.name()) == Some("external") {
        format!("{} → {description}", short_form(parameters))
    } else {
        description.clone()
    }
}

/// `run_subagent`, offered from the shared spec. The loop runs it with the turn's subagent host, never through here.
pub struct SubagentSpecGroup {
    specs: Vec<ToolSpec>,
}

impl Default for SubagentSpecGroup {
    fn default() -> Self {
        Self {
            specs: parse_specs(include_str!("../../../../shared/tools/agent.json")),
        }
    }
}

impl ToolGroup for SubagentSpecGroup {
    fn group(&self) -> &'static str {
        "agent"
    }

    fn specs(&self) -> &[ToolSpec] {
        &self.specs
    }

    fn run(
        &mut self,
        name: &str,
        _args: &Value,
        _ctx: &mut ToolContext<'_>,
        _text: &dyn TextLookup,
    ) -> String {
        format!("TOOL RESULT ({name}): Subagents are not available in this turn.")
    }
}

/// The app's skill library, the user's skills and the project's `.draggy/skills`, with the user's switches.
pub fn skill_source(app: &AppHandle, project: Option<PathBuf>) -> FsSkillSource {
    let (roots, switches) = crate::ipc::skills::agent_roots(app, project);
    FsSkillSource::new(roots, switches)
}

/// A project's folder for the tools that read it here, with Draggy's own data folder kept out as the app's file and
/// git channels keep it out. A project can contain it, as a home folder does.
pub(crate) fn project_context(
    root: &Path,
    data: &Path,
    runtime: tokio::runtime::Handle,
) -> WorkspaceContext {
    WorkspaceContext::new(root.to_path_buf(), runtime).with_guard(Guard::new([data.to_path_buf()]))
}

/// A turn's file tools, acting through the app's file channels where `workspaceOf` in files.ts puts them: a chat's own
/// folder, `chat:<id>`, first, else the project under its workspace. None where the window offers none.
pub(crate) fn files_group(
    setup: &ToolSetup,
    chat: &str,
    runtime: &tokio::runtime::Handle,
    files: impl FnOnce(&str, &str) -> ChatFiles,
) -> Option<FilesGroup> {
    if setup.chat_folder {
        let channels = files(&format!("chat:{chat}"), chat);
        // Rooted where the channels write; there is no project there, so no folder rules either.
        let group = FilesGroup::new(WorkspaceContext::new(channels.folder()?, runtime.clone()))
            .without_folder_rules();
        return Some(group.with_channels(Box::new(channels)));
    }
    let root = setup.project_root.as_ref()?;
    let group = FilesGroup::new(WorkspaceContext::new(root.clone(), runtime.clone()));
    Some(group.with_channels(Box::new(files(&setup.workspace_id, chat))))
}

/// Puts a drafted research plan to the user, who may edit it or cancel the run.
pub struct AppResearchApprover {
    pub run: RunContext,
    /// The deepest research the settings allow, so the card offers nothing above it.
    pub max_depth: Option<Depth>,
}

/// Plain-text summary of a research plan, matching `planText` in `app/src/tools/research.ts`.
fn research_plan_text(plan: &ResearchPlan) -> String {
    let minutes = (plan.depth.spec().wall_ms + 30_000) / 60_000;
    let sources: Vec<&str> = plan.sources.iter().map(|source| source.as_str()).collect();
    let mut lines = Vec::with_capacity(plan.sub_questions.len() + 2);
    lines.push(plan.question.clone());
    for (index, item) in plan.sub_questions.iter().enumerate() {
        lines.push(format!("{}. {item}", index + 1));
    }
    lines.push(format!(
        "{}, up to {minutes} min, sources: {}",
        plan.depth.as_str(),
        sources.join(", ")
    ));
    lines.join("\n")
}

impl draggy_agent_tools::research::ResearchApprover for AppResearchApprover {
    fn approve(&self, plan: &ResearchPlan) -> Option<ResearchPlan> {
        let run = &self.run;
        let id = format!("{}-plan-{}", run.run_id, plan_number());
        run.prompts
            .research_plan(&run.run_id, &id, &run.cancel, || {
                run.events.emit(EventBody::ResearchPlan {
                    id: id.clone(),
                    plan: plan.clone(),
                });
            })
    }

    fn approve_in(
        &self,
        plan: &ResearchPlan,
        ctx: &mut ToolContext<'_>,
        text: &dyn TextLookup,
    ) -> Option<ResearchPlan> {
        let run = &self.run;
        let id = ctx.new_id();
        let mut question_extra = serde_json::Map::new();
        question_extra.insert("id".to_owned(), json!(id));
        question_extra.insert("options".to_owned(), json!(["approve"]));
        question_extra.insert("multiple".to_owned(), json!(false));
        let mut step_extra = serde_json::Map::new();
        step_extra.insert("researchPlan".to_owned(), json!(plan));
        if let Some(depth) = self.max_depth {
            step_extra.insert("researchMaxDepth".to_owned(), json!(depth));
        }
        ctx.steps.push(SearchStep {
            id: Some(id.clone()),
            kind: "research_plan".to_owned(),
            content: Some(text.text("researchPlanTitle")),
            is_complete: Some(false),
            question: Some(StepQuestion {
                text: research_plan_text(plan),
                more: None,
                extra: question_extra,
            }),
            extra: step_extra,
            ..SearchStep::default()
        });
        let snapshot = ctx.steps.clone();
        let approved = run.prompts.research_plan(&run.run_id, &id, ctx.cancel, || {
            run.events.emit(EventBody::Steps { steps: snapshot });
            run.events.emit(EventBody::ResearchPlan {
                id: id.clone(),
                plan: plan.clone(),
            });
        });
        if let Some(step) = ctx
            .steps
            .iter_mut()
            .find(|step| step.id.as_deref() == Some(id.as_str()))
        {
            step.reply = Some(approved.as_ref().map_or_else(
                || json!("cancelled"),
                |plan| {
                    json!({
                        "choices": ["approve"],
                        "text": serde_json::to_string(plan).unwrap_or_default(),
                    })
                },
            ));
            step.is_complete = Some(true);
        }
        approved
    }
}

/// A count that keeps plan question ids apart within a run.
fn plan_number() -> u64 {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    NEXT.fetch_add(1, std::sync::atomic::Ordering::SeqCst)
}

const MAX_OPTIONS: usize = 8;
const MAX_FOLLOW_UPS: usize = 4;

/// `ask_user` of `app/src/tools/plan.ts`: a question card in the timeline, answered in the window.
pub struct AskUserGroup {
    specs: Vec<ToolSpec>,
    run: RunContext,
    unattended: bool,
}

impl AskUserGroup {
    pub fn new(run: RunContext, unattended: bool) -> Self {
        Self {
            specs: parse_specs(include_str!("../../../../shared/tools/ask.json")),
            run,
            unattended,
        }
    }
}

/// The options of a question: a list, or lines with any bullet or number taken off.
fn read_options(raw: Option<&Value>) -> Vec<String> {
    let lines: Vec<String> = match raw {
        Some(Value::Array(items)) => items.iter().map(js_string).collect(),
        Some(Value::String(text)) => text.split('\n').map(str::to_owned).collect(),
        Some(Value::Null) | None => Vec::new(),
        Some(other) => vec![js_string(other)],
    };
    lines
        .iter()
        .map(|line| strip_bullet(line).trim().to_owned())
        .filter(|line| !line.is_empty())
        .take(MAX_OPTIONS)
        .collect()
}

/// `String(value)` for the values a model sends.
fn js_string(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        Value::Null => "null".to_owned(),
        other => other.to_string(),
    }
}

/// `/^\s*(?:[-*]|\d+[.)])\s*/`
fn strip_bullet(line: &str) -> &str {
    let rest = line.trim_start();
    let after = if let Some(rest) = rest.strip_prefix(['-', '*']) {
        rest
    } else {
        let digits = rest.len()
            - rest
                .trim_start_matches(|letter: char| letter.is_ascii_digit())
                .len();
        match rest[digits..].strip_prefix(['.', ')']) {
            Some(rest) if digits > 0 => rest,
            _ => return line,
        }
    };
    after.trim_start()
}

fn read_item(text: String, options: Option<&Value>, multiple: bool) -> QuestionItem {
    let options = read_options(options);
    QuestionItem {
        multiple: options.len() > 1 && multiple,
        text,
        options,
    }
}

/// Follow-up questions, sent as a JSON list of `{ question, options, multiple }`.
fn read_more(raw: Option<&Value>) -> Vec<QuestionItem> {
    let Some(text) = raw
        .and_then(Value::as_str)
        .filter(|text| !text.trim().is_empty())
    else {
        return Vec::new();
    };
    let Ok(Value::Array(items)) = serde_json::from_str::<Value>(text) else {
        return Vec::new();
    };
    items
        .iter()
        .filter(|item| item.is_object())
        .filter_map(|item| {
            let said = item.get("question").or_else(|| item.get("text"));
            let text = said.map(js_string).unwrap_or_default().trim().to_owned();
            (!text.is_empty())
                .then(|| read_item(text, item.get("options"), item["multiple"] == json!(true)))
        })
        .take(MAX_FOLLOW_UPS)
        .collect()
}

/// The answer in words: the picks, then anything typed.
fn said(reply: Option<&UserReply>) -> String {
    let Some(reply) = reply else {
        return String::new();
    };
    reply
        .choices
        .iter()
        .map(String::as_str)
        .chain([reply.text.trim()])
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join("; ")
}

impl ToolGroup for AskUserGroup {
    fn group(&self) -> &'static str {
        "ask"
    }

    fn specs(&self) -> &[ToolSpec] {
        &self.specs
    }

    fn run(
        &mut self,
        _name: &str,
        args: &Value,
        ctx: &mut ToolContext<'_>,
        text: &dyn TextLookup,
    ) -> String {
        let asked = args.get("question").map(js_string).unwrap_or_default();
        let asked = asked.trim();
        if asked.is_empty() || args.get("question").is_some_and(Value::is_null) {
            return "TOOL RESULT (ask_user): There was no question. Send the question text."
                .to_owned();
        }
        if self.unattended {
            return "TOOL RESULT (ask_user): No one is there to answer. Choose yourself and say what you assumed."
                .to_owned();
        }
        let question = UserQuestion {
            id: ctx.new_id(),
            item: read_item(
                asked.to_owned(),
                args.get("options"),
                args["multiple"] == json!(true),
            ),
            more: read_more(args.get("more")),
        };
        ctx.steps.push(SearchStep {
            id: Some(question.id.clone()),
            kind: "question".to_owned(),
            content: Some(text.text("questionAsked")),
            is_complete: Some(false),
            question: serde_json::to_value(&question)
                .ok()
                .and_then(|value| serde_json::from_value::<StepQuestion>(value).ok()),
            ..SearchStep::default()
        });
        let run = &self.run;
        let snapshot = ctx.steps.clone();
        let reply = run
            .prompts
            .question(&run.run_id, &question.id, ctx.cancel, || {
                run.events.emit(EventBody::Steps { steps: snapshot });
                run.events.emit(EventBody::Question {
                    id: question.id.clone(),
                    question: question.clone(),
                });
            });
        if let Some(step) = ctx
            .steps
            .iter_mut()
            .find(|step| step.id.as_deref() == Some(question.id.as_str()))
        {
            step.reply = Some(
                reply
                    .as_ref()
                    .map_or_else(|| json!("cancelled"), |reply| json!(reply)),
            );
            step.is_complete = Some(true);
        }
        let Some(reply) = reply else {
            return "TOOL RESULT (ask_user): The user dismissed the question. Carry on with your best judgment, or say what you still need.".to_owned();
        };
        if question.more.is_empty() {
            return format!(
                "TOOL RESULT (ask_user): The user answered: {}",
                said(Some(&reply))
            );
        }
        let replies: Vec<Option<&UserReply>> = std::iter::once(Some(&reply))
            .chain(reply.more.iter().map(Some))
            .collect();
        let lines: Vec<String> = std::iter::once(&question.item)
            .chain(&question.more)
            .enumerate()
            .map(|(index, item)| {
                let answer = said(replies.get(index).copied().flatten());
                let answer = if answer.is_empty() {
                    "(no answer)".to_owned()
                } else {
                    answer
                };
                format!("{}. {} → {answer}", index + 1, item.text)
            })
            .collect();
        format!(
            "TOOL RESULT (ask_user): The user answered:\n{}",
            lines.join("\n")
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// One tool of a connected server.
    struct Connected(Vec<ToolSpec>);

    impl ToolGroup for Connected {
        fn group(&self) -> &'static str {
            "external"
        }

        fn specs(&self) -> &[ToolSpec] {
            &self.0
        }

        fn run(
            &mut self,
            _name: &str,
            _args: &Value,
            _ctx: &mut ToolContext<'_>,
            _text: &dyn TextLookup,
        ) -> String {
            String::new()
        }
    }

    #[test]
    fn a_text_prompt_shows_the_arguments_of_a_connected_tool() {
        let definition = json!({
            "type": "function",
            "function": {
                "name": "docs__search",
                "description": "Searches.",
                "parameters": { "type": "object", "properties": { "limit": { "type": "integer" } }, "required": [] },
            },
        });
        let spec = ToolSpec {
            definition: serde_json::from_value(definition).unwrap(),
            annotations: Default::default(),
            may_be_empty: Vec::new(),
        };
        let registry = ToolRegistry::new().with_group(Connected(vec![spec]));
        let (_, prompt_tools) = listed(&registry);
        assert_eq!(
            prompt_tools[0].usage,
            r#"{"limit": integer (optional)} → Searches."#
        );
    }

    #[test]
    fn options_lose_their_bullets_and_stop_at_eight() {
        let raw = json!("- Red\n2) Green\n* Blue\n\n10. Ten\nPlain");
        assert_eq!(
            read_options(Some(&raw)),
            ["Red", "Green", "Blue", "Ten", "Plain"]
        );
        let many = json!(["a", "b", "c", "d", "e", "f", "g", "h", "i"]);
        assert_eq!(read_options(Some(&many)).len(), 8);
        let more = json!(
            r#"[{"question": "Size?", "options": ["S", "M"], "multiple": true}, {"text": " "}, 3]"#
        );
        assert_eq!(
            read_more(Some(&more)),
            [QuestionItem {
                text: "Size?".to_owned(),
                options: vec!["S".to_owned(), "M".to_owned()],
                multiple: true
            }]
        );
        assert!(read_more(Some(&json!("not json"))).is_empty());
    }

    #[test]
    fn a_project_that_contains_the_data_folder_leaves_it_out() {
        let home = tempfile::tempdir().expect("temp dir");
        let data = home.path().join("Draggy");
        std::fs::create_dir(&data).expect("data folder");
        std::fs::write(data.join("clip.mp4"), "x").expect("a file");
        std::fs::write(home.path().join("clip.mp4"), "x").expect("a file");
        let runtime = tauri::async_runtime::handle().inner().clone();
        let project = project_context(home.path(), &data, runtime);
        assert!(project.resolve("clip.mp4", true, "video").is_ok());
        assert!(project.resolve("Draggy/clip.mp4", true, "video").is_err());
    }
}
