//! `run_command`, `request_outside_sandbox` and `run_as_admin` from `app/src/tools/commands.ts`. `run_command` runs in the
//! sandbox VM once one is set; it goes to a background task, the editor's terminal or this computer only without one.

use std::future::Future;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use draggy_agent::agent_loop::ToolContext;
use draggy_agent::resume::SearchStep;
use draggy_agent::task_manager::CancelSignal;
use draggy_tools::shell::{
    CommandOutput, CommandRequest, HostLookup, MAX_COMMAND_CHARS, ShellError, ShellInvocation,
    run_command, run_command_or_leave, shell_invocation, timeout_for,
};
use draggy_tools::spawn::CancelToken;
use serde_json::{Value, json};

use crate::registry::{TextLookup, ToolGroup, ToolOutcome};
use crate::spec::{ToolSpec, parse_specs};
use crate::tasks::TaskBackend;
use crate::workspace::{WorkspaceContext, flag, text};
use crate::{js, patch_step};
use draggy_tools::tasks::{TaskError, TaskInfo};

/// A command in progress somewhere other than this process.
pub type RunFuture<'a> = Pin<Box<dyn Future<Output = Result<Ran, ShellError>> + Send + 'a>>;

/// Where a running command's output goes as it arrives.
pub type OutputSink = Arc<dyn Fn(&str) + Send + Sync>;

/// How a command a runner took ended: it ran to an end, or it moved to a background task while still running.
#[derive(Debug)]
pub enum Ran {
    /// `notes` are what the shell or the folder it ended in add to the result, each on its own line after the status.
    Ended {
        output: CommandOutput,
        notes: Vec<String>,
        /// The files that appeared meanwhile, as the host lists them for the window. The row carries them as they are.
        files: Option<Value>,
        /// It passed its time limit, but nothing here could end it: a command with administrator rights on Windows.
        left: bool,
    },
    Moved {
        task_id: String,
        output: String,
        shell: String,
        /// The command itself ended; what runs on is a program it started.
        left: bool,
    },
}

impl Ran {
    /// A command that ended with nothing to add to its output.
    pub fn ended(output: CommandOutput) -> Self {
        Self::Ended {
            output,
            notes: Vec::new(),
            files: None,
            left: false,
        }
    }
}

/// One command's link to its row: the id the row's "Send to background" names, and where its output goes meanwhile.
pub struct Live {
    pub run_id: String,
    pub output: OutputSink,
}

/// The sandbox VM or this computer: runs a command with `root` as its project folder and stops it when
/// `request.cancel` fires.
pub trait CommandRunner: Send + Sync {
    fn run(&self, root: &Path, request: CommandRequest, live: Live) -> RunFuture<'_>;

    /// Where this chat's last command on this computer ended, which is where the next one starts.
    fn last_folder(&self) -> Option<PathBuf> {
        None
    }

    /// Starts `command` as a background task that runs where this runner runs, in the VM for the sandbox. `None`
    /// when this runner keeps no tasks of its own.
    fn start_background(
        &self,
        _root: &Path,
        _command: &str,
        _shell: Option<&str>,
    ) -> Option<Result<TaskInfo, TaskError>> {
        None
    }
}

/// The terminal pane's copy of each command, as commands.ts feeds `startAgentBlock`, `appendAgentBlock` and
/// `finishAgentBlock`. While a block runs, the command is the one the send-to-background shortcut reaches.
pub trait CommandBlocks: Send + Sync {
    fn start(&self, run_id: &str, command: &str, shell: Option<&str>);
    fn output(&self, run_id: &str, chunk: &str);
    fn finish(&self, run_id: &str, end: BlockEnd);
}

/// How a block ended, as `finishAgentBlock` takes it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BlockEnd {
    pub status: BlockStatus,
    pub exit_code: Option<i32>,
    pub shell: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BlockStatus {
    Done,
    Failed,
    Stopped,
    /// It runs on as a background task.
    Background,
}

