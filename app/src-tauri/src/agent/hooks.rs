//! The user's and the trusted project's hooks for a top-level turn, run on the host as `hooks:run` runs them, with
//! each notice written into the chat by its owner.

use std::path::PathBuf;

use draggy_agent::hook_runner::{HookRunner, HookSet, Noticed, decide_from_run, hook_notice_text};
use draggy_agent::hooks::{
    HookContext, HookDecision, HookEntry, HookEvent, UnansweredCause, build_hook_payload,
};
use draggy_agent::task_manager::CancelSignal;
use draggy_agent_tools::TextLookup;
use serde_json::{Value, json};

use super::events::{EventBody, EventEmitter};
use super::host::AppText;

/// The notice kind a hook's line is written with.
pub const HOOK_NOTE: &str = "hook_note";

/// Where each hook of a turn runs, looked up again for each hook as the window's runner does.
pub type HookRoot = Box<dyn Fn() -> Result<PathBuf, String>>;

/// What the window sent of a turn's hooks, and where they run.
#[derive(Debug, Clone, Default)]
pub struct HookSetup {
    pub set: HookSet,
    pub workspace_id: String,
    pub cwd: String,
    pub permission_mode: String,
}

/// What the hooks of one turn read besides the hooks themselves.
pub struct TurnHooks {
    pub runner: HookRunner,
    pub root: HookRoot,
    pub chat_id: String,
    /// The project folder, or "" for a chat with none.
    pub cwd: String,
    pub permission_mode: String,
    pub cancel: CancelSignal,
    pub text: AppText,
    pub events: EventEmitter,
}

impl TurnHooks {
    /// Runs the hooks of `event` and hands each notice to the chat. `tool` is the call's name for tool events.
    pub fn run(
        &mut self,
        event: HookEvent,
        tool: Option<&str>,
        input: Option<&Value>,
        response: Option<&str>,
        stop_hook_active: Option<bool>,
    ) -> HookDecision {
        let payload = build_hook_payload(
            event,
            HookContext {
                session_id: self.chat_id.clone(),
                cwd: self.cwd.clone(),
                permission_mode: self.permission_mode.clone(),
                tool_name: tool.map(str::to_owned),
                tool_input: input.cloned(),
                tool_response: response.map(|response| Value::String(response.to_owned())),
                stop_hook_active,
            },
        );
        let payload = serde_json::to_string(&payload).unwrap_or_default();
        let Self {
            runner,
            root,
            cancel,
            text,
            events,
            ..
        } = self;
        let mut run_one = |entry: &HookEntry| {
            let reply = match root() {
                Ok(root) => crate::ipc::hooks::run_hook_blocking(
                    &root,
                    &entry.command,
                    &payload,
                    entry.timeout,
                    cancel,
                ),
                Err(error) => json!({ "success": false, "error": error }),
            };
            let decision = decide_from_run(event, &reply);
            let cannot_start = matches!(
                decision,
                HookDecision::Unanswered {
                    cause: UnansweredCause::CannotStart,
                    ..
                }
            );
            // A hook the stop ended was cancelled, not one that failed.
            if cancel.is_aborted() && !cannot_start {
                return HookDecision::Continue { context: None };
            }
            decision
        };
        // Each line goes to the chat as its hook settles, as the window's runner shows it.
        let mut notify = |noticed: Noticed| {
            events.emit(EventBody::Notice {
                notice: HOOK_NOTE.to_owned(),
                content: hook_notice_text(&noticed.notice, &|key| text.text(key)),
                once_key: noticed.once_key,
            });
        };
        runner.run(
            event,
            tool,
            &|| cancel.is_aborted(),
            &mut run_one,
            &mut notify,
        )
    }
}

#[cfg(test)]
mod tests;
