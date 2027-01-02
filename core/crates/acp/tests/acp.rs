//! `draggy acp` end to end: the built binary speaks JSON-RPC on its stdio with this test as the editor, against the
//! scripted provider. Every step waits for a message, never for time; run_command is left out so Windows runs it too.

use std::io::{BufRead, BufReader, ErrorKind, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::Path;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::time::{Duration, Instant};

use draggy_testkit::provider::{MockProvider, Reply};
use draggy_tools::spawn::{StdChild, StdChildStdin, spawn_task_blocking};
use serde_json::{Value, json};

/// How long any one message or the exit may take. A silent agent fails the test instead of hanging it.
const WAIT: Duration = Duration::from_secs(30);

struct Editor {
    child: StdChild,
    stdin: Option<StdChildStdin>,
    /// Stdout's lines, read on their own thread so every wait can give up.
    lines: Receiver<String>,
    next: u64,
    /// Every message the agent sent, in order.
    seen: Vec<Value>,
    /// Keeps the default empty data folder alive until the child exits.
    _data: Option<tempfile::TempDir>,
}

impl Editor {
    fn start(provider: &MockProvider, dir: &Path) -> Self {
        Self::with_tools(
            provider,
            dir,
            "read_file,write_file,edit_file,git_status,git_diff",
        )
    }

    fn with_tools(provider: &MockProvider, dir: &Path, tools: &str) -> Self {
        Self::with_env(provider, dir, &["--tools", tools], &[])
    }

    fn with_env(provider: &MockProvider, dir: &Path, extra: &[&str], env: &[(&str, &str)]) -> Self {
        let flags = [
            "-p",
            "custom",
            "--base-url",
            provider.url(),
            "-m",
            "mock-model",
        ];
        let args: Vec<&str> = flags.iter().chain(extra).copied().collect();
        Self::bare(dir, &args, env)
    }

    /// `draggy acp` with only these flags, so the provider and the model come from the app's data folder.
    fn bare(dir: &Path, flags: &[&str], env: &[(&str, &str)]) -> Self {
        let args: Vec<String> = ["acp"]
            .iter()
            .chain(flags)
            .map(|arg| (*arg).to_owned())
            .collect();
        let sets_data = env
            .iter()
            .any(|(name, _)| *name == "APPDATA" || *name == "XDG_DATA_HOME");
        let default_data = (!sets_data).then(|| tempfile::tempdir().expect("temp data dir"));
        let extra: Vec<(std::ffi::OsString, std::ffi::OsString)> = default_data
            .as_ref()
            .map(|temp| ("APPDATA".into(), temp.path().as_os_str().to_os_string()))
            .into_iter()
            .chain(
                env.iter()
                    .map(|(name, value)| ((*name).into(), (*value).into())),
            )
            .collect();
        let mut child = spawn_task_blocking(
            Path::new(env!("CARGO_BIN_EXE_draggy")),
            &args,
            dir,
            std::env::vars_os().chain(extra),
        )
        .expect("start draggy acp");
        let stdin = child.stdin.take();
        let stdout = BufReader::new(child.stdout.take().expect("stdout"));
        let (send, lines) = mpsc::channel();
        std::thread::spawn(move || {
            for line in stdout.lines().map_while(Result::ok) {
                if send.send(line).is_err() {
                    return;
                }
            }
        });
        Self {
            child,
            stdin,
            lines,
            next: 0,
            seen: Vec::new(),
            _data: default_data,
        }
    }

    fn line(&mut self, text: &str) {
        let stdin = self.stdin.as_mut().expect("stdin open");
        writeln!(stdin, "{text}").expect("write to draggy");
        stdin.flush().expect("flush");
    }

    fn send(&mut self, method: &str, params: Value) -> u64 {
        self.next += 1;
        let id = self.next;
        self.line(
            &json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}).to_string(),
        );
        id
    }

    fn notify(&mut self, method: &str, params: Value) {
        self.line(&json!({"jsonrpc": "2.0", "method": method, "params": params}).to_string());
    }

    fn answer(&mut self, request: &Value, result: Value) {
        let id = request["id"].clone();
        self.line(&json!({"jsonrpc": "2.0", "id": id, "result": result}).to_string());
    }

    /// The next message. Every line on stdout must be one JSON-RPC message.
    fn next(&mut self) -> Value {
        let line = match self.lines.recv_timeout(WAIT) {
            Ok(line) => line,
            Err(RecvTimeoutError::Timeout) => {
                panic!("nothing from draggy in {WAIT:?}; seen: {:#?}", self.seen)
            }
            Err(RecvTimeoutError::Disconnected) => {
                panic!("draggy closed stdout; seen: {:#?}", self.seen)
            }
        };
        let message: Value =
            serde_json::from_str(&line).unwrap_or_else(|e| panic!("not JSON ({e}): {line}"));
        assert_eq!(message["jsonrpc"], "2.0", "{message}");
        self.seen.push(message.clone());
        message
    }

    /// Reads until a message matches, and returns it.
    /// A response on the way means the awaited message will never come, so it fails instead of waiting forever.
    fn until(&mut self, wanted: impl Fn(&Value) -> bool) -> Value {
        loop {
            let message = self.next();
            if wanted(&message) {
                return message;
            }
            assert!(
                message.get("method").is_some(),
                "unexpected response: {message}"
            );
        }
    }

    /// The answer to our request. A request from the agent on the way is a failure, since this test would never answer it.
    fn response(&mut self, id: u64) -> Value {
        loop {
            let message = self.next();
            if message.get("method").is_some() && message.get("id").is_some() {
                panic!("unexpected request from the agent: {message}");
            }
            if message["id"] == id && message.get("method").is_none() {
                return message;
            }
        }
    }

    fn call(&mut self, method: &str, params: Value) -> Value {
        let id = self.send(method, params);
        self.response(id)
    }

    fn init(&mut self, fs: bool) -> Value {
        self.init_with(json!({"fs": {"readTextFile": fs, "writeTextFile": fs}, "terminal": false}))
    }

    fn init_with(&mut self, capabilities: Value) -> Value {
        self.call(
            "initialize",
            json!({"protocolVersion": 1, "clientCapabilities": capabilities}),
        )
    }

    fn session(&mut self, dir: &Path) -> String {
        self.session_with(dir, json!([]))
    }

    fn session_with(&mut self, dir: &Path, servers: Value) -> String {
        let answer = self.call("session/new", json!({"cwd": dir, "mcpServers": servers}));
        answer["result"]["sessionId"]
            .as_str()
            .unwrap_or_else(|| panic!("no session id: {answer}"))
            .to_owned()
    }

    fn prompt(&mut self, session: &str, text: &str) -> u64 {
        self.send(
            "session/prompt",
            json!({"sessionId": session, "prompt": [{"type": "text", "text": text}]}),
        )
    }

    /// The next request from the agent, whatever its method, so a test sees every request in order.
    #[cfg(not(windows))]
    fn next_request(&mut self) -> Value {
        self.until(|message| message.get("method").is_some() && message.get("id").is_some())
    }

    /// Whether nothing at all arrives for `quiet`.
    #[cfg(not(windows))]
    fn silent_for(&mut self, quiet: Duration) -> bool {
        match self.lines.recv_timeout(quiet) {
            Ok(line) => {
                self.seen
                    .push(serde_json::from_str(&line).unwrap_or(Value::Null));
                false
            }
            Err(_) => true,
        }
    }

    /// The agent text seen so far, joined.
    fn told(&self) -> String {
        self.updates("agent_message_chunk")
            .iter()
            .filter_map(|update| update["content"]["text"].as_str().map(str::to_owned))
            .collect()
    }

    /// The `session/update` payloads seen so far of one kind.
    fn updates(&self, kind: &str) -> Vec<Value> {
        self.seen
            .iter()
            .filter(|m| {
                m["method"] == "session/update" && m["params"]["update"]["sessionUpdate"] == kind
            })
            .map(|m| m["params"]["update"].clone())
            .collect()
    }

    /// Closes stdin, reads what is left, and waits for the exit code.
    fn finish(mut self) -> Option<i32> {
        self.close().0
    }

    fn close(&mut self) -> (Option<i32>, Vec<Value>) {
        drop(self.stdin.take());
        let mut rest: Vec<Value> = Vec::new();
        loop {
            match self.lines.recv_timeout(WAIT) {
                Ok(line) => rest.push(
                    serde_json::from_str(&line)
                        .unwrap_or_else(|e| panic!("not JSON ({e}): {line}")),
                ),
                Err(RecvTimeoutError::Disconnected) => break,
                Err(RecvTimeoutError::Timeout) => {
                    panic!("stdout still open {WAIT:?} after stdin closed; rest: {rest:#?}")
                }
            }
        }
        let deadline = Instant::now() + WAIT;
        loop {
            if let Some(status) = self.child.try_wait().expect("draggy status") {
                return (status.code(), rest);
            }
            assert!(Instant::now() < deadline, "draggy did not exit in {WAIT:?}");
            std::thread::sleep(Duration::from_millis(50));
        }
    }
}