/// How much of a running command's output its row holds before it ends, as `LIVE_OUTPUT_CHARS` in commands.ts.
const LIVE_OUTPUT_CHARS: usize = 20_000;
/// How much of a block the terminal pane keeps, as `MAX_BLOCK_CHARS` in terminalBus.ts.
const PANE_CHARS: usize = 40_000;
/// The row and the pane are brought up to date a few times a second while output arrives, not on every chunk.
const REDRAW: Duration = Duration::from_millis(150);

/// The editor's own terminal, where the user watches a command that runs on this computer.
pub trait EditorTerminal: Send + Sync {
    /// Runs `invocation` in `cwd` until it ends, `limit` passes or `cancel` fires. The output comes back clipped.
    fn run(
        &self,
        invocation: &ShellInvocation,
        cwd: &Path,
        limit: Duration,
        cancel: &CancelSignal,
    ) -> Result<CommandOutput, String>;
}

const NO_BACKGROUND: &str = "TOOL RESULT (run_command): Background commands are not available here. Run it in the foreground, with timeout_seconds if it is slow.";
const REQUEST_OUTSIDE_SANDBOX: &str = "request_outside_sandbox";
const RUN_AS_ADMIN: &str = "run_as_admin";

pub struct CommandsGroup {
    /// The tools the model is offered.
    specs: Vec<ToolSpec>,
    /// Tools that run although the model is not offered them: a command the user allowed on this computer because
    /// the sandbox was not ready.
    hidden: Vec<ToolSpec>,
    workspace: WorkspaceContext,
    vm: Option<Box<dyn CommandRunner>>,
    outside: Option<Box<dyn CommandRunner>>,
    elevated: Option<Box<dyn CommandRunner>>,
    terminal: Option<Box<dyn EditorTerminal>>,
    tasks: Option<Arc<dyn TaskBackend>>,
    blocks: Option<Arc<dyn CommandBlocks>>,
}

fn spec(name: &str) -> ToolSpec {
    parse_specs(include_str!("../../../../shared/tools/commands.json"))
        .into_iter()
        .find(|spec| spec.name() == name)
        .expect("shared/tools/commands.json has every command tool")
}

impl CommandsGroup {
    pub fn new(workspace: WorkspaceContext) -> Self {
        Self {
            specs: vec![spec("run_command")],
            hidden: Vec::new(),
            workspace,
            vm: None,
            outside: None,
            elevated: None,
            terminal: None,
            tasks: None,
            blocks: None,
        }
    }

    /// The sandbox VM, where `run_command` runs once it is set.
    pub fn with_vm(mut self, vm: Option<Box<dyn CommandRunner>>) -> Self {
        self.vm = vm;
        self
    }

    /// This computer, for a command the user allowed to leave the sandbox, and for `run_command` without a VM.
    /// `offered` lists `request_outside_sandbox`; otherwise it runs only for a command the loop asked about because
    /// the sandbox was not ready.
    pub fn with_outside(mut self, outside: Box<dyn CommandRunner>, offered: bool) -> Self {
        self.outside = Some(outside);
        let list = if offered {
            &mut self.specs
        } else {
            &mut self.hidden
        };
        list.push(spec(REQUEST_OUTSIDE_SANDBOX));
        self
    }

    /// Administrator rights for `run_as_admin`, which is offered once this is set.
    pub fn with_elevated(mut self, elevated: Box<dyn CommandRunner>) -> Self {
        self.elevated = Some(elevated);
        self.specs.push(spec(RUN_AS_ADMIN));
        self
    }

    pub fn with_terminal(mut self, terminal: Option<Box<dyn EditorTerminal>>) -> Self {
        self.terminal = terminal;
        self
    }

    /// Where `background: true` commands start. Never used for a command that runs in the VM.
    pub fn with_tasks(mut self, tasks: Option<Arc<dyn TaskBackend>>) -> Self {
        self.tasks = tasks;
        self
    }

    /// The terminal pane, which gets every command this group runs.
    pub fn with_blocks(mut self, blocks: Arc<dyn CommandBlocks>) -> Self {
        self.blocks = Some(blocks);
        self
    }

