//! One turn's hooks in order, the first deny winning, and the chat line each failure gives. Port of `createHookRunner`
//! and `hookNoticeText` in `src/agent/hookRunner.ts`; the host runs each hook's process.

use serde::Deserialize;
use serde_json::Value;

use crate::hooks::{
    HookDecision, HookEntry, HookEvent, UnansweredCause, decide_from_exit, hook_matches_tool,
};
use crate::js::trim_js;

/// Where a project's hooks live, named in the chat when the file cannot be read.
pub const PROJECT_HOOKS_PATH: &str = ".draggy/hooks.json";

/// The hooks a turn may run, as the window read them: the user's, then a trusted project file's. Every field must be
/// there, null where it says nothing: a field missing or renamed would quietly run hooks it should block.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct HookSet {
    pub user: Vec<HookEntry>,
    pub project: Vec<HookEntry>,
    /// The project file has entries but is not the one the user trusted.
    pub untrusted: bool,
    /// Why a trusted project file is not a hooks file: every PreToolUse is blocked.
    #[serde(deserialize_with = "Option::deserialize")]
    pub unreadable: Option<String>,
    /// Reading the project file failed outright.
    #[serde(deserialize_with = "Option::deserialize")]
    pub load_error: Option<String>,
}

/// What the chat is told, so a skipped or failed hook is never silent.
#[derive(Debug, Clone, PartialEq)]
pub enum HookNotice {
    Untrusted,
    Unreadable {
        message: String,
    },
    Unanswered {
        event: HookEvent,
        command: String,
        cause: UnansweredCause,
        message: String,
        seconds: u32,
        project: bool,
    },
    Error {
        event: HookEvent,
        message: String,
    },
}

/// A notice, and the key a chat shows it under only once, when it is shown once per chat.
#[derive(Debug, Clone, PartialEq)]
pub struct Noticed {
    pub once_key: Option<String>,
    pub notice: HookNotice,
}

/// The hooks of one turn. The project file's state is told on the first round that reaches the hooks.
#[derive(Debug, Clone, Default)]
pub struct HookRunner {
    set: HookSet,
    loaded: bool,
    /// What SessionStart decided. A turn tried again after a failed connection is the same start of the same session.
    started: Option<HookDecision>,
}

const CONTINUE: HookDecision = HookDecision::Continue { context: None };

impl HookRunner {
    pub fn new(set: HookSet) -> Self {
        Self {
            set,
            ..Self::default()
        }
    }

    /// The hooks of a subagent's calls. Its parent ran hooks for the call that started it, so the chat has already
    /// heard about the project file.
    pub fn for_child(set: HookSet) -> Self {
        Self {
            set,
            loaded: true,
            ..Self::default()
        }
    }

    /// Runs the hooks of `event`. `tool` is the call's name for tool events, "" for a call with none, which matches no
    /// tool. `aborted` says the chat was stopped, read before each hook. `run_one` runs one hook to its decision, and
    /// `notify` hears each notice as it comes.
    pub fn run(
        &mut self,
        event: HookEvent,
        tool: Option<&str>,
        aborted: &dyn Fn() -> bool,
        run_one: &mut dyn FnMut(&HookEntry) -> HookDecision,
        notify: &mut dyn FnMut(Noticed),
    ) -> HookDecision {
        if event != HookEvent::SessionStart {
            return self.run_all(event, tool, aborted, run_one, notify);
        }
        if let Some(decision) = &self.started {
            return decision.clone();
        }
        let decision = self.run_all(event, tool, aborted, run_one, notify);
        self.started = Some(decision.clone());
        decision
    }

