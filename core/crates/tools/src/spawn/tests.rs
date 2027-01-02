use super::*;

#[test]
fn a_held_back_variable_is_found_in_any_case_only_on_windows() {
    let keys = ["DRAGGY_API_KEY".to_owned()];
    for any_case in [true, false] {
        assert!(is_named(OsStr::new("DRAGGY_API_KEY"), &keys, any_case));
        assert!(!is_named(OsStr::new("DRAGGY_API_KEYS"), &keys, any_case));
    }
    assert!(is_named(OsStr::new("draggy_api_key"), &keys, true));
    assert!(!is_named(OsStr::new("draggy_api_key"), &keys, false));
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn an_armed_server_starts_from_the_spawner_thread_with_the_app_hook_applied() {
    set_server_armer(|command| {
        command.env("DRAGGY_ARMED", "1");
    });
    let server =
        spawn_hidden_server("sh", &["-c", "echo \"$DRAGGY_ARMED\""], |_| {}).expect("starts");
    let out = server.wait_with_output().await.expect("runs");
    assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "1");
}

#[test]
fn pid_alive_sees_this_process_and_not_an_ended_one() {
    assert!(pid_alive(current_pid()));
    assert!(!pid_alive(0));
    assert!(!pid_alive(u32::MAX));
    let (program, args) = if cfg!(windows) {
        ("cmd", vec!["/c".to_owned(), "exit 0".to_owned()])
    } else {
        ("/bin/sh", vec!["-c".to_owned(), "exit 0".to_owned()])
    };
    let mut child = spawn_piped_blocking(Path::new(program), &args, None).expect("starts");
    let pid = child.id();
    child.wait().expect("ends");
    assert!(!pid_alive(pid));
}

/// An ended child nobody has waited for yet is a zombie: it has a pid but runs nothing.
#[cfg(target_os = "linux")]
#[test]
fn pid_alive_reads_a_zombie_as_ended() {
    let args = ["-c".to_owned(), "exit 0".to_owned()];
    let mut child = spawn_piped_blocking(Path::new("/bin/sh"), &args, None).expect("starts");
    let started = Instant::now();
    while pid_alive(child.id()) && started.elapsed() < Duration::from_secs(10) {
        std::thread::sleep(Duration::from_millis(20));
    }
    let stat = std::fs::read_to_string(format!("/proc/{}/stat", child.id()));
    assert!(!pid_alive(child.id()), "{stat:?}");
    assert!(
        stat.is_ok(),
        "the zombie keeps its /proc entry until it is waited for"
    );
    child.wait().expect("ends");
}

fn limits(limit: usize, head: usize, tail: usize) -> CaptureLimits {
    CaptureLimits { limit, head, tail }
}

#[test]
fn keeps_a_short_stream_whole() {
    let mut capture = Capture::new(limits(10, 3, 3));
    capture.push("abc");
    capture.push("def");
    assert_eq!(
        capture.finish(),
        Captured {
            head: "abcdef".into(),
            tail: String::new(),
            cut: 0
        }
    );
}

#[test]
fn keeps_the_start_and_a_rolling_end_past_the_limit() {
    let mut capture = Capture::new(limits(10, 3, 4));
    capture.push("0123456789");
    capture.push("ABCDEFGH");
    let captured = capture.finish();
    assert_eq!(captured.head, "012");
    assert_eq!(captured.tail, "EFGH");
    assert_eq!(captured.cut, 11);
    assert!(captured.is_cut());
}

#[test]
fn counts_characters_not_bytes() {
    let mut capture = Capture::new(limits(4, 2, 2));
    capture.push("éééééé");
    let captured = capture.finish();
    assert_eq!(captured.head, "éé");
    assert_eq!(captured.tail, "éé");
    assert_eq!(captured.cut, 2);
}

#[test]
fn unbounded_keeps_everything() {
    let mut capture = Capture::new(CaptureLimits::unbounded());
    capture.push(&"x".repeat(100_000));
    let captured = capture.finish();
    assert_eq!(captured.head.len(), 100_000);
    assert!(!captured.is_cut());
}

