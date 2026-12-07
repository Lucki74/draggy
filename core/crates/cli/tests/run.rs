//! `draggy run` end to end: the built binary against the scripted provider, in a scratch project folder.
//! Goldens pin the stream-json transcript; set DRAGGY_BLESS=1 to rewrite them after a deliberate change.

#[cfg(unix)]
use std::io::{BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use draggy_testkit::provider::{MockProvider, Reply};
use draggy_tools::spawn::{StdChild, spawn_task_blocking};
use serde_json::{Value, json};

const PROMPT: &str = "Check the notes for me";

/// Every tool but `run_command`, which Windows does not offer, so the goldens hold on every system.
const PORTABLE_TOOLS: &str = "read_file,write_file,edit_file,git_status,git_diff";

struct Project {
    dir: tempfile::TempDir,
}

impl Project {
    fn new() -> Self {
        let dir = tempfile::tempdir().expect("temp dir");
        std::fs::write(dir.path().join("notes.txt"), "remember the milk\n").expect("write notes");
        Self { dir }
    }

    fn path(&self) -> &Path {
        self.dir.path()
    }

    /// The folder as the CLI prints it: canonical, without the Windows `\\?\` prefix.
    fn shown(&self) -> String {
        let real = std::fs::canonicalize(self.path()).expect("canonical");
        let text = real.to_string_lossy().into_owned();
        text.strip_prefix(r"\\?\")
            .map_or(text.clone(), str::to_owned)
    }
}

/// Starts the binary with this process's environment plus `env`.
fn start(
    project: &Project,
    provider: &MockProvider,
    extra: &[&str],
    env: &[(&str, &str)],
) -> StdChild {
    let mut args: Vec<String> = [
        "run",
        "-p",
        "custom",
        "--base-url",
        provider.url(),
        "-m",
        "mock-model",
        "--output",
        "stream-json",
    ]
    .iter()
    .map(|arg| (*arg).to_owned())
    .collect();
    args.extend(extra.iter().map(|arg| (*arg).to_owned()));
    args.push(PROMPT.to_owned());
    let env = env
        .iter()
        .map(|(name, value)| ((*name).into(), (*value).into()));
    spawn_task_blocking(
        Path::new(env!("CARGO_BIN_EXE_draggy")),
        &args,
        project.path(),
        std::env::vars_os().chain(env),
    )
    .expect("start draggy")
}

struct Finished {
    code: Option<i32>,
    stdout: String,
    stderr: String,
}

impl Finished {
    fn lines(&self) -> Vec<Value> {
        self.stdout
            .lines()
            .map(|line| serde_json::from_str(line).unwrap_or_else(|e| panic!("{e}: {line}")))
            .collect()
    }

    fn result(&self) -> Value {
        self.lines().pop().expect("a result line")
    }
}

fn run(project: &Project, script: Vec<Reply>, extra: &[&str]) -> (Finished, MockProvider) {
    run_with(project, script, extra, &[])
}

fn run_with(
    project: &Project,
    script: Vec<Reply>,
    extra: &[&str],
    env: &[(&str, &str)],
) -> (Finished, MockProvider) {
    let provider = MockProvider::start(script);
    let child = start(project, &provider, extra, env);
    let output = child.wait_with_output().expect("draggy ran");
    let finished = Finished {
        code: output.status.code(),
        stdout: String::from_utf8_lossy(&output.stdout).into_owned(),
        stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
    };
    (finished, provider)
}

/// Paths become `<cwd>/...` with forward slashes, whatever the platform wrote.
fn normalize(value: Value, root: &str) -> Value {
    match value {
        Value::String(text) => {
            let replaced = text
                .replace(&format!(r"\\?\{root}"), "<cwd>")
                .replace(root, "<cwd>");
            Value::String(if replaced.contains("<cwd>") {
                replaced.replace('\\', "/")
            } else {
                replaced
            })
        }
        Value::Array(items) => {
            Value::Array(items.into_iter().map(|v| normalize(v, root)).collect())
        }
        Value::Object(map) => Value::Object(
            map.into_iter()
                .map(|(key, v)| (key, normalize(v, root)))
                .collect(),
        ),
        other => other,
    }
}

fn golden_path(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("golden")
        .join(format!("{name}.jsonl"))
}

fn assert_golden(name: &str, finished: &Finished, project: &Project) {
    let root = project.shown();
    let actual: String = finished
        .lines()
        .into_iter()
        .map(|line| format!("{}\n", normalize(line, &root)))
        .collect();
    let path = golden_path(name);
    if std::env::var_os("DRAGGY_BLESS").is_some() {
        std::fs::create_dir_all(path.parent().expect("golden folder")).expect("golden folder");
        std::fs::write(&path, &actual).expect("write golden");
    }
    let expected = std::fs::read_to_string(&path)
        .unwrap_or_else(|e| panic!("{}: {e}; run with DRAGGY_BLESS=1", path.display()));
    assert_eq!(
        actual,
        expected.replace("\r\n", "\n"),
        "stream-json for {name} changed; stderr:\n{}",
        finished.stderr
    );
    assert!(
        !finished.stdout.contains(PROMPT),
        "the prompt leaked into the stream"
    );
}

#[test]
fn a_tool_call_streams_the_call_its_result_and_the_answer() {
    let project = Project::new();
    let (finished, provider) = run(
        &project,
        vec![
            Reply::tool_call("read_file", json!({"path": "notes.txt"})),
            Reply::text("The note says to remember the milk."),
        ],
        &["--tools", PORTABLE_TOOLS],
    );
    assert_eq!(finished.code, Some(0), "{}", finished.stderr);
    assert_golden("tool_call", &finished, &project);
    let second = &provider.requests()[1];
    let tool_turn = second["messages"]
        .as_array()
        .and_then(|messages| messages.iter().find(|m| m["role"] == "tool"))
        .expect("the tool result went back to the model");
    assert!(
        tool_turn["content"]
            .as_str()
            .unwrap()
            .contains("remember the milk")
    );
}

#[test]
fn a_write_without_a_terminal_to_ask_is_refused() {
    let project = Project::new();
    let (finished, _provider) = run(
        &project,
        vec![
            Reply::tool_call("write_file", json!({"path": "out.txt", "content": "x"})),
            Reply::text("I was not allowed to write the file."),
        ],
        &["--mode", "ask", "--tools", PORTABLE_TOOLS],
    );
    assert_eq!(finished.code, Some(0), "{}", finished.stderr);
    assert!(!project.path().join("out.txt").exists());
    assert_golden("denied_permission", &finished, &project);
}

#[test]
fn accept_edits_writes_without_asking() {
    let project = Project::new();
    let (finished, _provider) = run(
        &project,
        vec![
            Reply::tool_call("write_file", json!({"path": "out.txt", "content": "x\n"})),
            Reply::text("Done."),
        ],
        &["--mode", "accept-edits"],
    );
    assert_eq!(finished.code, Some(0), "{}", finished.stderr);
    let written = std::fs::read_to_string(project.path().join("out.txt")).expect("written");
    assert_eq!(written, "x\n");
}

#[cfg(unix)]
#[test]
fn ctrl_c_stops_the_turn_and_exits_130() {
    let project = Project::new();
    let provider = MockProvider::start(vec![Reply::hang_after("Working on it")]);
    let mut child = start(&project, &provider, &[], &[]);
    let mut stdout = BufReader::new(child.stdout.take().expect("stdout"));
    let mut seen = String::new();
    while !seen.contains("message_delta") {
        let mut line = String::new();
        assert!(
            stdout.read_line(&mut line).expect("read") > 0,
            "no delta came"
        );
        seen.push_str(&line);
    }
    let pid = child.id().to_string();
    draggy_tools::spawn::output_blocking("kill", &["-INT".to_owned(), pid]).expect("kill");
    stdout.read_to_string(&mut seen).expect("read the rest");
    let status = child.wait().expect("draggy ended");
    let finished = Finished {
        code: status.code(),
        stdout: seen,
        stderr: String::new(),
    };
    assert_eq!(finished.code, Some(130));
    assert_eq!(finished.result()["stop_reason"], "cancelled");
}

#[test]
fn the_deadline_stops_a_stalled_stream_with_exit_4() {
    let project = Project::new();
    let started = Instant::now();
    let (finished, _provider) = run(&project, vec![Reply::hang_after("a")], &["--timeout", "1"]);
    assert!(started.elapsed() < Duration::from_secs(10));
    assert_eq!(finished.code, Some(4), "{}", finished.stderr);
    assert_eq!(finished.result()["stop_reason"], "timeout");
}

#[test]
fn running_out_of_turns_exits_5() {
    let project = Project::new();
    let call = || Reply::tool_call("read_file", json!({"path": "notes.txt"}));
    let (finished, provider) = run(
        &project,
        vec![call(), call(), call()],
        &["--max-turns", "2"],
    );
    assert_eq!(finished.code, Some(5), "{}", finished.stderr);
    assert_eq!(finished.result()["stop_reason"], "max_turns");
    assert_eq!(finished.result()["turns"], 2);
    assert_eq!(provider.requests().len(), 2);
}

#[test]
fn a_tool_error_the_model_recovers_from_still_exits_0() {
    let project = Project::new();
    let (finished, _provider) = run(
        &project,
        vec![
            Reply::tool_call("read_file", json!({"path": "missing.txt"})),
            Reply::text("There is no such file."),
        ],
        &[],
    );
    assert_eq!(finished.code, Some(0), "{}", finished.stderr);
    let lines = finished.lines();
    let result = lines
        .iter()
        .find(|line| line["type"] == "tool_result")
        .expect("a tool result");
    assert!(
        result["output"]
            .as_str()
            .unwrap()
            .starts_with("TOOL RESULT (read_file): ")
    );
    assert_eq!(finished.result()["text"], "There is no such file.");
}

#[test]
fn a_rejected_key_names_the_provider_and_exits_1() {
    let project = Project::new();
    let (finished, _provider) = run(
        &project,
        vec![Reply::status(
            401,
            r#"{"error":{"message":"bad key sk-123"}}"#,
        )],
        &[],
    );
    assert_eq!(finished.code, Some(1));
    let result = finished.result();
    assert_eq!(result["error"], "Invalid API key for custom.");
    assert!(!finished.stdout.contains("sk-123"));
}

#[test]
fn json_prints_only_the_result_and_text_prints_the_answer() {
    let project = Project::new();
    let (json_run, _provider) = run(
        &project,
        vec![Reply::text("Hello there.")],
        &["--output", "json"],
    );
    assert_eq!(json_run.code, Some(0), "{}", json_run.stderr);
    assert_eq!(json_run.lines().len(), 1);
    assert_eq!(json_run.result()["stop_reason"], "done");
    assert_eq!(json_run.result()["text"], "Hello there.");
    let (text_run, _provider) = run(
        &project,
        vec![Reply::text("Hello there.")],
        &["--output", "text"],
    );
    assert_eq!(text_run.code, Some(0), "{}", text_run.stderr);
    assert_eq!(text_run.stdout, "Hello there.\n");
}

#[test]
fn a_priced_model_reports_its_cost_and_a_custom_server_reports_null() {
    let project = Project::new();
    let (priced, _provider) = run_with(
        &project,
        vec![Reply::text("Hello there.")],
        &["-p", "openai", "-m", "gpt-5", "--output", "json"],
        &[("OPENAI_API_KEY", "sk-test")],
    );
    assert_eq!(priced.code, Some(0), "{}", priced.stderr);
    // 100 prompt tokens at $1.25 and 10 output tokens at $10 per million.
    assert_eq!(
        priced.result()["cost"],
        json!({"micros": 225, "currency": "USD", "source": "table"})
    );
    let (custom, _provider) = run(&project, vec![Reply::text("Hello there.")], &[]);
    assert_eq!(custom.result()["cost"], Value::Null);
}

#[test]
fn an_answer_spent_on_reasoning_is_explained_and_counted() {
    let project = Project::new();
    let (finished, _provider) = run(
        &project,
        vec![
            Reply::only_reasoning("Let me think"),
            Reply::only_reasoning("Still thinking"),
        ],
        &["--max-tokens", "16"],
    );
    assert_eq!(finished.code, Some(3), "{}", finished.stderr);
    let result = finished.result();
    assert_eq!(result["stop_reason"], "length");
    assert_eq!(result["usage"]["reasoning"], 2);
    assert!(
        result["notice"]
            .as_str()
            .unwrap()
            .contains("whole output budget reasoning")
    );
}

/// The first event of this type, or null when there is none.
fn first(finished: &Finished, kind: &str) -> Value {
    finished
        .lines()
        .into_iter()
        .find(|line| line["type"] == kind)
        .unwrap_or(Value::Null)
}

#[cfg(unix)]
#[test]
fn yolo_runs_a_command() {
    let project = Project::new();
    let (finished, provider) = run(
        &project,
        vec![
            Reply::tool_call("run_command", json!({"command": "echo draggy-echo-ok"})),
            Reply::text("Done."),
        ],
        &["--mode", "yolo"],
    );
    assert_eq!(finished.code, Some(0), "{}", finished.stderr);
    let output = first(&finished, "tool_result")["output"].clone();
    let output = output.as_str().unwrap();
    assert!(output.contains("Exit code 0."), "{output}");
    assert!(output.contains("draggy-echo-ok"), "{output}");
    let system = provider.requests()[0]["messages"][0]["content"].clone();
    assert_runs_on_this_computer(system.as_str().unwrap(), &provider.requests()[0]["tools"]);
}

#[cfg(unix)]
#[test]
fn ask_mode_without_a_terminal_refuses_a_command() {
    let project = Project::new();
    let (finished, _provider) = run(
        &project,
        vec![
            Reply::tool_call(
                "run_command",
                json!({"command": "echo draggy-echo-ok > ran.txt"}),
            ),
            Reply::text("I was not allowed."),
        ],
        &["--mode", "ask"],
    );
    assert_eq!(finished.code, Some(0), "{}", finished.stderr);
    assert_eq!(first(&finished, "permission_request")["decision"], "deny");
    assert!(!project.path().join("ran.txt").exists());
}

#[cfg(unix)]
#[test]
fn the_api_key_is_not_handed_to_commands() {
    let project = Project::new();
    let (finished, provider) = run_with(
        &project,
        vec![
            Reply::tool_call("run_command", json!({"command": "env", "shell": "sh"})),
            Reply::text("Done."),
        ],
        &["--mode", "yolo"],
        &[
            ("DRAGGY_API_KEY", "canary-key-5f2a"),
            ("GH_TOKEN", "visible-gh-token"),
        ],
    );
    assert_eq!(finished.code, Some(0), "{}", finished.stderr);
    // Another tool's token shows the listing ran and that only the run's own key is held back.
    assert!(
        finished.stdout.contains("visible-gh-token"),
        "{}",
        finished.stdout
    );
    assert!(!finished.stdout.contains("canary-key-5f2a"));
    assert!(
        !provider
            .requests()
            .iter()
            .any(|body| body.to_string().contains("canary-key-5f2a"))
    );
}

#[test]
fn a_tool_name_repeated_in_every_chunk_is_read_once() {
    let project = Project::new();
    let (finished, _provider) = run(
        &project,
        vec![
            Reply::NamedTwice("read_file".to_owned(), json!({"path": "notes.txt"})),
            Reply::text("Read it."),
        ],
        &[],
    );
    assert_eq!(finished.code, Some(0), "{}", finished.stderr);
    assert_eq!(first(&finished, "tool_call")["name"], "read_file");
    let output = first(&finished, "tool_result")["output"].clone();
    assert!(
        output.as_str().unwrap().contains("remember the milk"),
        "{output}"
    );
}

#[test]
fn a_closed_stdout_stops_the_run_and_says_why() {
    let project = Project::new();
    let provider = MockProvider::start(vec![
        Reply::tool_call("write_file", json!({"path": "out.txt", "content": "x"})),
        Reply::text("Done."),
    ]);
    let mut child = start(&project, &provider, &["--mode", "yolo"], &[]);
    drop(child.stdout.take());
    let output = child.wait_with_output().expect("draggy ended");
    assert_eq!(output.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&output.stderr).contains("stdout was closed"));
    assert!(!project.path().join("out.txt").exists());

    // In json the result is the only write, so the run has finished before it finds stdout closed.
    let provider = MockProvider::start(vec![Reply::text("Done.")]);
    let mut child = start(&project, &provider, &["--json"], &[]);
    drop(child.stdout.take());
    let output = child.wait_with_output().expect("draggy ended");
    assert_eq!(output.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&output.stderr).contains("stdout was closed"));
}