    /// `runInBox` in commands.ts: runs the call where it belongs and keeps a step that says what happened.
    fn command(
        &self,
        name: &str,
        args: &Value,
        ctx: &mut ToolContext<'_>,
        lookup: &dyn TextLookup,
    ) -> Result<String, String> {
        let command = text(args, "command").trim();
        let shell = Some(text(args, "shell")).filter(|shell| !shell.is_empty());
        let seconds = limit_seconds(args);
        let asked = Some(seconds * 1000.0);
        let background = name != RUN_AS_ADMIN && flag(args, "background");
        let (runner, sandboxed) = match name {
            RUN_AS_ADMIN => (self.elevated.as_deref(), false),
            REQUEST_OUTSIDE_SANDBOX => (self.outside.as_deref(), false),
            _ => match &self.vm {
                Some(vm) => (Some(vm.as_ref()), true),
                None => (self.outside.as_deref(), false),
            },
        };

        let id = ctx.new_id();
        let mut step = SearchStep {
            id: Some(id.clone()),
            kind: "command".to_owned(),
            content: Some(format!("{} `{command}`", lookup.text("runningCommand"))),
            is_complete: Some(false),
            file_content: Some(command.to_owned()),
            language: shell.map(str::to_owned),
            ..SearchStep::default()
        };
        step.extra.insert("runId".into(), json!(id));
        if name == RUN_AS_ADMIN {
            let reason = text(args, "reason").trim();
            step.extra.insert("adminReason".into(), json!(reason));
        }
        ctx.steps.push(step);
        ctx.show_steps();
        if let Some(blocks) = &self.blocks {
            blocks.start(&id, command, shell);
        }
        let finish = |status: BlockStatus, exit_code: Option<i32>, ran_in: Option<&str>| {
            if let Some(blocks) = &self.blocks {
                let shell = ran_in.filter(|ran_in| !ran_in.is_empty()).or(shell);
                let end = BlockEnd {
                    status,
                    exit_code,
                    shell: shell.map(str::to_owned),
                };
                blocks.finish(&id, end);
            }
        };
        let refused = |ctx: &mut ToolContext<'_>, why: &str, error: &str| {
            finish(BlockStatus::Failed, None, None);
            patch_step(ctx.steps, &id, |step| {
                step.kind = "error".to_owned();
                step.is_complete = Some(true);
                step.content = Some(format!(
                    "{} `{command}`: {why}",
                    lookup.text("commandFailed")
                ));
            });
            format!("TOOL RESULT (run_command): Could not run the command. {error}")
        };

        if background {
            let in_vm = runner
                .filter(|_| sandboxed)
                .and_then(|vm| vm.start_background(&self.workspace.root, command, shell));
            let started = match (in_vm, &self.tasks) {
                (Some(started), _) => started,
                (None, Some(tasks)) if !sandboxed => tasks.start(command, shell),
                _ => {
                    finish(BlockStatus::Failed, None, None);
                    patch_step(ctx.steps, &id, |step| {
                        step.kind = "error".to_owned();
                        step.is_complete = Some(true);
                    });
                    return Err(NO_BACKGROUND.to_owned());
                }
            };
            let info = match started {
                Ok(info) => info,
                Err(error) => {
                    let error = error.to_string();
                    return Err(refused(ctx, &error, &error));
                }
            };
            finish(BlockStatus::Background, None, Some(&info.shell));
            patch_step(ctx.steps, &id, |step| {
                step.is_complete = Some(true);
                step.content = Some(format!("{} `{command}`", lookup.text("commandBackground")));
                step.stdout = Some(String::new());
                step.extra.insert("taskId".into(), json!(info.id));
            });
            return Ok(format!(
                "TOOL RESULT (run_command): Started in the background as task {}. Read it with task_output, wait for it with task_wait, end it with task_stop. You are told when it ends.",
                info.id
            ));
        }