#[test]
fn a_character_split_across_reads_is_replaced_on_each_side() {
    // TS quirk: each read is decoded alone, so the two halves of "é" are two replacement characters.
    let bytes = "é!".as_bytes();
    let text = format!("{}{}", decode_read(&bytes[..1]), decode_read(&bytes[1..]));
    assert_eq!(text, "\u{FFFD}\u{FFFD}!");
}

#[test]
fn an_invalid_byte_becomes_a_replacement_character() {
    assert_eq!(decode_read(&[b'a', 0xff, b'b']), "a\u{FFFD}b");
}

#[test]
fn output_blocking_takes_an_empty_argument_list() {
    // Callers pass a bare `&[]`; a generic argument type cannot infer from it (E0283).
    let missing = output_blocking("draggy-no-such-program", &[]).expect_err("not on PATH");
    assert_eq!(missing.kind(), io::ErrorKind::NotFound);
}

#[cfg(unix)]
#[tokio::test]
async fn children_do_not_inherit_the_variable_the_app_set_for_itself() {
    withhold_from_children("DRAGGY_TEST_APP_ONLY");
    withhold_from_children("DRAGGY_TEST_APP_TOO");
    let script =
        r#"printf '%s|%s' "$DRAGGY_TEST_APP_ONLY$DRAGGY_TEST_APP_TOO" "$DRAGGY_TEST_USER""#;
    let env = [
        ("DRAGGY_TEST_APP_ONLY", "1"),
        ("DRAGGY_TEST_APP_TOO", "1"),
        ("DRAGGY_TEST_USER", "1"),
    ];
    let hidden = hidden_command("/bin/sh", &["-c", script], |command| {
        command.envs(env);
    })
    .output()
    .await
    .expect("sh runs");
    assert_eq!(String::from_utf8_lossy(&hidden.stdout), "|1");
    let mut replaced = hidden_command("/bin/sh", &["-c", script], |_| {});
    replaced.env_clear().envs(env);
    let replaced = spawn_command(replaced)
        .expect("sh runs")
        .wait_with_output()
        .await
        .expect("sh ends");
    assert_eq!(String::from_utf8_lossy(&replaced.stdout), "|1");
    let task = spawn_task_blocking(
        Path::new("/bin/sh"),
        &["-c".into(), script.into()],
        Path::new("/"),
        env.map(|(name, value)| (name.into(), value.into())),
    )
    .expect("sh runs")
    .wait_with_output()
    .expect("sh ends");
    assert_eq!(String::from_utf8_lossy(&task.stdout), "|1");
    let shell = crate::shell::command_env(env.map(|(name, value)| (name.into(), value.into())));
    assert!(shell.iter().all(|(name, _)| name != "DRAGGY_TEST_APP_ONLY"));
    assert!(shell.iter().any(|(name, _)| name == "DRAGGY_TEST_USER"));
}

#[tokio::test]
async fn cancel_wakes_every_waiter() {
    let token = CancelToken::new();
    let waiter = token.clone();
    let task = tokio::spawn(async move { waiter.cancelled().await });
    assert!(!token.is_cancelled());
    token.cancel();
    task.await.expect("waiter finishes");
    assert!(token.is_cancelled());
    token.cancelled().await;
}

#[tokio::test]
async fn run_returns_stdout_and_the_exit_code() {
    let output = run(
        "sh",
        &["-c", "printf hi; exit 4"],
        SpawnOptions {
            cwd: None,
            env: None,
            timeout: Duration::from_secs(20),
            cancel: CancelToken::new(),
            merge_output: false,
            capture: CaptureLimits::unbounded(),
        },
    )
    .await
    .expect("sh starts");
    assert_eq!(output.stdout.head, "hi");
    assert_eq!(output.exit_code, Some(4));
    assert!(!output.success());
}

#[tokio::test]
async fn kill_tree_ends_a_process_group() {
    let child = spawn_hidden("sh", &["-c", "sleep 30"], |_| {}).expect("sh starts");
    let pid = child.id().expect("pid is known before the wait");
    kill_tree(pid, false).await;
    let status = child.wait_with_output().await.expect("the child is reaped");
    assert!(!status.status.success());
}

