//! One session of `draggy acp`: the provider, the tools and the folder, and each prompt's turn, its stop signals and
//! how it ended.

use std::cell::RefCell;
use std::collections::{BTreeMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use draggy_agent::agent_loop::{
    AgentResult, ModelProfile, Permission, Ports, TailNotes, ToolAccess, TurnError, TurnRequest,
    run_turn,
};
use draggy_agent::compaction::CompactionState;
use draggy_agent::effort::Effort;
use draggy_agent::hook_runner::HookRunner;
use draggy_agent::permissions::{Grant, PermissionMode, PermissionRule};
use draggy_agent::prompts::{
    CommandSandbox, PromptEnvironment, PromptProfile, PromptSettings, WebMode,
};
use draggy_agent::retry::{TurnErrorKind, classify_turn_error};
use draggy_agent::skills::{InstalledSkill, Surface};
use draggy_agent::subagent::SubagentConfig;
use draggy_agent::task_manager::{CancelSignal, Message};
use draggy_agent::turn_history::model_history;
use draggy_agent_tools::commands::CommandsGroup;
use draggy_agent_tools::documents::DocumentsGroup;
use draggy_agent_tools::files::FilesGroup;
use draggy_agent_tools::git::GitGroup;
use draggy_agent_tools::github::GithubGroup;
use draggy_agent_tools::mcp::{McpGroup, McpSession};
use draggy_agent_tools::plan::PlanGroup;
use draggy_agent_tools::repomap::RepoMapGroup;
use draggy_agent_tools::skills::{FsSkillSource, SkillsGroup};
use draggy_agent_tools::tasks::TasksGroup;
use draggy_agent_tools::video::{
    Frame, Frames, ImportedVideo, MediaVideoBackend, VideoBackend, VideoGroup,
};
use draggy_agent_tools::web::{KeylessSearch, SearchBackend, WebGroup};
use draggy_agent_tools::{
    CommandRunner, CoreTaskBackend, EditorFiles, EditorTerminal, TaskBackend, ToolRegistry,
    ToolSpec, WorkspaceContext,
};
use draggy_media::{FfmpegPaths, VideoIndex};
use draggy_providers::types::{ErrorKind, FinishReason, ProviderError};
use draggy_storage::Storage;
use draggy_tools::fs_guard::Guard;
use draggy_tools::skills::{self as skill_files, Roots, Skills};
use draggy_tools::tasks::TaskManager;
use draggy_tools::vm::git_guard::{GitGuard, Notice};
use draggy_web::http::ReqwestClient;
use draggy_web::page::{PageCache, ReqwestPageSource};
use draggy_web::search::{Search, SystemClock};

use tokio::runtime::Handle;

use crate::connect::{self, ConnectError, Connected};
use crate::hooks::{Guards, Hooks, guards, unreadable_notice};
use crate::host::{
    Asker, Counter, Elapsed, FsSkillReader, Host, NoEngine, Observer, PlainRefs, STOP_POLL, SoFar,
};
use crate::mcp;
use crate::model::{self, HttpModel, Refusal, Sampling, refuses_request};
use crate::stream::{Outcome, Sink, Summary, printable};
use crate::{Options, sandbox};

mod fold;

/// Told to the model whenever it may run commands, since the shared tool description does not say where commands run.
const UNBOXED_NOTE: &str = "Commands run directly on this machine, not in a sandbox, and the user approves each one. Each one starts in the project folder. You are not told when a background task ends; check with task_wait or task_output. A command past its time limit is stopped.";
/// Told instead when commands go to the VM, where host paths do not exist.
const VM_NOTE: &str = "Commands run in a Debian Linux VM that sees only the project folder, at /mnt/project: use paths relative to it. Each one starts in the project folder and cannot run in the background.";
/// draggy acp finds no shell on a stock Windows, so there commands run only in the sandbox.
const NO_HOST_COMMANDS: &str =
    "commands are left out: on Windows draggy acp runs them only in the sandbox";
/// The workspace id a turn files skills and files under. draggy acp has one folder per session, so one id.
const WORKSPACE: &str = "cli";
/// Where the switches the user flipped on the app's skills are kept.
const SKILLS_ENABLED_KEY: &str = "skillsEnabled";

/// Sessions started by this process, so each one's background tasks and their logs are its own.
static SESSIONS: AtomicU64 = AtomicU64::new(0);

/// Why a turn was stopped from outside the loop. The first reason wins; the cancel signal stops the turn.
pub struct Halt {
    pub cancel: CancelSignal,
    reason: Mutex<Option<Outcome>>,
    started: Instant,
    asked: Mutex<Asked>,
}

/// The time a turn waited for the user's answers.
#[derive(Default)]
struct Asked {
    answered: Duration,
    open_since: Option<Instant>,
}

impl Halt {
    pub fn new() -> Self {
        Self {
            cancel: CancelSignal::new(),
            reason: Mutex::new(None),
            started: Instant::now(),
            asked: Mutex::default(),
        }
    }

    pub fn stop(&self, why: Outcome) {
        if let Ok(mut reason) = self.reason.lock() {
            reason.get_or_insert(why);
        }
        self.cancel.abort();
    }

    pub fn reason(&self) -> Option<Outcome> {
        self.reason.lock().ok().and_then(|reason| *reason)
    }

    /// Runs `ask`, which waits for the user. That time does not count towards the turn's limit.
    pub fn while_asking<T>(&self, ask: impl FnOnce() -> T) -> T {
        let since = Instant::now();
        self.asked().open_since = Some(since);
        let answer = ask();
        let mut asked = self.asked();
        asked.open_since = None;
        asked.answered += since.elapsed();
        answer
    }

    /// Stops the turn once it worked for `limit`.
    pub async fn stop_after(&self, limit: Duration) {
        loop {
            let left = limit.saturating_sub(self.worked());
            if left.is_zero() {
                return self.stop(Outcome::Timeout);
            }
            // A question opened meanwhile leaves some time over, so the clock is read again after the wait.
            tokio::time::sleep(left.max(STOP_POLL)).await;
        }
    }

    fn worked(&self) -> Duration {
        let asked = self.asked();
        let open = asked
            .open_since
            .map_or(Duration::ZERO, |since| since.elapsed());
        self.started.elapsed().saturating_sub(asked.answered + open)
    }

    fn asked(&self) -> std::sync::MutexGuard<'_, Asked> {
        self.asked.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// Why a session could not be set up: no model until `draggy acp --setup` runs, a mistake in what was asked, or a
/// failure to start.
pub enum Refused {
    AuthRequired(String),
    Usage(String),
    Failed(String),
}

impl From<ConnectError> for Refused {
    fn from(error: ConnectError) -> Self {
        match error {
            ConnectError::AuthRequired(message) => Self::AuthRequired(message),
            ConnectError::Usage(message) => Self::Usage(message),
        }
    }
}

/// What every prompt of a session shares: the provider, the model, the tools and the folder they work in.
pub struct Session {
    options: Options,
    connected: Connected,
    client: reqwest::blocking::Client,
    pub cwd: PathBuf,
    runtime: Handle,
    /// Where commands run, when the sandbox VM is set up.
    vm: Option<sandbox::Vm>,
    pub notices: Notices,
    /// Variables commands and servers never inherit: the keys this run read.
    keys: Vec<String>,
    /// Whether `run_command` is mounted: offered, and somewhere to run.
    commands: bool,
    /// Background tasks of commands run on this computer, and the chat id they are filed under.
    tasks: Option<(Arc<TaskManager>, String)>,
    /// The page reader, and the pages it read, kept across turns.
    web: Option<(ReqwestPageSource, Arc<Mutex<PageCache>>)>,
    /// Keyless web, paper, wiki and code search, with engine health and its cache kept across turns.
    search: Option<Arc<dyn SearchBackend>>,
    skills: Shelf,
    /// draggy acp's own store and ffmpeg, for the video tools.
    video: Option<(PathBuf, FfmpegPaths)>,
    /// The editor's MCP servers, running for as long as the session.
    mcp: Option<Arc<McpSession>>,
    /// Every tool a turn offers, built-in and the editor's.
    offered: Vec<ToolSpec>,
}

/// The skills a session's turns may use: where they are on disk, the user's switches, and the ones switched on.
#[derive(Default)]
struct Shelf {
    roots: Roots,
    overrides: BTreeMap<String, bool>,
    installed: Vec<InstalledSkill>,
}

/// The app's skill switches. While they cannot be read every skill is off, so none is on that the user switched off.
fn skill_switches(data: &Path) -> BTreeMap<String, bool> {
    let all_off = || BTreeMap::from([(skill_files::EVERY_SKILL.to_owned(), false)]);
    let raw = match draggy_storage::try_read_value(data, SKILLS_ENABLED_KEY) {
        Ok(Some(raw)) => raw,
        Ok(None) => return BTreeMap::new(),
        Err(_) => return all_off(),
    };
    serde_json::from_str::<BTreeMap<String, serde_json::Value>>(&raw).map_or_else(
        |_| all_off(),
        |saved| {
            let switches = saved.into_iter();
            switches
                .filter_map(|(id, value)| value.as_bool().map(|on| (id, on)))
                .collect()
        },
    )
}

impl Shelf {
    /// The user's skills in the app's data folder and the project's in `.draggy/skills`, with the app's switches.
    fn read(data: Option<&Path>, cwd: &Path) -> Self {
        let roots = Roots {
            library: None,
            user: data.map(|data| data.join("skills")),
            project: Some(cwd.to_path_buf()),
        };
        let overrides = data.map(skill_switches).unwrap_or_default();
        let installed = Skills::default()
            .list(&roots, &overrides)
            .into_iter()
            .filter(|skill| skill.enabled)
            .map(|skill| InstalledSkill {
                id: skill.id,
                name: skill.name,
                description: skill.description,
                surface: Some(match skill.surface {
                    skill_files::Surface::Chat => Surface::Chat,
                    skill_files::Surface::Code => Surface::Code,
                    skill_files::Surface::Both => Surface::Both,
                }),
                enabled: Some(true),
                model_invocable: Some(skill.model_invocable),
            })
            .collect();
        Self {
            roots,
            overrides,
            installed,
        }
    }

    fn source(&self) -> FsSkillSource {
        FsSkillSource::new(self.roots.clone(), self.overrides.clone())
    }
}

/// Where imported videos are kept, and the ffmpeg shipped beside this program, or on PATH. Without both there are no
/// video tools.
fn video_deps(data: Option<&Path>) -> Option<(PathBuf, FfmpegPaths)> {
    let folder = data?.join(crate::store::FOLDER);
    let here = std::env::current_exe()
        .ok()
        .and_then(|program| program.canonicalize().ok())
        .and_then(|program| program.parent().map(Path::to_path_buf));
    let paths = FfmpegPaths::find(here.as_deref(), true).ok()?;
    Some((folder, paths))
}

/// The video tools' store, opened with the first call that needs it: draggy acp's own, never the app's chats.
struct LazyVideo {
    folder: PathBuf,
    paths: FfmpegPaths,
    runtime: Handle,
    opened: Option<MediaVideoBackend>,
}

impl LazyVideo {
    fn backend(&mut self) -> Result<&mut MediaVideoBackend, String> {
        if self.opened.is_none() {
            let storage = Storage::open(&self.folder).map_err(|error| error.to_string())?;
            self.opened = Some(MediaVideoBackend::new(
                Arc::new(storage),
                self.paths.clone(),
                self.runtime.clone(),
            ));
        }
        self.opened
            .as_mut()
            .ok_or_else(|| "The video store did not open.".to_owned())
    }
}

impl VideoBackend for LazyVideo {
    fn index(&mut self, hash: &str) -> Option<VideoIndex> {
        self.backend().ok()?.index(hash)
    }

    fn stored_index(&mut self, hash: &str) -> Option<VideoIndex> {
        self.backend().ok()?.stored_index(hash)
    }

    fn import(&mut self, path: &Path) -> Result<ImportedVideo, String> {
        self.backend()?.import(path)
    }

    fn frames(&mut self, hash: &str, times: &[f64], grid: bool) -> Result<Frames, String> {
        self.backend()?.frames(hash, times, grid)
    }

    fn frame(&mut self, hash: &str, time_s: f64) -> Result<Frame, String> {
        self.backend()?.frame(hash, time_s)
    }
}

/// Background tasks stop with the session, so none outlives the editor that started it.
impl Drop for Session {
    fn drop(&mut self) {
        if let Some((tasks, _)) = &self.tasks {
            tasks.shutdown();
        }
    }
}

/// Repositories named one by one in a notice; past this, a count stands for the rest.
const NAMED: usize = 5;

/// What a session tells the user besides the answer: printed to stderr, and kept for the editor to show.
#[derive(Clone, Default)]
pub struct Notices(Arc<Mutex<NoticeLines>>);

#[derive(Default)]
struct NoticeLines {
    /// Every line already printed, so each path is named once per session.
    shown: HashSet<String>,
    pending: Vec<String>,
}

impl Notices {
    /// Prints `text` with control characters escaped, since it can hold a path a sandbox command chose.
    pub fn line(&self, text: &str) {
        let line = printable(&format!("draggy: {text}"));
        eprintln!("{line}");
        self.lock().pending.push(line);
    }

    /// `line`, once per session for each `key`.
    pub fn once(&self, key: &str, text: &str) {
        if self.lock().shown.insert(key.to_owned()) {
            self.line(text);
        }
    }

    /// What a sandbox did to git in the project: never deleted here, only named, since git run there by an editor or
    /// a terminal could run what such a repository holds.
    pub fn git(&self, notice: &Notice) {
        let planted = notice.planted.iter().map(|path| {
            format!(
                "a sandbox command made the git repository {}. It was left in place; an editor or a terminal that runs git there could run what is in it.",
                path.display()
            )
        });
        let changed = notice.changed.iter().map(|path| {
            format!(
                "a sandbox command changed the config, hooks or attributes of the git repository {}. An editor or a terminal that runs git there could run what is in it.",
                path.display()
            )
        });
        let mut fresh: Vec<String> = Vec::new();
        {
            let mut lines = self.lock();
            for line in planted.chain(changed) {
                if lines.shown.insert(line.clone()) {
                    fresh.push(line);
                }
            }
        }
        for line in fresh.iter().take(NAMED) {
            self.line(line);
        }
        if fresh.len() > NAMED {
            self.line(&format!(
                "and {} more git repositories a sandbox command made or changed.",
                fresh.len() - NAMED
            ));
        }
        if let Some(off) = &notice.git_off {
            let off = off.to_string();
            if self.lock().shown.insert(off.clone()) {
                self.line(&off);
            }
        }
    }

    /// The lines printed since the last call.
    pub fn take(&self) -> Vec<String> {
        std::mem::take(&mut self.lock().pending)
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, NoticeLines> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// Marks a saved reply whose hooks could not be read.
pub const HOOKS_UNREAD: &str = "hooksUnread";

/// Whether no reply so far could read the hooks. The loop starts a session on its first message only, so the
/// session-start hooks are still owed then.
fn owes_session_start(history: &[Message]) -> bool {
    let mut replies = history.iter().filter(|message| message.role == "assistant");
    !history.is_empty() && replies.all(|reply| reply.extra.contains_key(HOOKS_UNREAD))
}

/// One prompt and what the session held when it started: the conversation, the model, the mode and the grants.
pub struct Turn {
    pub session_id: String,
    pub history: Vec<Message>,
    /// The notes that stand for the oldest messages, once the session was folded.
    pub compaction: Option<CompactionState>,
    pub prompt: Message,
    pub model: String,
    pub mode: PermissionMode,
    pub grants: Vec<Grant>,
}

/// What a prompt takes from its caller: where its events go, who answers its questions, and the editor's files and
/// terminal.
pub struct Outside {
    pub sink: Rc<Sink>,
    pub asker: Box<dyn Asker>,
    pub editor: Option<Box<dyn EditorFiles>>,
    pub terminal: Option<Box<dyn EditorTerminal>>,
}

impl Session {
    /// Resolves the provider, the folder and the tools, and starts the editor's MCP servers. Only the running app's
    /// local API is asked anything else before the first prompt: which models it has.
    pub fn open(
        options: &Options,
        cwd: &Path,
        runtime: Handle,
        servers: mcp::Asked,
    ) -> Result<Self, Refused> {
        let connected = connect::connect_default(options)?;
        let cwd = project_folder(cwd).map_err(Refused::Usage)?;
        let no_proxy = draggy_web::proxy::is_loopback(&connected.target.connection.base_url);
        let client = model::client(Duration::from_secs(options.timeout_secs), no_proxy)
            .map_err(Refused::Failed)?;
        let notices = Notices::default();
        notices.git(&GitGuard::global().notice(&cwd));
        for reason in &servers.skipped {
            notices.line(reason);
        }
        let offers_commands = options.tools.iter().any(|name| name == "run_command");
        // Every mode, YOLO too, sends commands to the VM when one is set up.
        let vm = if offers_commands {
            match sandbox::open(&runtime, &cwd, options.network, notices.clone()) {
                Ok(vm) => Some(vm),
                Err(reason) if options.network => return Err(Refused::Usage(reason)),
                Err(reason) if cfg!(windows) => {
                    notices.line(&format!("{NO_HOST_COMMANDS}: {reason}."));
                    None
                }
                Err(reason) => {
                    if !reason.is_empty() {
                        notices.line(&format!(
                            "commands run on this computer, not in the sandbox, and each one asks first: {reason}."
                        ));
                    }
                    None
                }
            }
        } else {
            None
        };
        let data = draggy_tools::app_data::data_dir(std::env::var_os("APPDATA")).ok();
        let commands = offers_commands && !(cfg!(windows) && vm.is_none());
        let offers_tasks = options.tools.iter().any(|name| name.starts_with("task_"));
        let tasks = if commands && offers_tasks && vm.is_none() && !cfg!(windows) {
            data.as_deref().map(|dir| {
                let chat = format!(
                    "acp-{}-{}",
                    draggy_tools::spawn::current_pid(),
                    SESSIONS.fetch_add(1, Ordering::Relaxed) + 1
                );
                let logs = dir.join("acp-tasks");
                (Arc::new(TaskManager::new(logs)), chat)
            })
        } else {
            None
        };
        let keys = vec!["DRAGGY_API_KEY".to_owned(), connected.key_variable.clone()];
        let mut session = Self {
            options: options.clone(),
            connected,
            client,
            skills: Shelf::read(data.as_deref(), &cwd),
            video: video_deps(data.as_deref()),
            cwd,
            runtime,
            vm,
            notices,
            keys,
            commands,
            tasks,
            web: ReqwestPageSource::new()
                .map(|source| (source, Arc::new(Mutex::new(PageCache::new())))),
            search: keyless_search(data.as_deref()),
            mcp: None,
            offered: Vec::new(),
        };
        // Last, since nothing after it can refuse the session and leave the servers running for nothing. Server tools
        // are named apart from every built-in tool, offered or not.
        let builtin: Vec<String> = session
            .registry(None, None, true)
            .specs()
            .into_iter()
            .map(|spec| spec.name().to_owned())
            .collect();
        let notices = session.notices.clone();
        session.mcp = McpSession::start(
            &session.runtime,
            &session.cwd,
            servers.servers,
            &builtin,
            &session.keys,
            &|line| notices.line(line),
        )
        .map(Arc::new);
        session.offered = session
            .registry(None, None, true)
            .with_allowed_tools(session.allowed())
            .specs()
            .into_iter()
            .cloned()
            .collect();
        Ok(session)
    }

    /// The built-in tools `--tools` chose, and every tool of the editor's servers, which `--tools` never filters.
    fn allowed(&self) -> Vec<String> {
        let servers = self
            .mcp
            .iter()
            .flat_map(|mcp| mcp.names().map(str::to_owned));
        self.options.tools.iter().cloned().chain(servers).collect()
    }

    /// Every group a turn mounts, before `--tools` filters them. Memory, the browser and image making are the app's
    /// alone and never mounted here.
    fn registry(
        &self,
        editor: Option<Box<dyn EditorFiles>>,
        terminal: Option<Box<dyn EditorTerminal>>,
        native_vision: bool,
    ) -> ToolRegistry {
        let workspace = WorkspaceContext::new(self.cwd.clone(), self.runtime.clone())
            .with_scrub_keys(self.keys.clone());
        let mut registry = ToolRegistry::new()
            .with_group(FilesGroup::new(workspace.clone()).with_editor(editor))
            .with_group(DocumentsGroup::new(self.cwd.clone(), false));
        if self.commands {
            let tasks = self.tasks.as_ref().map(|(manager, chat)| {
                Arc::new(CoreTaskBackend::new(
                    Arc::clone(manager),
                    chat.clone(),
                    workspace.clone(),
                )) as Arc<dyn TaskBackend>
            });
            let vm = self
                .vm
                .clone()
                .map(|vm| Box::new(vm) as Box<dyn CommandRunner>);
            registry = registry.with_group(
                CommandsGroup::new(workspace.clone())
                    .with_vm(vm)
                    .with_terminal(terminal)
                    .with_tasks(tasks.clone()),
            );
            if let Some(tasks) = tasks {
                registry = registry.with_group(TasksGroup::new(tasks));
            }
        }
        // GitHub needs a token; acp reads it from the environment, as gh does.
        if draggy_agent_tools::github::env_token().is_some() {
            registry = registry.with_group(GithubGroup::for_project(
                self.cwd.clone(),
                self.runtime.clone(),
                Arc::new(draggy_agent_tools::github::env_token),
            ));
        }
        registry = registry.with_group(GitGroup::new(workspace));
        // The same index the app keeps for this folder, in the same cache.
        let cache = draggy_tools::app_data::data_dir(std::env::var_os("APPDATA"))
            .map(|dir| dir.join("cache"))
            .unwrap_or_else(|_| std::env::temp_dir().join("draggy-cache"));
        if let Ok(index) = draggy_repomap::shared(&self.cwd, &cache) {
            registry = registry.with_group(RepoMapGroup::new(index));
        }
        if let Some((source, cache)) = &self.web {
            let mut web = WebGroup::new(source.clone(), self.runtime.clone())
                .with_shared_cache(Arc::clone(cache));
            if let Some(search) = &self.search {
                web = web.with_search(Arc::clone(search));
            }
            registry = registry.with_group(web);
        }
        registry = registry.with_group(PlanGroup::new());
        if !self.skills.installed.is_empty() {
            registry =
                registry.with_group(SkillsGroup::new(Box::new(self.skills.source()), WORKSPACE));
        }
        if let Some((folder, paths)) = &self.video {
            let backend = LazyVideo {
                folder: folder.clone(),
                paths: paths.clone(),
                runtime: self.runtime.clone(),
                opened: None,
            };
            registry = registry.with_group(
                VideoGroup::new(Box::new(backend), Vec::new(), native_vision)
                    .with_project(self.cwd.clone(), Guard::new([])),
            );
        }
        if let Some(mcp) = &self.mcp {
            registry = registry.with_group(McpGroup::new(Arc::clone(mcp)));
        }
        registry
    }

    pub fn tools(&self) -> &[ToolSpec] {
        &self.offered
    }

    /// The model the session was opened with.
    pub fn model(&self) -> &str {
        &self.connected.model
    }

    /// The models the editor may switch to.
    pub fn models(&self) -> &[String] {
        &self.connected.models
    }

    /// The provider the session sends to, as the model profile names it.
    pub fn provider(&self) -> &str {
        &self.connected.provider
    }

    /// Runs one turn to its end, or until `halt` stops it, and says how it ended.
    pub fn prompt(&self, turn: &Turn, outside: Outside, halt: &Halt) -> Summary {
        let Outside {
            sink,
            asker,
            editor,
            terminal,
        } = outside;
        let native_vision =
            supports_vision(self.connected.target.connection.entry.as_ref(), &turn.model);
        let failed = Rc::new(RefCell::new(VecDeque::new()));
        let mut tools = self
            .registry(editor, terminal, native_vision)
            .with_allowed_tools(self.allowed())
            .with_outcome_queue(Rc::clone(&failed));
        let offered: Vec<ToolSpec> = tools.specs().into_iter().cloned().collect();
        let skills = if offered.iter().any(|spec| spec.name() == "use_skill") {
            self.skills.installed.clone()
        } else {
            Vec::new()
        };
        let (hooks, rules) = match guards(&self.cwd) {
            Ok(Guards { hooks, rules }) => (Ok(HookRunner::new(hooks)), rules),
            Err(error) => {
                let error = error.to_string();
                self.notices.line(&unreadable_notice(&error));
                (Err(error), Vec::new())
            }
        };
        let mut request = turn_request(
            &self.options,
            &format!("@{}/{}", self.connected.provider, turn.model),
            native_vision,
            &offered,
            skills,
            &self.cwd,
            turn,
            rules,
            self.vm.as_ref().map(sandbox::Vm::tools),
        );
        let mut client = self.model_client(&turn.model, halt, Rc::clone(&sink));
        let named = |wanted: fn(&ToolSpec) -> bool| {
            offered
                .iter()
                .filter(|spec| wanted(spec))
                .map(|spec| spec.name().to_owned())
                .collect()
        };
        let commands = named(|spec| spec.annotations.executes);
        let server_tools = named(|spec| spec.annotations.server_hints);
        let place = if self.vm.is_some() {
            "in the sandbox VM, which sees only the project folder"
        } else {
            "on this computer"
        };
        let hooks_unread = hooks.is_err();
        let mut hooks = Hooks {
            runner: hooks,
            runtime: self.runtime.clone(),
            session_id: turn.session_id.clone(),
            cwd: self.cwd.clone(),
            mode: turn.mode,
            keys: self.keys.clone(),
            cancel: halt.cancel.clone(),
            notices: self.notices.clone(),
        };
        let start_context = if !hooks_unread && owes_session_start(&turn.history) {
            hooks.start_session()
        } else {
            None
        };
        if let Some(prompt) = request.messages.last_mut() {
            prompt.start_context.clone_from(&start_context);
        }
        let mut host = Host::new(
            Rc::clone(&sink),
            asker,
            commands,
            server_tools,
            place,
            hooks,
        );
        let mut observer = Observer {
            sink: Rc::clone(&sink),
            failed,
            start_context,
            so_far: SoFar::default(),
        };
        let mut skills = FsSkillReader(self.skills.source());
        let clock = Elapsed(Instant::now());
        let result = run_turn(
            &request,
            &mut TailNotes::default(),
            Ports {
                model: &mut client,
                engine: &mut NoEngine,
                skills: &mut skills,
                tools: &mut tools,
                host: &mut host,
                observer: &mut observer,
                refs: &mut PlainRefs,
                ids: &mut Counter::default(),
                clock: &clock,
                cancel: &halt.cancel,
                subagents: None,
            },
        );
        Summary {
            start_context: observer.start_context,
            hooks_unread,
            ..summarize(
                result,
                observer.so_far,
                client.refusal.take().as_ref(),
                halt,
                &sink,
            )
        }
    }

    /// The session's provider, asked as `model` and reporting to `sink`.
    fn model_client(&self, model: &str, halt: &Halt, sink: Rc<Sink>) -> HttpModel {
        HttpModel {
            target: self.connected.target.clone(),
            model: model.to_owned(),
            sampling: Sampling {
                max_tokens: self.options.max_tokens,
                temperature: self.options.temperature,
            },
            client: self.client.clone(),
            cancel: halt.cancel.clone(),
            sink,
            refusal: Refusal::default(),
        }
    }
}

/// The folder the editor named for the session, without links. It has to exist.
fn project_folder(asked: &Path) -> Result<PathBuf, String> {
    let folder = std::fs::canonicalize(asked)
        .map_err(|error| format!("The folder {}: {error}", asked.display()))?;
    if !folder.is_dir() {
        return Err(format!("{} is not a folder.", folder.display()));
    }
    Ok(draggy_agent_tools::workspace::strip_verbatim(folder))
}

/// Where commands run, as the app's prompt names it: macOS has no sandbox, so it gets the Mac note.
fn command_place(in_vm: bool, macos: bool) -> CommandSandbox {
    if in_vm {
        CommandSandbox::Vm
    } else if macos {
        CommandSandbox::Mac
    } else {
        CommandSandbox::Host
    }
}

/// The "Never allow" rules saved in the app that hold outside any project, with a relative path read from `cwd`.
pub fn rules_from_settings(settings: &serde_json::Value, cwd: &Path) -> Vec<PermissionRule> {
    let rules = settings
        .get("permissionRules")
        .cloned()
        .and_then(|value| serde_json::from_value::<Vec<serde_json::Value>>(value).ok())
        .unwrap_or_default();
    rules
        .into_iter()
        .filter_map(|rule| serde_json::from_value::<PermissionRule>(rule).ok())
        .filter(|rule| rule.effect == "deny" && !rule.value.trim().is_empty())
        .filter(|rule| rule.workspace_id.as_deref().is_none_or(str::is_empty))
        .flat_map(|rule| {
            let root = cwd.to_string_lossy();
            draggy_agent::permissions::saved_values(&rule)
                .into_iter()
                .flat_map(|value| match rule.kind.as_str() {
                    "path" => {
                        draggy_agent::permissions::rule_paths(Some(&root), &rule.effect, &value)
                    }
                    _ => vec![value],
                })
                .map(|value| PermissionRule {
                    value,
                    ..rule.clone()
                })
                .collect::<Vec<_>>()
        })
        .collect()
}

/// Whether `model` takes images. Unknown, local, and catch-all (`""`) catalog entries default to true so
/// attached images go through; an explicit model pattern that omits `vision` turns it off so switching to
/// a known text-only model degrades cleanly.
fn supports_vision(entry: Option<&draggy_providers::catalog::CatalogEntry>, model: &str) -> bool {
    let Some(entry) = entry else {
        return true;
    };
    let specific: Vec<_> = entry
        .capability_patterns
        .iter()
        .flatten()
        .filter(|pattern| !pattern.pattern.is_empty())
        .cloned()
        .collect();
    if specific.is_empty() {
        return true;
    }
    let mut narrowed = entry.clone();
    narrowed.capability_patterns = Some(specific);
    let caps = draggy_providers::catalog::capabilities_for(Some(&narrowed), model);
    caps.capabilities.is_empty() || caps.capabilities.iter().any(|cap| cap == "vision")
}

/// Keyless search for the session. Engine health is kept in draggy acp's own folder, apart from the app's, since the two
/// stamp it with different versions and would otherwise clear each other's cooldowns.
fn keyless_search(data: Option<&Path>) -> Option<Arc<dyn SearchBackend>> {
    let http = ReqwestClient::new().ok()?;
    let version = env!("CARGO_PKG_VERSION");
    let mut search = Search::new(http.clone(), SystemClock);
    if let Some(data) = data {
        let file = data.join(crate::store::FOLDER).join("search-health.json");
        search = search.with_health_file(file, version);
    }
    Some(Arc::new(KeylessSearch::new(
        Arc::new(search),
        http,
        version,
    )))
}

/// The turn as the app would start it for a provider's model in a project folder.
#[allow(clippy::too_many_arguments)]
fn turn_request(
    options: &Options,
    model: &str,
    native_vision: bool,
    offered: &[ToolSpec],
    skills: Vec<InstalledSkill>,
    cwd: &Path,
    turn: &Turn,
    rules: Vec<PermissionRule>,
    vm_tools: Option<&[String]>,
) -> TurnRequest {
    let in_vm = vm_tools.is_some();
    let runs_commands = offered.iter().any(|spec| spec.annotations.executes);
    let mut instructions: Vec<String> = options.system.iter().cloned().collect();
    if runs_commands && in_vm {
        instructions.push(VM_NOTE.to_owned());
    } else if runs_commands {
        instructions.push(UNBOXED_NOTE.to_owned());
    }
    let (date, now) = utc_now();
    TurnRequest {
        auto_memory: None,
        project_files: None,
        resume_research_prompt: None,
        no_limits: false,
        profile: ModelProfile {
            model: model.to_owned(),
            tool_access: if offered.is_empty() {
                ToolAccess::Unavailable
            } else {
                ToolAccess::Native
            },
            can_think: None,
            efforts: None,
            thinking_allowed: true,
            // Known text-only catalog models degrade cleanly; unknown/local models let images through.
            native_vision,
            prompt_profile: PromptProfile::Full,
            scene_example: false,
            loop_limit: options.max_turns,
            max_context: None,
            fixed_context: None,
            constrained_tool_calls: true,
            colibri: false,
        },
        workspace_id: WORKSPACE.to_owned(),
        settings: PromptSettings {
            effort: Effort::Auto,
            allow_max_in_chat: false,
            web_mode: if offered.iter().any(|spec| spec.name() == "search_web") {
                WebMode::On
            } else {
                WebMode::Off
            },
            custom_instructions: instructions,
            project_instructions: None,
        },
        environment: PromptEnvironment {
            has_folder: true,
            project_root: Some(cwd.display().to_string()),
            code_execution: runs_commands,
            library_ready: false,
            has_skills: !skills.is_empty(),
            command_sandbox: Some(command_place(in_vm, cfg!(target_os = "macos"))),
            no_sandbox: cfg!(target_os = "macos"),
            sandbox_network: in_vm && options.network,
            sandbox_tools: vm_tools.map(<[String]>::to_vec).unwrap_or_default(),
            browser_absence: None,
            drawing_scripts: false,
        },
        tools: offered.iter().map(|spec| spec.definition.clone()).collect(),
        prompt_tools: Vec::new(),
        memory: None,
        skills,
        date,
        now,
        messages: model_history(&turn.history)
            .into_iter()
            .chain([turn.prompt.clone()])
            .collect(),
        is_continuation: false,
        seed: None,
        compaction: turn.compaction.clone(),
        permission: Some(Permission {
            mode: turn.mode,
            grants: turn.grants.clone(),
            rules,
            host_commands: !in_vm,
            rater: None,
        }),
        context_base: None,
        subagent: SubagentConfig::default(),
    }
}

/// One message of the conversation, numbered by its place in it.
pub fn message(role: &str, content: &str, index: usize) -> Message {
    Message {
        id: format!("{}{}", &role[..1], index + 1),
        role: role.to_owned(),
        content: content.to_owned(),
        attachments: None,
        versions: None,
        current_version_index: None,
        steps: None,
        text_content: None,
        thinking_content: None,
        thought_time: None,
        metrics: None,
        provider_state: None,
        fold: None,
        failed: None,
        ..Message::default()
    }
}

/// Today's date and the time in UTC, as `2026-12-01` and `09:30 UTC`. draggy acp has no locale to format for.
fn utc_now() -> (String, String) {
    let seconds = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_secs());
    let days = (seconds / 86_400) as i64;
    let minutes = (seconds % 86_400) / 60;
    // Howard Hinnant's days-to-civil algorithm, for dates from 1970 on.
    let z = days + 719_468;
    let era = z / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    (
        format!("{year:04}-{month:02}-{day:02}"),
        format!("{:02}:{:02} UTC", minutes / 60, minutes % 60),
    )
}

/// How the turn ended, with its answer, or with its error and what it got done before that.
fn summarize(
    result: Result<AgentResult, TurnError>,
    so_far: SoFar,
    refusal: Option<&ProviderError>,
    halt: &Halt,
    sink: &Sink,
) -> Summary {
    // A closed stdout stops the turn too, and that is a failure rather than a cancel.
    let stopped = halt
        .reason()
        .or_else(|| sink.is_broken().then_some(Outcome::Failed));
    match result {
        Err(error) => {
            let error = error.to_string();
            let stop_reason = stopped.unwrap_or(Outcome::Failed);
            let too_long = refusal.is_some_and(|error| error.kind == ErrorKind::ContextTooLong);
            Summary {
                text: so_far.text,
                error_kind: if too_long {
                    TurnErrorKind::Context
                } else {
                    classify_turn_error(&error)
                },
                prompt_refused: refusal
                    .filter(|error| so_far.tool_results.is_empty() && refuses_request(error))
                    .map(|error| error.kind),
                error: (stop_reason == Outcome::Failed).then_some(error),
                steps: so_far.steps,
                tool_results: so_far.tool_results,
                ..Summary::of(stop_reason)
            }
        }
        Ok(result) => {
            let outcome = if result.aborted {
                stopped.unwrap_or(Outcome::Cancelled)
            } else if result.exhausted {
                Outcome::MaxTurns
            } else if sink.last_finish() == Some(FinishReason::Length) {
                Outcome::Length
            } else {
                Outcome::Done
            };
            Summary {
                text: result.text_content,
                steps: result.steps,
                tool_results: result.tool_results,
                metrics: result.metrics,
                ..Summary::of(outcome)
            }
        }
    }
}

#[cfg(test)]
mod tests;