    fn run_all(
        &mut self,
        event: HookEvent,
        tool: Option<&str>,
        aborted: &dyn Fn() -> bool,
        run_one: &mut dyn FnMut(&HookEntry) -> HookDecision,
        notify: &mut dyn FnMut(Noticed),
    ) -> HookDecision {
        if tool == Some("") {
            return CONTINUE;
        }
        // A stopped chat does not start Stop or PostToolUse hooks.
        if aborted() && matches!(event, HookEvent::Stop | HookEvent::PostToolUse) {
            return CONTINUE;
        }
        if !self.loaded {
            self.loaded = true;
            if let Some(message) = &self.set.load_error {
                notify(every_time(HookNotice::Error {
                    event: HookEvent::SessionStart,
                    message: message.clone(),
                }));
            }
            if self.set.untrusted {
                notify(every_time(HookNotice::Untrusted));
            }
        }
        if let Some(unreadable) = &self.set.unreadable {
            notify(Noticed {
                once_key: Some(PROJECT_HOOKS_PATH.to_owned()),
                notice: HookNotice::Unreadable {
                    message: unreadable.clone(),
                },
            });
            if event == HookEvent::PreToolUse {
                let message = format!(
                    "This call was blocked because the project's hooks file {PROJECT_HOOKS_PATH} cannot be read: {unreadable}. Tell the user; it stays blocked until they fix or remove the file."
                );
                return HookDecision::Deny { message };
            }
        }
        let user = self.set.user.len();
        let entries = self.set.user.iter().chain(&self.set.project).enumerate();
        let mut contexts: Vec<String> = Vec::new();
        let mut first_error: Option<HookDecision> = None;
        for (at, entry) in entries {
            if entry.event == event && hook_matches_tool(entry, tool.unwrap_or("")) {
                // A stopped chat ends the running hook and skips the hooks that would follow.
                let decision = if aborted() { CONTINUE } else { run_one(entry) };
                match decision {
                    HookDecision::Deny { .. } => return decision,
                    HookDecision::Unanswered { cause, message } => {
                        let what = match cause {
                            UnansweredCause::CannotStart => format!("could not start: {message}"),
                            UnansweredCause::TimedOut => {
                                format!("timed out after {} s", entry.timeout)
                            }
                            UnansweredCause::Killed => "was stopped before it finished".to_owned(),
                        };
                        let key = [
                            event.name(),
                            &entry.matcher,
                            &entry.command,
                            cause_name(cause),
                        ]
                        .join("\n");
                        notify(Noticed {
                            once_key: Some(key),
                            notice: HookNotice::Unanswered {
                                event,
                                command: entry.command.clone(),
                                cause,
                                message: message.clone(),
                                seconds: entry.timeout,
                                project: at >= user,
                            },
                        });
                        if event == HookEvent::PreToolUse {
                            let message = format!(
                                "This call was blocked because the hook \"{}\" {what}. Tell the user; it stays blocked until they fix or turn off the hook.",
                                entry.command
                            );
                            return HookDecision::Deny { message };
                        }
                        first_error.get_or_insert(HookDecision::Error {
                            message: format!("{}: {message}", entry.command),
                        });
                    }
                    HookDecision::Error { message } => {
                        let message = format!("{}: {message}", entry.command);
                        first_error.get_or_insert(HookDecision::Error {
                            message: message.clone(),
                        });
                        notify(every_time(HookNotice::Error { event, message }));
                    }
                    HookDecision::Continue { context } => contexts.extend(context),
                }
            }
        }
        if contexts.is_empty() {
            first_error.unwrap_or(CONTINUE)
        } else {
            HookDecision::Continue {
                context: Some(contexts.join("\n")),
            }
        }
    }
}

/// What one `hooks:run` reply decides, as `runOne` reads it: a hook that could not start, else its exit.
pub fn decide_from_run(event: HookEvent, reply: &Value) -> HookDecision {
    let error = reply.get("error").and_then(Value::as_str);
    if let Some(error) = error.filter(|error| !error.is_empty()) {
        return HookDecision::Unanswered {
            cause: UnansweredCause::CannotStart,
            message: error.to_owned(),
        };
    }
    let exit = reply
        .get("exitCode")
        .and_then(Value::as_i64)
        .and_then(|code| i32::try_from(code).ok());
    let text = |field: &str| reply.get(field).and_then(Value::as_str).unwrap_or_default();
    let timed_out = reply.get("timedOut").and_then(Value::as_bool) == Some(true);
    decide_from_exit(event, exit, text("stdout"), text("stderr"), timed_out)
}

