//! Foreground commands the model runs in a project: a real shell in the project folder, stoppable, with output cut
//! to a size a model can read. A command can be moved to the
//! background as a task, and a chat's folder and environment carry over from one command to the next.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use draggy_tools::shell::{clip, timeout_for};
use draggy_tools::spawn::CancelToken;
use draggy_tools::task_text::{
    EnvDiff, HEAD_CHARS, MAX_OUTPUT_CHARS, StateFilter, apply_env_diff, clean_output, env_diff,
    parse_state, state_epilogue, supports_state,
};
use serde_json::{Value, json};
use tokio::sync::oneshot;

use super::launch::{Launch, Spawn, inside};
use super::pipe::{self, Pipe, PipeExit, PipeLaunch};
use super::shells::{self, Env, build_env};
use super::tasks::{Adopted, Exit, Manager as TaskManager};

const MAX_COMMAND_CHARS: usize = 8_000;
/// Git Bash reports these in MSYS form (`/usr/bin:/c/Windows/system32`, `/tmp`). Handed back to the next command as
/// Windows values they break it: cmd no longer finds System32 and bash cannot mount /tmp.
const MSYS_PATH_VARS: [&str; 6] = ["PATH", "HOME", "TMP", "TEMP", "TMPDIR", "LD_LIBRARY_PATH"];

/// Commands in flight by run id, so the renderer can stop one and a quit can stop them all.
static LIVE: LazyLock<Mutex<HashMap<String, Arc<Shared>>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));
/// Where each chat's commands left off: the folder and the environment changes, kept per shell because Git Bash
/// and PowerShell write the same variable (PATH) in different forms.
static STATE: LazyLock<Mutex<HashMap<String, Saved>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

/// One foreground run on this computer, as the IPC layer names it.
pub struct Request {
    pub run_id: Option<String>,
    pub root: PathBuf,
    pub command: String,
    pub shell: Option<String>,
    pub default_shell: Option<String>,
    pub timeout: Option<f64>,
    pub chat_id: String,
    /// Gets the command's output without the shell's state report at its end.
    pub on_output: Arc<dyn Fn(&str) + Send + Sync>,
}

#[derive(Clone, Default)]
struct Saved {
    cwd: Option<PathBuf>,
    env: HashMap<String, EnvDiff>,
    note: Option<String>,
}

/// One command in flight. Output, the process and the reply live behind one lock; the rest is fixed.
struct Shared {
    run_id: Option<String>,
    root: PathBuf,
    chat_id: String,
    command: String,
    shell: String,
    notice: Option<String>,
    marker: Option<String>,
    pristine: BTreeMap<String, String>,
    saved: Saved,
    started: Instant,
    tasks: &'static TaskManager,
    on_output: Arc<dyn Fn(&str) + Send + Sync>,
    /// None when the shell reports no state, so its output needs no filter.
    shown: Option<Shown>,
    live: Mutex<Live>,
}

/// Output on its way to a caller that shows it, with the shell's state report held back and dropped.
struct Shown {
    filter: Mutex<StateFilter>,
    to: Arc<dyn Fn(&str) + Send + Sync>,
}

impl Shown {
    fn new(marker: &str, to: Arc<dyn Fn(&str) + Send + Sync>) -> Self {
        Self {
            filter: Mutex::new(StateFilter::new(marker)),
            to,
        }
    }

    fn push(&self, chunk: &str) {
        let shown = self.lock().push(chunk);
        self.send(&shown);
    }

    /// The output stops reaching this caller, at its end or because it `moved` to a task: what is held and may go out.
    fn release(&self, moved: bool) {
        let rest = self.lock().release(moved);
        self.send(&rest);
    }

    fn lock(&self) -> MutexGuard<'_, StateFilter> {
        self.filter.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn send(&self, text: &str) {
        if !text.is_empty() {
            (self.to)(text);
        }
    }
}

#[derive(Default)]
struct Live {
    output: String,
    filter: Option<StateFilter>,
    sink: Option<Adopted>,
    pipe: Option<Pipe>,
    timer: Option<CancelToken>,
    cancelled: bool,
    timed_out: bool,
    settled: bool,
    reply: Option<oneshot::Sender<Value>>,
}

fn refused(error: &str) -> Value {
    json!({ "success": false, "error": error })
}

fn live_map() -> MutexGuard<'static, HashMap<String, Arc<Shared>>> {
    LIVE.lock().unwrap_or_else(PoisonError::into_inner)
}

fn saved_state(chat_id: &str) -> Saved {
    STATE
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .get(chat_id)
        .cloned()
        .unwrap_or_default()
}

/// Where a chat's last command on this computer ended, or None when it has run none.
pub fn last_folder(chat_id: &str) -> Option<PathBuf> {
    saved_state(chat_id).cwd
}