        let result = if let Some(runner) = runner {
            self.in_process(Some(runner), command, shell, asked, &id, ctx)
                .map_err(|error| refusal_words(&error, lookup))
        } else if let Some(terminal) = &self.terminal {
            self.in_terminal(terminal.as_ref(), command, shell, asked, ctx.cancel)
                .map(Ran::ended)
                .map_err(|error| (error.clone(), error))
        } else {
            self.in_process(None, command, shell, asked, &id, ctx)
                .map_err(|error| refusal_words(&error, lookup))
        };
        let (output, notes, files, left) = match result {
            Ok(Ran::Ended {
                output,
                notes,
                files,
                left,
            }) => (output, notes, files, left),
            Ok(Ran::Moved {
                task_id,
                output,
                shell: ran_in,
                left,
            }) => {
                finish(BlockStatus::Background, None, Some(&ran_in));
                patch_step(ctx.steps, &id, |step| {
                    step.is_complete = Some(true);
                    step.content =
                        Some(format!("{} `{command}`", lookup.text("commandBackground")));
                    step.stdout = Some(output.clone());
                    if !ran_in.is_empty() {
                        step.language = Some(ran_in.clone());
                    }
                    step.extra.insert("taskId".into(), json!(task_id));
                });
                return Ok(moved(&task_id, &output, seconds, sandboxed, left));
            }
            Err((why, error)) => return Err(refused(ctx, &why, &error)),
        };
        let verb = if output.cancelled {
            "commandStopped"
        } else if output.timed_out {
            "commandTimedOut"
        } else if output.success {
            "ranCommand"
        } else {
            "commandFailed"
        };
        let status = if output.cancelled || output.timed_out {
            BlockStatus::Stopped
        } else if output.success {
            BlockStatus::Done
        } else {
            BlockStatus::Failed
        };
        finish(status, output.exit_code, Some(&output.shell));
        let settled = output.success || output.cancelled;
        let exit = output
            .exit_code
            .map_or_else(|| "?".to_owned(), |code| code.to_string());
        patch_step(ctx.steps, &id, |step| {
            step.is_complete = Some(true);
            step.content = Some(if settled {
                format!("{} `{command}`", lookup.text(verb))
            } else {
                format!("{} `{command}` (exit {exit})", lookup.text(verb))
            });
            if !settled {
                step.extra.insert("failed".into(), json!(true));
            }
            step.stdout = Some(output.output.clone());
            if let Some(files) = files.filter(|_| output.success) {
                step.extra.insert("commandFiles".into(), files);
            }
            if !output.shell.is_empty() {
                step.language = Some(output.shell.clone());
            }
        });
        describe(&output, &notes, seconds, sandboxed, left)
    }

    /// Runs a command here, in `runner` when there is one, else on this computer. Output that arrives meanwhile
    /// reaches the row `id` a few times a second and the terminal pane at once.
    fn in_process(
        &self,
        runner: Option<&dyn CommandRunner>,
        command: &str,
        shell: Option<&str>,
        asked: Option<f64>,
        id: &str,
        ctx: &mut ToolContext<'_>,
    ) -> Result<Ran, ShellError> {
        let token = CancelToken::new();
        let request = CommandRequest {
            cwd: self.workspace.root.clone(),
            command: command.to_owned(),
            shell: shell.map(str::to_owned),
            timeout_ms: asked,
            base_env: Some(self.workspace.base_env()),
            cancel: token.clone(),
            sandbox: None,
        };
        let recent = Arc::new(Mutex::new(Recent::default()));
        let output: OutputSink = {
            let recent = Arc::clone(&recent);
            Arc::new(move |chunk: &str| {
                recent
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .push(chunk);
            })
        };
        let take = || recent.lock().unwrap_or_else(PoisonError::into_inner).take();
        let blocks = self.blocks.as_deref();
        let live = Live {
            run_id: id.to_owned(),
            output,
        };
        let root = &self.workspace.root;
        let tasks = self.tasks.as_deref();
        let running = async move {
            match runner {
                Some(runner) => runner.run(root, request, live).await,
                None => match tasks {
                    Some(tasks) => run_or_hand_over(tasks, command, request).await,
                    None => run_command(request).await.map(Ran::ended),
                },
            }
        };
        let cancel = ctx.cancel;
        self.workspace
            .block_until_cancelled(cancel, token, async move {
                tokio::pin!(running);
                let mut redraw = tokio::time::interval(REDRAW);
                redraw.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
                loop {
                    tokio::select! {
                        // An ended command is answered at once; the pane gets its last output, the row its result.
                        biased;
                        ran = &mut running => {
                            if let (Some(blocks), Some((fresh, _))) = (blocks, take()) {
                                blocks.output(id, &fresh);
                            }
                            return ran;
                        }
                        _ = redraw.tick() => {
                            if let Some((fresh, tail)) = take() {
                                if let Some(blocks) = blocks {
                                    blocks.output(id, &fresh);
                                }
                                patch_step(ctx.steps, id, |step| step.stdout = Some(tail));
                                ctx.show_steps();
                            }
                        }
                    }
                }
            })
    }

    /// Runs a command in the editor's terminal, checked as a local command is checked before it starts.
    fn in_terminal(
        &self,
        terminal: &dyn EditorTerminal,
        command: &str,
        shell: Option<&str>,
        asked: Option<f64>,
        cancel: &CancelSignal,
    ) -> Result<CommandOutput, String> {
        if command.trim().is_empty() {
            return Err(ShellError::NoCommand.to_string());
        }
        if command.chars().count() > MAX_COMMAND_CHARS {
            return Err(ShellError::TooLong.to_string());
        }
        let invocation = shell_invocation(command, shell, &HostLookup::current())
            .map_err(|error| error.to_string())?;
        terminal.run(
            &invocation,
            &self.workspace.root,
            timeout_for(asked),
            cancel,
        )
    }
}

