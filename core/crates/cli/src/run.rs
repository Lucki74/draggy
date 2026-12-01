//! One headless turn: the request, the ports, the stop signals, and the summary that ends the output.

use std::io;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use draggy_agent::agent_loop::{
    AgentResult, ModelProfile, Permission, Ports, TailNotes, ToolAccess, TurnError, TurnRequest,
    run_turn,
};
use draggy_agent::effort::Effort;
use draggy_agent::prompts::{PromptEnvironment, PromptProfile, PromptSettings, WebMode};
use draggy_agent::task_manager::{CancelSignal, Message};
use draggy_providers::catalog::{Catalog, CatalogEntry};
use draggy_providers::cost::{CostSource, PriceTable, cost_of_passes};
use draggy_providers::types::{FinishReason, TokenUsage, UsageSource};

use crate::host::{Counter, Elapsed, Host, NoEngine, NoSkills, Observer, PlainRefs};
use crate::model::{self, HttpModel, Sampling};
use crate::stream::{Event, Format, Outcome, RunCost, SCHEMA_VERSION, Sink, Summary};
use crate::tools::{self, CliTools, Tool, Workspace};
use crate::{RunOptions, USAGE_EXIT};

/// Told to the model whenever it may run commands, since the shared tool description promises a sandbox, background tasks and a kept folder.
const UNBOXED_NOTE: &str = "Commands run directly on this machine, not in a sandbox. Each one starts in the project folder and cannot run in the background.";

/// Why a run was stopped from outside the loop. The first reason wins; the cancel signal stops the turn.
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