/// The folder the next command starts in: where the last one ended, if that is still inside the project.
fn start_folder(root: &Path, saved: &Saved) -> PathBuf {
    saved
        .cwd
        .as_ref()
        .filter(|cwd| inside(root, cwd) && cwd.exists())
        .cloned()
        .unwrap_or_else(|| root.to_path_buf())
}

/// The environment a shell reported, with the variables Git Bash rewrites on Windows put back to their Windows values.
fn native_env(
    windows: bool,
    shell: &str,
    pristine: &BTreeMap<String, String>,
    mut reported: BTreeMap<String, String>,
) -> BTreeMap<String, String> {
    if !windows || !matches!(shell, "bash" | "sh") {
        return reported;
    }
    let rewritten = |key: &str| {
        MSYS_PATH_VARS
            .iter()
            .any(|name| name.eq_ignore_ascii_case(key))
    };
    reported.retain(|key, _| !rewritten(key));
    reported.extend(
        pristine
            .iter()
            .filter(|(key, _)| rewritten(key))
            .map(|(key, value)| (key.clone(), value.clone())),
    );
    reported
}

/// `/d/work` or `d:/work` from Git Bash is `D:\work` to everything else. Other paths are left alone.
pub fn from_shell_path(value: &str) -> String {
    let bytes = value.as_bytes();
    if bytes.len() >= 3 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' && bytes[2] == b'/' {
        return value.replace('/', "\\");
    }
    let stripped = value
        .strip_prefix("/mnt/")
        .or_else(|| value.strip_prefix('/'));
    if let Some(rest) = stripped {
        let mut chars = rest.chars();
        if let Some(drive) = chars.next().filter(char::is_ascii_alphabetic) {
            let after = chars.as_str();
            if after.is_empty() {
                return format!("{}:\\", drive.to_ascii_uppercase());
            }
            if let Some(path) = after.strip_prefix('/') {
                return format!(
                    "{}:\\{}",
                    drive.to_ascii_uppercase(),
                    path.replace('/', "\\")
                );
            }
        }
    }
    value.to_owned()
}

/// Runs one command and resolves with its result once it finishes, is cancelled, or is moved to the background.
pub async fn run(tasks: &'static TaskManager, request: Request) -> Value {
    let text = request.command.clone();
    if text.trim().is_empty() {
        return refused("No command was given.");
    }
    if text.chars().count() > MAX_COMMAND_CHARS {
        return refused("That command is too long to run.");
    }
    if !request.root.exists() {
        return refused("The project folder is not available.");
    }

    let env = Env::system();
    let shell = request.shell.as_deref();
    let default_shell = request.default_shell.as_deref();
    let plain = match shells::invocation(&env, &text, shell, default_shell) {
        Ok(invocation) => invocation,
        Err(error) => return refused(&error),
    };
    let marker = supports_state(&plain.shell).then(|| format!("DG{}", marker_token()));
    let invocation = match &marker {
        Some(marker) => {
            let epilogue = state_epilogue(&plain.shell, marker).unwrap_or_default();
            match shells::invocation(&env, &format!("{text}{epilogue}"), shell, default_shell) {
                Ok(invocation) => invocation,
                Err(error) => return refused(&error),
            }
        }
        None => plain,
    };

    let key = request.run_id.clone();
    if key.as_ref().is_some_and(|key| live_map().contains_key(key)) {
        return refused("A command with that id is already running.");
    }

    let limit = timeout_for(request.timeout);
    let saved = if marker.is_some() {
        saved_state(&request.chat_id)
    } else {
        Saved::default()
    };
    let pristine = build_env(&invocation.env);
    let child_env = match saved.env.get(&invocation.shell) {
        Some(diff) => apply_env_diff(&pristine, diff),
        None => pristine.clone(),
    };
    let folder = if marker.is_some() {
        start_folder(&request.root, &saved)
    } else {
        request.root.clone()
    };

    let (reply, answer) = oneshot::channel();
    let shown = marker
        .as_ref()
        .map(|marker| Shown::new(marker, Arc::clone(&request.on_output)));
    let shared = Arc::new(Shared {
        run_id: key.clone(),
        root: request.root.clone(),
        chat_id: request.chat_id.clone(),
        command: text.clone(),
        shell: invocation.shell.clone(),
        notice: invocation.notice.clone(),
        marker,
        pristine,
        saved,
        started: Instant::now(),
        tasks,
        on_output: Arc::clone(&request.on_output),
        shown,
        live: Mutex::new(Live {
            reply: Some(reply),
            ..Live::default()
        }),
    });
    if let Some(key) = &key {
        live_map().insert(key.clone(), Arc::clone(&shared));
    }

    let spawn = Spawn {
        file: &invocation.file,
        args: &invocation.args,
        verbatim: invocation.verbatim,
        cwd: &folder,
        env: &child_env,
    };
    shared.begin(Launch::direct(&spawn), limit);
    await_reply(answer).await
}