fn every_time(notice: HookNotice) -> Noticed {
    Noticed {
        once_key: None,
        notice,
    }
}

fn cause_name(cause: UnansweredCause) -> &'static str {
    match cause {
        UnansweredCause::CannotStart => "cannotStart",
        UnansweredCause::TimedOut => "timedOut",
        UnansweredCause::Killed => "killed",
    }
}

/// The chat line for a notice. A hook that never answered is named with its cause and where to fix it.
pub fn hook_notice_text(notice: &HookNotice, text: &dyn Fn(&str) -> String) -> String {
    match notice {
        HookNotice::Untrusted => text("hooksUntrustedNotice"),
        HookNotice::Error { event, message } => {
            format!("{} {}: {message}", text("hookFailedNotice"), event.name())
        }
        HookNotice::Unreadable { message } => {
            text("hooksFileUnreadable").replacen("{error}", message, 1)
        }
        HookNotice::Unanswered {
            command,
            cause,
            message,
            seconds,
            project,
            ..
        } => {
            let what = match cause {
                UnansweredCause::CannotStart => "hookCannotStart",
                UnansweredCause::TimedOut => "hookTimedOut",
                UnansweredCause::Killed => "hookKilled",
            };
            let trimmed = trim_js(message);
            let error = trimmed.strip_suffix('.').unwrap_or(trimmed);
            let filled = text(what)
                .replacen("{command}", command, 1)
                .replacen("{error}", error, 1)
                .replacen("{seconds}", &seconds.to_string(), 1);
            let fix = text(if *project {
                "hookFixInProject"
            } else {
                "hookFixInSettings"
            });
            format!("{filled} {fix}")
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hook(command: &str) -> HookEntry {
        HookEntry {
            event: HookEvent::Stop,
            matcher: String::new(),
            command: command.to_owned(),
            timeout: 5,
            enabled: true,
        }
    }

    #[test]
    fn a_child_runs_the_hooks_without_telling_the_project_files_state_again() {
        let set = HookSet {
            user: vec![hook("./check.sh")],
            untrusted: true,
            ..HookSet::default()
        };
        let told = |mut runner: HookRunner| {
            let mut notices = Vec::new();
            let mut ran = 0;
            runner.run(
                HookEvent::Stop,
                None,
                &|| false,
                &mut |_| {
                    ran += 1;
                    CONTINUE
                },
                &mut |noticed| notices.push(noticed.notice),
            );
            (ran, notices)
        };
        assert_eq!(
            told(HookRunner::new(set.clone())),
            (1, vec![HookNotice::Untrusted])
        );
        assert_eq!(told(HookRunner::for_child(set)), (1, Vec::new()));
    }

    #[test]
    fn each_notice_is_heard_as_its_hook_settles() {
        let mut runner = HookRunner::new(HookSet {
            user: vec![hook("./first.sh"), hook("./second.sh")],
            ..HookSet::default()
        });
        let log = std::cell::RefCell::new(Vec::new());
        runner.run(
            HookEvent::Stop,
            None,
            &|| false,
            &mut |entry| {
                log.borrow_mut().push(format!("ran {}", entry.command));
                HookDecision::Error {
                    message: "hook exited with 1".to_owned(),
                }
            },
            &mut |noticed| {
                if let HookNotice::Error { message, .. } = noticed.notice {
                    log.borrow_mut().push(format!("told {message}"));
                }
            },
        );
        assert_eq!(
            log.into_inner(),
            [
                "ran ./first.sh",
                "told ./first.sh: hook exited with 1",
                "ran ./second.sh",
                "told ./second.sh: hook exited with 1",
            ]
        );
    }
}
