use super::*;
use std::sync::mpsc;

/// A manager whose log folder is removed when the test ends.
struct TestManager {
    manager: Manager,
    _logs: tempfile::TempDir,
}

impl std::ops::Deref for TestManager {
    type Target = Manager;
    fn deref(&self) -> &Manager {
        &self.manager
    }
}

fn manager(tag: &str) -> (TestManager, mpsc::Receiver<Value>) {
    let (tx, rx) = mpsc::channel();
    let logs = tempfile::Builder::new()
        .prefix(&format!("draggy-tasks-{tag}-"))
        .tempdir()
        .expect("a temp folder");
    let manager = Manager::new(Some(logs.path().to_path_buf()), move |event| {
        let _ = tx.send(event);
    });
    (
        TestManager {
            manager,
            _logs: logs,
        },
        rx,
    )
}

fn start(manager: &Manager, chat: &str, command: &str) -> Result<Started, String> {
    manager.start(&StartOptions {
        chat_id: chat,
        cwd: &std::env::temp_dir(),
        command,
        shell: Some("cmd"),
        default_shell: None,
        cols: 120,
        rows: 30,
    })
}

#[cfg(windows)]
fn wait_status(manager: &Manager, chat: &str, id: &str) -> Value {
    for _ in 0..600 {
        let task = manager
            .output(chat, id, &OutputOptions::default())
            .expect("output")["task"]
            .clone();
        if task["status"] != "running" {
            return task;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    panic!("task did not end");
}

#[test]
fn rejects_empty_and_oversized_commands() {
    let (manager, _rx) = manager("reject");
    assert_eq!(
        start(&manager, "c", "   ").err().as_deref(),
        Some("No command was given.")
    );
    let long = "x".repeat(MAX_COMMAND_CHARS + 1);
    assert_eq!(
        start(&manager, "c", &long).err().as_deref(),
        Some("That command is too long to run.")
    );
}

#[test]
fn a_missing_folder_is_reported() {
    let (manager, _rx) = manager("folder");
    let missing = std::env::temp_dir().join("draggy-tasks-no-such-folder-xyz");
    let error = manager
        .start(&StartOptions {
            chat_id: "c",
            cwd: &missing,
            command: "echo hi",
            shell: None,
            default_shell: None,
            cols: 120,
            rows: 30,
        })
        .err();
    assert_eq!(
        error.as_deref(),
        Some("The project folder is not available.")
    );
}

#[test]
fn unknown_tasks_name_the_list_tool() {
    let (manager, _rx) = manager("unknown");
    let error = manager.stop("c", "t9").expect_err("unknown");
    assert_eq!(
        error,
        "There is no task t9 in this chat. Use task_list to see them."
    );
    assert!(manager.list("c").is_empty());
    assert!(!manager.has_running("c"));
}

#[cfg(windows)]
#[test]
fn a_real_command_reports_its_output_and_exit_code() {
    let (manager, rx) = manager("exit");
    let started = start(&manager, "c", "echo hi & exit 2").expect("start");
    assert_eq!(started.task["id"], "t1");
    let task = wait_status(&manager, "c", "t1");
    assert_eq!(task["status"], "failed");
    assert_eq!(task["exitCode"], 2);
    let read = manager
        .output(
            "c",
            "t1",
            &OutputOptions {
                since: Some(0.0),
                ..OutputOptions::default()
            },
        )
        .expect("output");
    assert!(read["output"].as_str().unwrap_or_default().contains("hi"));
    let inbox = manager.take_inbox("c");
    assert_eq!(inbox.len(), 1);
    assert!(manager.take_inbox("c").is_empty());
    assert!(rx.try_iter().any(|event| event["type"] == "ended"));
}

#[cfg(windows)]
#[test]
fn the_chat_cap_is_enforced_per_chat() {
    let (manager, _rx) = manager("cap");
    for _ in 0..MAX_RUNNING_PER_CHAT {
        start(&manager, "cap", "ping -n 30 127.0.0.1 > nul").expect("start");
    }
    let error = start(&manager, "cap", "echo no").err().expect("capped");
    assert!(error.starts_with("This chat already has 5 background tasks running:"));
    start(&manager, "other", "echo yes").expect("another chat is not capped");
    manager.stop_all();
}

#[cfg(windows)]
#[test]
fn stop_ends_a_long_command_as_stopped() {
    let (manager, _rx) = manager("stop");
    start(&manager, "c", "ping -n 30 127.0.0.1 > nul").expect("start");
    manager.stop("c", "t1").expect("stop");
    let task = wait_status(&manager, "c", "t1");
    assert_eq!(task["status"], "stopped");
    assert!(manager.take_inbox("c").is_empty());
    let again = manager.stop("c", "t1").expect("stop again");
    assert_eq!(again["alreadyEnded"], true);
}

#[test]
fn grep_and_tail_read_from_the_start() {
    let (manager, _rx) = manager("grep");
    let adopted = manager
        .adopt("c", "build", "cmd", "one\ntwo error\nthree\n", || {})
        .expect("adopt");
    adopted.push("four error\n");
    let grep = manager
        .output(
            "c",
            "t1",
            &OutputOptions {
                grep: Some("error".into()),
                ..OutputOptions::default()
            },
        )
        .expect("grep");
    let text = grep["output"].as_str().unwrap_or_default();
    assert!(
        text.contains("2: two error") && text.contains("4: four error"),
        "{text}"
    );
    let tail = manager
        .output(
            "c",
            "t1",
            &OutputOptions {
                tail: Some(1.0),
                ..OutputOptions::default()
            },
        )
        .expect("tail");
    assert_eq!(tail["output"], "four error");
    adopted.exit(Exit {
        code: Some(0),
        ..Exit::default()
    });
    assert_eq!(manager.list("c")[0]["status"], "exited");
}

#[test]
fn an_invalid_pattern_is_an_error() {
    let (manager, _rx) = manager("pattern");
    let adopted = manager.adopt("c", "x", "cmd", "", || {}).expect("adopt");
    let error = manager
        .output(
            "c",
            "t1",
            &OutputOptions {
                grep: Some("(".into()),
                ..OutputOptions::default()
            },
        )
        .expect_err("invalid");
    assert_eq!(error, "That pattern is not a valid regular expression.");
    adopted.exit(Exit::default());
}

#[test]
fn wait_returns_on_timeout_or_a_match() {
    let (manager, _rx) = manager("wait");
    let adopted = manager.adopt("c", "x", "cmd", "", || {}).expect("adopt");
    let abort = CancelToken::new();
    let writer = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(100));
        adopted.push("ready\n");
        adopted
    });
    let matched =
        tauri::async_runtime::block_on(manager.wait("c", "t1", 5.0, Some("READY"), &abort))
            .expect("wait");
    assert_eq!(matched.reason, "matched");
    let adopted = writer.join().expect("writer");
    let timed =
        tauri::async_runtime::block_on(manager.wait("c", "t1", 1.0, None, &abort)).expect("wait");
    assert_eq!(timed.reason, "timeout");
    adopted.exit(Exit::default());
    let ended =
        tauri::async_runtime::block_on(manager.wait("c", "t1", 5.0, None, &abort)).expect("wait");
    assert_eq!(ended.reason, "ended");
}