async fn await_reply(answer: oneshot::Receiver<Value>) -> Value {
    answer
        .await
        .unwrap_or_else(|_| refused("The command did not finish."))
}

impl Shared {
    fn locked(&self) -> MutexGuard<'_, Live> {
        self.live.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Starts the process, with a timer that moves it to the background at the time limit, or stops it when it cannot move.
    fn begin(self: &Arc<Self>, launch: Launch, limit: Duration) {
        if self.locked().cancelled {
            self.finish(json!({ "success": false, "cancelled": true, "error": "The command was cancelled." }));
            return;
        }
        let timer = CancelToken::new();
        self.locked().timer = Some(timer.clone());
        let weak = Arc::downgrade(self);
        tauri::async_runtime::spawn(async move {
            tokio::select! {
                () = tokio::time::sleep(limit) => {}
                () = timer.cancelled() => return,
            }
            let Some(shared) = weak.upgrade() else {
                return;
            };
            if shared.detach()["success"] == json!(true) {
                return;
            }
            shared.locked().timed_out = true;
            shared.kill();
        });

        let on_chunk = {
            let shared = Arc::clone(self);
            move |chunk: &str| shared.collect(chunk)
        };
        let on_exit = {
            let shared = Arc::clone(self);
            move |exit: PipeExit| shared.exited(exit)
        };
        let plain = PipeLaunch {
            file: &launch.file,
            args: &launch.args,
            verbatim: launch.verbatim,
            cwd: &launch.cwd,
            env: &launch.env,
        };
        let on_left = {
            let shared = Arc::clone(self);
            move || shared.left_running()
        };
        match pipe::spawn_watched(&plain, on_chunk, on_left, on_exit) {
            Ok(process) => {
                let cancelled = {
                    let mut live = self.locked();
                    live.pipe = Some(process.clone());
                    live.cancelled
                };
                if cancelled {
                    process.kill();
                }
            }
            Err(error) => self.finish(refused(&error.to_string())),
        }
    }

    /// Output as it arrives: kept while the command runs, or handed to the task once it has been moved.
    fn collect(&self, chunk: &str) {
        {
            let mut guard = self.locked();
            let live = &mut *guard;
            if let Some(sink) = live.sink.as_ref() {
                let shown = match live.filter.as_mut() {
                    Some(filter) => filter.push(chunk),
                    None => chunk.to_owned(),
                };
                if !shown.is_empty() {
                    sink.push(&shown);
                }
                return;
            }
            live.output.push_str(chunk);
            // Kept bounded while it runs: the start, and a generous end.
            if live.output.len() > MAX_OUTPUT_CHARS * 3 {
                bound(&mut live.output);
            }
        }
        match &self.shown {
            Some(shown) => shown.push(chunk),
            None => (self.on_output)(chunk),
        }
    }

    fn exited(&self, exit: PipeExit) {
        let mut guard = self.locked();
        let live = &mut *guard;
        if let Some(sink) = live.sink.as_ref() {
            let rest = live
                .filter
                .as_mut()
                .map(StateFilter::end)
                .unwrap_or_default();
            if !rest.is_empty() {
                sink.push(&rest);
            }
            sink.exit(Exit {
                code: exit.code,
                signal: None,
                error: exit.error,
            });
            return;
        }
        if let Some(error) = exit.error {
            drop(guard);
            self.release_shown(false);
            self.finish(refused(&error));
            return;
        }
        let (output, timed_out, cancelled) = (live.output.clone(), live.timed_out, live.cancelled);
        drop(guard);
        self.release_shown(false);

        let (shown, outside) = self.record_state(&output);
        let clipped = clip(&shown);
        let mut result = json!({
            "success": !timed_out && !cancelled && exit.code == Some(0),
            "exitCode": exit.code,
            "signal": null,
            "timedOut": timed_out,
            "cancelled": cancelled,
            "output": clipped.text,
            "truncated": clipped.truncated,
        });
        if let Some(note) = outside {
            result["outside"] = json!(note);
        }
        self.finish(result);
    }

    /// Reads the folder and environment the shell reported, and returns the output the model sees.
    fn record_state(&self, output: &str) -> (String, Option<String>) {
        let Some(marker) = &self.marker else {
            return (output.to_owned(), None);
        };
        let (shown, state) = parse_state(output, marker);
        if let Some(state) = state {
            let next = PathBuf::from(from_shell_path(&state.cwd));
            let within = inside(&self.root, &next);
            let mut env = self.saved.env.clone();
            let reported = native_env(cfg!(windows), &self.shell, &self.pristine, state.env);
            env.insert(self.shell.clone(), env_diff(&self.pristine, &reported));
            let cwd = if within && next.exists() {
                Some(next.clone())
            } else {
                self.saved.cwd.clone()
            };
            let note = (!within).then(|| next.display().to_string());
            STATE
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .insert(self.chat_id.clone(), Saved { cwd, env, note });
        }
        let note = STATE
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(&self.chat_id)
            .and_then(|saved| saved.note.clone());
        (shown, note)
    }

