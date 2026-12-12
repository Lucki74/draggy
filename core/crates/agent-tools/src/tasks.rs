//! The background task tools from `app/src/tools/tasks.ts`: read a task's output, list, wait for, stop and type into
//! the tasks `run_command` started with `background: true`.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use draggy_agent::agent_loop::ToolContext;
use draggy_agent::resume::SearchStep;
use draggy_agent::task_manager::CancelSignal;
use draggy_tools::spawn::CancelToken;
use draggy_tools::tasks::{
    MAX_WAIT, OutputQuery, OutputRead, TaskError, TaskInfo, TaskManager, WaitResult, describe_task,
};
use serde_json::{Value, json};

use crate::registry::{ConcurrentGroup, TextLookup, ToolGroup, ToolOutcome};
use crate::spec::{ToolSpec, parse_specs};
use crate::workspace::{CANCEL_POLL, WorkspaceContext, text};

/// How long `task_wait` waits when the call names no time.
const DEFAULT_WAIT: Duration = Duration::from_secs(30);

/// The tasks of one chat, wherever they run.
pub trait TaskBackend: Send + Sync {
    fn start(&self, command: &str, shell: Option<&str>) -> Result<TaskInfo, TaskError>;
    fn list(&self) -> Vec<TaskInfo>;
    fn output(&self, id: &str, query: &OutputQuery) -> Result<OutputRead, TaskError>;
    /// Blocks until the task ends, its new output matches `pattern`, `timeout` passes or `cancel` fires.
    fn wait(
        &self,
        id: &str,
        pattern: Option<&str>,
        timeout: Duration,
        cancel: &CancelSignal,
    ) -> Result<WaitResult, TaskError>;
    fn stop(&self, id: &str) -> Result<TaskInfo, TaskError>;
    fn input(&self, id: &str, data: &str) -> Result<(), TaskError>;
}

/// Tasks as child processes of this computer, through `draggy_tools::tasks::TaskManager`.
pub struct CoreTaskBackend {
    manager: Arc<TaskManager>,
    chat_id: String,
    workspace: WorkspaceContext,
}

impl CoreTaskBackend {
    /// Tasks of `chat_id` start in the workspace folder, without its scrubbed variables.
    pub fn new(
        manager: Arc<TaskManager>,
        chat_id: impl Into<String>,
        workspace: WorkspaceContext,
    ) -> Self {
        Self {
            manager,
            chat_id: chat_id.into(),
            workspace,
        }
    }
}

impl TaskBackend for CoreTaskBackend {
    fn start(&self, command: &str, shell: Option<&str>) -> Result<TaskInfo, TaskError> {
        self.manager.start(
            &self.chat_id,
            command,
            shell,
            &self.workspace.root,
            Some(self.workspace.base_env()),
        )
    }

    fn list(&self) -> Vec<TaskInfo> {
        self.manager.list(&self.chat_id)
    }

    fn output(&self, id: &str, query: &OutputQuery) -> Result<OutputRead, TaskError> {
        self.manager.output(&self.chat_id, id, query)
    }

    fn wait(
        &self,
        id: &str,
        pattern: Option<&str>,
        timeout: Duration,
        cancel: &CancelSignal,
    ) -> Result<WaitResult, TaskError> {
        let token = CancelToken::new();
        let finished = AtomicBool::new(false);
        std::thread::scope(|scope| {
            scope.spawn(|| {
                while !finished.load(Ordering::Relaxed) {
                    if cancel.is_aborted() {
                        token.cancel();
                        return;
                    }
                    std::thread::sleep(CANCEL_POLL);
                }
            });
            let result = self
                .manager
                .wait(&self.chat_id, id, pattern, timeout, &token);
            finished.store(true, Ordering::Relaxed);
            result
        })
    }

    fn stop(&self, id: &str) -> Result<TaskInfo, TaskError> {
        self.manager.stop(&self.chat_id, id)
    }

    fn input(&self, id: &str, data: &str) -> Result<(), TaskError> {
        self.manager.input(&self.chat_id, id, data)
    }
}

/// The keys `task_input` can press, by the names the model uses.
const KEYS: [(&str, &str); 13] = [
    ("enter", "\r"),
    ("tab", "\t"),
    ("esc", "\u{1b}"),
    ("escape", "\u{1b}"),
    ("ctrl+c", "\u{3}"),
    ("ctrl+d", "\u{4}"),
    ("ctrl+z", "\u{1a}"),
    ("up", "\u{1b}[A"),
    ("down", "\u{1b}[B"),
    ("right", "\u{1b}[C"),
    ("left", "\u{1b}[D"),
    ("space", " "),
    ("backspace", "\u{7f}"),
];

fn key(name: &str) -> Option<&'static str> {
    let name = name.trim().to_lowercase();
    KEYS.iter()
        .find(|(known, _)| *known == name)
        .map(|(_, bytes)| *bytes)
}

