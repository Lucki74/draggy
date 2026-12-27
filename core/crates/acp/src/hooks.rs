//! The hooks the user saved in the app, and those of a project file they trusted there, for the turns of `draggy acp`.
//! They run on this computer in every mode, with the shell the app gives them.

use std::path::{Path, PathBuf};
use std::time::Duration;

use draggy_agent::hook_runner::{
    HookRunner, HookSet, Noticed, PROJECT_HOOKS_PATH, decide_from_run, hook_notice_text,
};
use draggy_agent::hooks::{
    HOOKS_NOT_AN_OBJECT, HookContext, HookDecision, HookEntry, HookEvent, NOT_AN_OBJECT,
    UnansweredCause, build_hook_payload, is_project_hooks_trusted, parse_hooks_config,
    sanitize_hook_entries,
};
use draggy_agent::permissions::{PermissionMode, PermissionRule};
use draggy_agent::task_manager::CancelSignal;
use draggy_agent_tools::web::block_on;
use draggy_storage::{StorageError, sha256_hex};
use draggy_tools::shells::{self, Env, build_env};
use draggy_tools::spawn::{self, CancelToken, CaptureLimits, Captured, SpawnOptions};
use serde_json::{Value, json};
use tokio::runtime::Handle;

use crate::host::STOP_POLL;
use crate::session::{Notices, rules_from_settings};

const OUTPUT_CAP: usize = 64 * 1024;
/// How long past its limit a hook's output is still waited for, when a program it left behind holds the pipes.
const GRACE: Duration = Duration::from_secs(1);

/// What the user set up in the app for a turn in `cwd`.
#[derive(Default)]
pub struct Guards {
    pub hooks: HookSet,
    /// The "Never allow" rules that hold outside any project.
    pub rules: Vec<PermissionRule>,
}

/// The guards of a turn in `cwd`, read again for every prompt, so a change in the app counts from the next one.
/// An error when the app's database is there and cannot be read, since nobody knows then what it guards.
pub fn guards(cwd: &Path) -> Result<Guards, StorageError> {
    let Ok(data) = draggy_tools::app_data::data_dir(std::env::var_os("APPDATA")) else {
        return Ok(Guards::default());
    };
    let settings: Value = match draggy_storage::try_read_value(&data, "draggy_settings")? {
        Some(settings) => serde_json::from_str(&settings)?,
        None => Value::Null,
    };
    // The app keeps its trust per project, so the folder's hooks are trusted when the project that has it is.
    let projects: Vec<String> = draggy_storage::read_projects(&data)?
        .into_iter()
        .filter(|(_, root)| std::fs::canonicalize(root).is_ok_and(|root| same_folder(&root, cwd)))
        .map(|(id, _)| id)
        .collect();
    let file = std::fs::read(cwd.join(PROJECT_HOOKS_PATH)).ok();
    let file = file.map(|bytes| String::from_utf8_lossy(&bytes).into_owned());
    Ok(Guards {
        hooks: read_hooks(&settings, &projects, file.as_deref()),
        rules: rules_from_settings(&settings, cwd),
    })
}

fn same_folder(root: &Path, cwd: &Path) -> bool {
    std::fs::canonicalize(cwd).is_ok_and(|cwd| cwd == root)
}

/// The app's `hookSet`: the user's hooks, and the project file's only while it is the text the user trusted.
fn read_hooks(settings: &Value, projects: &[String], file: Option<&str>) -> HookSet {
    let user = sanitize_hook_entries(&settings["hooks"]);
    let Some(file) = file else {
        return HookSet {
            user,
            ..HookSet::default()
        };
    };
    let digests: Vec<&str> = projects
        .iter()
        .filter_map(|id| settings["hookTrust"][id.as_str()].as_str())
        .filter(|digest| !digest.is_empty())
        .collect();
    let (hooks, broken) = match serde_json::from_str::<Value>(file) {
        Ok(raw) => {
            let parsed = parse_hooks_config(&raw);
            let broken = parsed
                .errors
                .into_iter()
                .find(|error| error == NOT_AN_OBJECT || error == HOOKS_NOT_AN_OBJECT);
            (parsed.hooks, broken)
        }
        Err(error) => (Vec::new(), Some(error.to_string())),
    };
    let digest = sha256_hex(file.as_bytes());
    let trusted = digests
        .iter()
        .any(|trusted| is_project_hooks_trusted(Some(trusted), &digest));
    HookSet {
        user,
        untrusted: !trusted && !hooks.is_empty(),
        project: if trusted { hooks } else { Vec::new() },
        unreadable: broken.filter(|_| !digests.is_empty()),
        load_error: None,
    }
}