    /// The command ended, but a program it started, such as a dev server, still runs: that becomes a task. With no
    /// place for one more task the run goes on, up to its time limit.
    fn left_running(self: &Arc<Self>) {
        let output = {
            let live = self.locked();
            if live.settled || live.cancelled || live.timed_out || live.sink.is_some() {
                return;
            }
            live.output.clone()
        };
        self.record_state(&output);
        self.hand_over(true);
    }

    fn detach(self: &Arc<Self>) -> Value {
        self.hand_over(false)
    }

    /// Hands the running process to the task manager. The output so far goes with it, and the run resolves at once.
    /// `left` says that the command itself has ended.
    fn hand_over(self: &Arc<Self>, left: bool) -> Value {
        let mut guard = self.locked();
        let live = &mut *guard;
        if live.settled || live.sink.is_some() {
            return refused("This command cannot be moved to the background.");
        }
        // The task reads on with the filter that read the output so far, so a report cut by the move stays hidden.
        live.filter = self.marker.as_ref().map(|marker| StateFilter::new(marker));
        let shown = match live.filter.as_mut() {
            Some(filter) => filter.push(&live.output),
            None => live.output.clone(),
        };
        let weak = Arc::downgrade(self);
        let kill = move || {
            if let Some(shared) = weak.upgrade() {
                shared.kill();
            }
        };
        let adopted =
            match self
                .tasks
                .adopt(&self.chat_id, &self.command, &self.shell, &shown, kill)
            {
                Ok(adopted) => adopted,
                Err(error) => return refused(&error),
            };
        let id = adopted.task.get("id").cloned().unwrap_or(Value::Null);
        live.sink = Some(adopted);
        let output = clean_output(&shown);
        drop(guard);
        self.release_shown(true);
        self.finish(json!({
            "success": true,
            "detached": true,
            "left": left,
            "taskId": id,
            "output": output,
            "truncated": false,
        }));
        json!({ "success": true, "taskId": id })
    }

    /// Output stops reaching the caller, at its end or because it `moved` to a task.
    fn release_shown(&self, moved: bool) {
        if let Some(shown) = &self.shown {
            shown.release(moved);
        }
    }

    fn kill(&self) {
        let process = self.locked().pipe.clone();
        if let Some(process) = process {
            process.kill();
        }
    }

    /// Resolves the run once. Adds the shell, duration and notice to the result, and drops the run from the live list.
    fn finish(&self, result: Value) {
        let (reply, timer) = {
            let mut live = self.locked();
            if live.settled {
                return;
            }
            live.settled = true;
            (live.reply.take(), live.timer.take())
        };
        if let Some(timer) = timer {
            timer.cancel();
        }
        if let Some(key) = &self.run_id {
            let mut map = live_map();
            if map
                .get(key)
                .is_some_and(|entry| std::ptr::eq(Arc::as_ptr(entry), self))
            {
                map.remove(key);
            }
        }
        let mut body = match result {
            Value::Object(map) => map,
            _ => serde_json::Map::new(),
        };
        body.insert("shell".into(), json!(self.shell));
        body.insert(
            "durationMs".into(),
            json!(u64::try_from(self.started.elapsed().as_millis()).unwrap_or(u64::MAX)),
        );
        if let Some(notice) = &self.notice {
            body.insert("notice".into(), json!(notice));
        }
        if let Some(reply) = reply {
            let _ = reply.send(Value::Object(body));
        }
    }
}

/// Keeps the start and a generous end of an output that has grown past three times what the model reads.
fn bound(output: &mut String) {
    let total = output.chars().count();
    if total <= MAX_OUTPUT_CHARS * 3 {
        return;
    }
    let place = |nth: usize| {
        output
            .char_indices()
            .nth(nth)
            .map_or(output.len(), |(at, _)| at)
    };
    let (head, tail) = (place(HEAD_CHARS), place(total - MAX_OUTPUT_CHARS * 2));
    output.drain(head..tail);
}

/// Moves a running command to the background. Fails when it has already finished or cannot move.
pub fn detach(run_id: &str) -> Value {
    let shared = live_map().get(run_id).cloned();
    match shared {
        Some(shared) => shared.detach(),
        None => refused("That command is not running."),
    }
}

/// Stops one command and everything it started. False when it had already finished.
pub fn cancel(run_id: &str) -> bool {
    let Some(shared) = live_map().remove(run_id) else {
        return false;
    };
    let process = {
        let mut live = shared.locked();
        live.cancelled = true;
        live.pipe.clone()
    };
    if let Some(process) = process {
        process.kill();
    }
    true
}

