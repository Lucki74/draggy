//! One session of `draggy acp`: the provider, the tools and the folder, and each prompt's turn, its stop signals and
//! how it ended.

use std::cell::RefCell;
use std::collections::{HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use draggy_agent::agent_loop::{
    AgentResult, ModelProfile, Permission, Ports, TailNotes, ToolAccess, TurnError, TurnRequest,
    run_turn,
};
use draggy_agent::effort::Effort;
use draggy_agent::permissions::{Grant, PermissionMode, PermissionRule};
use draggy_agent::prompts::{
    CommandSandbox, PromptEnvironment, PromptProfile, PromptSettings, WebMode,
};
use draggy_agent::task_manager::{CancelSignal, Message};
use draggy_providers::types::FinishReason;
use draggy_tools::vm::git_guard::{GitGuard, Notice};

use tokio::runtime::Handle;

use crate::connect::{self, ConnectError, Connected};
use crate::host::{Asker, Counter, Elapsed, Host, NoEngine, NoSkills, Observer, PlainRefs};
use crate::mcp::{self, McpSession};
use crate::model::{self, HttpModel, Sampling};
use crate::stream::{Outcome, Sink, Summary, printable};
use crate::tools::{self, CliTools, EditorFiles, EditorTerminal, Tool, Workspace};
use crate::{Options, sandbox};

/// Told to the model whenever it may run commands, since the shared tool description does not say where commands run and offers background tasks.
const UNBOXED_NOTE: &str = "Commands run directly on this machine, not in a sandbox, and the user approves each one. Each one starts in the project folder and cannot run in the background.";
/// Told instead when commands go to the VM, where host paths do not exist.
const VM_NOTE: &str = "Commands run in a Debian Linux VM that sees only the project folder, at /mnt/project: use paths relative to it. Each one starts in the project folder and cannot run in the background.";
/// draggy acp finds no shell on a stock Windows, so there commands run only in the sandbox.
const NO_HOST_COMMANDS: &str =
    "commands are left out: on Windows draggy acp runs them only in the sandbox";

/// Why a turn was stopped from outside the loop. The first reason wins; the cancel signal stops the turn.
pub struct Halt {
    pub cancel: CancelSignal,
    reason: Mutex<Option<Outcome>>,
}

impl Halt {
    pub fn new() -> Self {
        Self {
            cancel: CancelSignal::new(),
            reason: Mutex::new(None),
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
    offered: Vec<Tool>,
    runtime: Handle,
    /// Where commands run, when the sandbox VM is set up.
    vm: Option<sandbox::Vm>,
    pub notices: Notices,
    /// The app's "Never allow" rules, which hold here too.
    rules: Vec<PermissionRule>,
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

/// One prompt and what the session held when it started: the conversation, the model, the mode and the grants.
pub struct Turn {
    pub history: Vec<Message>,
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
        let no_proxy = model::is_loopback(&connected.target.connection.base_url);
        let client = model::client(Duration::from_secs(options.timeout_secs), no_proxy)
            .map_err(Refused::Failed)?;
        let offered: Vec<Tool> = tools::catalog()
            .into_iter()
            .filter(|tool| options.tools.iter().any(|name| name == tool.name()))
            .collect();
        let notices = Notices::default();
        notices.git(&GitGuard::global().notice(&cwd));
        // Every mode, YOLO too, sends commands to the VM when one is set up.
        let vm = if offered.iter().any(|tool| tool.annotations.executes) {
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
        let mut offered: Vec<Tool> = if cfg!(windows) && vm.is_none() {
            offered
                .into_iter()
                .filter(|tool| !tool.annotations.executes)
                .collect()
        } else {
            offered
        };
        // Last, since nothing after it can refuse the session and leave the servers running for nothing.
        let keys = vec!["DRAGGY_API_KEY".to_owned(), connected.key_variable.clone()];
        let from_servers = McpSession::start(&runtime, &cwd, servers, &offered, &keys, &notices);
        offered.extend(from_servers);
        let rules = never_allow_rules(&cwd);
        Ok(Self {
            options: options.clone(),
            connected,
            client,
            cwd,
            offered,
            runtime,
            vm,
            notices,
            rules,
        })
    }

    pub fn tools(&self) -> &[Tool] {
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
        let request = turn_request(
            &self.options,
            &format!("@{}/{}", self.connected.provider, turn.model),
            native_vision,
            turn.mode,
            &self.offered,
            &self.cwd,
            &turn.history,
            &turn.prompt,
            turn.grants.clone(),
            self.rules.clone(),
            self.vm.as_ref().map(sandbox::Vm::tools),
        );
        let mut client = HttpModel {
            target: self.connected.target.clone(),
            model: turn.model.clone(),
            sampling: Sampling {
                max_tokens: self.options.max_tokens,
                temperature: self.options.temperature,
            },
            client: self.client.clone(),
            cancel: halt.cancel.clone(),
            sink: Rc::clone(&sink),
        };
        let keys = vec![
            "DRAGGY_API_KEY".to_owned(),
            self.connected.key_variable.clone(),
        ];
        let workspace = Workspace::new(self.cwd.clone(), keys, self.runtime.clone())
            .with_editor(editor)
            .with_terminal(terminal)
            .with_vm(self.vm.clone());
        let named = |wanted: fn(&Tool) -> bool| {
            self.offered
                .iter()
                .filter(|tool| wanted(tool))
                .map(|tool| tool.name().to_owned())
                .collect()
        };
        let commands = named(|tool| tool.annotations.executes);
        let server_tools = named(|tool| tool.annotations.server_hints);
        let failed = Rc::new(RefCell::new(VecDeque::new()));
        let mut runtime_tools = CliTools::new(self.offered.clone(), workspace, Rc::clone(&failed));
        let place = if self.vm.is_some() {
            "in the sandbox VM, which sees only the project folder"
        } else {
            "on this computer"
        };
        let mut host = Host::new(Rc::clone(&sink), asker, commands, server_tools, place);
        let mut observer = Observer {
            sink: Rc::clone(&sink),
            failed,
        };
        let clock = Elapsed(Instant::now());
        let result = run_turn(
            &request,
            &mut TailNotes::default(),
            Ports {
                model: &mut client,
                engine: &mut NoEngine,
                skills: &mut NoSkills,
                tools: &mut runtime_tools,
                host: &mut host,
                observer: &mut observer,
                refs: &mut PlainRefs,
                ids: &mut Counter::default(),
                clock: &clock,
                cancel: &halt.cancel,
            },
        );
        summarize(result, halt, &sink)
    }
}

/// The folder the editor named for the session, without links. It has to exist.
fn project_folder(asked: &Path) -> Result<PathBuf, String> {
    let folder = std::fs::canonicalize(asked)
        .map_err(|error| format!("The folder {}: {error}", asked.display()))?;
    if !folder.is_dir() {
        return Err(format!("{} is not a folder.", folder.display()));
    }
    Ok(strip_verbatim(folder))
}

/// Windows canonical paths start with `\\?\`, which shells and the model read badly; a plain drive path is the same.
pub fn strip_verbatim(path: PathBuf) -> PathBuf {
    let text = path.to_string_lossy();
    match text.strip_prefix(r"\\?\") {
        Some(rest) if !rest.starts_with("UNC") => PathBuf::from(rest),
        _ => path,
    }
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
/// Missing or unreadable settings give none.
fn never_allow_rules(cwd: &Path) -> Vec<PermissionRule> {
    let Ok(data) = draggy_tools::app_data::data_dir(std::env::var_os("APPDATA")) else {
        return Vec::new();
    };
    let Some(settings) = draggy_storage::read_value(&data, "draggy_settings") else {
        return Vec::new();
    };
    rules_from_settings(&settings, cwd)
}

fn rules_from_settings(settings: &str, cwd: &Path) -> Vec<PermissionRule> {
    let rules = serde_json::from_str::<serde_json::Value>(settings)
        .ok()
        .and_then(|value| value.get("permissionRules").cloned())
        .and_then(|value| serde_json::from_value::<Vec<serde_json::Value>>(value).ok())
        .unwrap_or_default();
    rules
        .into_iter()
        .filter_map(|rule| serde_json::from_value::<PermissionRule>(rule).ok())
        .filter(|rule| rule.effect == "deny" && !rule.value.trim().is_empty())
        .filter(|rule| rule.workspace_id.as_deref().is_none_or(str::is_empty))
        .map(|mut rule| {
            let value = rule.value.trim();
            let absolute =
                value.starts_with(['/', '\\', '~']) || value.as_bytes().get(1) == Some(&b':');
            if rule.kind == "path" && !absolute {
                let relative = value.trim_start_matches("./").trim_start_matches(".\\");
                rule.value = cwd.join(relative).display().to_string();
            }
            rule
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

/// The turn as the app would start it for a provider's model in a project folder.
#[allow(clippy::too_many_arguments)]
fn turn_request(
    options: &Options,
    model: &str,
    native_vision: bool,
    mode: PermissionMode,
    offered: &[Tool],
    cwd: &Path,
    history: &[Message],
    prompt: &Message,
    grants: Vec<Grant>,
    rules: Vec<PermissionRule>,
    vm_tools: Option<&[String]>,
) -> TurnRequest {
    let in_vm = vm_tools.is_some();
    let runs_commands = offered.iter().any(|tool| tool.annotations.executes);
    let mut instructions: Vec<String> = options.system.iter().cloned().collect();
    if runs_commands && in_vm {
        instructions.push(VM_NOTE.to_owned());
    } else if runs_commands {
        instructions.push(UNBOXED_NOTE.to_owned());
    }
    let (date, now) = utc_now();
    TurnRequest {
        profile: ModelProfile {
            model: model.to_owned(),
            tool_access: if offered.is_empty() {
                ToolAccess::Unavailable
            } else {
                ToolAccess::Native
            },
            probed: true,
            has_thinking: false,
            thinking_allowed: true,
            // Known text-only catalog models degrade cleanly; unknown/local models let images through.
            native_vision,
            prompt_profile: PromptProfile::Full,
            loop_limit: options.max_turns,
            max_context: None,
            fixed_context: None,
            constrained_tool_calls: true,
            colibri: false,
        },
        workspace_id: "cli".to_owned(),
        settings: PromptSettings {
            effort: Effort::Medium,
            allow_max_in_chat: false,
            web_mode: WebMode::Off,
            custom_instructions: instructions,
        },
        environment: PromptEnvironment {
            has_folder: true,
            project_root: Some(cwd.display().to_string()),
            code_execution: runs_commands,
            library_ready: false,
            has_skills: false,
            command_sandbox: Some(command_place(in_vm, cfg!(target_os = "macos"))),
            sandbox_network: in_vm && options.network,
            sandbox_tools: vm_tools.map(<[String]>::to_vec).unwrap_or_default(),
        },
        tools: offered.iter().map(|tool| tool.definition.clone()).collect(),
        prompt_tools: Vec::new(),
        memory: None,
        skills: Vec::new(),
        date,
        now,
        messages: history.iter().chain([prompt]).cloned().collect(),
        is_continuation: false,
        seed: None,
        compaction: None,
        permission: Some(Permission {
            mode,
            grants,
            rules,
            host_commands: !in_vm,
        }),
        context_base: None,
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
        extra: serde_json::Map::new(),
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

/// How the turn ended, with its answer or its error.
fn summarize(result: Result<AgentResult, TurnError>, halt: &Halt, sink: &Sink) -> Summary {
    // A closed stdout stops the turn too, and that is a failure rather than a cancel.
    let stopped = halt
        .reason()
        .or_else(|| sink.is_broken().then_some(Outcome::Failed));
    let (stop_reason, text, error) = match result {
        Err(error) => (
            stopped.unwrap_or(Outcome::Failed),
            String::new(),
            Some(error.to_string()),
        ),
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
            (outcome, result.text_content, None)
        }
    };
    Summary {
        stop_reason,
        text,
        error: error.filter(|_| stop_reason == Outcome::Failed),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn acp_keeps_the_never_allow_rules_for_every_project() {
        let settings = r#"{"permissionRules":[
            {"id":"a","effect":"deny","kind":"command","value":"curl"},
            {"id":"b","effect":"allow","kind":"command","value":"npm"},
            {"id":"c","effect":"deny","kind":"command","value":"wget","workspaceId":"w1"},
            {"id":"d","effect":"deny","kind":"path","value":"secret"},
            {"id":"e","effect":"deny","kind":"path","value":"/etc"}
        ]}"#;
        let rules = rules_from_settings(settings, Path::new("/p"));
        let kept: Vec<(&str, String)> = rules
            .iter()
            .map(|rule| (rule.id.as_str(), rule.value.clone()))
            .collect();
        assert_eq!(
            kept,
            vec![
                ("a", "curl".to_owned()),
                ("d", Path::new("/p").join("secret").display().to_string()),
                ("e", "/etc".to_owned()),
            ]
        );
        assert!(rules_from_settings("not json", Path::new("/p")).is_empty());
    }

    #[test]
    fn only_commands_outside_the_vm_ask_each_time() {
        let args: Vec<String> = ["acp", "-m", "q", "--mode", "yolo"]
            .into_iter()
            .map(str::to_owned)
            .collect();
        let Ok(crate::Command::Acp(options)) = crate::parse_args(&args) else {
            panic!("expected acp");
        };
        for (in_vm, asks) in [(false, true), (true, false)] {
            let request = turn_request(
                &options,
                "@p/q",
                true,
                options.mode,
                &tools::catalog(),
                Path::new("/p"),
                &[],
                &message("user", "hi", 0),
                Vec::new(),
                Vec::new(),
                in_vm.then_some(&[][..]),
            );
            let permission = request.permission.expect("a permission");
            assert_eq!(
                permission.mode,
                draggy_agent::permissions::PermissionMode::Auto
            );
            assert_eq!(permission.host_commands, asks, "in VM {in_vm}");
        }
    }

    #[test]
    fn only_commands_in_the_vm_follow_the_network_flag() {
        for (network, in_vm, told) in [
            (true, true, true),
            (false, true, false),
            (true, false, false),
        ] {
            let mut args = vec!["acp", "-m", "q"];
            if network {
                args.push("--network");
            }
            let args: Vec<String> = args.into_iter().map(str::to_owned).collect();
            let Ok(crate::Command::Acp(options)) = crate::parse_args(&args) else {
                panic!("expected acp");
            };
            let request = turn_request(
                &options,
                "@p/q",
                true,
                options.mode,
                &tools::catalog(),
                Path::new("/p"),
                &[],
                &message("user", "hi", 0),
                Vec::new(),
                Vec::new(),
                in_vm.then_some(&[][..]),
            );
            assert_eq!(
                request.environment.sandbox_network, told,
                "network {network}, in VM {in_vm}"
            );
        }
    }

    #[test]
    fn on_macos_the_prompt_says_where_commands_run_as_the_app_does() {
        use draggy_agent::prompts::{
            PromptMode, PromptTool, SystemPromptInput, build_system_prompt,
        };
        let fixtures: serde_json::Value = serde_json::from_str(include_str!(
            "../../../../shared/fixtures/agent/prompts.json"
        ))
        .expect("the prompt fixtures parse");
        let app = fixtures["cases"]
            .as_array()
            .and_then(|cases| {
                cases
                    .iter()
                    .find(|case| case["input"]["environment"]["commandSandbox"] == "mac")
            })
            .and_then(|case| case["expected"].as_str())
            .expect("a mac case");
        let args: Vec<String> = ["acp", "-m", "q"].into_iter().map(str::to_owned).collect();
        let Ok(crate::Command::Acp(options)) = crate::parse_args(&args) else {
            panic!("expected acp");
        };
        let request = turn_request(
            &options,
            "@p/q",
            true,
            options.mode,
            &tools::catalog(),
            Path::new("/p"),
            &[],
            &message("user", "hi", 0),
            Vec::new(),
            Vec::new(),
            None,
        );
        let mut environment = request.environment;
        environment.command_sandbox = Some(command_place(false, true));
        let prompt = build_system_prompt(&SystemPromptInput {
            settings: &request.settings,
            mode: PromptMode {
                native_tools: true,
                native_thinking: false,
                profile: Some(PromptProfile::Full),
            },
            environment: &environment,
            tools: &[PromptTool {
                name: "run_command".to_owned(),
                group: "shell".to_owned(),
                usage: String::new(),
                required: Vec::new(),
            }],
            date: "",
            memory: None,
            skills: &[],
            model: None,
            cloud: None,
        });
        let note = prompt
            .split("\n\n")
            .find(|part| part.starts_with("Environment: macOS"))
            .expect("the CLI names the Mac");
        assert!(app.contains(note), "{note}");
        assert_eq!(command_place(true, true), CommandSandbox::Vm);
        assert_eq!(command_place(false, false), CommandSandbox::Host);
    }

    #[test]
    fn in_the_vm_the_prompt_names_the_tier_tools_as_the_app_does() {
        use draggy_agent::prompts::{
            PromptMode, PromptTool, SystemPromptInput, build_system_prompt,
        };
        let fixtures: serde_json::Value = serde_json::from_str(include_str!(
            "../../../../shared/fixtures/agent/prompts.json"
        ))
        .expect("the prompt fixtures parse");
        let case = fixtures["cases"]
            .as_array()
            .and_then(|cases| {
                cases
                    .iter()
                    .find(|case| case["input"]["environment"]["sandboxTools"].is_array())
            })
            .expect("a case with the tier's tools");
        let app = case["expected"].as_str().expect("a prompt");
        let tools: Vec<String> = case["input"]["environment"]["sandboxTools"]
            .as_array()
            .expect("tools")
            .iter()
            .filter_map(|name| name.as_str().map(str::to_owned))
            .collect();
        let args: Vec<String> = ["acp", "-m", "q", "--network"]
            .into_iter()
            .map(str::to_owned)
            .collect();
        let Ok(crate::Command::Acp(options)) = crate::parse_args(&args) else {
            panic!("expected acp");
        };
        let request = turn_request(
            &options,
            "@p/q",
            true,
            options.mode,
            &tools::catalog(),
            Path::new("/p"),
            &[],
            &message("user", "hi", 0),
            Vec::new(),
            Vec::new(),
            Some(&tools),
        );
        let prompt = build_system_prompt(&SystemPromptInput {
            settings: &request.settings,
            mode: PromptMode {
                native_tools: true,
                native_thinking: false,
                profile: Some(PromptProfile::Full),
            },
            environment: &request.environment,
            tools: &[PromptTool {
                name: "run_command".to_owned(),
                group: "shell".to_owned(),
                usage: String::new(),
                required: Vec::new(),
            }],
            date: "",
            memory: None,
            skills: &[],
            model: None,
            cloud: None,
        });
        let note = prompt
            .split("\n\n")
            .find(|part| part.starts_with("Commands run in bash in a Debian Linux VM"))
            .expect("the CLI names the VM");
        assert!(note.contains("Pre-installed in the VM"), "{note}");
        assert!(app.contains(note), "{note}");
    }

    #[test]
    fn the_first_stop_wins() {
        let halt = Halt::new();
        assert_eq!(halt.reason(), None);
        halt.stop(Outcome::Timeout);
        halt.stop(Outcome::Cancelled);
        assert_eq!(halt.reason(), Some(Outcome::Timeout));
        assert!(halt.cancel.is_aborted());
    }

    #[test]
    fn the_date_is_iso() {
        let (date, now) = utc_now();
        assert_eq!(date.len(), 10);
        assert!(date.starts_with("20"));
        assert!(now.ends_with(" UTC"));
    }

    #[test]
    fn supports_vision_follows_catalog_patterns_and_defaults_to_true() {
        assert!(supports_vision(None, "local-model"));
        let catalog = draggy_providers::catalog::Catalog::bundled();
        let entry = catalog.find("deepseek").expect("deepseek catalog entry");
        assert!(!supports_vision(Some(entry), "deepseek-chat"));
        let openai = catalog.find("openai").expect("openai catalog entry");
        assert!(supports_vision(Some(openai), "gpt-4o"));
        assert!(supports_vision(Some(openai), "unlisted-custom-model"));
        assert!(supports_vision(catalog.find("custom"), "mock-model"));
        assert!(supports_vision(
            catalog.find("openrouter"),
            "anthropic/claude-sonnet-4"
        ));
    }
}