/// Runs a command here. A program it leaves running, such as a dev server started with `&`, becomes a task.
async fn run_or_hand_over(
    tasks: &dyn TaskBackend,
    command: &str,
    request: CommandRequest,
) -> Result<Ran, ShellError> {
    let (mut output, left) = run_command_or_leave(request).await?;
    let Some(left) = left else {
        return Ok(Ran::ended(output));
    };
    match tasks.adopt(command, &output.shell, &output.output, left) {
        Ok(task) => Ok(Ran::Moved {
            task_id: task.id,
            output: output.output,
            shell: output.shell,
            left: true,
        }),
        Err(left) => {
            output.exit_code = left.end();
            output.success = output.exit_code == Some(0);
            let note = "A program it started was still running and was ended, because this chat cannot take another background task.";
            Ok(Ran::Ended {
                output,
                notes: vec![note.to_owned()],
                files: None,
                left: false,
            })
        }
    }
}

/// What the model reads of a command that keeps running as a task: it passed its time limit, the user sent it away, or
/// it ended and `left` a program running.
fn moved(task_id: &str, output: &str, seconds: f64, sandboxed: bool, left: bool) -> String {
    let what = if left {
        "The command ended, but a program it started is still running.".to_owned()
    } else {
        format!(
            "The command is still running: it passed its {} second limit or the user sent it away.",
            draggy_js::number_to_string(seconds)
        )
    };
    let hint = if sandboxed && !left {
        " If it should have finished by now, it may be stuck in the sandbox: run it once with request_outside_sandbox rather than trying variants."
    } else {
        ""
    };
    let seen = if output.is_empty() {
        String::new()
    } else {
        format!("\n\nOutput so far:\n{output}")
    };
    format!(
        "TOOL RESULT (run_command): {what} It keeps running as background task {task_id}. Read it with task_output, wait for it with task_wait, end it with task_stop. You are told when it ends.{hint}{seen}"
    )
}

/// What a running command printed lately, at least the last `PANE_CHARS` characters, and how many bytes at its end the
/// screen has not seen. The reader only appends here, so a slow window never holds the command back.
#[derive(Default)]
struct Recent {
    text: String,
    unseen: usize,
}

impl Recent {
    fn push(&mut self, chunk: &str) {
        self.text.push_str(chunk);
        self.unseen += chunk.len();
        // Four bytes per character at most; cutting only past twice that keeps each byte's share of the work constant.
        if self.text.len() > 8 * PANE_CHARS {
            let mut cut = self.text.len() - 4 * PANE_CHARS;
            while !self.text.is_char_boundary(cut) {
                cut -= 1;
            }
            self.text.drain(..cut);
            self.unseen = self.unseen.min(self.text.len());
        }
    }