/// `inputFor` in tasks.ts: the text, then Enter unless told otherwise, or one named key. `None` when there is nothing
/// to type or the key is unknown.
pub fn input_for(args: &Value) -> Option<String> {
    let named = args.get("key").and_then(Value::as_str);
    let pressed = named.and_then(key);
    let typed = text(args, "text");
    if named.is_some() && pressed.is_none() {
        return None;
    }
    match pressed {
        Some(pressed) if typed.is_empty() => Some(pressed.to_owned()),
        None if typed.is_empty() => None,
        _ => {
            let enter = if args.get("enter") == Some(&Value::Bool(false)) {
                ""
            } else {
                "\r"
            };
            Some(format!("{typed}{enter}"))
        }
    }
}

/// `isHarmlessInput` in tasks.ts: y, n, yes or no sent with Enter, or a known key. Anything else typed into a task is
/// a command in all but name.
pub fn is_harmless_input(args: &Value) -> bool {
    let typed = text(args, "text").trim().to_lowercase();
    if !typed.is_empty() {
        return matches!(typed.as_str(), "y" | "n" | "yes" | "no")
            && args.get("enter") != Some(&Value::Bool(false));
    }
    args.get("key")
        .and_then(Value::as_str)
        .is_some_and(|name| key(name).is_some())
}

/// A number the model may send as a number or a numeric string.
fn number(args: &Value, name: &str) -> Option<f64> {
    let value = args.get(name)?;
    value
        .as_f64()
        .or_else(|| value.as_str()?.trim().parse().ok())
        .filter(|number| number.is_finite())
}

pub struct TasksGroup {
    specs: Vec<ToolSpec>,
    tasks: Arc<dyn TaskBackend>,
}

impl TasksGroup {
    pub fn new(tasks: Arc<dyn TaskBackend>) -> Self {
        Self {
            specs: parse_specs(include_str!("../../../../shared/tools/tasks.json")),
            tasks,
        }
    }

    fn output(&self, args: &Value) -> Result<String, String> {
        let query = OutputQuery {
            since: number(args, "since"),
            tail: number(args, "tail"),
            grep: args.get("grep").and_then(Value::as_str).map(str::to_owned),
        };
        let read = self
            .tasks
            .output(text(args, "task_id"), &query)
            .map_err(|error| format!("TOOL RESULT (task_output): {error}"))?;
        let (output, cut) = latest(read.text, number(args, "max_chars"));
        let cut = if read.truncated || cut {
            " The middle was cut."
        } else {
            ""
        };
        let output = if output.is_empty() {
            "(no new output)".to_owned()
        } else {
            output
        };
        Ok(format!(
            "TOOL RESULT (task_output): {}. Next offset {}.{cut}\n\n{output}",
            describe_task(&read.info),
            read.next
        ))
    }

    fn list(&self) -> Result<String, String> {
        let tasks = self.tasks.list();
        if tasks.is_empty() {
            return Ok(
                "TOOL RESULT (task_list): There are no background tasks in this chat.".to_owned(),
            );
        }
        let plural = if tasks.len() == 1 { "" } else { "s" };
        let lines: Vec<String> = tasks.iter().map(describe_task).collect();
        Ok(format!(
            "TOOL RESULT (task_list): {} task{plural}.\n\n{}",
            tasks.len(),
            lines.join("\n")
        ))
    }

    fn stop(
        &self,
        args: &Value,
        ctx: &mut ToolContext<'_>,
        text_for: &dyn TextLookup,
    ) -> Result<String, String> {
        let id = text(args, "task_id");
        let info = match self.tasks.stop(id) {
            Ok(info) => info,
            Err(TaskError::NotRunning(_)) => {
                let ended = self.tasks.list().into_iter().find(|info| info.id == id);
                return ended
                    .map(|info| {
                        format!(
                            "TOOL RESULT (task_stop): Task {id} had already ended. {}",
                            describe_task(&info)
                        )
                    })
                    .ok_or_else(|| format!("TOOL RESULT (task_stop): Task {id} is not running."));
            }
            Err(error) => return Err(format!("TOOL RESULT (task_stop): {error}")),
        };
        push_step(
            ctx,
            format!("{} `{}`", text_for.text("stoppedTask"), info.command),
            Some(&info.id),
            true,
        );
        Ok(format!(
            "TOOL RESULT (task_stop): Task {} is being stopped.",
            info.id
        ))
    }

    fn wait(
        &self,
        args: &Value,
        ctx: &mut ToolContext<'_>,
        text_for: &dyn TextLookup,
    ) -> Result<String, String> {
        let id = text(args, "task_id");
        let timeout = number(args, "seconds")
            .map_or(DEFAULT_WAIT, |seconds| {
                Duration::from_secs_f64(seconds.max(0.0))
            })
            .min(MAX_WAIT);
        let step = push_step(
            ctx,
            format!("{} {id}", text_for.text("waitingForTask")),
            None,
            false,
        );
        let pattern = args.get("until").and_then(Value::as_str);
        let waited = self.tasks.wait(id, pattern, timeout, ctx.cancel);
        crate::patch_step(ctx.steps, &step, |step| step.is_complete = Some(true));
        let result = waited.map_err(|error| format!("TOOL RESULT (task_wait): {error}"))?;
        let why = if result.matched {
            "The output matched."
        } else if result.cancelled {
            "The wait was cancelled."
        } else if result.timed_out {
            "The time ran out and the task is still going."
        } else {
            "The task ended."
        };
        Ok(format!(
            "TOOL RESULT (task_wait): {why} {}. Read the output with task_output.",
            describe_task(&result.info)
        ))
    }

