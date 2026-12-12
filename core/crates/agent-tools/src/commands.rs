//! `run_command` from `app/src/tools/commands.ts` for a headless host. The sandbox VM always wins: a command goes to
//! a background task, the editor's terminal or this computer only when there is no VM.

use std::future::Future;
use std::path::Path;
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;

use draggy_agent::agent_loop::ToolContext;
use draggy_agent::task_manager::CancelSignal;
use draggy_tools::shell::{
    CommandOutput, CommandRequest, HostLookup, MAX_COMMAND_CHARS, ShellError, ShellInvocation,
    run_command, shell_invocation, timeout_for,
};
use draggy_tools::spawn::CancelToken;
use serde_json::Value;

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

const VM_BACKGROUND: &str = "TOOL RESULT (run_command): Background tasks cannot run in the sandbox VM yet. Run the command in the foreground with a longer timeout_seconds.";
const NO_BACKGROUND: &str = "TOOL RESULT (run_command): Background commands are not available here. Run it in the foreground, with timeout_seconds if it is slow.";

pub struct CommandsGroup {
    specs: Vec<ToolSpec>,
    workspace: WorkspaceContext,
    vm: Option<Box<dyn CommandRunner>>,
    terminal: Option<Box<dyn EditorTerminal>>,
    tasks: Option<Arc<dyn TaskBackend>>,
}

impl CommandsGroup {
    pub fn new(workspace: WorkspaceContext) -> Self {
        Self {
            specs: parse_specs(include_str!("../../../../shared/tools/commands.json")),
            workspace,
            vm: None,
            terminal: None,
            tasks: None,
        }
    }

    pub fn with_vm(mut self, vm: Option<Box<dyn CommandRunner>>) -> Self {
        self.vm = vm;
        self
    }

    pub fn with_terminal(mut self, terminal: Option<Box<dyn EditorTerminal>>) -> Self {
        self.terminal = terminal;
        self
    }

    /// Where `background: true` commands start. Never used while a VM is set.
    pub fn with_tasks(mut self, tasks: Option<Arc<dyn TaskBackend>>) -> Self {
        self.tasks = tasks;
        self
    }

    fn command(&self, args: &Value, cancel: &CancelSignal) -> Result<String, String> {
        let command = text(args, "command");
        let shell = Some(text(args, "shell")).filter(|shell| !shell.is_empty());
        let asked = args
            .get("timeout_seconds")
            .and_then(Value::as_f64)
            .map(|seconds| seconds * 1000.0);
        let result = if let Some(vm) = &self.vm {
            if flag(args, "background") {
                return Err(VM_BACKGROUND.to_owned());
            }
            self.in_process(Some(vm.as_ref()), command, shell, asked, cancel)
                .map_err(|error| error.to_string())
        } else if flag(args, "background") {
            return self.in_background(command, shell);
        } else if let Some(terminal) = &self.terminal {
            self.in_terminal(terminal.as_ref(), command, shell, asked, cancel)
        } else {
            self.in_process(None, command, shell, asked, cancel)
                .map_err(|error| error.to_string())
        };
        let output = result.map_err(|error| {
            format!("TOOL RESULT (run_command): Could not run the command. {error}")
        })?;
        describe(&output, asked)
    }

    fn in_background(&self, command: &str, shell: Option<&str>) -> Result<String, String> {
        let tasks = self
            .tasks
            .as_ref()
            .ok_or_else(|| NO_BACKGROUND.to_owned())?;
        let info = tasks.start(command, shell).map_err(|error| {
            format!("TOOL RESULT (run_command): Could not run the command. {error}")
        })?;
        Ok(format!(
            "TOOL RESULT (run_command): Started in the background as task {}. Read it with task_output, wait for it with task_wait, end it with task_stop.",
            info.id
        ))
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
fn describe(output: &CommandOutput, asked: Option<f64>) -> Result<String, String> {
    if output.cancelled {
        return Err("TOOL RESULT (run_command): The user stopped the command.".to_owned());
    }
    let status = if output.timed_out {
        format!(
            "The command was still running after {} seconds and was stopped.",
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
        _name: &str,
        args: &Value,
        ctx: &mut ToolContext<'_>,
        _text: &dyn TextLookup,
    ) -> ToolOutcome {
        self.command(args, ctx.cancel).into()
    }
}