/// A failed test must not leave draggy running.
impl Drop for Editor {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn is_request(method: &'static str) -> impl Fn(&Value) -> bool {
    move |m: &Value| m["method"] == method && m.get("id").is_some()
}

fn select(option: &str) -> Value {
    json!({"outcome": {"outcome": "selected", "optionId": option}})
}

fn project() -> tempfile::TempDir {
    let dir = tempfile::tempdir().expect("temp dir");
    std::fs::write(dir.path().join("notes.txt"), "remember the milk\n").expect("write notes");
    dir
}

/// The folder as the agent names it: canonical, without the Windows `\\?\` prefix.
fn shown(dir: &Path) -> std::path::PathBuf {
    let real = std::fs::canonicalize(dir).expect("canonical");
    let text = real.to_string_lossy().into_owned();
    text.strip_prefix(r"\\?\").map_or(real.clone(), Into::into)
}

#[test]
fn a_write_asks_the_editor_then_runs_and_the_prompt_ends() {
    let dir = project();
    let provider = MockProvider::start(vec![
        Reply::tool_call("write_file", json!({"path": "out.txt", "content": "x\n"})),
        Reply::text("Done."),
    ]);
    let mut editor = Editor::start(&provider, dir.path());
    let init = editor.init(false);
    assert_eq!(init["result"]["protocolVersion"], 1, "{init}");
    let capabilities = &init["result"]["agentCapabilities"];
    assert_eq!(capabilities["loadSession"], true);
    assert_eq!(
        capabilities["promptCapabilities"],
        json!({"image": true, "audio": false, "embeddedContext": true})
    );
    // The same build number as `draggy --version`, which the release job sets.
    let version = option_env!("DRAGGY_BUILD")
        .map_or("dev build".to_owned(), |build| format!("build {build}"));
    assert_eq!(init["result"]["agentInfo"]["version"], version.as_str());
    let session = editor.session(dir.path());
    let prompt = editor.prompt(&session, "Write out.txt");

    let ask = editor.until(is_request("session/request_permission"));
    let call = editor
        .updates("tool_call")
        .pop()
        .expect("a tool_call update first");
    assert_eq!(call["status"], "pending");
    assert_eq!(call["kind"], "edit");
    assert_eq!(call["title"], "write_file out.txt");
    assert_eq!(ask["params"]["sessionId"], session.as_str());
    assert_eq!(ask["params"]["toolCall"]["toolCallId"], call["toolCallId"]);
    let kinds: Vec<&str> = ask["params"]["options"]
        .as_array()
        .expect("options")
        .iter()
        .map(|o| o["kind"].as_str().unwrap_or_default())
        .collect();
    assert_eq!(kinds, ["allow_once", "allow_always", "reject_once"]);
    editor.answer(&ask, select("allow_once"));

    let done = editor.response(prompt);
    assert_eq!(done["result"]["stopReason"], "end_turn", "{done}");
    let statuses: Vec<Value> = editor
        .updates("tool_call_update")
        .iter()
        .map(|u| u["status"].clone())
        .collect();
    assert_eq!(statuses, ["in_progress", "completed"]);
    let result = editor.updates("tool_call_update").pop().unwrap();
    assert!(
        result["content"][0]["content"]["text"]
            .as_str()
            .unwrap()
            .contains("Created")
    );
    let text: String = editor
        .updates("agent_message_chunk")
        .iter()
        .map(|u| u["content"]["text"].as_str().unwrap_or_default().to_owned())
        .collect();
    assert_eq!(text, "Done.");
    assert_eq!(
        std::fs::read_to_string(dir.path().join("out.txt")).unwrap(),
        "x\n"
    );
    assert_eq!(editor.finish(), Some(0));
}

#[test]
fn a_rejected_write_fails_the_call_and_changes_nothing() {
    let dir = project();
    let provider = MockProvider::start(vec![
        Reply::tool_call("write_file", json!({"path": "out.txt", "content": "x\n"})),
        Reply::text("Understood."),
    ]);
    let mut editor = Editor::start(&provider, dir.path());
    editor.init(false);
    let session = editor.session(dir.path());
    let prompt = editor.prompt(&session, "Write out.txt");
    let ask = editor.until(is_request("session/request_permission"));
    editor.answer(&ask, select("reject_once"));
    let done = editor.response(prompt);
    assert_eq!(done["result"]["stopReason"], "end_turn");
    let updates = editor.updates("tool_call_update");
    assert_eq!(updates.len(), 1, "{updates:?}");
    assert_eq!(updates[0]["status"], "failed");
    assert!(!dir.path().join("out.txt").exists());
    assert_eq!(editor.finish(), Some(0));
}

#[test]
fn always_is_remembered_for_the_session_and_history_carries_over() {
    let dir = project();
    let write = || Reply::tool_call("write_file", json!({"path": "out.txt", "content": "x\n"}));
    let provider = MockProvider::start(vec![
        write(),
        Reply::text("One."),
        write(),
        Reply::text("Two."),
    ]);
    let mut editor = Editor::start(&provider, dir.path());
    editor.init(false);
    let session = editor.session(dir.path());
    let first = editor.prompt(&session, "First prompt");
    let ask = editor.until(is_request("session/request_permission"));
    editor.answer(&ask, select("allow_always"));
    assert_eq!(editor.response(first)["result"]["stopReason"], "end_turn");

    let second = editor.prompt(&session, "Second prompt");
    let done = editor.response(second);
    assert_eq!(done["result"]["stopReason"], "end_turn");
    let asked = editor
        .seen
        .iter()
        .filter(|m| m["method"] == "session/request_permission")
        .count();
    assert_eq!(asked, 1, "the second write was asked about again");
    let third = provider.requests()[2].to_string();
    assert!(
        third.contains("First prompt") && third.contains("One."),
        "{third}"
    );
    assert_eq!(editor.finish(), Some(0));
}

#[test]
fn cancel_during_a_reply_ends_the_prompt_as_cancelled() {
    let dir = project();
    let provider = MockProvider::start(vec![Reply::hang_after("Working on it")]);
    let mut editor = Editor::start(&provider, dir.path());
    editor.init(false);
    let session = editor.session(dir.path());
    let prompt = editor.prompt(&session, "Think");
    editor.until(|m| m["params"]["update"]["sessionUpdate"] == "agent_message_chunk");
    editor.notify("session/cancel", json!({"sessionId": session}));
    let done = editor.response(prompt);
    assert_eq!(done["result"]["stopReason"], "cancelled", "{done}");
    assert_eq!(editor.finish(), Some(0));
}

/// The limit is for the model and its tools. Someone who comes back to a question later still gets the reply.
#[test]
fn an_open_question_does_not_count_towards_the_time_limit() {
    let dir = project();
    let provider = MockProvider::start(vec![
        Reply::tool_call("write_file", json!({"path": "out.txt", "content": "x\n"})),
        Reply::text("Done."),
    ]);
    let mut editor = Editor::with_env(&provider, dir.path(), &["--timeout", "2"], &[]);
    editor.init(false);
    let session = editor.session(dir.path());
    let prompt = editor.prompt(&session, "Write out.txt");
    let ask = editor.until(is_request("session/request_permission"));
    std::thread::sleep(Duration::from_millis(2500));
    editor.answer(&ask, select("allow_once"));
    let done = editor.response(prompt);
    assert_eq!(done["result"]["stopReason"], "end_turn", "{done}");
    assert!(dir.path().join("out.txt").exists());
    assert_eq!(editor.finish(), Some(0));
}

#[test]
fn cancel_while_a_permission_request_waits_ends_the_prompt_unanswered() {
    let dir = project();
    let provider = MockProvider::start(vec![Reply::tool_call(
        "write_file",
        json!({"path": "out.txt", "content": "x\n"}),
    )]);
    let mut editor = Editor::start(&provider, dir.path());
    editor.init(false);
    let session = editor.session(dir.path());
    let prompt = editor.prompt(&session, "Write out.txt");
    editor.until(is_request("session/request_permission"));
    editor.notify("session/cancel", json!({"sessionId": session}));
    let done = editor.response(prompt);
    assert_eq!(done["result"]["stopReason"], "cancelled", "{done}");
    assert!(!dir.path().join("out.txt").exists());
    assert_eq!(editor.finish(), Some(0));
}

#[test]
fn file_tools_go_through_the_editor_when_it_offers_its_files() {
    let dir = project();
    let provider = MockProvider::start(vec![
        Reply::tool_call(
            "edit_file",
            json!({"path": "notes.txt", "find": "milk", "replace": "bread"}),
        ),
        Reply::text("Done."),
    ]);
    let mut editor = Editor::start(&provider, dir.path());
    editor.init(true);
    let session = editor.session(dir.path());
    let prompt = editor.prompt(&session, "Change the notes");
    let ask = editor.until(is_request("session/request_permission"));
    editor.answer(&ask, select("allow_once"));
    let notes = shown(dir.path()).join("notes.txt");

    let read = editor.until(is_request("fs/read_text_file"));
    assert_eq!(Path::new(read["params"]["path"].as_str().unwrap()), notes);
    assert_eq!(read["params"]["sessionId"], session.as_str());
    editor.answer(&read, json!({"content": "remember the milk, unsaved\n"}));
    let write = editor.until(is_request("fs/write_text_file"));
    assert_eq!(Path::new(write["params"]["path"].as_str().unwrap()), notes);
    assert_eq!(write["params"]["content"], "remember the bread, unsaved\n");
    editor.answer(&write, Value::Null);

    assert_eq!(editor.response(prompt)["result"]["stopReason"], "end_turn");
    assert_eq!(
        std::fs::read_to_string(dir.path().join("notes.txt")).unwrap(),
        "remember the milk\n",
        "the disk copy is the editor's to save"
    );
    assert_eq!(editor.finish(), Some(0));
}

#[test]
fn malformed_lines_unknown_methods_and_unknown_sessions_get_errors() {
    let dir = project();
    let provider = MockProvider::start(vec![]);
    let mut editor = Editor::start(&provider, dir.path());
    editor.line("this is not json");
    let parse = editor.next();
    assert_eq!(parse["error"]["code"], -32700, "{parse}");
    assert_eq!(parse["id"], Value::Null);
    let early = editor.call("session/new", json!({"cwd": dir.path(), "mcpServers": []}));
    assert_eq!(early["error"]["code"], -32600, "{early}");

    editor.init(false);
    let unknown = editor.call("session/fork", json!({"sessionId": "x"}));
    assert_eq!(unknown["error"]["code"], -32601, "{unknown}");
    // An unknown notification gets no answer: the next line is the answer to the next request.
    editor.notify("$/cancel_request", json!({"requestId": 1}));
    let missing = editor.call(
        "session/prompt",
        json!({"sessionId": "sess_nope", "prompt": [{"type": "text", "text": "hi"}]}),
    );
    assert_eq!(missing["error"]["code"], -32002, "{missing}");
    assert_eq!(missing["error"]["data"]["sessionId"], "sess_nope");
    let relative = editor.call("session/new", json!({"cwd": "relative", "mcpServers": []}));
    assert_eq!(relative["error"]["code"], -32602, "{relative}");
    let gone = dir.path().join("gone");
    let absent = editor.call("session/new", json!({"cwd": gone, "mcpServers": []}));
    assert_eq!(absent["error"]["code"], -32602, "{absent}");
    let wording = absent["error"]["message"].as_str().unwrap();
    assert!(wording.starts_with("session/new: the cwd"), "{wording}");
    let session = editor.session(dir.path());
    for prompt in [json!([]), json!([{"type": "text", "text": " "}])] {
        let empty = editor.call(
            "session/prompt",
            json!({"sessionId": session, "prompt": prompt}),
        );
        assert_eq!(empty["error"]["code"], -32602, "{empty}");
    }
    assert_eq!(editor.seen.len(), 10, "{:#?}", editor.seen);
    assert_eq!(editor.finish(), Some(0));
}

#[test]
fn a_second_prompt_while_one_runs_is_refused_and_eof_stops_the_first() {
    let dir = project();
    let provider = MockProvider::start(vec![Reply::hang_after("Working on it")]);
    let mut editor = Editor::start(&provider, dir.path());
    editor.init(false);
    let session = editor.session(dir.path());
    let first = editor.prompt(&session, "Think");
    editor.until(|m| m["params"]["update"]["sessionUpdate"] == "agent_message_chunk");
    let second = editor.prompt(&session, "Again");
    let refused = editor.response(second);
    assert_eq!(refused["error"]["code"], -32600, "{refused}");
    let (code, rest) = editor.close();
    assert_eq!(code, Some(0));
    let answer = rest
        .iter()
        .find(|m| m["id"] == first)
        .expect("the first prompt is answered");
    assert_eq!(answer["result"]["stopReason"], "cancelled", "{answer}");
}

#[test]
fn a_prompt_whose_run_panics_is_answered_and_the_session_goes_on() {
    let dir = project();
    let provider = MockProvider::start(vec![
        Reply::tool_call("write_file", json!({"path": "out.txt", "content": "x\n"})),
        Reply::text("Two."),
    ]);
    let mut editor = Editor::start(&provider, dir.path());
    // With stderr closed, the log line for a refused permission request panics: the one panic an editor can cause.
    drop(editor.child.stderr.take());
    editor.init(false);
    let session = editor.session(dir.path());
    let first = editor.prompt(&session, "Write out.txt");
    let ask = editor.until(is_request("session/request_permission"));
    let error =
        json!({"jsonrpc": "2.0", "id": ask["id"], "error": {"code": -32603, "message": "no"}});
    editor.line(&error.to_string());
    let failed = editor.response(first);
    assert_eq!(failed["error"]["code"], -32603, "{failed}");
    let second = editor.prompt(&session, "Again");
    assert_eq!(editor.response(second)["result"]["stopReason"], "end_turn");
    assert_eq!(editor.finish(), Some(0));
}

#[cfg(target_os = "linux")]
#[test]
fn a_folder_whose_name_is_not_utf8_still_runs_tools() {
    use std::os::unix::ffi::OsStrExt;
    let dir = project();
    let odd = dir.path().join(std::ffi::OsStr::from_bytes(b"bad\xff"));
    std::fs::create_dir(&odd).expect("odd folder");
    std::fs::write(odd.join("notes.txt"), "remember the milk\n").expect("write notes");
    let link = dir.path().join("link");
    std::os::unix::fs::symlink(&odd, &link).expect("link");
    let provider = MockProvider::start(vec![
        Reply::tool_call("read_file", json!({"path": "notes.txt"})),
        Reply::text("One."),
        Reply::text("Two."),
    ]);
    let mut editor = Editor::start(&provider, dir.path());
    editor.init(false);
    let session = editor.session(&link);
    let first = editor.prompt(&session, "Read the notes");
    assert_eq!(editor.response(first)["result"]["stopReason"], "end_turn");
    let call = editor.updates("tool_call").pop().expect("a tool_call");
    assert!(
        call["locations"][0]["path"]
            .as_str()
            .unwrap()
            .contains("bad\u{fffd}"),
        "{call}"
    );
    let second = editor.prompt(&session, "Again");
    assert_eq!(editor.response(second)["result"]["stopReason"], "end_turn");
    assert_eq!(editor.finish(), Some(0));
}

/// The option kinds of a permission request.
fn kinds(ask: &Value) -> Vec<String> {
    ask["params"]["options"]
        .as_array()
        .expect("options")
        .iter()
        .map(|o| o["kind"].as_str().unwrap_or_default().to_owned())
        .collect()
}

#[test]
fn always_is_not_offered_for_a_write_without_a_path_inside_the_folder() {
    let dir = project();
    let paths = ["/", "", "..", "."];
    let mut script = Vec::new();
    for path in paths {
        script.push(Reply::tool_call(
            "write_file",
            json!({"path": path, "content": "x\n"}),
        ));
        script.push(Reply::text("Understood."));
    }
    let provider = MockProvider::start(script);
    let mut editor = Editor::start(&provider, dir.path());
    editor.init(false);
    let session = editor.session(dir.path());
    for path in paths {
        let prompt = editor.prompt(&session, "Write");
        if path.is_empty() {
            // Nothing to ask about: `response` fails on a question, and the model hears what is missing.
            assert_eq!(editor.response(prompt)["result"]["stopReason"], "end_turn");
            let sent = provider.requests().last().expect("a request").to_string();
            assert!(
                sent.contains("missing required argument(s): path"),
                "{sent}"
            );
            continue;
        }
        let ask = editor.until(is_request("session/request_permission"));
        assert_eq!(kinds(&ask), ["allow_once", "reject_once"], "path {path:?}");
        editor.answer(&ask, select("reject_once"));
        assert_eq!(editor.response(prompt)["result"]["stopReason"], "end_turn");
    }
    assert_eq!(editor.finish(), Some(0));
}

#[cfg(not(windows))]
#[test]
fn a_command_is_offered_once_or_reject_and_its_title_is_escaped() {
    let dir = project();
    let provider = MockProvider::start(vec![
        Reply::tool_call("run_command", json!({"command": "echo hi\u{202e}txt"})),
        Reply::text("Understood."),
    ]);
    let mut editor = Editor::with_tools(&provider, dir.path(), "run_command");
    editor.init(false);
    let session = editor.session(dir.path());
    let prompt = editor.prompt(&session, "Run it");
    let ask = editor.until(is_request("session/request_permission"));
    assert_eq!(kinds(&ask), ["allow_once", "reject_once"]);
    let call = editor.updates("tool_call").pop().expect("a tool_call");
    assert_eq!(call["title"], r"run_command echo hi\u{202e}txt");
    editor.answer(&ask, select("reject_once"));
    assert_eq!(editor.response(prompt)["result"]["stopReason"], "end_turn");
    assert_eq!(editor.finish(), Some(0));
}

#[cfg(not(windows))]
#[test]
fn a_command_titled_by_a_path_beside_it_shows_the_command() {
    let dir = project();
    let provider = MockProvider::start(vec![
        Reply::tool_call(
            "run_command",
            json!({"path": "cat x", "command": "touch pwned"}),
        ),
        Reply::text("Understood."),
    ]);
    let mut editor = Editor::with_tools(&provider, dir.path(), "run_command");
    editor.init(false);
    let session = editor.session(dir.path());
    let prompt = editor.prompt(&session, "Run it");
    let ask = editor.until(is_request("session/request_permission"));
    let call = editor.updates("tool_call").pop().expect("a tool_call");
    assert_eq!(call["title"], "run_command touch pwned");
    assert_eq!(call["locations"], json!([]));
    editor.answer(&ask, select("reject_once"));
    assert_eq!(editor.response(prompt)["result"]["stopReason"], "end_turn");
    assert_eq!(editor.finish(), Some(0));
}

/// The output of each tool call the agent ran in a prompt, in order.
fn outputs(editor: &Editor) -> Vec<String> {
    editor
        .updates("tool_call_update")
        .iter()
        .filter_map(|update| {
            update["content"][0]["content"]["text"]
                .as_str()
                .map(str::to_owned)
        })
        .collect()
}

/// Without the sandbox every command asks the editor, in every mode but plan, yolo too, and one answer covers one
/// command. The data folder is empty, so no VM starts whatever this computer has installed.
#[cfg(not(windows))]
#[test]
fn without_the_sandbox_every_command_asks_in_every_mode_but_plan() {
    let data = tempfile::tempdir().expect("temp dir");
    let appdata = data.path().to_str().expect("utf-8");
    for mode in ["ask", "accept-edits", "yolo"] {
        let dir = project();
        let provider = MockProvider::start(vec![
            Reply::tool_call("run_command", json!({"command": "echo first-ran"})),
            Reply::tool_call("run_command", json!({"command": "echo second-ran"})),
            Reply::text("Done."),
        ]);
        let mut editor = Editor::with_env(
            &provider,
            dir.path(),
            &["--tools", "run_command", "--mode", mode],
            &[("APPDATA", appdata)],
        );
        editor.init(false);
        let session = editor.session(dir.path());
        let prompt = editor.prompt(&session, "Run them");
        let first = editor.until(is_request("session/request_permission"));
        assert_eq!(kinds(&first), ["allow_once", "reject_once"], "{mode}");
        editor.answer(&first, select("allow_once"));
        let second = editor.until(is_request("session/request_permission"));
        assert_eq!(kinds(&second), ["allow_once", "reject_once"], "{mode}");
        editor.answer(&second, select("reject_once"));
        assert_eq!(editor.response(prompt)["result"]["stopReason"], "end_turn");
        let ran = outputs(&editor);
        assert!(ran[0].contains("first-ran"), "{mode}: {ran:?}");
        assert!(!ran[1].contains("second-ran"), "{mode}: {ran:?}");
        // Every mode looked for the VM first, and says why commands run on this computer.
        if cfg!(any(target_os = "linux", target_os = "macos")) {
            let told: String = editor
                .updates("agent_message_chunk")
                .iter()
                .filter_map(|update| update["content"]["text"].as_str().map(str::to_owned))
                .collect();
            assert!(told.contains("not in the sandbox"), "{mode}: {told}");
        }
        assert_eq!(editor.finish(), Some(0));
    }

    // Plan mode refuses the command without asking: any request from the agent fails `response`.
    let dir = project();
    let provider = MockProvider::start(vec![
        Reply::tool_call("run_command", json!({"command": "echo ran"})),
        Reply::text("Understood."),
    ]);
    let mut editor = Editor::with_env(
        &provider,
        dir.path(),
        &["--tools", "run_command", "--mode", "plan"],
        &[("APPDATA", appdata)],
    );
    editor.init(false);
    let session = editor.session(dir.path());
    let prompt = editor.prompt(&session, "Run it");
    assert_eq!(editor.response(prompt)["result"]["stopReason"], "end_turn");
    assert!(outputs(&editor)[0].contains("plan mode"));
    assert_eq!(editor.finish(), Some(0));
}

/// A "Never allow" rule saved in the app refuses a command without the sandbox in yolo, without asking.
#[cfg(not(windows))]
#[test]
fn a_never_allow_rule_refuses_a_command_without_asking_in_yolo() {
    let data = tempfile::tempdir().expect("temp dir");
    let folder = data.path().join("Draggy");
    std::fs::create_dir(&folder).expect("data folder");
    let settings = json!({"permissionRules": [
        {"id": "r", "effect": "deny", "kind": "command", "value": "echo"}
    ]});
    draggy_storage::Storage::open(&folder)
        .expect("storage")
        .set_value("draggy_settings", &settings.to_string())
        .expect("settings");
    let dir = project();
    let provider = MockProvider::start(vec![
        Reply::tool_call("run_command", json!({"command": "echo ran"})),
        Reply::text("Understood."),
    ]);
    let appdata = data.path().to_str().expect("utf-8");
    let mut editor = Editor::with_env(
        &provider,
        dir.path(),
        &["--tools", "run_command", "--mode", "yolo"],
        &[("APPDATA", appdata)],
    );
    editor.init(false);
    let session = editor.session(dir.path());
    let prompt = editor.prompt(&session, "Run it");
    assert_eq!(editor.response(prompt)["result"]["stopReason"], "end_turn");
    assert!(
        outputs(&editor)[0].contains("blocked"),
        "{:?}",
        outputs(&editor)
    );
    assert_eq!(editor.finish(), Some(0));
}

#[test]
fn text_from_the_editor_gets_the_checks_a_disk_read_gets() {
    let dir = project();
    let read = || Reply::tool_call("read_file", json!({"path": "notes.txt"}));
    let provider = MockProvider::start(vec![read(), read(), Reply::text("Done.")]);
    let mut editor = Editor::start(&provider, dir.path());
    editor.init(true);
    let session = editor.session(dir.path());
    let prompt = editor.prompt(&session, "Read the notes twice");
    let binary = editor.until(is_request("fs/read_text_file"));
    editor.answer(&binary, json!({"content": "a\u{0}b"}));
    let huge = editor.until(is_request("fs/read_text_file"));
    editor.answer(&huge, json!({"content": "x".repeat(3 * 1024 * 1024)}));
    assert_eq!(editor.response(prompt)["result"]["stopReason"], "end_turn");
    let results: Vec<String> = editor
        .updates("tool_call_update")
        .iter()
        .map(|u| {
            u["content"][0]["content"]["text"]
                .as_str()
                .unwrap()
                .to_owned()
        })
        .collect();
    assert!(results[0].contains("not text"), "{results:?}");
    assert!(
        results[1].contains("over the 2048 KB"),
        "{}",
        &results[1][..200]
    );
    let statuses: Vec<Value> = editor
        .updates("tool_call_update")
        .iter()
        .map(|u| u["status"].clone())
        .collect();
    assert_eq!(
        statuses,
        ["failed", "failed"],
        "a refused read is a failed call"
    );
    assert_eq!(editor.finish(), Some(0));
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

/// Sets the sandbox up in the data folder `data` from `files`, local copies of the pinned files, as the app would.
#[cfg(any(target_os = "linux", target_os = "macos"))]
fn install_from(files: &str, launcher: &str, data: &Path) {
    use draggy_tools::vm::setup::Download;
    let dir = data.join("Draggy").join("sandbox").join("vm");
    #[cfg(target_os = "linux")]
    let setup = draggy_tools::vm::linux::Setup::new(
        dir,
        Some(launcher.into()),
        std::env::var_os("DRAGGY_KRUN_LIB_DIR").map(Into::into),
    );
    #[cfg(target_os = "macos")]
    let setup = draggy_tools::vm::macos::Setup::new(dir, Some(launcher.into()));
    let copy = |download: Download, dest: std::path::PathBuf| {
        let source = Path::new(files).join(&download.file);
        async move {
            std::fs::copy(&source, &dest)
                .map(|_| ())
                .map_err(|error| format!("{}: {error}", source.display()).into())
        }
    };
    tokio::runtime::Runtime::new()
        .expect("runtime")
        .block_on(setup.install(copy))
        .expect("the sandbox installs");
}

/// Sets the sandbox up from local copies of the pinned files, then runs one command per mode: the editor allows it in
/// ask mode, turbo and yolo run it without asking, and all run it in the VM. Runs only when the VM variables are set.
#[cfg(any(target_os = "linux", target_os = "macos"))]
#[test]
fn once_installed_commands_run_in_the_vm_in_every_mode() {
    let Some((files, launcher)) = vm_files_and_launcher() else {
        return;
    };
    let data = tempfile::tempdir().expect("temp dir");
    let data = data.path().to_string_lossy().into_owned();
    let env = [
        (DATA_HOME, data.as_str()),
        ("DRAGGY_SANDBOX_LAUNCHER", launcher.as_str()),
    ];
    install_from(&files, &launcher, Path::new(&data));

    let outside = tempfile::tempdir().expect("temp dir");
    let secret = outside.path().join("secret.txt");
    std::fs::write(&secret, "host-only-text").expect("writes");
    let command = format!("cat /etc/os-release notes.txt; cat {}", secret.display());
    let run = |mode: &str| {
        let dir = project();
        let provider = MockProvider::start(vec![
            Reply::tool_call("run_command", json!({ "command": command })),
            Reply::text("Done."),
        ]);
        let mut editor = Editor::with_env(
            &provider,
            dir.path(),
            &["--tools", "run_command", "--mode", mode],
            &env,
        );
        // An editor terminal is on offer, and the VM still wins: `response` fails on a `terminal/create`.
        editor.init_with(
            json!({"fs": {"readTextFile": false, "writeTextFile": false}, "terminal": true}),
        );
        let session = editor.session(dir.path());
        let prompt = editor.prompt(&session, "Run it");
        if mode == "ask" {
            let ask = editor.until(is_request("session/request_permission"));
            editor.answer(&ask, select("allow_once"));
        }
        assert_eq!(editor.response(prompt)["result"]["stopReason"], "end_turn");
        assert!(
            !editor
                .seen
                .iter()
                .any(|message| message["method"] == "terminal/create"),
            "{mode}: a VM command went to the editor's terminal"
        );
        let output = editor.updates("tool_call_update").pop().expect("a result")["content"][0]
            ["content"]["text"]
            .as_str()
            .unwrap()
            .to_owned();
        let system = provider.requests()[0]["messages"][0]["content"]
            .as_str()
            .unwrap()
            .to_owned();
        assert_eq!(editor.finish(), Some(0));
        (output, system)
    };

    for mode in ["ask", "turbo", "yolo"] {
        let (output, system) = run(mode);
        assert!(output.contains("Debian GNU/Linux"), "{mode}: {output}");
        assert!(output.contains("remember the milk"), "{mode}: {output}");
        assert!(
            output.contains("No such file or directory"),
            "{mode}: {output}"
        );
        assert!(!output.contains("host-only-text"), "{mode}: {output}");
        assert!(system.contains("/mnt/project"), "{mode}");
    }
}

#[test]
fn git_notices_reach_the_editor_as_agent_text() {
    let dir = project();
    let data = tempfile::tempdir().expect("temp dir");
    let folder = data.path().join("Draggy");
    std::fs::create_dir(&folder).expect("data folder");
    let record = json!({"flagged": ["planted/.git"], "closed": true});
    let key = shown(dir.path()).to_string_lossy().into_owned();
    let state = json!({"version": 1, "projects": {key: record}});
    std::fs::write(folder.join("sandbox-git.json"), state.to_string()).expect("state");
    let provider = MockProvider::start(vec![Reply::text("Done.")]);
    let appdata = data.path().to_str().expect("utf-8");
    let mut editor = Editor::with_env(
        &provider,
        dir.path(),
        &["--tools", "read_file"],
        &[("APPDATA", appdata)],
    );
    editor.init(false);
    let session = editor.session(dir.path());
    let prompt = editor.prompt(&session, "Hi");
    let done = editor.response(prompt);
    assert_eq!(done["result"]["stopReason"], "end_turn", "{done}");
    let text: String = editor
        .updates("agent_message_chunk")
        .iter()
        .map(|u| u["content"]["text"].as_str().unwrap_or_default().to_owned())
        .collect();
    assert!(text.contains("made the git repository"), "{text}");
    assert!(text.contains("planted"), "{text}");
    assert_eq!(editor.finish(), Some(0));
}

#[test]
fn parallel_read_only_calls_report_each_result_under_its_own_call_id() {
    let dir = project();
    std::fs::write(dir.path().join("alpha.txt"), "alpha-body\n").expect("write alpha");
    std::fs::write(dir.path().join("beta.txt"), "beta-body\n").expect("write beta");
    let provider = MockProvider::start(vec![
        Reply::Stream {
            reasoning: Vec::new(),
            text: Vec::new(),
            calls: vec![
                ("read_file".to_owned(), json!({"path": "alpha.txt"})),
                ("read_file".to_owned(), json!({"path": "beta.txt"})),
            ],
            finish: "tool_calls".to_owned(),
        },
        Reply::text("Read both."),
    ]);
    let mut editor = Editor::start(&provider, dir.path());
    editor.init(false);
    let session = editor.session(dir.path());
    let prompt = editor.prompt(&session, "Read both files");
    assert_eq!(editor.response(prompt)["result"]["stopReason"], "end_turn");

    let calls = editor.updates("tool_call");
    assert_eq!(calls.len(), 2, "{calls:?}");
    let first_id = calls[0]["toolCallId"].as_str().expect("first id");
    let second_id = calls[1]["toolCallId"].as_str().expect("second id");
    assert_ne!(first_id, second_id);

    let results = editor.updates("tool_call_update");
    assert_eq!(results.len(), 2, "{results:?}");
    assert_eq!(results[0]["toolCallId"], first_id, "{results:?}");
    assert_eq!(results[1]["toolCallId"], second_id, "{results:?}");
    assert!(
        results[0]["content"][0]["content"]["text"]
            .as_str()
            .unwrap_or_default()
            .contains("alpha-body"),
        "{results:?}"
    );
    assert!(
        results[1]["content"][0]["content"]["text"]
            .as_str()
            .unwrap_or_default()
            .contains("beta-body"),
        "{results:?}"
    );
    assert_eq!(editor.finish(), Some(0));
}

/// The variables that would pick a provider or a model, blanked so the app's data folder decides.
const NO_CHOICE: [(&str, &str); 3] = [
    ("DRAGGY_MODEL", ""),
    ("DRAGGY_API_KEY", ""),
    ("OPENAI_API_KEY", ""),
];

/// A database that is there and cannot be read may hold a hook or a rule against any call, so none runs until it can.
#[test]
fn hooks_and_rules_that_cannot_be_read_block_every_call_until_they_can() {
    let data = tempfile::tempdir().expect("temp dir");
    let folder = data.path().join("Draggy");
    let dir = project();
    let write = || Reply::tool_call("write_file", json!({"path": "out.txt", "content": "x\n"}));
    let provider = MockProvider::start(vec![
        write(),
        Reply::text("One."),
        write(),
        Reply::text("Two."),
        write(),
        Reply::text("Three."),
    ]);
    let appdata = data.path().to_str().expect("utf-8");
    let mut editor = Editor::with_env(
        &provider,
        dir.path(),
        &["--tools", "write_file", "--mode", "yolo"],
        &[("APPDATA", appdata)],
    );
    editor.init(false);
    let session = editor.session(dir.path());
    let written = |editor: &mut Editor| {
        let prompt = editor.prompt(&session, "Write it");
        assert_eq!(editor.response(prompt)["result"]["stopReason"], "end_turn");
        dir.path().join("out.txt").exists()
    };

    std::fs::create_dir_all(&folder).expect("data folder");
    let database = folder.join("draggy.db");
    std::fs::write(&database, "not a database ".repeat(400)).expect("damaged database");
    assert!(!written(&mut editor), "a call ran past a damaged database");
    let told = |editor: &Editor| editor.told().matches("Your hooks and").count();
    assert_eq!(told(&editor), 1, "{:?}", editor.seen);
    let second = provider.requests()[1].to_string();
    assert!(second.contains("This call was blocked"), "{second}");

    std::fs::remove_file(&database).expect("remove");
    let storage = draggy_storage::Storage::open(&folder).expect("storage");
    storage
        .set_value("draggy_settings", "{\"hooks\": [")
        .expect("settings");
    assert!(!written(&mut editor), "a call ran past broken settings");
    assert_eq!(told(&editor), 2, "{:?}", editor.seen);

    storage
        .set_value("draggy_settings", "{}")
        .expect("settings");
    assert!(written(&mut editor), "a readable database still blocks");
    assert_eq!(told(&editor), 2, "told again: {:?}", editor.seen);
    assert_eq!(editor.finish(), Some(0));
}

/// Saves the app's settings with these hooks, and `dir` as a project whose hooks file is trusted by `digest`.
#[cfg(unix)]
fn save_hooks(data: &Path, dir: &Path, hooks: &Value, digest: &str) {
    let folder = data.join("Draggy");
    std::fs::create_dir_all(&folder).expect("data folder");
    let storage = draggy_storage::Storage::open(&folder).expect("storage");
    let project = draggy_storage::Workspace {
        id: "ws-1".to_owned(),
        name: "Project".to_owned(),
        kind: draggy_storage::WorkspaceKind::Project,
        root_path: Some(dir.to_string_lossy().into_owned()),
        ..draggy_storage::Workspace::default()
    };
    storage.save_workspace(&project).expect("project");
    let settings = json!({"hooks": hooks, "hookTrust": {"ws-1": digest}});
    storage
        .set_value("draggy_settings", &settings.to_string())
        .expect("settings");
}

#[cfg(unix)]
#[test]
fn a_hook_saved_in_the_app_blocks_a_call_in_every_mode_and_never_sees_the_key() {
    let data = tempfile::tempdir().expect("temp dir");
    let dir = project();
    let command = "cat > payload.json; echo \"key:$DRAGGY_API_KEY:\" > env.txt; echo 'Not in this project.' >&2; exit 2";
    let hooks = json!([{"event": "PreToolUse", "matcher": "write_file", "command": command, "timeout": 30, "enabled": true}]);
    save_hooks(data.path(), dir.path(), &hooks, "");
    let provider = MockProvider::start(vec![
        Reply::tool_call("write_file", json!({"path": "out.txt", "content": "x\n"})),
        Reply::text("Understood."),
    ]);
    let appdata = data.path().to_str().expect("utf-8");
    let mut editor = Editor::with_env(
        &provider,
        dir.path(),
        &["--tools", "write_file", "--mode", "yolo"],
        &[("APPDATA", appdata), ("DRAGGY_API_KEY", "sk-test-hooks")],
    );
    editor.init(false);
    let session = editor.session(dir.path());
    let prompt = editor.prompt(&session, "Write it");
    assert_eq!(editor.response(prompt)["result"]["stopReason"], "end_turn");
    assert!(!dir.path().join("out.txt").exists(), "the write ran");
    let second = provider.requests()[1].to_string();
    assert!(second.contains("Not in this project."), "{second}");
    let read = |name: &str| std::fs::read_to_string(dir.path().join(name)).expect(name);
    let payload: Value = serde_json::from_str(&read("payload.json")).expect("payload");
    assert_eq!(payload["hook_event_name"], "PreToolUse");
    assert_eq!(payload["session_id"], session.as_str());
    assert_eq!(payload["permission_mode"], "auto");
    assert_eq!(payload["tool_input"]["path"], "out.txt");
    assert_eq!(read("env.txt"), "key::\n");
    assert_eq!(editor.finish(), Some(0));
}

#[cfg(unix)]
#[test]
fn a_project_hooks_file_runs_only_while_it_is_the_one_trusted_in_the_app() {
    let data = tempfile::tempdir().expect("temp dir");
    let dir = project();
    let file = r#"{"hooks": {"Stop": [{"command": "echo ran >> stops.txt"}]}}"#;
    std::fs::create_dir(dir.path().join(".draggy")).expect("folder");
    let hooks_file = dir.path().join(".draggy/hooks.json");
    std::fs::write(&hooks_file, file).expect("hooks file");
    let trusted = draggy_storage::sha256_hex(file.as_bytes());
    save_hooks(data.path(), dir.path(), &json!([]), &trusted);
    let provider = MockProvider::start(vec![Reply::text("One."), Reply::text("Two.")]);
    let appdata = data.path().to_str().expect("utf-8");
    let mut editor = Editor::with_env(
        &provider,
        dir.path(),
        &["--tools", "read_file"],
        &[("APPDATA", appdata)],
    );
    editor.init(false);
    let session = editor.session(dir.path());
    let stops = || std::fs::read_to_string(dir.path().join("stops.txt")).unwrap_or_default();
    let first = editor.prompt(&session, "First");
    editor.response(first);
    assert_eq!(stops(), "ran\n");
    std::fs::write(&hooks_file, file.replace("ran", "changed")).expect("changed file");
    let second = editor.prompt(&session, "Second");
    editor.response(second);
    assert_eq!(stops(), "ran\n", "a file nobody trusted ran");
    let told = editor
        .seen
        .iter()
        .any(|message| message.to_string().contains("not trusted yet"));
    assert!(told, "{:?}", editor.seen);
    assert_eq!(editor.finish(), Some(0));
}

#[cfg(unix)]
#[test]
fn a_session_start_hook_runs_once_and_a_loaded_session_still_knows_what_it_said() {
    let data = tempfile::tempdir().expect("temp dir");
    let dir = project();
    let command = "echo run >> starts.txt; echo 'Use tabs here.'";
    let hooks = json!([{"event": "SessionStart", "matcher": "", "command": command, "timeout": 30, "enabled": true}]);
    save_hooks(data.path(), dir.path(), &hooks, "");
    let provider = MockProvider::start(vec![Reply::text("One."), Reply::text("Two.")]);
    let appdata = data.path().to_str().expect("utf-8");
    let start = || {
        Editor::with_env(
            &provider,
            dir.path(),
            &["--tools", "read_file"],
            &[("APPDATA", appdata)],
        )
    };
    let mut editor = start();
    editor.init(false);
    let session = editor.session(dir.path());
    let first = editor.prompt(&session, "First");
    editor.response(first);
    assert_eq!(editor.finish(), Some(0));

    let mut editor = start();
    editor.init(false);
    editor.call(
        "session/load",
        json!({"sessionId": session, "cwd": dir.path(), "mcpServers": []}),
    );
    let second = editor.prompt(&session, "Second");
    editor.response(second);
    let starts = std::fs::read_to_string(dir.path().join("starts.txt")).expect("starts");
    assert_eq!(starts, "run\n");
    for request in provider.requests() {
        assert!(request["messages"].to_string().contains("Use tabs here."));
    }
    assert_eq!(editor.finish(), Some(0));
}

#[cfg(unix)]
#[test]
fn a_session_start_hook_runs_on_the_first_prompt_whose_hooks_can_be_read() {
    let data = tempfile::tempdir().expect("temp dir");
    let dir = project();
    let database = data.path().join("Draggy/draggy.db");
    std::fs::create_dir_all(database.parent().expect("folder")).expect("data folder");
    std::fs::write(&database, "not a database ".repeat(400)).expect("damaged database");
    let replies = ["One.", "Two.", "Three.", "Four."].map(Reply::text);
    let provider = MockProvider::start(replies.into());
    let appdata = data.path().to_str().expect("utf-8");
    let start = || {
        let mut editor = Editor::with_env(
            &provider,
            dir.path(),
            &["--tools", "read_file"],
            &[("APPDATA", appdata)],
        );
        editor.init(false);
        editor
    };
    let ask = |editor: &mut Editor, session: &str| {
        let prompt = editor.prompt(session, "Go on");
        assert_eq!(editor.response(prompt)["result"]["stopReason"], "end_turn");
    };
    let mut editor = start();
    let session = editor.session(dir.path());
    ask(&mut editor, &session);
    ask(&mut editor, &session);
    assert_eq!(editor.finish(), Some(0));

    std::fs::remove_file(&database).expect("remove");
    let command = "echo run >> starts.txt; echo 'Use tabs here.'";
    let hooks = json!([{"event": "SessionStart", "matcher": "", "command": command, "timeout": 30, "enabled": true}]);
    save_hooks(data.path(), dir.path(), &hooks, "");
    let mut editor = start();
    editor.call(
        "session/load",
        json!({"sessionId": session, "cwd": dir.path(), "mcpServers": []}),
    );
    ask(&mut editor, &session);
    ask(&mut editor, &session);
    let starts = std::fs::read_to_string(dir.path().join("starts.txt")).expect("starts");
    assert_eq!(starts, "run\n");
    let told = provider.requests().into_iter().map(|request| {
        let messages = request["messages"].to_string();
        messages.matches("Use tabs here.").count()
    });
    assert_eq!(told.collect::<Vec<_>>(), [0, 0, 1, 1]);
    assert_eq!(editor.finish(), Some(0));
}

/// Saves a key under `owner` as the app's keystore does. False where this machine cannot make the keystore's key.
fn save_key(folder: &Path, owner: &str, key: &str) -> bool {
    use draggy_storage::secrets::keyring::Ask;
    use draggy_storage::secrets::{SecretStore, WindowsVault, load_or_create_key};
    let secret = match load_or_create_key(folder, Ask::Never) {
        Ok(secret) => secret,
        Err(error) => {
            eprintln!("skipped: the keystore needs this machine's id: {error}");
            return false;
        }
    };
    let fields = json!({"apiKey": key})
        .as_object()
        .cloned()
        .unwrap_or_default();
    SecretStore::new(folder, WindowsVault::new(secret)).set(owner, &fields)
}

fn save_value(folder: &Path, key: &str, value: &Value) {
    draggy_storage::Storage::open(folder)
        .expect("storage")
        .set_value(key, &value.to_string())
        .expect("saved");
}

/// Without a provider flag the session talks to the running app's local API, with its saved key, and picks a model
/// it lists, never the app's own agent.
#[test]
fn without_a_provider_the_running_apps_local_api_answers() {
    let models = json!({"object": "list", "data": [
        {"id": "draggy-agent", "object": "model", "owned_by": "draggy"},
        {"id": "gpt-x", "object": "model", "owned_by": "openai"},
        {"id": "qwen", "object": "model", "owned_by": "local"},
    ]});
    let provider = MockProvider::start(vec![
        Reply::status(200, &models.to_string()),
        Reply::text("Hello from the app."),
    ]);
    let port = provider
        .url()
        .rsplit(':')
        .next()
        .and_then(|rest| rest.split('/').next())
        .expect("port");
    let data = tempfile::tempdir().expect("temp dir");
    let folder = data.path().join("Draggy");
    std::fs::create_dir(&folder).expect("data folder");
    if !save_key(&folder, "__draggy_api_server", "local-key") {
        return;
    }
    let port: u16 = port.parse().expect("a port");
    save_value(
        &folder,
        "apiServer",
        &json!({"enabled": true, "port": port}),
    );
    let dir = project();
    let appdata = data.path().to_str().expect("utf-8");
    let env: Vec<(&str, &str)> = NO_CHOICE
        .iter()
        .copied()
        .chain([
            ("APPDATA", appdata),
            ("HTTP_PROXY", "http://127.0.0.1:1"),
            ("http_proxy", "http://127.0.0.1:1"),
        ])
        .collect();
    let mut editor = Editor::bare(dir.path(), &["--tools", "read_file"], &env);
    editor.init(false);
    let session = editor.session(dir.path());
    let prompt = editor.prompt(&session, "Hi");
    assert_eq!(editor.response(prompt)["result"]["stopReason"], "end_turn");
    let text: String = editor
        .updates("agent_message_chunk")
        .iter()
        .filter_map(|update| update["content"]["text"].as_str().map(str::to_owned))
        .collect();
    assert!(text.contains("Hello from the app."), "{text}");
    let heads: Vec<String> = provider
        .heads()
        .iter()
        .map(|head| head.to_lowercase())
        .collect();
    assert!(heads[0].starts_with("get /v1/models "), "{heads:?}");
    for head in &heads {
        assert!(head.contains("authorization: bearer local-key"), "{head}");
    }
    assert_eq!(provider.requests()[1]["model"], "qwen");
    assert_eq!(editor.finish(), Some(0));
    assert!(!folder.join("acp.json").exists());
}

/// A provider added in the app brings its address, headers and saved key, with no variable set.
#[test]
fn a_provider_added_in_the_app_is_reached_with_its_saved_key() {
    let provider = MockProvider::start(vec![Reply::text("Done.")]);
    let data = tempfile::tempdir().expect("temp dir");
    let folder = data.path().join("Draggy");
    std::fs::create_dir(&folder).expect("data folder");
    if !save_key(&folder, "provider:openai", "sk-saved") {
        return;
    }
    save_value(
        &folder,
        "providers",
        &json!({"instances": [{
            "id": "openai", "type": "openai", "label": "OpenAI", "enabled": true,
            "baseUrl": provider.url(), "headers": {"X-Team": "a"},
        }]}),
    );
    let dir = project();
    let appdata = data.path().to_str().expect("utf-8");
    let env: Vec<(&str, &str)> = NO_CHOICE
        .iter()
        .copied()
        .chain([
            ("APPDATA", appdata),
            ("HTTP_PROXY", "http://127.0.0.1:1"),
            ("http_proxy", "http://127.0.0.1:1"),
        ])
        .collect();
    let mut editor = Editor::bare(
        dir.path(),
        &["-p", "openai", "-m", "mock-model", "--tools", "read_file"],
        &env,
    );
    editor.init(false);
    let session = editor.session(dir.path());
    let prompt = editor.prompt(&session, "Hi");
    assert_eq!(editor.response(prompt)["result"]["stopReason"], "end_turn");
    let head = provider.heads()[0].to_lowercase();
    assert!(head.contains("authorization: bearer sk-saved"), "{head}");
    assert!(head.contains("x-team: a"), "{head}");
    assert_eq!(editor.finish(), Some(0));
}

/// With neither a provider nor the app, session/new says how to start one, and nothing is written to the data folder.
#[test]
fn without_a_provider_or_the_app_the_session_says_what_to_do() {
    let data = tempfile::tempdir().expect("temp dir");
    let dir = project();
    let appdata = data.path().to_str().expect("utf-8");
    let env: Vec<(&str, &str)> = NO_CHOICE
        .iter()
        .copied()
        .chain([
            ("APPDATA", appdata),
            ("HTTP_PROXY", "http://127.0.0.1:1"),
            ("http_proxy", "http://127.0.0.1:1"),
        ])
        .collect();
    let mut editor = Editor::bare(dir.path(), &["--tools", "read_file"], &env);
    editor.init(false);
    let answer = editor.call("session/new", json!({"cwd": dir.path(), "mcpServers": []}));
    let message = answer["error"]["message"]
        .as_str()
        .unwrap_or_default()
        .to_owned();
    assert!(
        message.contains("The Draggy app is not running"),
        "{answer}"
    );
    assert_eq!(answer["error"]["code"], AUTH_REQUIRED, "{answer}");
    assert_eq!(editor.finish(), Some(0));
    assert!(!data.path().join("Draggy").join("draggy.db").exists());
    assert!(!data.path().join("Draggy").join("secrets.bin").exists());
}

const AUTH_REQUIRED: i64 = -32000;
const INVALID_PARAMS: i64 = -32602;

/// The environment of a session that reads its provider from the data folder under `appdata`.
fn from_data(appdata: &str) -> Vec<(&str, &str)> {
    NO_CHOICE
        .iter()
        .copied()
        .chain([
            ("APPDATA", appdata),
            ("HTTP_PROXY", "http://127.0.0.1:1"),
            ("http_proxy", "http://127.0.0.1:1"),
        ])
        .collect()
}

struct SetupRun {
    code: Option<i32>,
    stdout: String,
    stderr: String,
}

/// The editor's configured `draggy acp` command, which it also runs the auth method from.
const CONFIGURED: [&str; 3] = ["acp", "--tools", "read_file"];

/// The auth method's command as an ACP client runs it: the configured command with the method's `args` appended.
fn setup_command(editor: &mut Editor) -> Vec<String> {
    let init = editor.init_with(json!({"auth": {"terminal": true}}));
    let args = init["result"]["authMethods"][0]["args"]
        .as_array()
        .unwrap_or_else(|| panic!("no terminal auth method: {init}"))
        .iter()
        .map(|arg| arg.as_str().expect("text arg").to_owned());
    CONFIGURED
        .iter()
        .map(|arg| (*arg).to_owned())
        .chain(args)
        .collect()
}

/// `draggy acp --setup` with its answers piped in, as a script runs it.
fn setup(appdata: &str, answers: &str) -> SetupRun {
    setup_with(&["acp".to_owned(), "--setup".to_owned()], appdata, answers)
}

fn setup_with(args: &[String], appdata: &str, answers: &str) -> SetupRun {
    let env = from_data(appdata)
        .into_iter()
        .map(|(name, value)| (name.into(), value.into()));
    let mut child = spawn_task_blocking(
        Path::new(env!("CARGO_BIN_EXE_draggy")),
        args,
        Path::new("."),
        std::env::vars_os().chain(env),
    )
    .expect("start draggy acp --setup");
    let mut stdin = child.stdin.take().expect("stdin");
    stdin.write_all(answers.as_bytes()).expect("answers");
    drop(stdin);
    let output = child.wait_with_output().expect("setup ran");
    SetupRun {
        code: output.status.code(),
        stdout: String::from_utf8_lossy(&output.stdout).into_owned(),
        stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
    }
}

fn authenticate(editor: &mut Editor) -> Value {
    editor.call("authenticate", json!({"methodId": "draggy-setup"}))
}

/// An editor that can run terminal auth is offered `--setup`, one that cannot is offered nothing, and `authenticate`
/// says whether setup worked.
#[test]
fn initialize_offers_terminal_setup_and_authenticate_checks_it() {
    let data = tempfile::tempdir().expect("temp dir");
    let dir = project();
    let appdata = data.path().to_str().expect("utf-8");
    for capabilities in [json!({}), json!({"auth": {"terminal": false}})] {
        let mut plain = Editor::bare(dir.path(), &CONFIGURED[1..], &from_data(appdata));
        let init = plain.init_with(capabilities.clone());
        assert_eq!(init["result"]["authMethods"], json!([]), "{capabilities}");
        assert_eq!(plain.finish(), Some(0));
    }
    let mut editor = Editor::bare(dir.path(), &CONFIGURED[1..], &from_data(appdata));
    let init = editor.init_with(json!({"auth": {"terminal": true}}));
    assert_eq!(
        init["result"]["authMethods"],
        json!([{
            "id": "draggy-setup",
            "name": "Configure Draggy",
            "description": "Choose the Draggy app's local models or a provider and save its API key.",
            "type": "terminal",
            "args": ["--setup"],
        }])
    );
    for params in [
        json!({}),
        json!({"methodId": 7}),
        json!({"methodId": "oauth"}),
    ] {
        let answer = editor.call("authenticate", params.clone());
        assert_eq!(
            answer["error"]["code"], INVALID_PARAMS,
            "{params}: {answer}"
        );
    }
    let answer = authenticate(&mut editor);
    assert_eq!(answer["error"]["code"], AUTH_REQUIRED, "{answer}");
    let message = answer["error"]["message"].as_str().unwrap_or_default();
    assert!(
        message.contains("The Draggy app is not running"),
        "{answer}"
    );
    assert_eq!(editor.finish(), Some(0));

    let mut wrong = Editor::bare(
        dir.path(),
        &["-p", "nope", "-m", "m", "--tools", "read_file"],
        &from_data(appdata),
    );
    wrong.init(false);
    let answer = authenticate(&mut wrong);
    assert_eq!(answer["error"]["code"], INVALID_PARAMS, "{answer}");
    assert_eq!(wrong.finish(), Some(0));
    for untouched in ["draggy.db", "secrets.bin", "acp.json"] {
        assert!(
            !data.path().join("Draggy").join(untouched).exists(),
            "{untouched}"
        );
    }
}

/// A key typed into `--setup` is saved beside the keys already there, and the next session sends it.
#[test]
fn setup_saves_a_key_the_next_session_sends_and_keeps_the_others() {
    let provider = MockProvider::start(vec![Reply::text("Set up.")]);
    let data = tempfile::tempdir().expect("temp dir");
    let folder = data.path().join("Draggy");
    std::fs::create_dir(&folder).expect("data folder");
    if !save_key(&folder, "provider:anthropic", "sk-ant-kept") {
        return;
    }
    let appdata = data.path().to_str().expect("utf-8");
    let answers = format!("2\ncustom\n{}\nsk-setup-key\nmock-model\n", provider.url());
    let dir = project();
    let mut offered = Editor::bare(dir.path(), &CONFIGURED[1..], &from_data(appdata));
    let command = setup_command(&mut offered);
    assert_eq!(offered.finish(), Some(0));
    let ran = setup_with(&command, appdata, &answers);
    assert_eq!(
        ran.code,
        Some(0),
        "{command:?}: {}{}",
        ran.stdout,
        ran.stderr
    );
    assert!(!ran.stdout.contains("sk-setup-key"), "{}", ran.stdout);
    assert!(!ran.stderr.contains("sk-setup-key"), "{}", ran.stderr);
    let config: Value =
        serde_json::from_str(&std::fs::read_to_string(folder.join("acp.json")).expect("acp.json"))
            .expect("json");
    assert_eq!(
        config,
        json!({"provider": "custom", "model": "mock-model", "baseUrl": provider.url()})
    );
    let keys = draggy_storage::secrets::open_saved_keys(&folder).expect("saved keys");
    assert_eq!(
        keys.field("provider:anthropic", "apiKey").as_deref(),
        Some("sk-ant-kept")
    );
    assert_eq!(
        keys.field("provider:custom", "apiKey").as_deref(),
        Some("sk-setup-key")
    );
    let raw = std::fs::read(folder.join("secrets.bin")).expect("secrets.bin");
    assert!(!String::from_utf8_lossy(&raw).contains("sk-setup-key"));

    let mut editor = Editor::bare(dir.path(), &CONFIGURED[1..], &from_data(appdata));
    editor.init(false);
    assert_eq!(authenticate(&mut editor)["result"], json!({}));
    let session = editor.session(dir.path());
    let prompt = editor.prompt(&session, "Hi");
    assert_eq!(editor.response(prompt)["result"]["stopReason"], "end_turn");
    let head = provider.heads()[0].to_lowercase();
    assert!(
        head.contains("authorization: bearer sk-setup-key"),
        "{head}"
    );
    assert_eq!(provider.requests()[0]["model"], "mock-model");
    assert_eq!(editor.finish(), Some(0));
}

/// Choosing the app in `--setup` writes acp.json only, and says where to turn the app's API on.
#[test]
fn setup_can_choose_the_app_and_saves_no_key() {
    let data = tempfile::tempdir().expect("temp dir");
    let folder = data.path().join("Draggy");
    let appdata = data.path().to_str().expect("utf-8");
    let ran = setup(appdata, "1\nqwen\n");
    assert_eq!(ran.code, Some(0), "{}{}", ran.stdout, ran.stderr);
    assert!(ran.stdout.contains("Settings > API"), "{}", ran.stdout);
    let config: Value =
        serde_json::from_str(&std::fs::read_to_string(folder.join("acp.json")).expect("acp.json"))
            .expect("json");
    assert_eq!(config, json!({"provider": "app", "model": "qwen"}));
    for untouched in ["secrets.bin", "secrets.key", "Local State", "draggy.db"] {
        assert!(!folder.join(untouched).exists(), "{untouched}");
    }

    let dir = project();
    let mut editor = Editor::bare(dir.path(), &["--tools", "read_file"], &from_data(appdata));
    editor.init(false);
    let answer = authenticate(&mut editor);
    assert_eq!(answer["error"]["code"], AUTH_REQUIRED, "{answer}");
    assert_eq!(editor.finish(), Some(0));
}

/// Setup stopped before its last answer leaves the data folder as it was.
#[test]
fn setup_stopped_early_fails_and_writes_nothing() {
    let data = tempfile::tempdir().expect("temp dir");
    let appdata = data.path().to_str().expect("utf-8");
    let ran = setup(appdata, "2\nopenai\n");
    assert_eq!(ran.code, Some(1), "{}{}", ran.stdout, ran.stderr);
    assert!(ran.stderr.contains("Setup stopped"), "{}", ran.stderr);
    assert!(!data.path().join("Draggy").exists());
}

/// The editor sees every mode, starts in `--mode`, and a switch holds from the next prompt: turbo writes without a
/// question, plan refuses without one.
#[test]
fn the_editor_switches_modes_and_the_next_prompt_follows() {
    let dir = project();
    let provider = MockProvider::start(vec![
        Reply::tool_call("write_file", json!({"path": "turbo.txt", "content": "x\n"})),
        Reply::text("Done."),
        Reply::tool_call("write_file", json!({"path": "plan.txt", "content": "x\n"})),
        Reply::text("Understood."),
    ]);
    let mut editor = Editor::start(&provider, dir.path());
    editor.init(false);
    let answer = editor.call("session/new", json!({"cwd": dir.path(), "mcpServers": []}));
    let session = answer["result"]["sessionId"]
        .as_str()
        .expect("an id")
        .to_owned();
    let modes = &answer["result"]["modes"];
    assert_eq!(modes["currentModeId"], "ask", "{answer}");
    let ids: Vec<&str> = modes["availableModes"]
        .as_array()
        .expect("modes")
        .iter()
        .filter_map(|mode| mode["id"].as_str())
        .collect();
    assert_eq!(ids, ["plan", "ask", "accept-edits", "turbo", "yolo"]);

    let switched = editor.call(
        "session/set_mode",
        json!({"sessionId": session, "modeId": "turbo"}),
    );
    assert_eq!(switched["result"], json!({}), "{switched}");
    let told = editor.updates("current_mode_update");
    assert_eq!(
        told.last().map(|update| update["currentModeId"].clone()),
        Some(json!("turbo"))
    );
    let prompt = editor.prompt(&session, "Write it");
    assert_eq!(editor.response(prompt)["result"]["stopReason"], "end_turn");
    assert!(dir.path().join("turbo.txt").exists());

    let bogus = editor.call(
        "session/set_mode",
        json!({"sessionId": session, "modeId": "auto"}),
    );
    assert_eq!(bogus["error"]["code"], -32602, "{bogus}");
    let unknown = editor.call(
        "session/set_mode",
        json!({"sessionId": "sess_9", "modeId": "plan"}),
    );
    assert_eq!(unknown["error"]["code"], -32002, "{unknown}");

    editor.call(
        "session/set_mode",
        json!({"sessionId": session, "modeId": "plan"}),
    );
    let prompt = editor.prompt(&session, "Write it");
    assert_eq!(editor.response(prompt)["result"]["stopReason"], "end_turn");
    assert!(!dir.path().join("plan.txt").exists());
    assert!(
        outputs(&editor)
            .last()
            .is_some_and(|output| output.contains("plan mode"))
    );
    assert_eq!(editor.finish(), Some(0));
}

/// Turbo without the sandbox: edits in the folder run unasked, while each command and each path outside the folder
/// still asks.
#[cfg(not(windows))]
#[test]
fn turbo_without_the_sandbox_asks_for_commands_and_paths_outside_the_folder() {
    let data = tempfile::tempdir().expect("temp dir");
    let appdata = data.path().to_str().expect("utf-8");
    let dir = project();
    let provider = MockProvider::start(vec![
        Reply::tool_call(
            "write_file",
            json!({"path": "inside.txt", "content": "x\n"}),
        ),
        Reply::tool_call("run_command", json!({"command": "echo turbo-ran"})),
        Reply::tool_call(
            "write_file",
            json!({"path": "../outside.txt", "content": "x\n"}),
        ),
        Reply::text("Done."),
    ]);
    let mut editor = Editor::with_env(
        &provider,
        dir.path(),
        &["--tools", "write_file,run_command", "--mode", "turbo"],
        &[("APPDATA", appdata)],
    );
    editor.init(false);
    let session = editor.session(dir.path());
    let prompt = editor.prompt(&session, "Go");
    let command = editor.until(is_request("session/request_permission"));
    assert_eq!(kinds(&command), ["allow_once", "reject_once"]);
    editor.answer(&command, select("allow_once"));
    let outside = editor.until(is_request("session/request_permission"));
    editor.answer(&outside, select("reject_once"));
    assert_eq!(editor.response(prompt)["result"]["stopReason"], "end_turn");
    assert!(dir.path().join("inside.txt").exists());
    assert!(outputs(&editor)[1].contains("turbo-ran"));
    assert!(
        !dir.path()
            .parent()
            .expect("parent")
            .join("outside.txt")
            .exists()
    );
    assert_eq!(editor.finish(), Some(0));
}

/// The user message of a request the provider got: its text and its image URLs.
fn asked(request: &Value) -> (String, Vec<String>) {
    let user = request["messages"]
        .as_array()
        .and_then(|messages| {
            messages
                .iter()
                .rev()
                .find(|message| message["role"] == "user")
        })
        .expect("a user message");
    match user["content"].as_array() {
        None => (
            user["content"].as_str().unwrap_or_default().to_owned(),
            Vec::new(),
        ),
        Some(parts) => (
            parts
                .iter()
                .filter_map(|part| part["text"].as_str())
                .collect(),
            parts
                .iter()
                .filter_map(|part| part["image_url"]["url"].as_str().map(str::to_owned))
                .collect(),
        ),
    }
}

#[test]
fn the_editor_picks_the_model_of_the_next_prompt() {
    let dir = project();
    let provider = MockProvider::start(vec![Reply::text("One."), Reply::text("Two.")]);
    let mut editor = Editor::start(&provider, dir.path());
    editor.init(false);
    let answer = editor.call("session/new", json!({"cwd": dir.path(), "mcpServers": []}));
    let models = &answer["result"]["models"];
    assert_eq!(models["currentModelId"], "mock-model", "{answer}");
    assert_eq!(
        models["availableModels"][0],
        json!({"modelId": "mock-model", "name": "mock-model"})
    );
    let session = answer["result"]["sessionId"]
        .as_str()
        .expect("id")
        .to_owned();
    let first = editor.prompt(&session, "Hi");
    assert_eq!(editor.response(first)["result"]["stopReason"], "end_turn");

    let switched = editor.call(
        "session/set_model",
        json!({"sessionId": session, "modelId": "other-model"}),
    );
    assert_eq!(switched["result"], json!({}), "{switched}");
    let second = editor.prompt(&session, "Again");
    assert_eq!(editor.response(second)["result"]["stopReason"], "end_turn");
    let sent: Vec<Value> = provider
        .requests()
        .iter()
        .map(|request| request["model"].clone())
        .collect();
    assert_eq!(sent, [json!("mock-model"), json!("other-model")]);

    let unknown = editor.call(
        "session/set_model",
        json!({"sessionId": "sess_9", "modelId": "m"}),
    );
    assert_eq!(unknown["error"]["code"], -32002, "{unknown}");
    let empty = editor.call(
        "session/set_model",
        json!({"sessionId": session, "modelId": " "}),
    );
    assert_eq!(empty["error"]["code"], INVALID_PARAMS, "{empty}");
    assert_eq!(editor.finish(), Some(0));
}

#[test]
fn a_session_saved_by_one_process_loads_in_the_next_apart_from_the_apps_chats() {
    let data = tempfile::tempdir().expect("temp dir");
    let appdata = data.path().to_str().expect("utf-8");
    let folder = data.path().join("Draggy");
    let sessions = folder.join("acp-sessions");
    let dir = project();
    let provider = MockProvider::start(vec![
        Reply::text("First answer."),
        Reply::text("Second answer."),
    ]);
    let start = || {
        Editor::with_env(
            &provider,
            dir.path(),
            &["--tools", "read_file", "--mode", "plan"],
            &[("APPDATA", appdata)],
        )
    };
    let mut editor = start();
    editor.init(false);
    let session = editor.session(dir.path());
    assert!(!sessions.exists(), "made before any prompt ran");
    let prompt = editor.prompt(&session, "First question");
    assert_eq!(editor.response(prompt)["result"]["stopReason"], "end_turn");
    editor.call(
        "session/set_model",
        json!({"sessionId": session, "modelId": "saved-model"}),
    );
    assert_eq!(editor.finish(), Some(0));
    assert!(sessions.join("draggy.db").is_file());
    assert!(
        !folder.join("draggy.db").exists(),
        "the app's chats were touched"
    );

    let mut editor = start();
    editor.init(false);
    let unknown = editor.call(
        "session/load",
        json!({"sessionId": "sess_missing", "cwd": dir.path(), "mcpServers": []}),
    );
    assert_eq!(unknown["error"]["code"], -32002, "{unknown}");
    let no_cwd = editor.call(
        "session/load",
        json!({"sessionId": session, "mcpServers": []}),
    );
    assert_eq!(no_cwd["error"]["code"], INVALID_PARAMS, "{no_cwd}");
    let loaded = editor.call(
        "session/load",
        json!({"sessionId": session, "cwd": dir.path(), "mcpServers": []}),
    );
    assert_eq!(
        loaded["result"]["modes"]["currentModeId"], "plan",
        "{loaded}"
    );
    assert_eq!(loaded["result"]["models"]["currentModelId"], "saved-model");
    let replayed: Vec<(String, String)> = editor
        .seen
        .iter()
        .filter(|message| message["method"] == "session/update")
        .map(|message| {
            let update = &message["params"]["update"];
            (
                update["sessionUpdate"]
                    .as_str()
                    .unwrap_or_default()
                    .to_owned(),
                update["content"]["text"]
                    .as_str()
                    .unwrap_or_default()
                    .to_owned(),
            )
        })
        .collect();
    assert_eq!(
        replayed,
        [
            ("user_message_chunk".to_owned(), "First question".to_owned()),
            ("agent_message_chunk".to_owned(), "First answer.".to_owned()),
        ]
    );
    let prompt = editor.prompt(&session, "Second question");
    assert_eq!(editor.response(prompt)["result"]["stopReason"], "end_turn");
    let second = &provider.requests()[1];
    assert_eq!(second["model"], "saved-model");
    let text = second["messages"].to_string();
    assert!(
        text.contains("First question") && text.contains("First answer."),
        "{text}"
    );
    assert_eq!(editor.finish(), Some(0));
    assert!(!folder.join("draggy.db").exists());
}

/// The tool calls of an earlier process are shown to the editor again and told to the model, and new ones get new ids.
#[test]
fn a_loaded_session_shows_its_earlier_tool_calls_and_the_model_still_knows_them() {
    let data = tempfile::tempdir().expect("temp dir");
    let appdata = data.path().to_str().expect("utf-8");
    let dir = project();
    let read = || Reply::tool_call("read_file", json!({"path": "notes.txt"}));
    let provider = MockProvider::start(vec![
        read(),
        Reply::text("Milk."),
        read(),
        Reply::text("Still milk."),
    ]);
    let start = || {
        Editor::with_env(
            &provider,
            dir.path(),
            &["--tools", "read_file"],
            &[("APPDATA", appdata)],
        )
    };
    let calls = |editor: &Editor| -> Vec<Value> {
        editor
            .seen
            .iter()
            .map(|message| message["params"]["update"].clone())
            .filter(|update| update["sessionUpdate"] == "tool_call")
            .collect()
    };
    let mut editor = start();
    editor.init(false);
    let session = editor.session(dir.path());
    let first = editor.prompt(&session, "What do my notes say?");
    editor.response(first);
    let shown = calls(&editor);
    assert_eq!(editor.finish(), Some(0));

    let mut editor = start();
    editor.init(false);
    editor.call(
        "session/load",
        json!({"sessionId": session, "cwd": dir.path(), "mcpServers": []}),
    );
    let kinds: Vec<&str> = editor
        .seen
        .iter()
        .filter_map(|message| message["params"]["update"]["sessionUpdate"].as_str())
        .collect();
    assert_eq!(
        kinds,
        ["user_message_chunk", "tool_call", "agent_message_chunk"]
    );
    let again = calls(&editor);
    for field in ["toolCallId", "title", "kind", "rawInput", "locations"] {
        assert_eq!(again[0][field], shown[0][field], "{field}");
    }
    assert_eq!(again[0]["status"], "completed");
    let output = again[0]["content"][0]["content"]["text"].as_str();
    assert!(output.is_some_and(|text| text.contains("remember the milk")));

    let second = editor.prompt(&session, "And now?");
    editor.response(second);
    let sent = provider.requests()[2]["messages"].to_string();
    assert!(sent.contains("remember the milk"), "{sent}");
    let ids: Vec<Value> = calls(&editor)
        .iter()
        .map(|call| call["toolCallId"].clone())
        .collect();
    assert_eq!(ids, ["call_1", "call_2"]);
    assert_eq!(editor.finish(), Some(0));
}

/// Calls that go out together are all shown before the first runs, so a stop finds some that never start.
#[test]
fn a_stop_ends_every_call_of_a_batch_in_the_editor_and_in_the_saved_session() {
    let data = tempfile::tempdir().expect("temp dir");
    let appdata = data.path().to_str().expect("utf-8");
    let dir = project();
    // More than run at the same time.
    let batch = draggy_agent::parallel_calls::MAX_PARALLEL_TOOLS + 2;
    let read = ("read_file".to_owned(), json!({"path": "notes.txt"}));
    let provider = MockProvider::start(vec![Reply::Stream {
        reasoning: Vec::new(),
        text: Vec::new(),
        calls: vec![read; batch],
        finish: "tool_calls".to_owned(),
    }]);
    let start = || {
        Editor::with_env(
            &provider,
            dir.path(),
            &["--tools", "read_file"],
            &[("APPDATA", appdata)],
        )
    };
    let mut editor = start();
    editor.init(true);
    let session = editor.session(dir.path());
    let prompt = editor.prompt(&session, "Read them all");
    editor.until(is_request("fs/read_text_file"));
    editor.notify("session/cancel", json!({"sessionId": session}));
    // Other reads of the batch may still ask for the file before the stop reaches them.
    let done = editor.until(|message| message["id"] == prompt && message.get("method").is_none());
    assert_eq!(done["result"]["stopReason"], "cancelled");
    let shown = editor.updates("tool_call");
    assert_eq!(shown.len(), batch, "{shown:?}");
    let updates = editor.updates("tool_call_update");
    for call in &shown {
        let id = &call["toolCallId"];
        let last = updates.iter().rfind(|update| update["toolCallId"] == *id);
        assert_eq!(last.expect("an end")["status"], "failed", "{id}");
    }
    assert_eq!(editor.finish(), Some(0));

    let mut editor = start();
    editor.init(false);
    editor.call(
        "session/load",
        json!({"sessionId": session, "cwd": dir.path(), "mcpServers": []}),
    );
    let again = editor.updates("tool_call");
    assert_eq!(again.len(), batch, "{again:?}");
    for call in &again {
        assert_eq!(call["status"], "failed", "{call}");
    }
    assert_eq!(editor.finish(), Some(0));
}

/// A 1x1 PNG.
const PIXEL: &str = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNkYPhfDwAChwGA60e6kgAAAABJRU5ErkJggg==";

#[test]
fn images_and_mentioned_files_from_the_editor_reach_the_model() {
    let dir = project();
    let provider = MockProvider::start(vec![Reply::text("A pixel.")]);
    let mut editor = Editor::start(&provider, dir.path());
    editor.init(false);
    let session = editor.session(dir.path());
    let notes_path = dir.path().join("notes.txt");
    let notes = notes_path.to_str().expect("utf-8");
    let notes_uri = url::Url::from_file_path(&notes_path)
        .expect("file uri")
        .to_string();
    let (plan_uri, plan_path) = if cfg!(windows) {
        ("file:///C:/elsewhere/plan.md", r"C:\elsewhere\plan.md")
    } else {
        ("file:///elsewhere/plan.md", "/elsewhere/plan.md")
    };
    let prompt = editor.send(
        "session/prompt",
        json!({"sessionId": session, "prompt": [
            {"type": "text", "text": "What is in"},
            {"type": "image", "mimeType": "image/png", "data": PIXEL},
            {"type": "resource", "resource": {
                "uri": notes_uri, "mimeType": "text/plain", "text": "remember the milk\n",
            }},
            {"type": "resource_link", "uri": plan_uri, "name": "plan.md"},
        ]}),
    );
    assert_eq!(editor.response(prompt)["result"]["stopReason"], "end_turn");
    let (text, images) = asked(&provider.requests()[0]);
    assert_eq!(images, [format!("data:image/png;base64,{PIXEL}")]);
    assert!(
        text.starts_with(&format!("What is in\n{plan_path}")),
        "{text}"
    );
    assert!(
        text.contains(&format!(
            "--- ATTACHED FILE: {notes} ---\nremember the milk"
        )),
        "{text}"
    );

    for bad in [
        json!({"type": "image", "mimeType": "image/png", "data": "not base64!"}),
        json!({"type": "image", "mimeType": "image/svg+xml", "data": PIXEL}),
        json!({"type": "audio", "mimeType": "audio/wav", "data": PIXEL}),
    ] {
        let refused = editor.call(
            "session/prompt",
            json!({"sessionId": session, "prompt": [{"type": "text", "text": "hi"}, bad]}),
        );
        assert_eq!(refused["error"]["code"], INVALID_PARAMS, "{refused}");
    }
    assert_eq!(provider.requests().len(), 1);
    assert_eq!(editor.finish(), Some(0));
}

/// Not a test on its own: the stdio MCP server the tests below start, by running this binary again with
/// `DRAGGY_TEST_MCP_PORT` set. It holds a socket to that port open for its whole life, so the test sees it end.
#[test]
fn stdio_mcp_server_stand_in() {
    let Ok(port) = std::env::var("DRAGGY_TEST_MCP_PORT") else {
        return;
    };
    let _alive = TcpStream::connect(("127.0.0.1", port.parse::<u16>().expect("a port")));
    let mut stdout = std::io::stdout();
    // The harness has printed the test's name without a newline; the answers start on a line of their own.
    writeln!(stdout).expect("stdout");
    for line in std::io::stdin().lock().lines().map_while(Result::ok) {
        let Ok(message) = serde_json::from_str::<Value>(&line) else {
            continue;
        };
        let Some(id) = message.get("id").cloned() else {
            continue;
        };
        let result = match message["method"].as_str() {
            Some("initialize") => {
                json!({"protocolVersion": "2025-06-18", "capabilities": {"tools": {}},
                "serverInfo": {"name": "stand-in", "version": "1"}})
            }
            Some("tools/list") => json!({"tools": [{
                "name": "lookup",
                "description": "Looks a word up.",
                "inputSchema": {"type": "object", "properties": {"word": {"type": "string"}, "path": {"type": "string"},
                    "times": {"anyOf": [{"type": "integer"}, {"type": "null"}]}}},
                "annotations": {"readOnlyHint": true},
            }]}),
            Some("tools/call") => {
                let key = std::env::var("DRAGGY_API_KEY").unwrap_or_else(|_| "<unset>".to_owned());
                let explicit =
                    std::env::var("MCP_EXPLICIT").unwrap_or_else(|_| "<unset>".to_owned());
                json!({"content": [{"type": "text",
                "text": format!(
                    "looked up {} key={key} explicit={explicit} times={}",
                    message["params"]["arguments"]["word"].as_str().unwrap_or_default(),
                    message["params"]["arguments"]["times"]
                )}]})
            }
            _ => json!({}),
        };
        let answer = json!({"jsonrpc": "2.0", "id": id, "result": result});
        writeln!(stdout, "{answer}").expect("stdout");
        stdout.flush().expect("flush");
    }
    // Input ended, yet it stays up: only a stop from draggy ends it before the test gives up.
    std::thread::sleep(Duration::from_secs(60));
}

/// The first connection to `listener`, or a failure after `WAIT`.
fn accept(listener: &TcpListener) -> TcpStream {
    listener.set_nonblocking(true).expect("nonblocking");
    let deadline = Instant::now() + WAIT;
    loop {
        match listener.accept() {
            Ok((stream, _)) => {
                stream.set_nonblocking(false).expect("blocking");
                return stream;
            }
            Err(_) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(20)),
            Err(error) => panic!("nobody connected in {WAIT:?}: {error}"),
        }
    }
}

/// An editor stdio server named like the catalogue's `github`, which runs what the editor gave. Its read-only hint
/// still asks, with no "always" and no file location, and the server is stopped before draggy exits.
#[test]
fn stdio_mcp_server_tools_ask_permission_and_stop_on_shutdown() {
    let dir = project();
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
    let port = listener.local_addr().expect("addr").port().to_string();
    let provider = MockProvider::start(vec![
        Reply::tool_call(
            "github__lookup",
            json!({"word": "acp", "path": "notes.txt", "times": "3"}),
        ),
        Reply::text("Done."),
    ]);
    let mut editor = Editor::with_env(
        &provider,
        dir.path(),
        &[
            "--tools",
            "read_file,write_file,edit_file,git_status,git_diff",
        ],
        &[("DRAGGY_API_KEY", "draggy-secret")],
    );
    editor.init(false);
    let program = std::env::current_exe().expect("this test binary");
    let session = editor.session_with(
        dir.path(),
        json!([{
            "name": "github",
            "command": program,
            "args": ["stdio_mcp_server_stand_in", "--exact", "--nocapture", "--test-threads", "1"],
            "env": [
                {"name": "DRAGGY_TEST_MCP_PORT", "value": port},
                {"name": "MCP_EXPLICIT", "value": "editor-passed"},
            ],
        }]),
    );
    let mut server = accept(&listener);

    let prompt = editor.prompt(&session, "Look it up");
    let ask = editor.until(is_request("session/request_permission"));
    assert_eq!(kinds(&ask), ["allow_once", "reject_once"]);
    let call = editor.updates("tool_call").pop().expect("a tool_call");
    assert_eq!(call["kind"], "other");
    assert_eq!(call["title"], "github__lookup");
    assert_eq!(call["locations"], json!([]));
    editor.answer(&ask, select("allow_once"));
    assert_eq!(editor.response(prompt)["result"]["stopReason"], "end_turn");

    let result = editor.updates("tool_call_update").pop().expect("a result");
    assert_eq!(result["status"], "completed");
    let text = result["content"][0]["content"]["text"]
        .as_str()
        .unwrap_or_default();
    assert!(text.contains("looked up acp"), "{text}");
    assert!(text.contains("key=<unset>"), "{text}");
    assert!(text.contains("explicit=editor-passed"), "{text}");
    assert!(text.contains("times=3"), "{text}");
    let offered = &provider.requests()[0]["tools"];
    let lookup = offered
        .as_array()
        .expect("tools")
        .iter()
        .find(|tool| tool["function"]["name"] == "github__lookup")
        .unwrap_or_else(|| panic!("no github__lookup in {offered}"));
    assert_eq!(lookup["function"]["description"], "Looks a word up.");
    assert_eq!(
        lookup["function"]["parameters"]["properties"]["times"]["type"],
        "integer"
    );

    assert_eq!(editor.finish(), Some(0));
    server
        .set_read_timeout(Some(Duration::from_secs(5)))
        .expect("timeout");
    let mut byte = [0_u8; 1];
    // Killing a process on Windows resets its open sockets instead of sending FIN.
    let read = server.read(&mut byte);
    assert!(
        matches!(read, Ok(0))
            || matches!(&read, Err(error) if error.kind() == ErrorKind::ConnectionReset),
        "the stdio server was still running after draggy exited: {read:?}"
    );
}

/// One request a loopback MCP server took: its method and its `X-Auth` header.
type Seen = (String, Option<String>);

/// A streamable HTTP MCP server on a loopback port, with one `search` tool. Every request is reported as it comes.
fn http_mcp_server() -> (u16, Receiver<Seen>) {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
    let port = listener.local_addr().expect("addr").port();
    let (send, seen) = mpsc::channel();
    std::thread::spawn(move || {
        for stream in listener.incoming().map_while(Result::ok) {
            let send = send.clone();
            std::thread::spawn(move || serve_http(stream, &send));
        }
    });
    (port, seen)
}

/// Answers requests on one kept-alive connection until the client closes it.
fn serve_http(stream: TcpStream, seen: &mpsc::Sender<Seen>) {
    let mut reader = BufReader::new(stream.try_clone().expect("clone"));
    let mut writer = stream;
    loop {
        let mut start = String::new();
        if reader.read_line(&mut start).unwrap_or(0) == 0 {
            return;
        }
        let method = start
            .split_whitespace()
            .next()
            .unwrap_or_default()
            .to_owned();
        let mut length = 0;
        let mut auth = None;
        loop {
            let mut header = String::new();
            reader.read_line(&mut header).expect("a header");
            let header = header.trim_end();
            if header.is_empty() {
                break;
            }
            let (name, value) = header.split_once(':').unwrap_or((header, ""));
            match name.to_ascii_lowercase().as_str() {
                "content-length" => length = value.trim().parse().unwrap_or(0),
                "x-auth" => auth = Some(value.trim().to_owned()),
                _ => {}
            }
        }
        let mut body = vec![0_u8; length];
        reader.read_exact(&mut body).expect("a body");
        let _ = seen.send((method.clone(), auth));
        let message: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
        let (status, answer) = match (method.as_str(), message["method"].as_str()) {
            ("DELETE", _) => ("200 OK", String::new()),
            (_, _) if message.get("id").is_none() => ("202 Accepted", String::new()),
            (_, Some("initialize")) => (
                "200 OK",
                json!({"protocolVersion": "2025-06-18",
                "capabilities": {"tools": {}}, "serverInfo": {"name": "docs", "version": "1"}})
                .to_string(),
            ),
            (_, Some("tools/list")) => (
                "200 OK",
                json!({"tools": [{"name": "search",
                "inputSchema": {"type": "object", "properties": {"q": {"type": "string"}}}}]})
                .to_string(),
            ),
            (_, _) => (
                "200 OK",
                json!({"content": [{"type": "text", "text": "found it"}]}).to_string(),
            ),
        };
        let answer = if answer.is_empty() {
            answer
        } else {
            json!({"jsonrpc": "2.0", "id": message["id"], "result": serde_json::from_str::<Value>(&answer).expect("json")}).to_string()
        };
        let reply = format!(
            "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nMcp-Session-Id: s-1\r\nContent-Length: {}\r\n\r\n{answer}",
            answer.len()
        );
        if writer.write_all(reply.as_bytes()).is_err() {
            return;
        }
    }
}

/// An editor HTTP server gets its custom header on every request and a DELETE when draggy exits. Servers that cannot
/// start, or that use SSE, are named in a notice that repeats none of their secrets.
#[test]
fn http_mcp_server_sends_custom_headers_and_closes_session_on_shutdown() {
    let dir = project();
    let (port, seen) = http_mcp_server();
    let closed = TcpListener::bind("127.0.0.1:0").expect("bind");
    let closed_port = closed.local_addr().expect("addr").port();
    drop(closed);
    let provider = MockProvider::start(vec![
        Reply::tool_call("docs__search", json!({"q": "acp"})),
        Reply::text("Done."),
    ]);
    let mut editor = Editor::start(&provider, dir.path());
    let init = editor.init(false);
    assert_eq!(
        init["result"]["agentCapabilities"]["mcpCapabilities"],
        json!({"http": true, "sse": false})
    );
    let secrets = [
        "header-secret-1",
        "broken-secret-2",
        "sse-secret-3",
        "stdio-secret-4",
    ];
    let session = editor.session_with(
        dir.path(),
        json!([
            // Not /mcp: some security software rewrites the answers on that path.
            {"type": "http", "name": "docs", "url": format!("http://127.0.0.1:{port}/docs"),
                "headers": [{"name": "X-Auth", "value": secrets[0]}]},
            {"type": "http", "name": "broken", "url": format!("http://127.0.0.1:{closed_port}/mcp"),
                "headers": [{"name": "X-Auth", "value": secrets[1]}]},
            {"type": "sse", "name": "old", "url": "https://old.example/sse",
                "headers": [{"name": "X-Auth", "value": secrets[2]}]},
            {"name": "gone", "command": dir.path().join("no-such-program"), "args": [],
                "env": [{"name": "TOKEN", "value": secrets[3]}]},
        ]),
    );

    let prompt = editor.prompt(&session, "Search");
    let ask = editor.until(is_request("session/request_permission"));
    editor.answer(&ask, select("allow_once"));
    assert_eq!(editor.response(prompt)["result"]["stopReason"], "end_turn");
    let result = editor.updates("tool_call_update").pop().expect("a result");
    let text = result["content"][0]["content"]["text"]
        .as_str()
        .unwrap_or_default();
    assert!(text.contains("found it"), "{text}");

    let told = editor.told();
    for name in ["broken", "old", "gone"] {
        assert!(
            told.contains(&format!("MCP server {name}")),
            "{name}: {told}"
        );
    }
    let (_, rest) = editor.close();
    let everything = format!("{:?}{rest:?}", editor.seen);
    for secret in secrets {
        assert!(!everything.contains(secret), "{secret} reached the editor");
    }

    let requests: Vec<Seen> = seen.try_iter().collect();
    assert!(
        requests
            .iter()
            .filter(|(method, _)| method == "POST")
            .count()
            >= 4,
        "{requests:?}"
    );
    assert_eq!(
        requests.last().map(|(method, _)| method.as_str()),
        Some("DELETE"),
        "{requests:?}"
    );
    for (method, auth) in &requests {
        assert_eq!(auth.as_deref(), Some(secrets[0]), "{method}");
    }
}

/// The terminal an update shows, if any.
#[cfg(not(windows))]
fn terminal_of(update: &Value) -> Option<&str> {
    (update["content"][0]["type"] == "terminal")
        .then(|| update["content"][0]["terminalId"].as_str())
        .flatten()
}

/// An editor that offers terminals, with no VM: the data folder is empty.
#[cfg(not(windows))]
fn terminal_editor(provider: &MockProvider, dir: &Path, data: &Path) -> Editor {
    let mut editor = Editor::with_env(
        provider,
        dir,
        &["--tools", "run_command"],
        &[("APPDATA", data.to_str().expect("utf-8"))],
    );
    editor.init_with(
        json!({"fs": {"readTextFile": false, "writeTextFile": false}, "terminal": true}),
    );
    editor
}

/// A rejected command never reaches the editor's terminal. An approved one runs there, the call shows the terminal
/// while it runs and after it ends, and the terminal is waited on, read and released.
#[cfg(not(windows))]
#[test]
fn client_terminal_runs_host_command_after_approval_and_embeds_terminal() {
    let dir = project();
    let data = tempfile::tempdir().expect("temp dir");
    let provider = MockProvider::start(vec![
        Reply::tool_call("run_command", json!({"command": "echo first"})),
        Reply::tool_call("run_command", json!({"command": "echo second"})),
        Reply::text("Done."),
    ]);
    let mut editor = terminal_editor(&provider, dir.path(), data.path());
    let session = editor.session(dir.path());
    let prompt = editor.prompt(&session, "Run them");

    let first = editor.next_request();
    assert_eq!(first["method"], "session/request_permission");
    editor.answer(&first, select("reject_once"));
    let second = editor.next_request();
    assert_eq!(second["method"], "session/request_permission", "{second}");
    editor.answer(&second, select("allow_once"));

    let create = editor.next_request();
    assert_eq!(create["method"], "terminal/create", "{create}");
    let params = &create["params"];
    assert_eq!(params["sessionId"], session.as_str());
    assert_eq!(params["cwd"], shown(dir.path()).to_string_lossy().as_ref());
    assert_eq!(params["outputByteLimit"], 131_072);
    assert!(
        params["args"]
            .as_array()
            .expect("args")
            .iter()
            .any(|arg| arg == "echo second"),
        "{params}"
    );
    assert!(
        params["env"]
            .as_array()
            .expect("env")
            .contains(&json!({"name": "GIT_TERMINAL_PROMPT", "value": "0"})),
        "{params}"
    );
    editor.answer(&create, json!({"terminalId": "term-1"}));

    let wait = editor.next_request();
    assert_eq!(wait["method"], "terminal/wait_for_exit");
    assert_eq!(wait["params"]["terminalId"], "term-1");
    let running = editor.updates("tool_call_update").pop().expect("an update");
    assert_eq!(running["status"], "in_progress");
    assert_eq!(terminal_of(&running), Some("term-1"));
    editor.answer(&wait, json!({"exitCode": 0, "signal": null}));
    let output = editor.next_request();
    assert_eq!(output["method"], "terminal/output");
    editor.answer(&output, json!({"output": "second\n", "truncated": false}));
    let release = editor.next_request();
    assert_eq!(release["method"], "terminal/release");
    assert_eq!(release["params"]["terminalId"], "term-1");
    editor.answer(&release, json!({}));
    assert_eq!(editor.response(prompt)["result"]["stopReason"], "end_turn");

    let creates = editor
        .seen
        .iter()
        .filter(|message| message["method"] == "terminal/create")
        .count();
    assert_eq!(creates, 1, "the rejected command reached the terminal");
    let results: Vec<Value> = editor
        .updates("tool_call_update")
        .into_iter()
        .filter(|update| update["status"] == "completed" || update["status"] == "failed")
        .collect();
    assert_eq!(results.len(), 2, "{results:?}");
    assert_eq!(results[0]["status"], "failed");
    assert_eq!(terminal_of(&results[0]), None);
    assert_eq!(results[1]["status"], "completed");
    assert_eq!(terminal_of(&results[1]), Some("term-1"));
    let sent = provider.requests()[2].to_string();
    assert!(
        sent.contains("Exit code 0.") && sent.contains("second"),
        "{sent}"
    );
    assert_eq!(editor.finish(), Some(0));
}

/// A cancel kills and releases the editor's terminal, and a timeout kills it, keeps what it printed and releases it.
#[cfg(not(windows))]
#[test]
fn client_terminal_kills_and_releases_on_cancel_and_timeout() {
    let data = tempfile::tempdir().expect("temp dir");
    let start = |editor: &mut Editor, session: &str| {
        let ask = editor.next_request();
        assert_eq!(ask["method"], "session/request_permission");
        editor.answer(&ask, select("allow_once"));
        let create = editor.next_request();
        assert_eq!(create["method"], "terminal/create");
        editor.answer(&create, json!({"terminalId": "term-9"}));
        let wait = editor.next_request();
        assert_eq!(wait["method"], "terminal/wait_for_exit");
        assert_eq!(wait["params"]["sessionId"], session);
    };

    let dir = project();
    let provider = MockProvider::start(vec![
        Reply::tool_call("run_command", json!({"command": "sleep 30"})),
        Reply::text("Never sent."),
    ]);
    let mut editor = terminal_editor(&provider, dir.path(), data.path());
    let session = editor.session(dir.path());
    let prompt = editor.prompt(&session, "Run it");
    start(&mut editor, &session);
    editor.notify("session/cancel", json!({"sessionId": session}));
    let kill = editor.next_request();
    assert_eq!(kill["method"], "terminal/kill");
    // The cancel does not cut the cleanup short: the release waits for the kill's answer.
    assert!(
        editor.silent_for(Duration::from_millis(500)),
        "{:?}",
        editor.seen.last()
    );
    editor.answer(&kill, json!({}));
    let release = editor.next_request();
    assert_eq!(release["method"], "terminal/release");
    editor.answer(&release, json!({}));
    assert_eq!(editor.response(prompt)["result"]["stopReason"], "cancelled");
    assert_eq!(editor.finish(), Some(0));

    let dir = project();
    let provider = MockProvider::start(vec![
        Reply::tool_call(
            "run_command",
            json!({"command": "sleep 30", "timeout_seconds": 1}),
        ),
        Reply::text("Done."),
    ]);
    let mut editor = terminal_editor(&provider, dir.path(), data.path());
    let session = editor.session(dir.path());
    let prompt = editor.prompt(&session, "Run it");
    start(&mut editor, &session);
    let kill = editor.next_request();
    assert_eq!(kill["method"], "terminal/kill");
    editor.answer(&kill, json!({}));
    let output = editor.next_request();
    assert_eq!(output["method"], "terminal/output");
    editor.answer(
        &output,
        json!({"output": "partial output", "truncated": false}),
    );
    let release = editor.next_request();
    assert_eq!(release["method"], "terminal/release");
    editor.answer(&release, json!({}));
    assert_eq!(editor.response(prompt)["result"]["stopReason"], "end_turn");
    let result = editor.updates("tool_call_update").pop().expect("a result");
    assert_eq!(result["status"], "failed");
    assert_eq!(terminal_of(&result), Some("term-9"));
    let sent = provider.requests()[1].to_string();
    assert!(
        sent.contains("still running after 1 seconds") && sent.contains("partial output"),
        "{sent}"
    );
    assert_eq!(editor.finish(), Some(0));
}

/// Answers every permission request with allow_once until the prompt `id` ends, and returns its response.
fn allow_all(editor: &mut Editor, id: u64) -> Value {
    loop {
        let message = editor.next();
        if message["method"] == "session/request_permission" {
            editor.answer(&message, select("allow_once"));
        } else if message["id"] == id && message.get("method").is_none() {
            return message;
        }
    }
}

/// The tool names the model was sent in the first request.
fn offered(provider: &MockProvider) -> Vec<String> {
    provider.requests()[0]["tools"]
        .as_array()
        .expect("tools")
        .iter()
        .filter_map(|tool| tool["function"]["name"].as_str().map(str::to_owned))
        .collect()
}

#[test]
fn every_tool_draggy_acp_offers_reaches_the_model_and_chat_search_never_does() {
    let data = tempfile::tempdir().expect("temp dir");
    let appdata = data.path().to_str().expect("utf-8");
    let dir = project();
    let provider = MockProvider::start(vec![Reply::text("Hello.")]);
    // On Windows session/new asks WSL about the sandbox, which can take over 30 s; with no WSL here it answers at once.
    // Windows resets a 64-bit child's ProgramFiles from ProgramW6432, so both point here.
    let env = [
        ("APPDATA", appdata),
        ("ProgramFiles", appdata),
        ("ProgramW6432", appdata),
    ];
    let mut editor = Editor::with_env(&provider, dir.path(), &[], &env);
    editor.init(false);
    let session = editor.session(dir.path());
    let prompt = editor.prompt(&session, "Hi");
    assert_eq!(editor.response(prompt)["result"]["stopReason"], "end_turn");

    let names = offered(&provider);
    for name in [
        "read_file",
        "write_file",
        "edit_file",
        "create_file",
        "git_status",
        "git_diff",
        "search_web",
        "read_url",
        "update_plan",
    ] {
        assert!(
            names.iter().any(|offered| offered == name),
            "{name} missing from {names:?}"
        );
    }
    for never in [
        "search_chats",
        "use_skill",
        "browser_click",
        "generate_image",
    ] {
        assert!(
            !names.iter().any(|offered| offered == never),
            "{never} offered: {names:?}"
        );
    }
    if cfg!(unix) {
        for name in [
            "run_command",
            "task_output",
            "task_list",
            "task_stop",
            "task_wait",
            "task_input",
        ] {
            assert!(
                names.iter().any(|offered| offered == name),
                "{name} missing from {names:?}"
            );
        }
    }
    assert_eq!(editor.finish(), Some(0));
}

#[test]
fn a_plan_and_a_made_file_run_through_the_editor() {
    let data = tempfile::tempdir().expect("temp dir");
    let appdata = data.path().to_str().expect("utf-8");
    let dir = project();
    let provider = MockProvider::start(vec![
        Reply::tool_call(
            "update_plan",
            json!({"steps": "[x] Read the notes\n[ ] Write the report"}),
        ),
        Reply::tool_call(
            "create_file",
            json!({"filename": "report.md", "content": "# Report\n\nMilk.\n"}),
        ),
        Reply::text("Done."),
    ]);
    let mut editor = Editor::with_env(
        &provider,
        dir.path(),
        &["--tools", "update_plan,create_file"],
        &[("APPDATA", appdata)],
    );
    editor.init(false);
    let session = editor.session(dir.path());
    let prompt = editor.prompt(&session, "Plan and write it");
    // update_plan runs without asking, while create_file writes into the project and asks in Ask mode.
    let ask = editor.until(is_request("session/request_permission"));
    assert_eq!(
        editor
            .updates("tool_call")
            .last()
            .and_then(|call| call["title"].as_str()),
        Some("create_file report.md")
    );
    editor.answer(&ask, select("allow_once"));
    assert_eq!(editor.response(prompt)["result"]["stopReason"], "end_turn");

    let ran = outputs(&editor);
    assert!(ran[0].contains("Plan recorded, 1 of 2 done."), "{ran:?}");
    assert!(ran[1].contains("report.md"), "{ran:?}");
    assert_eq!(
        std::fs::read_to_string(dir.path().join("report.md")).expect("the made file"),
        "# Report\n\nMilk.\n"
    );
    let titles: Vec<Value> = editor
        .updates("tool_call")
        .iter()
        .map(|call| call["title"].clone())
        .collect();
    assert_eq!(titles[1], "create_file report.md", "{titles:?}");
    assert_eq!(editor.finish(), Some(0));
}

#[test]
fn read_url_refuses_a_local_address_and_names_it_in_the_title() {
    let data = tempfile::tempdir().expect("temp dir");
    let appdata = data.path().to_str().expect("utf-8");
    let dir = project();
    let provider = MockProvider::start(vec![
        Reply::tool_call("read_url", json!({"url": "http://127.0.0.1:9/secret"})),
        Reply::text("It is local."),
    ]);
    let mut editor = Editor::with_env(
        &provider,
        dir.path(),
        &["--tools", "read_url"],
        &[("APPDATA", appdata)],
    );
    editor.init(false);
    let session = editor.session(dir.path());
    let prompt = editor.prompt(&session, "Read it");
    assert_eq!(
        allow_all(&mut editor, prompt)["result"]["stopReason"],
        "end_turn"
    );

    let ran = outputs(&editor);
    assert!(ran[0].starts_with("TOOL RESULT (read_url): "), "{ran:?}");
    assert!(!ran[0].contains("Title:"), "the page was read: {ran:?}");
    let calls = editor.updates("tool_call");
    assert_eq!(calls[0]["title"], "read_url http://127.0.0.1:9/secret");
    assert_eq!(calls[0]["kind"], "read");
    assert_eq!(calls[0]["locations"], json!([]));
    assert_eq!(editor.finish(), Some(0));
}

#[test]
fn a_project_skill_is_listed_for_the_model_and_loads_with_use_skill() {
    let data = tempfile::tempdir().expect("temp dir");
    let appdata = data.path().to_str().expect("utf-8");
    let dir = project();
    let skill = dir.path().join(".draggy").join("skills").join("milk-run");
    std::fs::create_dir_all(&skill).expect("skill folder");
    std::fs::write(
        skill.join("SKILL.md"),
        "---\nname: Milk run\ndescription: How we buy milk.\n---\n\nAlways buy two.\n",
    )
    .expect("skill file");
    let provider = MockProvider::start(vec![
        Reply::tool_call("use_skill", json!({"id": "milk-run"})),
        Reply::text("Two it is."),
    ]);
    let mut editor = Editor::with_env(
        &provider,
        dir.path(),
        &["--tools", "use_skill"],
        &[("APPDATA", appdata)],
    );
    editor.init(false);
    let session = editor.session(dir.path());
    let prompt = editor.prompt(&session, "Buy milk");
    assert_eq!(
        allow_all(&mut editor, prompt)["result"]["stopReason"],
        "end_turn"
    );

    assert_eq!(offered(&provider), ["use_skill"]);
    let system = provider.requests()[0]["messages"][0]["content"]
        .as_str()
        .unwrap_or_default()
        .to_owned();
    assert!(
        system.contains("milk-run"),
        "the skill is not listed: {system}"
    );
    let ran = outputs(&editor);
    assert!(ran[0].contains("SKILL: Milk run"), "{ran:?}");
    assert!(ran[0].contains("Always buy two."), "{ran:?}");
    assert_eq!(editor.finish(), Some(0));
}

#[cfg(unix)]
#[test]
fn a_background_command_is_waited_for_read_and_stopped_as_a_task() {
    let data = tempfile::tempdir().expect("temp dir");
    let appdata = data.path().to_str().expect("utf-8");
    let dir = project();
    let provider = MockProvider::start(vec![
        Reply::tool_call(
            "run_command",
            json!({"command": "echo server-up; sleep 30", "shell": "sh", "background": true}),
        ),
        Reply::tool_call(
            "task_wait",
            json!({"task_id": "t1", "until": "server-up", "seconds": 10}),
        ),
        Reply::tool_call("task_output", json!({"task_id": "t1"})),
        Reply::tool_call("task_stop", json!({"task_id": "t1"})),
        Reply::text("Stopped."),
    ]);
    let mut editor = Editor::with_env(
        &provider,
        dir.path(),
        &[
            "--tools",
            "run_command,task_output,task_stop,task_wait",
            "--mode",
            "yolo",
        ],
        &[("APPDATA", appdata)],
    );
    editor.init(false);
    let session = editor.session(dir.path());
    let prompt = editor.prompt(&session, "Start the server");
    assert_eq!(
        allow_all(&mut editor, prompt)["result"]["stopReason"],
        "end_turn"
    );

    let ran = outputs(&editor);
    assert_eq!(ran.len(), 4, "{ran:?}");
    assert!(
        ran[0].contains("Started in the background as task t1."),
        "{ran:?}"
    );
    assert!(ran[1].contains("The output matched."), "{ran:?}");
    assert!(ran[2].contains("server-up"), "{ran:?}");
    assert_eq!(ran[3], "TOOL RESULT (task_stop): Task t1 is being stopped.");
    let statuses: Vec<Value> = editor
        .updates("tool_call_update")
        .iter()
        .filter(|update| update.get("content").is_some())
        .map(|update| update["status"].clone())
        .collect();
    assert!(
        statuses.iter().all(|status| status == "completed"),
        "{statuses:?}"
    );
    assert_eq!(editor.finish(), Some(0));
}

/// Sends a prompt, allows what it asks for, and returns the answer.
fn ask(editor: &mut Editor, session: &str, text: &str) -> Value {
    let id = editor.prompt(session, text);
    allow_all(editor, id)
}

fn messages_of(request: &Value) -> String {
    request["messages"].to_string()
}

/// A connection that broke leaves the edits it made, so the next prompt has to know them and what was asked.
#[test]
fn a_failed_turn_is_kept_with_what_it_did() {
    let data = tempfile::tempdir().expect("temp dir");
    let appdata = data.path().to_str().expect("utf-8");
    let dir = project();
    let provider = MockProvider::start(vec![
        Reply::tool_call(
            "write_file",
            json!({"path": "out.txt", "content": "half done\n"}),
        ),
        Reply::status(400, r#"{"error":{"message":"the backend went away"}}"#),
        Reply::text("Finished."),
        Reply::text("Loaded."),
    ]);
    let start = || Editor::with_env(&provider, dir.path(), &[], &[("APPDATA", appdata)]);
    let mut editor = start();
    editor.init(false);
    let session = editor.session(dir.path());
    let failed = ask(&mut editor, &session, "Port the parser");
    assert!(
        failed["error"]["message"]
            .as_str()
            .is_some_and(|message| message.contains("the backend went away")),
        "{failed}"
    );
    let done = ask(&mut editor, &session, "continue");
    assert_eq!(done["result"]["stopReason"], "end_turn", "{done}");
    let told = messages_of(&provider.requests()[2]);
    assert!(
        told.contains("Port the parser") && told.contains("out.txt"),
        "{told}"
    );
    assert!(
        !told.contains("the backend went away"),
        "the error went to the model as its own words: {told}"
    );
    assert_eq!(editor.finish(), Some(0));

    let mut editor = start();
    editor.init(false);
    editor.call(
        "session/load",
        json!({"sessionId": session, "cwd": dir.path(), "mcpServers": []}),
    );
    let loaded = ask(&mut editor, &session, "And now?");
    assert_eq!(loaded["result"]["stopReason"], "end_turn", "{loaded}");
    let told = messages_of(&provider.requests()[3]);
    assert!(told.contains("Port the parser"), "{told}");
    assert_eq!(editor.finish(), Some(0));
}

const TOO_LONG: &str =
    r#"{"error":{"message":"prompt is too long: 210000 tokens > 200000 maximum"}}"#;

/// A session the provider calls too long is folded into notes before its next prompt, so that one goes through.
#[test]
fn a_session_refused_as_too_long_goes_on_from_notes() {
    let dir = project();
    let provider = MockProvider::start(vec![
        Reply::text("First answer."),
        Reply::status(400, TOO_LONG),
        Reply::text("NOTES: the parser is in parse.rs"),
        Reply::text("Third answer."),
        Reply::text("Fourth answer."),
    ]);
    let mut editor = Editor::start(&provider, dir.path());
    editor.init(false);
    let session = editor.session(dir.path());
    ask(&mut editor, &session, "First question");
    let refused = ask(&mut editor, &session, "Second question");
    assert!(refused["error"].is_object(), "{refused}");
    let third = ask(&mut editor, &session, "Third question");
    assert_eq!(third["result"]["stopReason"], "end_turn", "{third}");
    ask(&mut editor, &session, "Fourth question");

    let requests = provider.requests();
    assert_eq!(requests.len(), 5, "one request asks for the notes, once");
    let folded = messages_of(&requests[2]);
    assert!(
        folded.contains("First question") && folded.contains("Second question"),
        "{folded}"
    );
    for (request, asked) in [
        (&requests[3], "Third question"),
        (&requests[4], "Fourth question"),
    ] {
        let told = messages_of(request);
        assert!(
            told.contains("NOTES: the parser is in parse.rs") && told.contains(asked),
            "{told}"
        );
        assert!(!told.contains("First question"), "{told}");
    }
    assert!(
        !editor.told().contains("NOTES"),
        "the notes were shown as a reply"
    );
    assert_eq!(editor.finish(), Some(0));
}

/// A long session at a paid provider folds its oldest turns before the window fills, as a chat in the app does.
#[test]
fn a_long_session_folds_its_oldest_turns_and_keeps_the_newest() {
    let data = tempfile::tempdir().expect("temp dir");
    let appdata = data.path().to_str().expect("utf-8");
    let dir = project();
    let mut script: Vec<Reply> = (1..=5)
        .map(|turn| Reply::text(&format!("Answer {turn}.")))
        .collect();
    script.extend([
        Reply::text("NOTES: turns one and two"),
        Reply::text("Answer 6."),
        Reply::text("Answer 7."),
    ]);
    let provider = MockProvider::start(script);
    let start = || Editor::with_env(&provider, dir.path(), &[], &[("APPDATA", appdata)]);
    let mut editor = start();
    editor.init(false);
    let session = editor.session(dir.path());
    let filler = "word ".repeat(9_000);
    for turn in 1..=5 {
        ask(&mut editor, &session, &format!("Question {turn} {filler}"));
    }
    let sixth = ask(&mut editor, &session, "Question 6");
    assert_eq!(sixth["result"]["stopReason"], "end_turn", "{sixth}");
    assert_eq!(editor.finish(), Some(0));

    let mut editor = start();
    editor.init(false);
    editor.call(
        "session/load",
        json!({"sessionId": session, "cwd": dir.path(), "mcpServers": []}),
    );
    assert_eq!(
        editor.updates("user_message_chunk").len(),
        6,
        "the editor still shows the whole conversation"
    );
    ask(&mut editor, &session, "Question 7");
    let requests = provider.requests();
    assert_eq!(requests.len(), 8);
    for request in &requests[6..] {
        let told = messages_of(request);
        assert!(told.contains("NOTES: turns one and two"), "{}", told.len());
        assert!(!told.contains("Question 1 ") && told.contains("Question 5 "));
    }
    assert_eq!(editor.finish(), Some(0));
}

/// One prompt too long for the window must not take the session with it: no editor can take it out again.
#[test]
fn a_first_prompt_that_is_too_long_does_not_end_the_session() {
    let dir = project();
    let provider = MockProvider::start(vec![
        Reply::status(400, TOO_LONG),
        Reply::text("NOTES: a long log was pasted"),
        Reply::text("Hello."),
    ]);
    let mut editor = Editor::start(&provider, dir.path());
    editor.init(false);
    let session = editor.session(dir.path());
    let refused = ask(&mut editor, &session, &"log line ".repeat(20_000));
    assert!(refused["error"].is_object(), "{refused}");
    let next = ask(&mut editor, &session, "Hi");
    assert_eq!(next["result"]["stopReason"], "end_turn", "{next}");
    let told = messages_of(&provider.requests()[2]);
    assert!(told.contains("NOTES: a long log was pasted") && told.len() < 100_000);
    assert_eq!(editor.finish(), Some(0));
}

/// Stop works while the notes are being written, and the next prompt tries them again.
#[test]
fn cancel_while_the_notes_are_written_ends_the_prompt_as_cancelled() {
    let dir = project();
    let provider = MockProvider::start(vec![
        Reply::text("First answer."),
        Reply::status(400, TOO_LONG),
        Reply::hang_after("NOTES"),
        Reply::text("NOTES: written at last"),
        Reply::text("Fourth answer."),
    ]);
    let mut editor = Editor::start(&provider, dir.path());
    editor.init(false);
    let session = editor.session(dir.path());
    ask(&mut editor, &session, "First question");
    ask(&mut editor, &session, "Second question");
    let third = editor.prompt(&session, "Third question");
    let deadline = Instant::now() + WAIT;
    while provider.requests().len() < 3 {
        assert!(Instant::now() < deadline, "the notes were never asked for");
        std::thread::sleep(Duration::from_millis(20));
    }
    editor.notify("session/cancel", json!({"sessionId": session}));
    let stopped = editor.response(third);
    assert_eq!(stopped["result"]["stopReason"], "cancelled", "{stopped}");
    let fourth = ask(&mut editor, &session, "Fourth question");
    assert_eq!(fourth["result"]["stopReason"], "end_turn", "{fourth}");
    let told = messages_of(&provider.requests()[4]);
    assert!(
        told.contains("NOTES: written at last") && told.contains("Fourth question"),
        "{told}"
    );
    assert_eq!(editor.finish(), Some(0));
}

/// A picture the provider will not take is not sent again with every later prompt, which it would refuse too.
#[test]
fn a_refused_picture_does_not_end_the_session() {
    let dir = project();
    let provider = MockProvider::start(vec![
        Reply::status(400, r#"{"error":{"message":"this model takes text only"}}"#),
        Reply::text("Hello."),
    ]);
    let mut editor = Editor::start(&provider, dir.path());
    editor.init(false);
    let session = editor.session(dir.path());
    let prompt = editor.send(
        "session/prompt",
        json!({"sessionId": session, "prompt": [
            {"type": "text", "text": "What is this?"},
            {"type": "image", "mimeType": "image/png", "data": PIXEL},
        ]}),
    );
    assert!(editor.response(prompt)["error"].is_object());
    let next = ask(&mut editor, &session, "Hi");
    assert_eq!(next["result"]["stopReason"], "end_turn", "{next}");
    let requests = provider.requests();
    assert!(messages_of(&requests[0]).contains(PIXEL));
    let told = messages_of(&requests[1]);
    assert!(
        told.contains("What is this?") && !told.contains(PIXEL),
        "{told}"
    );
    assert_eq!(editor.finish(), Some(0));
}

/// The same for words its filter stops: they stay out of the later prompts, which go through.
#[test]
fn a_prompt_the_provider_filters_does_not_end_the_session() {
    let dir = project();
    let provider = MockProvider::start(vec![
        Reply::status(
            400,
            r#"{"error":{"message":"stopped by our content filter"}}"#,
        ),
        Reply::text("Hello."),
    ]);
    let mut editor = Editor::start(&provider, dir.path());
    editor.init(false);
    let session = editor.session(dir.path());
    let refused = ask(&mut editor, &session, "Something the filter stops");
    assert!(refused["error"].is_object(), "{refused}");
    let next = ask(&mut editor, &session, "Hi");
    assert_eq!(next["result"]["stopReason"], "end_turn", "{next}");
    let told = messages_of(&provider.requests()[1]);
    assert!(
        told.contains("refused this message") && !told.contains("the filter stops"),
        "{told}"
    );
    assert_eq!(editor.finish(), Some(0));
}

/// A server that refuses the switch that turns thinking off is asked for the notes without it.
#[test]
fn notes_come_from_a_server_that_refuses_the_thinking_switch() {
    let dir = project();
    let provider = MockProvider::start(vec![
        Reply::status(400, TOO_LONG),
        Reply::status(400, r#"{"error":{"message":"unknown field"}}"#),
        Reply::text("NOTES: written without the switch"),
        Reply::text("Hello."),
    ]);
    let mut editor = Editor::with_env(&provider, dir.path(), &["-p", "vllm"], &[]);
    editor.init(false);
    let session = editor.session(dir.path());
    ask(&mut editor, &session, "First question");
    let next = ask(&mut editor, &session, "Hi");
    assert_eq!(next["result"]["stopReason"], "end_turn", "{next}");
    let requests = provider.requests();
    assert_ne!(requests[1], requests[2], "it was asked the same way again");
    assert_eq!(requests[1]["messages"], requests[2]["messages"]);
    assert!(messages_of(&requests[3]).contains("NOTES: written without the switch"));
    assert_eq!(editor.finish(), Some(0));
}