/// The variable that moves the app's data folder, which holds the sandbox.
#[cfg(any(target_os = "linux", target_os = "macos"))]
const DATA_HOME: &str = if cfg!(target_os = "macos") {
    "APPDATA"
} else {
    "XDG_DATA_HOME"
};

/// The folder of sandbox files and the launcher, when the variables that boot a VM here are set.
#[cfg(any(target_os = "linux", target_os = "macos"))]
fn vm_files_and_launcher() -> Option<(String, String)> {
    let var = |name| std::env::var(name).ok();
    #[cfg(target_os = "linux")]
    let launcher = var("DRAGGY_KRUN_LIB_DIR").and(var("DRAGGY_KRUN_LAUNCHER"));
    #[cfg(target_os = "macos")]
    let launcher = var("DRAGGY_VZ_LAUNCHER");
    let found = var("DRAGGY_SANDBOX_FILES").zip(launcher);
    if found.is_none() {
        eprintln!(
            "skipped: set DRAGGY_SANDBOX_FILES and DRAGGY_KRUN_LAUNCHER with DRAGGY_KRUN_LIB_DIR on Linux, or DRAGGY_VZ_LAUNCHER on macOS, to boot a VM"
        );
    }
    found
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
#[test]
fn without_the_sandbox_commands_run_here_and_say_why() {
    let project = Project::new();
    let data = tempfile::tempdir().expect("temp dir");
    let data = data.path().to_string_lossy().into_owned();
    let env = [(DATA_HOME, data.as_str()), ("DRAGGY_SANDBOX_LAUNCHER", "")];
    let (finished, _provider) = run_with(
        &project,
        vec![Reply::text("Done.")],
        &["--mode", "ask"],
        &env,
    );
    assert_eq!(finished.code, Some(0), "{}", finished.stderr);
    assert!(
        finished
            .stderr
            .contains("draggy: commands run on this computer, not in the sandbox: "),
        "{}",
        finished.stderr
    );

    // yolo never looks for the VM, so it has nothing to explain.
    let (finished, provider) = run_with(
        &project,
        vec![
            Reply::tool_call("run_command", json!({"command": "echo draggy-echo-ok"})),
            Reply::text("Done."),
        ],
        &["--mode", "yolo"],
        &env,
    );
    assert_eq!(finished.code, Some(0), "{}", finished.stderr);
    assert!(
        !finished.stderr.contains("not in the sandbox"),
        "{}",
        finished.stderr
    );
    let output = first(&finished, "tool_result")["output"].clone();
    assert!(output.as_str().unwrap().contains("draggy-echo-ok"));
    let system = provider.requests()[0]["messages"][0]["content"].clone();
    assert_runs_on_this_computer(system.as_str().unwrap(), &provider.requests()[0]["tools"]);
}

/// The pids of VM launchers serving `project`, found by the project path in their arguments.
#[cfg(target_os = "macos")]
fn launchers(project: &Path) -> Vec<String> {
    let needle = std::fs::canonicalize(project).expect("canonical");
    let needle = needle.to_string_lossy();
    let listing = std::process::Command::new("ps")
        .args(["-axww", "-o", "pid=,command="])
        .output()
        .expect("ps");
    String::from_utf8_lossy(&listing.stdout)
        .lines()
        .filter(|line| line.contains("--vz") && line.contains(needle.as_ref()))
        .filter_map(|line| line.split_whitespace().next().map(str::to_owned))
        .collect()
}

/// The pids of VM launchers serving `project`, found by the project path in their arguments.
#[cfg(target_os = "linux")]
fn launchers(project: &Path) -> Vec<String> {
    let needle = std::fs::canonicalize(project).expect("canonical");
    let needle = needle.to_string_lossy();
    std::fs::read_dir("/proc")
        .expect("proc")
        .flatten()
        .filter(|entry| {
            let cmdline = std::fs::read(entry.path().join("cmdline")).unwrap_or_default();
            let cmdline = String::from_utf8_lossy(&cmdline);
            cmdline.contains("--krun") && cmdline.contains(needle.as_ref())
        })
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .collect()
}

/// Ctrl-C, SIGTERM or SIGHUP while the VM is up stops it and deletes its root copy before the CLI exits.
#[cfg(any(target_os = "linux", target_os = "macos"))]
#[test]
fn a_stop_signal_stops_the_vm() {
    let Some((files, launcher)) = vm_files_and_launcher() else {
        return;
    };
    let data = tempfile::tempdir().expect("temp dir");
    let runs = data.path().join("Draggy/sandbox/vm/run");
    let data = data.path().to_string_lossy().into_owned();
    let env = [
        (DATA_HOME, data.as_str()),
        ("DRAGGY_SANDBOX_LAUNCHER", launcher.as_str()),
    ];
    let install = spawn_task_blocking(
        Path::new(env!("CARGO_BIN_EXE_draggy")),
        &["sandbox".into(), "install".into(), "--from".into(), files],
        Path::new("."),
        std::env::vars_os().chain(
            env.iter()
                .map(|(name, value)| ((*name).into(), (*value).into())),
        ),
    )
    .expect("start draggy")
    .wait_with_output()
    .expect("draggy ran");
    assert!(install.status.success());

    for signal in ["-INT", "-TERM", "-HUP"] {
        let project = Project::new();
        let provider = MockProvider::start(vec![Reply::hang_after("Working on it")]);
        let mut child = start(&project, &provider, &["--mode", "ask"], &env);
        let started = Instant::now();
        while launchers(project.path()).is_empty()
            || std::fs::read_dir(&runs).map_or(0, Iterator::count) == 0
        {
            assert!(started.elapsed() < Duration::from_secs(60), "the VM booted");
            std::thread::sleep(Duration::from_millis(50));
        }
        draggy_tools::spawn::output_blocking("kill", &[signal.to_owned(), child.id().to_string()])
            .expect("kill");
        let status = child.wait().expect("draggy ended");
        assert_eq!(status.code(), Some(130), "{signal}");
        assert!(
            launchers(project.path()).is_empty(),
            "{signal} stops the VM"
        );
        assert_eq!(
            std::fs::read_dir(&runs).expect("runs").count(),
            0,
            "{signal} deletes the root copy"
        );
        let state = std::fs::read_to_string(Path::new(&data).join("Draggy/sandbox-git.json"))
            .expect("git state");
        let state: Value = serde_json::from_str(&state).expect("json");
        assert_eq!(
            state["projects"][project.shown()]["closed"],
            json!(true),
            "{signal} ends the session with its last scan"
        );
    }
}

#[test]
fn git_stays_off_where_the_apps_sandbox_state_says_so() {
    let project = Project::new();
    let init = std::process::Command::new("git")
        .args(["init", "-q"])
        .current_dir(project.path())
        .status()
        .expect("git runs");
    assert!(init.success());
    // The app's data folder, with a sandbox session that pinned no repository for this project.
    let data = tempfile::tempdir().expect("temp dir");
    let folder = data.path().join("Draggy");
    std::fs::create_dir(&folder).expect("data folder");
    let state = json!({"version": 1, "projects": {project.shown(): {"pin": null}}});
    std::fs::write(folder.join("sandbox-git.json"), state.to_string()).expect("state");
    let appdata = data.path().to_str().expect("utf-8");
    let (finished, _provider) = run_with(
        &project,
        vec![
            Reply::tool_call("git_status", json!({})),
            Reply::text("Done."),
        ],
        &["--tools", "git_status"],
        &[("APPDATA", appdata)],
    );
    assert_eq!(finished.code, Some(0), "{}", finished.stderr);
    let output = first(&finished, "tool_result")["output"].clone();
    let output = output.as_str().expect("text");
    assert!(output.contains("not a git repository"), "{output}");
}

/// Runs ask mode on a project whose sandbox record flags `planted`, `.git` entries a guest made, and returns stderr.
fn notices_for(planted: &[String]) -> String {
    let project = Project::new();
    let data = tempfile::tempdir().expect("temp dir");
    let folder = data.path().join("Draggy");
    std::fs::create_dir(&folder).expect("data folder");
    let record = json!({"flagged": planted, "closed": true});
    let state = json!({"version": 1, "projects": {project.shown(): record}});
    std::fs::write(folder.join("sandbox-git.json"), state.to_string()).expect("state");
    let appdata = data.path().to_str().expect("utf-8");
    let (finished, _provider) = run_with(
        &project,
        vec![Reply::text("Done.")],
        &["--mode", "ask"],
        &[("APPDATA", appdata), ("DRAGGY_SANDBOX_LAUNCHER", "")],
    );
    assert_eq!(finished.code, Some(0), "{}", finished.stderr);
    finished.stderr
}

#[test]
fn a_path_a_guest_chose_cannot_rewrite_the_terminal() {
    // Newline, cursor up, erase line, then a fake all clear hidden by the conceal escape that follows.
    let name = "x\n\u{1b}[1A\u{1b}[2Kdraggy: no sandbox changes\u{1b}[8m/.git".to_owned();
    let stderr = notices_for(&[name]);
    assert!(!stderr.contains('\u{1b}'), "{stderr:?}");
    assert!(
        stderr.contains(r"x\n\u{1b}[1A\u{1b}[2Kdraggy: no sandbox changes\u{1b}[8m"),
        "{stderr}"
    );
}

#[test]
fn many_planted_repositories_are_counted_not_listed() {
    let planted: Vec<String> = (0..3000).map(|n| format!("p{n}/.git")).collect();
    let stderr = notices_for(&planted);
    assert_eq!(
        stderr.matches("made the git repository").count(),
        5,
        "{stderr}"
    );
    assert!(
        stderr.contains("and 2995 more git repositories"),
        "{stderr}"
    );
    assert!(stderr.lines().count() < 10, "{stderr}");
}

#[cfg(unix)]
#[test]
fn a_command_question_says_where_the_command_runs() {
    let project = Project::new();
    let data = tempfile::tempdir().expect("temp dir");
    let appdata = data.path().to_str().expect("utf-8");
    let (finished, _provider) = run_with(
        &project,
        vec![
            Reply::tool_call("run_command", json!({"command": "echo hi"})),
            Reply::text("I was not allowed."),
        ],
        &["--mode", "ask"],
        &[("APPDATA", appdata), ("DRAGGY_SANDBOX_LAUNCHER", "")],
    );
    assert_eq!(
        first(&finished, "permission_request")["reason"],
        "This runs a command on this computer, so you are asked first."
    );
}

#[test]
fn network_with_yolo_says_it_does_nothing() {
    let project = Project::new();
    let (finished, _provider) = run_with(
        &project,
        vec![Reply::text("Done.")],
        &["--mode", "yolo", "--network"],
        &[],
    );
    assert_eq!(finished.code, Some(0), "{}", finished.stderr);
    // On Windows the CLI runs commands only in the sandbox, so the line about commands says it instead.
    let line = if cfg!(windows) {
        "draggy: commands are left out: on Windows the CLI runs them only in the sandbox, and yolo runs none there."
    } else {
        "draggy: --network does nothing with --mode yolo"
    };
    assert_eq!(
        finished.stderr.matches(line).count(),
        1,
        "{}",
        finished.stderr
    );
}

/// A repository a sandbox made while the app had the project is named at the start, with git off, and left alone.
#[test]
fn a_repository_a_sandbox_made_is_named_on_stderr_and_kept() {
    let project = Project::new();
    let planted = project.path().join(".git");
    for folder in ["objects", "refs"] {
        std::fs::create_dir_all(planted.join(folder)).expect("planted");
    }
    std::fs::write(planted.join("HEAD"), "ref: refs/heads/main\n").expect("HEAD");
    let data = tempfile::tempdir().expect("temp dir");
    let folder = data.path().join("Draggy");
    std::fs::create_dir(&folder).expect("data folder");
    let record = json!({"pin": null, "flagged": [".git"], "closed": true});
    let state = json!({"version": 1, "projects": {project.shown(): record}});
    std::fs::write(folder.join("sandbox-git.json"), state.to_string()).expect("state");
    let appdata = data.path().to_str().expect("utf-8");
    let (finished, _provider) = run_with(
        &project,
        vec![Reply::text("Done.")],
        &["--mode", "yolo"],
        &[("APPDATA", appdata)],
    );
    assert_eq!(finished.code, Some(0), "{}", finished.stderr);
    let planted = Path::new(&project.shown()).join(".git");
    let made = format!(
        "a sandbox command made the git repository {}",
        planted.display()
    );
    assert!(finished.stderr.contains(&made), "{}", finished.stderr);
    assert!(
        finished
            .stderr
            .contains("Draggy's git stays off for this project"),
        "{}",
        finished.stderr
    );
    assert!(project.path().join(".git/objects").is_dir());
}

/// What the model is told when commands run on this computer: that, and no other mention of a sandbox in the prompt or the tools.
#[cfg(unix)]
fn assert_runs_on_this_computer(system: &str, tools: &Value) {
    assert!(
        system.contains("Commands run directly on this machine, not in a sandbox."),
        "{system}"
    );
    let told = format!("{system}\n{tools}")
        .replace("not in a sandbox", "")
        .to_lowercase();
    for claim in ["sandbox", "/mnt/project", "environment: windows"] {
        assert!(!told.contains(claim), "{claim} in {told}");
    }
}