#[cfg(unix)]
#[tokio::test]
async fn kill_tree_sigkills_a_group_that_ignores_sigterm_at_once() {
    use std::os::unix::process::ExitStatusExt;

    let mut child = spawn_hidden(
        "sh",
        &["-c", "trap '' TERM; echo ready; exec sleep 30"],
        |_| {},
    )
    .expect("sh starts");
    let pid = child.id().expect("pid is known before the wait");
    let mut stdout = child.stdout.take().expect("stdout is piped");
    let mut ready = [0u8; 6];
    stdout
        .read_exact(&mut ready)
        .await
        .expect("the trap is set before the kill");
    kill_tree(pid, false).await;
    let status = tokio::time::timeout(Duration::from_secs(1), child.wait())
        .await
        .expect("the group dies without a grace period")
        .expect("the child is reaped");
    assert_eq!(
        status.signal(),
        Some(nix::sys::signal::Signal::SIGKILL as i32)
    );
}

/// A shell that starts children without a pause is almost always inside a fork when the kill comes.
#[cfg(unix)]
#[tokio::test]
async fn kill_tree_leaves_no_child_forked_during_the_kill() {
    for round in 0..60 {
        let script = "echo ready; while :; do sleep 20 & done";
        let mut child = spawn_hidden("sh", &["-c", script], |_| {}).expect("sh starts");
        let pid = child.id().expect("pid is known before the wait");
        let mut stdout = child.stdout.take().expect("stdout is piped");
        let mut ready = [0u8; 6];
        stdout.read_exact(&mut ready).await.expect("sh is ready");
        tokio::time::sleep(Duration::from_micros(round * 50)).await;
        kill_tree(pid, false).await;
        // Every child holds the pipe, so it reaches its end only when none of them is left.
        let mut rest = Vec::new();
        let ended =
            tokio::time::timeout(Duration::from_secs(5), stdout.read_to_end(&mut rest)).await;
        if ended.is_err() {
            let _ = signal_group(pid, nix::sys::signal::Signal::SIGKILL);
        }
        assert!(ended.is_ok(), "a child outlived the kill in round {round}");
        child.wait().await.expect("the shell is reaped");
    }
}

#[cfg(unix)]
#[tokio::test]
async fn kill_tree_after_the_exit_sends_nothing() {
    use tokio::io::{AsyncBufReadExt, BufReader};

    // The shell exits, but its background sleep keeps the group and the pipe alive.
    let mut child = spawn_hidden("sh", &["-c", "sleep 30 & echo $!"], |_| {}).expect("sh starts");
    let pid = child.id().expect("pid is known before the wait");
    let mut stdout = BufReader::new(child.stdout.take().expect("stdout is piped"));
    let mut line = String::new();
    stdout
        .read_line(&mut line)
        .await
        .expect("the shell prints the sleep's pid");
    child.wait().await.expect("the shell exits");
    kill_tree(pid, true).await;
    let mut rest = Vec::new();
    let drained =
        tokio::time::timeout(Duration::from_millis(500), stdout.read_to_end(&mut rest)).await;
    if let Ok(sleep) = line.trim().parse::<i32>() {
        let _ = nix::sys::signal::kill(
            nix::unistd::Pid::from_raw(sleep),
            nix::sys::signal::Signal::SIGKILL,
        );
    }
    assert!(
        drained.is_err(),
        "a kill after the exit must leave the group running"
    );
}

/// A shell that ends at once and leaves `sleep` behind in its group, holding the output pipe.
#[cfg(unix)]
const LEAVES_A_PROGRAM: &str = "sleep 8 & echo $!";

#[cfg(unix)]
fn run_options(timeout: Duration, cancel: CancelToken) -> SpawnOptions {
    SpawnOptions {
        cwd: None,
        env: None,
        timeout,
        cancel,
        merge_output: true,
        capture: CaptureLimits::unbounded(),
    }
}

