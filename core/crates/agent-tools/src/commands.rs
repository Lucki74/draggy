//! `run_command`, `request_outside_sandbox` and `run_as_admin` from `app/src/tools/commands.ts`. `run_command` runs in the
//! sandbox VM once one is set; it goes to a background task, the editor's terminal or this computer only without one.

use std::future::Future;
use std::path::Path;
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;

use draggy_agent::agent_loop::ToolContext;
use draggy_agent::resume::SearchStep;
use draggy_agent::task_manager::CancelSignal;
use draggy_tools::shell::{
    CommandOutput, CommandRequest, HostLookup, MAX_COMMAND_CHARS, ShellError, ShellInvocation,
    run_command, shell_invocation, timeout_for,
};
use draggy_tools::spawn::CancelToken;
use serde_json::{Value, json};

use crate::patch_step;
use crate::registry::{TextLookup, ToolGroup, ToolOutcome};
use crate::spec::{ToolSpec, parse_specs};
use crate::tasks::TaskBackend;
use crate::workspace::{WorkspaceContext, flag, text};

/// A command in progress somewhere other than this process.
pub type RunFuture<'a> =
    Pin<Box<dyn Future<Output = Result<CommandOutput, ShellError>> + Send + 'a>>;

/// The sandbox VM: runs a command with `root` as its project folder and stops it when `request.cancel` fires.
pub trait CommandRunner: Send + Sync {
    fn run(&self, root: &Path, request: CommandRequest) -> RunFuture<'_>;
}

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

const VM_BACKGROUND: &str = "Background tasks cannot run in the sandbox VM yet. Run the command in the foreground with a longer timeout_seconds.";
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
        let asked = args
            .get("timeout_seconds")
            .and_then(Value::as_f64)
            .map(|seconds| seconds * 1000.0);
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
        ctx.steps.push(SearchStep {
            id: Some(id.clone()),
            kind: "command".to_owned(),
            content: Some(format!("{} `{command}`", lookup.text("runningCommand"))),
            is_complete: Some(false),
            file_content: Some(command.to_owned()),
            language: shell.map(str::to_owned),
            ..SearchStep::default()
        });
        ctx.show_steps();
        let refused = |ctx: &mut ToolContext<'_>, why: &str, error: &str| {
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
            if sandboxed {
                return Err(refused(ctx, VM_BACKGROUND, VM_BACKGROUND));
            }
            let Some(tasks) = &self.tasks else {
                patch_step(ctx.steps, &id, |step| {
                    step.kind = "error".to_owned();
                    step.is_complete = Some(true);
                });
                return Err(NO_BACKGROUND.to_owned());
            };
            let info = match tasks.start(command, shell) {
                Ok(info) => info,
                Err(error) => {
                    let error = error.to_string();
                    return Err(refused(ctx, &error, &error));
                }
            };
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
            self.in_process(Some(runner), command, shell, asked, ctx.cancel)
                .map_err(|error| refusal_words(&error, lookup))
        } else if let Some(terminal) = &self.terminal {
            self.in_terminal(terminal.as_ref(), command, shell, asked, ctx.cancel)
                .map_err(|error| (error.clone(), error))
        } else {
            self.in_process(None, command, shell, asked, ctx.cancel)
                .map_err(|error| refusal_words(&error, lookup))
        };
        let output = match result {
            Ok(output) => output,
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
            if !output.shell.is_empty() {
                step.language = Some(output.shell.clone());
            }
        });
        describe(&output, asked, sandboxed)
    }
    /// Runs a command here, in `vm` when there is one, else on this computer.
    fn in_process(
        &self,
        vm: Option<&dyn CommandRunner>,
        command: &str,
        shell: Option<&str>,
        asked: Option<f64>,
        cancel: &CancelSignal,
    ) -> Result<CommandOutput, ShellError> {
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
        let root = &self.workspace.root;
        self.workspace
            .block_until_cancelled(cancel, token, async move {
                match vm {
                    Some(vm) => vm.run(root, request).await,
                    None => run_command(request).await,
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

/// What the model reads of a finished command. Anything but exit code 0 fails.
fn describe(output: &CommandOutput, asked: Option<f64>, sandboxed: bool) -> Result<String, String> {
    if output.cancelled {
        return Err("TOOL RESULT (run_command): The user stopped the command.".to_owned());
    }
    let status = if output.timed_out {
        let hint = if sandboxed {
            " If it hung in the sandbox, run it once with request_outside_sandbox rather than trying variants."
        } else {
            ""
        };
        format!(
            "The command was still running after {} seconds and was stopped.{hint}",
            timeout_for(asked).as_secs()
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
    let shown = format!("TOOL RESULT (run_command): {status}{cut}\n\n{printed}");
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
