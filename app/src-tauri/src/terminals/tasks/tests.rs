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

/// The shell of the task has ended; what it started ignores the end of the terminal and runs on. macOS takes the
/// terminal away from every program once the shell ends, so nothing holds it there.
#[cfg(target_os = "linux")]
#[test]
fn stop_ends_what_a_task_left_running() {
    let (manager, events) = manager("left");
    let started = manager.start(&StartOptions {
        chat_id: "chat",
        cwd: &std::env::temp_dir(),
        command: "trap '' HUP; sleep 60 & echo pid=$!=",
        shell: Some("sh"),
        default_shell: None,
        cols: 120,
        rows: 30,
    });
    let task = started.unwrap_or_else(|error| panic!("{error}")).task;
    let id = task["id"].as_str().expect("an id").to_owned();
    let next = || {
        let event = events.recv_timeout(Duration::from_secs(20));
        event.expect("an event in time")
    };
    let mut said = String::new();
    while said.matches('=').count() < 2 {
        said.push_str(next()["chunk"].as_str().unwrap_or_default());
    }
    let pid: u32 = said.split('=').nth(1).unwrap().parse().expect("a number");
    // Long enough for the shell to have ended.
    std::thread::sleep(Duration::from_secs(1));
    assert!(draggy_tools::spawn::pid_alive(pid));
    assert_eq!(manager.list("chat")[0]["status"], json!("running"));

    manager.stop("chat", &id).expect("stops");
    let ended = loop {
        let event = next();
        if event["type"] == "ended" {
            break event;
        }
    };
    assert_eq!(ended["task"]["status"], json!("stopped"), "{ended}");
    assert!(pipe::left_tests::is_gone(pid));
}

#[test]
fn forget_stops_what_still_runs_and_drops_it_once_it_has_ended() {
    let (manager, events) = manager("forget-running");
    let (tx, killed) = mpsc::channel();
    let tx = Mutex::new(tx);
    let kill = move || {
        let _ = tx.lock().unwrap().send(());
    };
    let adopted = manager
        .adopt("c", "x", "cmd", "hello\n", kill)
        .expect("adopt");
    let log = manager.lock().tasks["c/t1"]
        .log_path
        .clone()
        .expect("a log");
    manager.forget("c");
    assert_eq!(killed.try_recv(), Ok(()));
    assert!(manager.list("c").is_empty());

    adopted.push("last words\n");
    adopted.exit(Exit::default());
    assert!(manager.lock().tasks.is_empty());
    assert!(!log.exists());
    assert!(manager.take_inbox("c").is_empty());
    assert!(events.try_iter().all(|event| event["type"] != "ended"));
}

#[test]
fn a_wait_looks_only_at_what_comes_after_it_began() {
    let (manager, _rx) = manager("wait-new");
    let adopted = manager
        .adopt("c", "x", "cmd", "ready ", || {})
        .expect("adopt");
    let abort = CancelToken::new();
    let wait = |until| {
        let waited = manager.wait("c", "t1", 1.0, Some(until), &abort);
        tauri::async_runtime::block_on(waited).expect("wait").reason
    };
    assert_eq!(wait("ready"), "timeout");
    let writer = std::thread::spawn(move || {
        for piece in ["été 1\n", "été 2\n", "do", "ne\n"] {
            std::thread::sleep(Duration::from_millis(20));
            adopted.push(piece);
        }
    });
    assert_eq!(wait("1\\nété 2\\ndone"), "matched");
    writer.join().expect("writer");
}

/// Each stop comes when the task is on the list already, but the program it is for has only just started.
#[cfg(unix)]
#[test]
fn a_stop_that_comes_while_a_task_starts_ends_it() {
    let stops: [fn(&Manager); 3] = [
        |manager| drop(manager.stop("chat", "t1").expect("stops")),
        Manager::stop_all,
        |manager| manager.forget("chat"),
    ];
    for stop in stops {
        let (manager, _events) = manager("starting");
        let uid = manager
            .register("chat", "x", "sh", Mode::Pipe, Handle::None)
            .expect("a place");
        stop(&manager);
        let folder = tempfile::tempdir().expect("a temp folder");
        let env = shells::build_env(&[]);
        let args = ["-c".to_owned(), "echo $$ > pid; exec sleep 60".to_owned()];
        let plain = Plain::direct(&Spawn {
            file: Path::new("/bin/sh"),
            args: &args,
            verbatim: false,
            cwd: folder.path(),
            env: &env,
        });
        tauri::async_runtime::block_on(async { manager.begin_piped(&uid, &plain) });

        let started = std::time::Instant::now();
        let runs = || {
            let state = manager.lock();
            let task = state.tasks.get(&uid);
            task.is_some_and(|task| task.status == Status::Running)
        };
        while runs() && started.elapsed() < Duration::from_secs(20) {
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(!runs());
        let pid = fs::read_to_string(folder.path().join("pid")).unwrap_or_default();
        if let Ok(pid) = pid.trim().parse() {
            assert!(pipe::left_tests::is_gone(pid));
        }
    }
}

/// A pane that listens first and then reads can tell which pieces the reading already held.
#[test]
fn every_piece_of_output_says_where_it_ends() {
    let (manager, events) = manager("places");
    let adopted = manager.adopt("c", "x", "sh", "é1\n", || {}).expect("adopt");
    let shown = manager.snapshot("c/t1").expect("a snapshot");
    adopted.push("two\n");
    let totals: Vec<Value> = events
        .try_iter()
        .filter(|event| event["type"] == "output")
        .map(|event| event["total"].clone())
        .collect();
    assert_eq!(shown["total"], json!(3));
    assert_eq!(totals, [json!(3), json!(7)]);
}