#[test]
fn forget_drops_finished_tasks_and_their_logs() {
    let (manager, _rx) = manager("forget");
    let adopted = manager
        .adopt("c", "x", "cmd", "hello\n", || {})
        .expect("adopt");
    adopted.exit(Exit::default());
    manager.forget("c");
    assert!(manager.list("c").is_empty());
}

#[test]
fn stop_all_removes_the_log_folder() {
    let (manager, _rx) = manager("stopall");
    let adopted = manager
        .adopt("c", "x", "cmd", "hello\n", || {})
        .expect("adopt");
    let dir = manager.inner.log_dir.clone().expect("dir");
    assert!(dir.exists());
    manager.stop_all();
    assert!(!dir.exists());
    adopted.exit(Exit::default());
}

#[cfg(windows)]
#[test]
fn pty_runs_a_quoted_cmd_line() {
    let (manager, _rx) = manager("pty-quotes");
    let started = start(&manager, "c", "echo \"a b\" & exit 0").expect("start");
    let id = started.task["id"].as_str().expect("id").to_owned();
    let task = wait_status(&manager, "c", &id);
    assert_eq!(task["exitCode"], 0);
    let read = manager
        .output(
            "c",
            &id,
            &OutputOptions {
                since: Some(0.0),
                ..OutputOptions::default()
            },
        )
        .expect("output");
    assert!(read["output"].as_str().unwrap_or_default().contains("a b"));
}