/// Kills every command still going, for a quit.
pub fn stop_all() {
    let running: Vec<Arc<Shared>> = live_map().drain().map(|(_, shared)| shared).collect();
    for shared in running {
        let process = {
            let mut live = shared.locked();
            live.cancelled = true;
            live.pipe.clone()
        };
        if let Some(process) = process {
            process.kill();
        }
    }
}

/// Forgets a chat's folder and environment, so its next command starts fresh. True when there was any.
pub fn reset_state(chat_id: &str) -> bool {
    STATE
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .remove(chat_id)
        .is_some()
}

/// Twelve random hex digits that name one command's state marker.
fn marker_token() -> String {
    let mut bytes = [0u8; 6];
    if getrandom::fill(&mut bytes).is_err() {
        return format!("{:012x}", Instant::now().elapsed().as_nanos());
    }
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::terminals::tasks::OutputOptions;

    #[test]
    fn git_bash_paths_keep_their_windows_values() {
        let pristine = BTreeMap::from([
            ("Path".to_owned(), r"C:\Windows\system32".to_owned()),
            ("TEMP".to_owned(), r"C:\Temp".to_owned()),
        ]);
        let reported = BTreeMap::from([
            ("PATH".to_owned(), "/usr/bin:/c/Windows/system32".to_owned()),
            ("TEMP".to_owned(), "/tmp".to_owned()),
            ("DG_STATE".to_owned(), "carried".to_owned()),
        ]);
        let env = native_env(true, "bash", &pristine, reported.clone());
        let diff = env_diff(&pristine, &env);
        assert_eq!(
            diff.set,
            BTreeMap::from([("DG_STATE".to_owned(), "carried".to_owned())])
        );
        assert!(diff.unset.is_empty());
        assert_eq!(
            native_env(false, "bash", &pristine, reported.clone()),
            reported
        );
        assert_eq!(
            native_env(true, "pwsh", &pristine, reported.clone()),
            reported
        );
    }

    const MARKER: &str = "DG0123456789ab";

    /// What `Shown` hands on when `pieces` arrive and the output then ends, or `moved` to a task.
    fn shown_of(pieces: &[&str], moved: bool) -> String {
        let seen = Arc::new(Mutex::new(Vec::new()));
        let to = {
            let seen = Arc::clone(&seen);
            Arc::new(move |text: &str| seen.lock().unwrap().push(text.to_owned()))
        };
        let shown = Shown::new(MARKER, to);
        for piece in pieces {
            shown.push(piece);
        }
        shown.release(moved);
        seen.lock().unwrap().concat()
    }

    #[test]
    fn shown_output_leaves_out_the_state_report_wherever_it_is_split() {
        let printed = "hello\nworld\n";
        let report = format!(
            "\n{MARKER}:cwd:/work/sub\n{MARKER}:env:PATH=/usr/bin\n{MARKER}:env:HOME=/home/me\n{MARKER}:end\n"
        );
        let stream = format!("{printed}{report}");
        for at in (0..=stream.len()).filter(|at| stream.is_char_boundary(*at)) {
            for moved in [false, true] {
                let pieces = [&stream[..at], &stream[at..]];
                assert_eq!(
                    shown_of(&pieces, moved),
                    printed,
                    "split at {at}, moved {moved}"
                );
            }
        }
    }

    #[test]
    fn a_command_that_ends_or_moves_gives_the_pane_all_it_printed() {
        let tag = format!("{MARKER}:cwd:");
        let endings = [
            "hello\nworld\n".to_owned(),
            "ok D".to_owned(),
            format!("ok {}", &MARKER[..MARKER.len() - 1]),
            format!("ok {}", &tag[..tag.len() - 1]),
        ];
        for printed in endings {
            for at in 0..=printed.len() {
                for moved in [false, true] {
                    let pieces = [&printed[..at], &printed[at..]];
                    assert_eq!(
                        shown_of(&pieces, moved),
                        printed,
                        "split at {at}, moved {moved}"
                    );
                }
            }
        }
    }

    #[test]
    fn a_move_between_two_reads_of_the_first_report_line_gives_none_of_it() {
        let tag = format!("{MARKER}:cwd:");
        for cut in 1..tag.len() {
            let start = format!("\n{}", &tag[..cut]);
            assert_eq!(shown_of(&["ok\n", &start], true), "ok\n", "cut at {cut}");
        }
        // Cut right after the line break the report starts with: that break goes out, as a blank line.
        assert_eq!(shown_of(&["ok\n", "\n"], true), "ok\n\n");
        // At the very start of the output, the report's first line needs no break before it.
        assert_eq!(shown_of(&[&tag[..5]], true), "");
    }

    #[test]
    fn inside_the_report_nothing_of_it_goes_out_at_an_end_or_a_move() {
        let inside = format!("\n{MARKER}:cwd:/work\n{MARKER}:env:A=");
        for moved in [false, true] {
            assert_eq!(shown_of(&["ok\n", &inside], moved), "ok\n", "moved {moved}");
        }
    }

    /// What a task holds of `stream` when the command moves to it after `at` bytes and then ends.
    fn task_output_of(stream: &str, at: usize) -> String {
        let tasks: &'static TaskManager = Box::leak(Box::new(TaskManager::new(None, |_| {})));
        let shared = Arc::new(Shared {
            run_id: None,
            root: PathBuf::new(),
            chat_id: "moved".to_owned(),
            command: "build".to_owned(),
            shell: "bash".to_owned(),
            notice: None,
            marker: Some(MARKER.to_owned()),
            pristine: BTreeMap::new(),
            saved: Saved::default(),
            started: Instant::now(),
            tasks,
            on_output: Arc::new(|_| {}),
            shown: None,
            live: Mutex::default(),
        });
        shared.collect(&stream[..at]);
        let id = shared.detach()["taskId"].as_str().expect("task").to_owned();
        shared.collect(&stream[at..]);
        shared.exited(PipeExit {
            code: Some(0),
            error: None,
        });
        let all = OutputOptions {
            since: Some(0.0),
            ..OutputOptions::default()
        };
        let read = tasks.output("moved", &id, &all).expect("output");
        read["output"].as_str().expect("text").to_owned()
    }

    #[test]
    fn a_task_gets_all_a_moved_command_printed_and_none_of_the_state_report() {
        let printed = "hello\nworld";
        let stream = format!(
            "{printed}\n{MARKER}:cwd:/work/sub\n{MARKER}:env:PATH=/usr/bin\n{MARKER}:env:HOME=/home/me\n{MARKER}:end\n"
        );
        for at in 0..=stream.len() {
            assert_eq!(task_output_of(&stream, at), printed, "moved at {at}");
        }
        // A command that ends without a report keeps the text that looked like the start of one.
        let unfinished = format!("ok {}", &MARKER[..5]);
        for at in 0..=unfinished.len() {
            assert_eq!(task_output_of(&unfinished, at), unfinished, "moved at {at}");
        }
    }

    #[test]
    fn shell_paths_become_windows_paths() {
        assert_eq!(from_shell_path("/d/work"), "D:\\work");
        assert_eq!(from_shell_path("/mnt/c/x/y"), "C:\\x\\y");
        assert_eq!(from_shell_path("/d"), "D:\\");
        assert_eq!(from_shell_path("E:/dev/app"), "E:\\dev\\app");
        assert_eq!(from_shell_path("/etc/hosts"), "/etc/hosts");
        assert_eq!(from_shell_path("/mnt"), "/mnt");
    }
}