/// Whether the program whose pid a command printed ends within a second.
#[cfg(unix)]
async fn ended_soon(printed: &str) -> bool {
    let pid = printed.trim().parse().expect("the shell prints a pid");
    for _ in 0..50 {
        if !pid_alive(pid) {
            return true;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    false
}

#[cfg(unix)]
#[tokio::test]
async fn the_time_limit_ends_a_program_the_command_left_behind() {
    let started = Instant::now();
    let options = run_options(Duration::from_secs(1), CancelToken::new());
    let output = run("sh", &["-c", LEAVES_A_PROGRAM], options)
        .await
        .expect("sh runs");
    assert!(output.timed_out);
    assert!(started.elapsed() < Duration::from_secs(5), "{output:?}");
    assert!(ended_soon(&output.stdout.head).await);
}

#[cfg(unix)]
#[tokio::test]
async fn a_stop_ends_a_program_the_command_left_behind() {
    let started = Instant::now();
    let cancel = CancelToken::new();
    let options = run_options(Duration::from_secs(60), cancel.clone());
    let stop = async {
        tokio::time::sleep(Duration::from_secs(1)).await;
        cancel.cancel();
    };
    let args = ["-c", LEAVES_A_PROGRAM];
    let (output, ()) = tokio::join!(run("sh", &args, options), stop);
    let output = output.expect("sh runs");
    assert!(output.cancelled);
    assert!(started.elapsed() < Duration::from_secs(5), "{output:?}");
    assert!(ended_soon(&output.stdout.head).await);
}

/// `setsid` takes the program out of the command's group, so a stop may not touch it, and may not wait for it either.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn a_stop_does_not_wait_for_a_program_that_left_the_group() {
    let started = Instant::now();
    let options = run_options(Duration::from_secs(1), CancelToken::new());
    let output = run("sh", &["-c", "setsid sleep 8 & echo $!"], options)
        .await
        .expect("sh runs");
    assert!(output.timed_out);
    assert!(started.elapsed() < Duration::from_secs(6), "{output:?}");
}

/// The number of an ended command stays taken until it is collected, so a stop can't reach another program's group.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn an_ended_command_keeps_its_number_until_it_is_collected() {
    let mut child = spawn_hidden("sh", &["-c", "exit 3"], |_| {}).expect("sh starts");
    let pid = child.id().expect("pid is known before the wait");
    ended(&mut child).await;
    let stat = std::path::PathBuf::from(format!("/proc/{pid}/stat"));
    assert!(stat.exists() && !pid_alive(pid));
    let status = child.wait().await.expect("the child is collected");
    assert_eq!(status.code(), Some(3));
    assert!(!stat.exists());
}

#[cfg(unix)]
#[tokio::test]
async fn a_command_that_leaves_a_program_running_comes_back_and_hands_it_over() {
    let started = Instant::now();
    let options = run_options(Duration::from_secs(60), CancelToken::new());
    let command = "(sleep 2; echo later; sleep 30) & echo $!";
    let run = run_or_leave("sh", &["-c", command], options).await;
    let Ok(Run::Left(output, mut left)) = run else {
        panic!("the program was not handed over");
    };
    assert!(started.elapsed() < Duration::from_secs(2), "{output:?}");
    assert_eq!(left.next().await.as_deref(), Some("later\n"));
    drop(left);
    assert!(ended_soon(&output.stdout.head).await);
}

#[cfg(unix)]
#[tokio::test]
async fn a_command_that_leaves_nothing_just_ends() {
    let options = run_options(Duration::from_secs(20), CancelToken::new());
    let run = run_or_leave("sh", &["-c", "sleep 0.1 & echo hi; exit 4"], options).await;
    let Ok(Run::Ended(output)) = run else {
        panic!("nothing was left running");
    };
    assert_eq!(
        (output.stdout.head.as_str(), output.exit_code),
        ("hi\n", Some(4))
    );
}

/// Without an adopter nothing holds the number of an ended command, so what it started is waited for.
#[cfg(windows)]
#[tokio::test]
async fn without_an_adopter_a_command_leaves_nothing_over() {
    let options = run_options(Duration::from_secs(60), CancelToken::new());
    let command = "start /b ping -n 4 127.0.0.1";
    let run = run_or_leave("cmd", &["/c", command], options).await;
    assert!(matches!(run, Ok(Run::Ended(output)) if !output.timed_out));
}