    /// What arrived since the last look, for the pane, and the row's tail; `None` when nothing did.
    // TS quirk: JavaScript counts UTF-16 units, so an emoji counts as two there and as one here.
    fn take(&mut self) -> Option<(String, String)> {
        if self.unseen == 0 {
            return None;
        }
        let fresh = self.text[self.text.len() - std::mem::take(&mut self.unseen)..].to_owned();
        let tail = self
            .text
            .char_indices()
            .rev()
            .nth(LIVE_OUTPUT_CHARS - 1)
            .map_or(0, |(at, _)| at);
        Some((fresh, self.text[tail..].to_owned()))
    }
}

/// `seconds` in commands.ts: `Math.min(Math.max(Number(timeout_seconds) || 120, 1), 600)`.
fn limit_seconds(args: &Value) -> f64 {
    let asked = js::number(args.get("timeout_seconds"));
    let asked = if asked.is_nan() || asked == 0.0 {
        120.0
    } else {
        asked
    };
    asked.clamp(1.0, 600.0)
}

/// What the model reads of a finished command. Anything but exit code 0 fails.
fn describe(
    output: &CommandOutput,
    notes: &[String],
    seconds: f64,
    sandboxed: bool,
    left: bool,
) -> Result<String, String> {
    if output.cancelled {
        return Err("TOOL RESULT (run_command): The user stopped the command.".to_owned());
    }
    let status = if output.timed_out {
        let hint = if sandboxed {
            " If it hung in the sandbox, run it once with request_outside_sandbox rather than trying variants."
        } else {
            ""
        };
        let end = if left {
            "and cannot be ended from here, so it may still be running as administrator."
        } else {
            "and was stopped."
        };
        format!(
            "The command was still running after {} seconds {end}{hint}",
            draggy_js::number_to_string(seconds)
        )
    } else {
        match (output.exit_code, &output.signal) {
            (Some(code), _) => format!("Exit code {code}."),
            (None, Some(signal)) => format!("Ended by signal {signal}."),
            (None, None) => "Ended without an exit code.".to_owned(),
        }
    };
    let cut = if output.truncated {
        " The middle of the output was cut."
    } else {
        ""
    };
    let printed = if output.output.is_empty() {
        "(no output)"
    } else {
        &output.output
    };
    let notes: String = notes.iter().map(|note| format!("\n{note}")).collect();
    let shown = format!("TOOL RESULT (run_command): {status}{cut}{notes}\n\n{printed}");
    if output.exit_code == Some(0) && !output.timed_out {
        Ok(shown)
    } else {
        Err(shown)
    }
}

impl ToolGroup for CommandsGroup {
    fn group(&self) -> &'static str {
        "shell"
    }

    fn specs(&self) -> &[ToolSpec] {
        &self.specs
    }

    fn hidden(&self) -> &[ToolSpec] {
        &self.hidden
    }

    fn command_folder(&self) -> Option<PathBuf> {
        self.outside.as_ref()?.last_folder()
    }

    fn run(
        &mut self,
        name: &str,
        args: &Value,
        ctx: &mut ToolContext<'_>,
        text: &dyn TextLookup,
    ) -> String {
        self.run_outcome(name, args, ctx, text).text
    }

    fn run_outcome(
        &mut self,
        name: &str,
        args: &Value,
        ctx: &mut ToolContext<'_>,
        text: &dyn TextLookup,
    ) -> ToolOutcome {
        self.command(name, args, ctx, text).into()
    }
}

/// Why a command did not run: the step's words and the model's. A sandbox that stopped answering is named in the
/// user's language on the step, as the window words it.
fn refusal_words(error: &ShellError, lookup: &dyn TextLookup) -> (String, String) {
    let said = error.to_string();
    match error {
        ShellError::SandboxNotAnswering(_) => (lookup.text("sandboxNoAnswerRefused"), said),
        _ => (said.clone(), said),
    }
}