/// Runs the turn and prints it. Returns the exit code.
pub fn run(options: &RunOptions) -> u8 {
    let env = |name: &str| std::env::var(name).ok();
    let target = match model::resolve(
        &options.provider,
        options.base_url.as_deref(),
        &Catalog::bundled(),
        &env,
    ) {
        Ok(target) => target,
        Err(message) => {
            eprintln!("draggy: {message}");
            return USAGE_EXIT;
        }
    };
    let cwd = match project_folder(options.cwd.as_deref()) {
        Ok(cwd) => cwd,
        Err(message) => {
            eprintln!("draggy: {message}");
            return USAGE_EXIT;
        }
    };
    let limit = Duration::from_secs(options.timeout_secs);
    let started = (|| {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .map_err(|error| format!("Could not start the runtime: {}", model::chain(&error)))?;
        Ok::<_, String>((runtime, model::client(limit)?))
    })();
    let (runtime, client) = match started {
        Ok(started) => started,
        Err(message) => {
            eprintln!("draggy: {message}");
            return Outcome::Failed.code();
        }
    };
    let halt = Arc::new(Halt::new());
    watch(Arc::clone(&halt), limit, &runtime);

    let offered: Vec<Tool> = tools::catalog()
        .into_iter()
        .filter(|tool| options.tools.iter().any(|name| name == tool.name()))
        .collect();
    let sink = Rc::new(Sink::new(
        options.format,
        Box::new(io::stdout()),
        halt.cancel.clone(),
    ));
    sink.emit(&Event::Start {
        version: SCHEMA_VERSION,
        provider: options.provider.clone(),
        model: options.model.clone(),
        mode: options.mode_name(),
        cwd: cwd.display().to_string(),
        tools: offered.iter().map(|tool| tool.name().to_owned()).collect(),
    });
    let request = turn_request(options, &offered, &cwd);

    let entry = target.connection.entry.clone();
    let mut client = HttpModel {
        target,
        model: options.model.clone(),
        sampling: Sampling {
            max_tokens: options.max_tokens,
            temperature: options.temperature,
        },
        client,
        cancel: halt.cancel.clone(),
        sink: Rc::clone(&sink),
    };
    let keys = vec![
        "DRAGGY_API_KEY".to_owned(),
        model::key_variable(&options.provider),
    ];
    let workspace = Workspace::new(cwd, keys, runtime.handle().clone());
    let commands = offered
        .iter()
        .filter(|tool| tool.annotations.executes)
        .map(|tool| tool.name().to_owned())
        .collect();
    let mut runtime_tools = CliTools::new(offered, workspace);
    let mut host = Host::new(Rc::clone(&sink), halt.cancel.clone(), commands);
    let mut observer = Observer {
        sink: Rc::clone(&sink),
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
    let cost = run_cost(entry.as_ref(), &options.model, &sink.usages());
    let summary = summarize(result, &halt, &sink, options, cost);
    if sink.format() == Format::Text {
        if let Some(error) = &summary.error {
            eprintln!("draggy: {error}");
        }
        if let Some(notice) = &summary.notice {
            eprintln!("draggy: {notice}");
        }
    }
    sink.emit(&Event::Result(summary.clone()));
    // A closed stdout cannot carry the result, so stderr is the only place left to say why.
    if sink.is_broken() {
        eprintln!("draggy: Stopped: stdout was closed.");
        return Outcome::Failed.code();
    }
    summary.exit_code
}

/// The folder the tools work in: `--cwd`, or the current one. It has to exist.
fn project_folder(asked: Option<&Path>) -> Result<PathBuf, String> {
    let folder = match asked {
        Some(folder) => folder.to_path_buf(),
        None => std::env::current_dir()
            .map_err(|error| format!("Could not read the current folder: {error}"))?,
    };
    let folder = std::fs::canonicalize(&folder)
        .map_err(|error| format!("--cwd {}: {error}", folder.display()))?;
    if !folder.is_dir() {
        return Err(format!("--cwd {} is not a folder.", folder.display()));
    }
    Ok(strip_verbatim(folder))
}

/// Windows canonical paths start with `\\?\`, which shells and the model read badly; a plain drive path is the same.
fn strip_verbatim(path: PathBuf) -> PathBuf {
    let text = path.to_string_lossy();
    match text.strip_prefix(r"\\?\") {
        Some(rest) if !rest.starts_with("UNC") => PathBuf::from(rest),
        _ => path,
    }
}

/// The turn as the app would start it for a provider's model in a project folder.
fn turn_request(options: &RunOptions, offered: &[Tool], cwd: &Path) -> TurnRequest {
    let runs_commands = offered.iter().any(|tool| tool.annotations.executes);
    let mut instructions: Vec<String> = options.system.iter().cloned().collect();
    if runs_commands {
        instructions.push(UNBOXED_NOTE.to_owned());
    }
    let (date, now) = utc_now();
    TurnRequest {
        profile: ModelProfile {
            model: format!("@{}/{}", options.provider, options.model),
            tool_access: if offered.is_empty() {
                ToolAccess::Unavailable
            } else {
                ToolAccess::Native
            },
            probed: true,
            has_thinking: false,
            thinking_allowed: true,
            native_vision: false,
            prompt_profile: PromptProfile::Full,
            loop_limit: options.max_turns,
            max_context: None,
            fixed_context: None,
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
        },
        tools: offered.iter().map(|tool| tool.definition.clone()).collect(),
        prompt_tools: Vec::new(),
        memory: None,
        skills: Vec::new(),
        date,
        now,
        messages: vec![Message {
            id: "u1".to_owned(),
            role: "user".to_owned(),
            content: options.prompt.clone(),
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
        }],
        is_continuation: false,
        seed: None,
        compaction: None,
        permission: Some(Permission {
            mode: options.mode,
            grants: Vec::new(),
        }),
        context_base: None,
    }
}

/// Today's date and the time in UTC, as `2026-12-01` and `09:30 UTC`. The CLI has no locale to format for.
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

/// The last line: how the run ended, and what it cost in tokens.
fn summarize(
    result: Result<AgentResult, TurnError>,
    halt: &Halt,
    sink: &Sink,
    options: &RunOptions,
    cost: Option<RunCost>,
) -> Summary {
    // A closed stdout stops the turn too, and that is a failure rather than a Ctrl-C.
    let stopped = halt
        .reason()
        .or_else(|| sink.is_broken().then_some(Outcome::Failed));
    let (outcome, text, error) = match result {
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
    let error = match outcome {
        Outcome::Failed => error,
        _ => None,
    };
    let notice = match outcome {
        Outcome::Timeout => Some(format!(
            "Stopped after {} s (--timeout).",
            options.timeout_secs
        )),
        Outcome::MaxTurns => Some(format!(
            "Stopped after {} model requests (--max-turns).",
            options.max_turns.unwrap_or_default()
        )),
        Outcome::Cancelled => Some("Stopped by Ctrl-C.".to_owned()),
        Outcome::Length => sink
            .notice()
            .or_else(|| Some("Stopped: an answer hit the length limit.".to_owned())),
        Outcome::Done | Outcome::Failed => sink.notice(),
    };
    Summary {
        stop_reason: outcome,
        exit_code: outcome.code(),
        turns: sink.passes(),
        usage: sink.tokens(),
        cost,
        text,
        error,
        notice,
    }
}

/// Prices the run as the app prices a turn, from the bundled rate card only. A local engine carries no cost.
fn run_cost(entry: Option<&CatalogEntry>, model: &str, passes: &[TokenUsage]) -> Option<RunCost> {
    let entry = entry.filter(|entry| entry.kind == "cloud")?;
    let table = PriceTable::bundled();
    // A custom server can be anything, so only a figure it reports itself can price it.
    let price = match (&table, entry.id.as_str()) {
        (Some(table), id) if id != "custom" => table.lookup(id, model),
        _ => None,
    };
    let cost = cost_of_passes(passes, price);
    let estimated = cost.source == CostSource::Table
        && passes
            .iter()
            .any(|pass| pass.source == UsageSource::Estimated);
    Some(RunCost {
        micros: cost.micros?,
        currency: "USD",
        source: match cost.source {
            _ if estimated => "estimated",
            CostSource::Reported => "reported",
            _ => "table",
        },
    })
}

/// Stops the run at the deadline, or on Ctrl-C. A failed Ctrl-C hookup leaves the default, which ends the process.
fn watch(halt: Arc<Halt>, limit: Duration, runtime: &tokio::runtime::Runtime) {
    let on_deadline = Arc::clone(&halt);
    runtime.spawn(async move {
        tokio::time::sleep(limit).await;
        on_deadline.stop(Outcome::Timeout);
    });
    runtime.spawn(async move {
        if tokio::signal::ctrl_c().await.is_ok() {
            halt.stop(Outcome::Cancelled);
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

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
}