/// One prompt's hooks, and what they are told about the session.
pub struct Hooks {
    /// The hooks, or why the app's database that holds them cannot be read.
    pub runner: Result<HookRunner, String>,
    pub runtime: Handle,
    pub session_id: String,
    pub cwd: PathBuf,
    pub mode: PermissionMode,
    /// Key variables no hook is handed, as no command is.
    pub keys: Vec<String>,
    pub cancel: CancelSignal,
    pub notices: Notices,
}

impl Hooks {
    /// Runs the session-start hooks and returns what they said.
    pub fn start_session(&mut self) -> Option<String> {
        match self.run(HookEvent::SessionStart, None, None, None, Some(false)) {
            HookDecision::Continue { context } => context.filter(|context| !context.is_empty()),
            _ => None,
        }
    }

    /// Runs the hooks of `event` and tells the editor about each one that failed.
    pub fn run(
        &mut self,
        event: HookEvent,
        tool: Option<&str>,
        input: Option<&Value>,
        response: Option<&str>,
        stop_hook_active: Option<bool>,
    ) -> HookDecision {
        let runner = match &mut self.runner {
            Ok(runner) => runner,
            Err(error) => return without_guards(event, error),
        };
        let payload = build_hook_payload(
            event,
            HookContext {
                session_id: self.session_id.clone(),
                cwd: self.cwd.display().to_string(),
                permission_mode: json!(self.mode).as_str().unwrap_or_default().to_owned(),
                tool_name: tool.map(str::to_owned),
                tool_input: input.cloned(),
                tool_response: response.map(|response| Value::String(response.to_owned())),
                stop_hook_active,
            },
        );
        let payload = serde_json::to_string(&payload).unwrap_or_default();
        let Self {
            runtime,
            cwd,
            keys,
            cancel,
            notices,
            ..
        } = self;
        let mut run_one = |entry: &HookEntry| {
            let reply = block_on(runtime, run_hook(entry, cwd, keys, &payload, cancel));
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
        let mut notify = |noticed: Noticed| {
            let line = hook_notice_text(&noticed.notice, &|key| words(key).to_owned());
            match noticed.once_key {
                Some(key) => notices.once(&key, &line),
                None => notices.line(&line),
            }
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

/// What the editor is told when the hooks and rules cannot be read, on each prompt until they can.
pub fn unreadable_notice(error: &str) -> String {
    format!(
        "Your hooks and \"Never allow\" rules cannot be read from the Draggy app's database, so every tool call in this reply is blocked: {error}. Open the Draggy app and check Settings > Code > Hooks. If the app is busy with the database, close it. Then send your message again."
    )
}

/// Hooks and rules nobody can read may forbid any call, so every one is blocked until they can be read again.
fn without_guards(event: HookEvent, error: &str) -> HookDecision {
    if event != HookEvent::PreToolUse {
        return HookDecision::Continue { context: None };
    }
    HookDecision::Deny {
        message: format!(
            "This call was blocked because the user's hooks and rules cannot be read from the Draggy app's database: {error}. Tell the user; every call stays blocked until they can be read."
        ),
    }
}

/// Runs one hook with its payload on stdin, and answers as the app's `hooks:run` does.
async fn run_hook(
    entry: &HookEntry,
    cwd: &Path,
    keys: &[String],
    payload: &str,
    cancel: &CancelSignal,
) -> Value {
    let invocation = match shells::invocation(&Env::system(), &entry.command, None, None) {
        Ok(invocation) => invocation,
        Err(error) => return cannot_start(&error),
    };
    let mut env = build_env(&invocation.env);
    env.retain(|name, _| !spawn::is_variable_in(name.as_ref(), keys));
    let limit = Duration::from_secs(u64::from(entry.timeout));
    let stop = CancelToken::new();
    let options = SpawnOptions {
        cwd: Some(cwd.to_path_buf()),
        env: Some(
            env.into_iter()
                .map(|(name, value)| (name.into(), value.into()))
                .collect(),
        ),
        timeout: limit,
        cancel: stop.clone(),
        merge_output: false,
        capture: CaptureLimits {
            limit: OUTPUT_CAP,
            head: OUTPUT_CAP,
            tail: 0,
        },
    };
    let run = spawn::run_with_input(&invocation.file, &invocation.args, options, payload);
    let run = tokio::time::timeout(limit + GRACE, run);
    tokio::pin!(run);
    let ended = loop {
        // Looked at before the run is first polled, since that poll starts the process.
        if cancel.is_aborted() {
            stop.cancel();
        }
        tokio::select! {
            ended = &mut run => break ended,
            () = tokio::time::sleep(STOP_POLL) => {}
        }
    };
    let output = match ended {
        Ok(Ok(output)) => output,
        Ok(Err(error)) => return cannot_start(&error.to_string()),
        Err(_) => return json!({ "timedOut": true }),
    };
    let stderr = whole(&output.stderr);
    // POSIX shells and the PowerShell wrapper end with these when they find no command to run.
    if !output.timed_out && matches!(output.exit_code, Some(126 | 127)) {
        let said = stderr.lines().map(str::trim).find(|line| !line.is_empty());
        return cannot_start(said.unwrap_or("The shell could not find or run the command."));
    }
    json!({
        "exitCode": output.exit_code.filter(|_| !output.timed_out),
        "stdout": whole(&output.stdout),
        "stderr": stderr,
        "timedOut": output.timed_out,
    })
}

fn cannot_start(error: &str) -> Value {
    json!({ "error": error })
}

fn whole(output: &Captured) -> String {
    if output.is_cut() {
        format!("{}\n[output cut]", output.head)
    } else {
        output.head.clone()
    }
}

/// The app's English words for a hook's notice. `draggy acp` speaks English only.
fn words(key: &str) -> &str {
    match key {
        "hooksUntrustedNotice" => {
            "Project hooks were skipped because they are not trusted yet. Trust them in Settings > Code > Hooks."
        }
        "hookFailedNotice" => "A hook failed and was skipped:",
        "hookCannotStart" => "The hook \"{command}\" cannot start: {error}.",
        "hookTimedOut" => "The hook \"{command}\" timed out after {seconds} s.",
        "hookKilled" => "The hook \"{command}\" was stopped before it finished.",
        "hookFixInSettings" => "Fix it or turn it off in Settings > Code > Hooks.",
        "hookFixInProject" => "Fix it or turn it off in the project's .draggy/hooks.json.",
        "hooksFileUnreadable" => {
            "The project's hooks file .draggy/hooks.json cannot be read: {error}. Tool calls in this project stay blocked until you fix the file in an editor or remove it."
        }
        other => other,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The window's own cases for the hooks it sends a turn, so both read the same settings the same way.
    #[test]
    fn hooks_are_read_as_the_window_reads_them() {
        let fixture: Value = serde_json::from_str(include_str!(
            "../../../../shared/fixtures/turnsetup/hooksAndMemory.json"
        ))
        .expect("fixture");
        for case in fixture["cases"].as_array().expect("cases") {
            let input = &case["input"];
            if input.get("digestFails").is_some() {
                continue;
            }
            let id = input["workspaceId"].as_str().unwrap_or_default();
            let file = input["projectFile"].as_str().filter(|_| !id.is_empty());
            let set = read_hooks(&input["settings"], &[id.to_owned()], file);
            let mut expected: HookSet =
                serde_json::from_value(case["expected"]["hooks"].clone()).expect("hooks");
            // The two JSON readers word a syntax error differently.
            assert_eq!(set.unreadable.is_some(), expected.unreadable.is_some());
            expected.unreadable.clone_from(&set.unreadable);
            assert_eq!(set, expected, "{}", case["name"]);
        }
    }

    #[test]
    fn a_folder_the_app_does_not_know_trusts_no_project_file() {
        let file = r#"{"hooks":{"Stop":[{"command":"./stop.sh"}]}}"#;
        let settings = json!({"hookTrust": {"ws-1": sha256_hex(file.as_bytes())}});
        let unknown = read_hooks(&settings, &[], Some(file));
        assert!(unknown.untrusted && unknown.project.is_empty());
        let known = read_hooks(&settings, &["ws-1".to_owned()], Some(file));
        assert!(!known.untrusted && known.project.len() == 1);
    }

    #[test]
    fn a_trusted_file_that_is_no_hooks_file_blocks() {
        let settings = json!({"hookTrust": {"ws-1": "digest"}});
        for file in ["[]", r#"{"hooks": 1}"#, "{"] {
            let trusted = read_hooks(&settings, &["ws-1".to_owned()], Some(file));
            assert!(trusted.unreadable.is_some(), "{file}");
            assert!(read_hooks(&settings, &[], Some(file)).unreadable.is_none());
        }
    }

    #[test]
    fn the_notices_are_the_apps_words() {
        let translations = include_str!("../../../../app/src/translations.ts");
        for key in [
            "hooksUntrustedNotice",
            "hookFailedNotice",
            "hookCannotStart",
            "hookTimedOut",
            "hookKilled",
            "hookFixInSettings",
            "hookFixInProject",
            "hooksFileUnreadable",
        ] {
            let line = format!("{key}: {:?},", words(key)).replace("\\'", "'");
            assert!(translations.contains(&line), "{line}");
        }
    }
}