    fn input(
        &self,
        args: &Value,
        ctx: &mut ToolContext<'_>,
        text_for: &dyn TextLookup,
    ) -> Result<String, String> {
        let Some(data) = input_for(args) else {
            return Err("TOOL RESULT (task_input): Give text or a key to type. Keys: enter, tab, esc, up, down, left, right, space, backspace, ctrl+c, ctrl+d, ctrl+z.".to_owned());
        };
        let id = text(args, "task_id");
        self.tasks
            .input(id, &data)
            .map_err(|error| format!("TOOL RESULT (task_input): {error}"))?;
        push_step(
            ctx,
            format!("{} {id}", text_for.text("sentToTask")),
            Some(id),
            true,
        );
        Ok(format!(
            "TOOL RESULT (task_input): Sent to task {id}. Read what it printed next with task_output."
        ))
    }
}

/// The last `max_chars` characters of `output`, and whether any were dropped.
fn latest(output: String, max_chars: Option<f64>) -> (String, bool) {
    let Some(limit) = max_chars.filter(|limit| *limit >= 0.0) else {
        return (output, false);
    };
    let limit = limit as usize;
    let total = output.chars().count();
    if total <= limit {
        return (output, false);
    }
    (output.chars().skip(total - limit).collect(), true)
}

/// A command step of the timeline, about `task` when there is one, returning its id.
fn push_step(
    ctx: &mut ToolContext<'_>,
    content: String,
    task: Option<&str>,
    complete: bool,
) -> String {
    let id = ctx.new_id();
    let mut step = SearchStep {
        id: Some(id.clone()),
        kind: "command".to_owned(),
        content: Some(content),
        is_complete: Some(complete),
        ..SearchStep::default()
    };
    if let Some(task) = task {
        step.extra.insert("taskId".to_owned(), json!(task));
    }
    ctx.steps.push(step);
    id
}

impl ToolGroup for TasksGroup {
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
        name: &str,
        args: &Value,
        ctx: &mut ToolContext<'_>,
        text: &dyn TextLookup,
    ) -> ToolOutcome {
        match name {
            "task_stop" => self.stop(args, ctx, text).into(),
            "task_input" => self.input(args, ctx, text).into(),
            _ => self.run_concurrent(name, args, ctx, text),
        }
    }

    fn concurrent(&self) -> Option<&dyn ConcurrentGroup> {
        Some(self)
    }
}

impl ConcurrentGroup for TasksGroup {
    fn is_concurrent(&self, name: &str) -> bool {
        matches!(name, "task_output" | "task_list" | "task_wait")
    }

    fn run_concurrent(
        &self,
        name: &str,
        args: &Value,
        ctx: &mut ToolContext<'_>,
        text: &dyn TextLookup,
    ) -> ToolOutcome {
        match name {
            "task_output" => self.output(args),
            "task_list" => self.list(),
            _ => self.wait(args, ctx, text),
        }
        .into()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn input_is_the_text_with_enter_or_one_key() {
        assert_eq!(input_for(&json!({"text": "y"})).as_deref(), Some("y\r"));
        assert_eq!(
            input_for(&json!({"text": "ls", "enter": false})).as_deref(),
            Some("ls")
        );
        assert_eq!(
            input_for(&json!({"key": " Ctrl+C "})).as_deref(),
            Some("\u{3}")
        );
        assert_eq!(
            input_for(&json!({"text": "q", "key": "enter"})).as_deref(),
            Some("q\r")
        );
        assert_eq!(input_for(&json!({"key": "f13"})), None);
        assert_eq!(input_for(&json!({})), None);
    }

    #[test]
    fn only_yes_no_and_keys_are_harmless() {
        assert!(is_harmless_input(&json!({"text": " Yes "})));
        assert!(is_harmless_input(&json!({"key": "esc"})));
        assert!(!is_harmless_input(&json!({"text": "y", "enter": false})));
        assert!(!is_harmless_input(&json!({"text": "rm -rf ."})));
        assert!(!is_harmless_input(&json!({"key": "f13"})));
    }

    #[test]
    fn max_chars_keeps_the_latest() {
        assert_eq!(
            latest("abcdef".to_owned(), Some(2.0)),
            ("ef".to_owned(), true)
        );
        assert_eq!(latest("ab".to_owned(), Some(5.0)), ("ab".to_owned(), false));
        assert_eq!(latest("ab".to_owned(), None), ("ab".to_owned(), false));
    }
}