#[cfg(test)]
mod run_tests {
    use super::*;

    fn manager() -> &'static TaskManager {
        Box::leak(Box::new(TaskManager::new(None, |_| {})))
    }

    fn request(command: &str, root: PathBuf) -> Request {
        Request {
            run_id: None,
            root,
            command: command.to_owned(),
            shell: Some("cmd".to_owned()),
            default_shell: None,
            timeout: None,
            chat_id: "test-chat".to_owned(),
            on_output: Arc::new(|_| {}),
        }
    }

    #[tokio::test]
    async fn refuses_empty_and_missing_folders() {
        let empty = run(manager(), request("   ", std::env::temp_dir())).await;
        assert_eq!(empty["success"], json!(false));
        let missing = run(
            manager(),
            request("echo hi", PathBuf::from("Z:/no/such/folder")),
        )
        .await;
        assert_eq!(
            missing["error"],
            json!("The project folder is not available.")
        );
    }

    /// Bytes of output before the report, so one full read ends eight bytes into the report's first line.
    #[cfg(target_os = "linux")]
    const BEFORE_REPORT: usize = pipe::READ_BYTES - 8;

    /// Runs a command whose shell has exited, report and all, before its output after "A" is read: the next read then
    /// ends inside the report's first line. `cut` runs on the reader with that read, as the pane is handed it.
    #[cfg(target_os = "linux")]
    async fn with_cut_report(
        run_id: &str,
        cut: impl Fn() + Send + Sync + 'static,
    ) -> (Value, Vec<String>) {
        let root = tempfile::tempdir().unwrap();
        let folder = root.path().to_path_buf();
        let seen = Arc::new(Mutex::new(Vec::<String>::new()));
        let on_output = {
            let seen = Arc::clone(&seen);
            Arc::new(move |chunk: &str| {
                let count = {
                    let mut seen = seen.lock().unwrap();
                    seen.push(chunk.to_owned());
                    seen.len()
                };
                if count == 1 {
                    std::fs::write(folder.join("go"), "").unwrap();
                    let pid = Instant::now();
                    // The shell is gone, or a zombie, once it has written everything; a minute is far past that.
                    while pid.elapsed() < Duration::from_secs(60) {
                        let shell = std::fs::read_to_string(folder.join("pid")).unwrap_or_default();
                        let state = std::fs::read_to_string(format!("/proc/{}/stat", shell.trim()));
                        if !shell.trim().is_empty()
                            && state.map_or(true, |stat| stat.contains(") Z "))
                        {
                            break;
                        }
                        std::thread::sleep(Duration::from_millis(5));
                    }
                } else if count == 2 {
                    cut();
                }
            })
        };
        let mut req = request(
            &format!(
                "echo $$ > pid; printf A; while [ ! -f go ]; do sleep 0.01; done; head -c {BEFORE_REPORT} /dev/zero | tr '\\0' x"
            ),
            root.path().to_path_buf(),
        );
        req.shell = Some("sh".to_owned());
        req.run_id = Some(run_id.to_owned());
        req.chat_id = run_id.to_owned();
        req.on_output = on_output;
        let result = tokio::time::timeout(Duration::from_secs(60), run(manager(), req))
            .await
            .expect("answered");
        let seen = seen.lock().unwrap().clone();
        (result, seen)
    }

    #[cfg(unix)]
    fn sh(command: &str, root: &Path, chat: &str) -> Request {
        let mut request = request(command, root.to_path_buf());
        request.shell = Some("sh".to_owned());
        request.chat_id = chat.to_owned();
        request
    }

    #[cfg(unix)]
    async fn ends(tasks: &TaskManager, chat: &str, id: &str) -> Value {
        let ended = tasks.wait(chat, id, 60.0, None, &CancelToken::new()).await;
        ended.expect("a task").task
    }

    /// Started with `&` on purpose, so it must run on, be seen and be stoppable.
    #[cfg(unix)]
    #[tokio::test]
    async fn a_program_the_command_left_running_becomes_a_task_that_can_be_stopped() {
        let root = tempfile::tempdir().unwrap();
        let tasks = manager();
        let command = "mkdir sub; cd sub; sleep 60 & echo $!";
        let result = run(tasks, sh(command, root.path(), "left-chat")).await;
        assert_eq!(result["detached"], json!(true), "{result}");
        assert_eq!(result["left"], json!(true), "{result}");
        let id = result["taskId"].as_str().expect("a task");
        let pid = result["output"].as_str().unwrap_or_default().trim();
        let pid: u32 = pid.parse().expect("the program's number");
        assert!(draggy_tools::spawn::pid_alive(pid));
        // The command itself ended, so the next one starts where it ended.
        let folder = last_folder("left-chat").expect("a folder");
        assert!(folder.ends_with("sub"), "{}", folder.display());

        tasks.stop("left-chat", id).expect("stops");
        let task = ends(tasks, "left-chat", id).await;
        assert_eq!(task["status"], json!("stopped"), "{task}");
        assert!(pipe::left_tests::is_gone(pid));
    }

    /// Fifty thousand characters, most of two bytes: past the limit in bytes, not in characters.
    #[cfg(unix)]
    #[tokio::test]
    async fn long_output_in_another_alphabet_keeps_its_start_once() {
        let root = tempfile::tempdir().unwrap();
        let tasks = manager();
        let command = "echo first; yes ééééé | head -n 8500; echo last; sleep 60";
        let mut request = sh(command, root.path(), "letters-chat");
        request.timeout = Some(3_000.0);
        let result = run(tasks, request).await;
        assert_eq!(result["detached"], json!(true), "{result}");
        let output = result["output"].as_str().unwrap_or_default();
        assert_eq!(output.matches("first").count(), 1);
        assert!(output.trim_end().ends_with("last"));
        let id = result["taskId"].as_str().expect("a task");
        tasks.stop("letters-chat", id).expect("stops");
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn with_no_place_for_a_task_the_time_limit_ends_what_was_left() {
        let root = tempfile::tempdir().unwrap();
        let tasks = manager();
        let mut others = Vec::new();
        for _ in 0..crate::terminals::tasks::MAX_RUNNING_PER_CHAT {
            let other = tasks.adopt("full-chat", "make", "sh", "", || {});
            others.push(other.unwrap_or_else(|error| panic!("{error}")));
        }
        let mut request = sh("sleep 60 & echo $!", root.path(), "full-chat");
        request.timeout = Some(2_000.0);
        let result = run(tasks, request).await;
        assert_eq!(result["timedOut"], json!(true), "{result}");
        assert!(result["durationMs"].as_u64() < Some(30_000), "{result}");
        let pid = result["output"].as_str().unwrap_or_default().trim();
        assert!(pipe::left_tests::is_gone(pid.parse().expect("a number")));
    }

    #[cfg(target_os = "linux")]
    fn printed() -> String {
        format!("A{}", "x".repeat(BEFORE_REPORT))
    }

    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn a_report_cut_between_two_reads_at_the_end_never_reaches_the_pane() {
        let (result, shown) = with_cut_report("cut-end", || {}).await;
        assert_eq!(result["success"], json!(true));
        assert_eq!(shown.concat(), printed());
    }

    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn a_report_cut_between_two_reads_at_a_stop_never_reaches_the_pane() {
        let (result, shown) = with_cut_report("cut-stop", || {
            cancel("cut-stop");
        })
        .await;
        assert_eq!(result["cancelled"], json!(true));
        assert_eq!(shown.concat(), printed());
    }

    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn a_report_cut_between_two_reads_at_a_move_never_reaches_the_pane() {
        let (result, shown) = with_cut_report("cut-move", || {
            detach("cut-move");
        })
        .await;
        assert_eq!(result["detached"], json!(true));
        assert_eq!(shown.concat(), printed());
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn echo_returns_output_and_exit_code() {
        let result = run(manager(), request("echo hi", std::env::temp_dir())).await;
        assert_eq!(result["success"], json!(true));
        assert_eq!(result["exitCode"], json!(0));
        assert!(result["output"].as_str().unwrap_or_default().contains("hi"));
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn timeout_moves_the_command_to_a_background_task() {
        let manager = manager();
        let mut req = request("ping -n 20 127.0.0.1 >nul", std::env::temp_dir());
        req.timeout = Some(1000.0);
        req.chat_id = "timeout-chat".to_owned();
        let result = run(manager, req).await;
        assert_eq!(result["detached"], json!(true));
        let id = result["taskId"].as_str().expect("task id").to_owned();
        manager.stop("timeout-chat", &id).expect("stop");
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn cancel_stops_a_running_command_by_run_id() {
        let mut req = request("ping -n 20 127.0.0.1 >nul", std::env::temp_dir());
        req.run_id = Some("cancel-run".to_owned());
        let running = tokio::spawn(run(manager(), req));
        tokio::time::sleep(Duration::from_millis(300)).await;
        assert!(cancel("cancel-run"));
        let result = running.await.expect("join");
        assert_eq!(result["cancelled"], json!(true));
        assert_eq!(result["success"], json!(false));
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn refuses_a_duplicate_run_id() {
        let manager = manager();
        let mut req = request("ping -n 20 127.0.0.1 >nul", std::env::temp_dir());
        req.run_id = Some("dup-run".to_owned());
        let first = tokio::spawn(run(manager, req));
        tokio::time::sleep(Duration::from_millis(300)).await;
        let mut again = request("echo hi", std::env::temp_dir());
        again.run_id = Some("dup-run".to_owned());
        let second = run(manager, again).await;
        assert_eq!(
            second["error"],
            json!("A command with that id is already running.")
        );
        assert!(cancel("dup-run"));
        first.await.expect("join");
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn detach_hands_a_running_command_to_a_task() {
        let manager = manager();
        let mut req = request("ping -n 20 127.0.0.1 >nul", std::env::temp_dir());
        req.run_id = Some("detach-run".to_owned());
        req.chat_id = "detach-chat".to_owned();
        let running = tokio::spawn(run(manager, req));
        tokio::time::sleep(Duration::from_millis(300)).await;
        let moved = detach("detach-run");
        assert_eq!(moved["success"], json!(true));
        let result = running.await.expect("join");
        assert_eq!(result["detached"], json!(true));
        let id = moved["taskId"].as_str().expect("task id").to_owned();
        manager.stop("detach-chat", &id).expect("stop");
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn carries_folder_and_environment_until_reset() {
        let manager = manager();
        let root = std::env::temp_dir().join(format!("dg-state-{}", marker_token()));
        std::fs::create_dir_all(root.join("sub")).expect("folder");
        let chat = "state-chat";
        let mut first = request("cd sub && export DG_STATE=carried", root.clone());
        first.shell = Some("bash".to_owned());
        first.chat_id = chat.to_owned();
        assert_eq!(run(manager, first).await["success"], json!(true));

        let mut second = request("pwd && echo $DG_STATE", root.clone());
        second.shell = Some("bash".to_owned());
        second.chat_id = chat.to_owned();
        let seen = run(manager, second).await;
        let output = seen["output"].as_str().unwrap_or_default().to_owned();
        assert!(output.contains("sub") && output.contains("carried"));

        assert!(reset_state(chat));
        assert!(!reset_state(chat));
        let mut third = request("pwd", root);
        third.shell = Some("bash".to_owned());
        third.chat_id = chat.to_owned();
        let fresh = run(manager, third).await;
        assert!(!fresh["output"].as_str().unwrap_or_default().contains("sub"));
    }
}
