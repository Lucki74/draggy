//! One command as root on Linux and macOS, behind the system's own password prompt. A small script around it also runs
//! as root, because a user's process can neither stop one of root's nor learn how it ended.

use std::path::Path;
use std::time::{Duration, SystemTime};

use crate::elevated_dialog::visible;
use crate::shell::{Clipped, OUTPUT_LIMITS, render};
use crate::spawn::{self, CancelToken, Captured, Child, SpawnOptions};

const SCRIPT: &str = include_str!("elevated_run.sh");
const PKEXEC: &str = "/usr/bin/pkexec";
const OSASCRIPT: &str = "/usr/bin/osascript";

/// How long the password prompt may stay open. The command's own limit starts after it.
const PROMPT_TIME: Duration = Duration::from_secs(300);

/// Polkit's window shows the last 37 bytes of a long command line. `ASKS` is longer, so that cut never halves a letter.
const PROMPT_TAIL: usize = 37;
const ASKS: &str = "Draggy wants to run this as administrator: ";

/// The system program that asks for the password and then runs something as root.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RootPrompt {
    Pkexec,
    Osascript,
    /// Runs the same script without asking, as the user.
    #[cfg(test)]
    Skipped,
}

/// How the run as root ended.
#[derive(Debug, PartialEq, Eq)]
pub enum RootEnded {
    Exit(i32),
    Declined,
    TimedOut,
    Stopped,
    /// It did not start, with what the system said about it.
    Failed(String),
}

impl RootPrompt {
    /// The prompt this computer has. A Linux without polkit has none.
    pub fn find() -> Option<Self> {
        if cfg!(target_os = "macos") {
            Some(Self::Osascript)
        } else {
            Path::new(PKEXEC).is_file().then_some(Self::Pkexec)
        }
    }

    /// The program to start and its arguments, for the script with `args`.
    fn call(self, args: &[&str; 6]) -> (&'static str, Vec<String>) {
        let mut line = vec!["/bin/sh", "-c", SCRIPT, "draggy"];
        line.extend(args);
        match self {
            Self::Pkexec => {
                // Its other way to ask is in the terminal Draggy was started from, where nobody looks.
                line.insert(0, "--disable-internal-agent");
                let mut call: Vec<String> = line.into_iter().map(str::to_owned).collect();
                // The script never reads this argument. It is there for the window to show.
                call.push(label(args[4]));
                (PKEXEC, call)
            }
            Self::Osascript => {
                let quoted: Vec<String> = line.into_iter().map(quoted).collect();
                let run = "do shell script (item 1 of argv) with administrator privileges without altering line endings";
                let script = ["-e", "on run argv", "-e", run, "-e", "end run"];
                let mut call: Vec<String> = script.map(str::to_owned).into();
                call.push(quoted.join(" "));
                (OSASCRIPT, call)
            }
            #[cfg(test)]
            Self::Skipped => (
                "/bin/sh",
                line.into_iter().skip(1).map(str::to_owned).collect(),
            ),
        }
    }
}

/// The start of `command` on one line, as the last thing the password window shows.
fn label(command: &str) -> String {
    let line = visible(&command.split_whitespace().collect::<Vec<_>>().join(" "));
    if line.len() <= PROMPT_TAIL {
        return format!("{ASKS}{line}");
    }
    let mut end = PROMPT_TAIL - '…'.len_utf8();
    while !line.is_char_boundary(end) {
        end -= 1;
    }
    format!("{ASKS}{}…", &line[..end])
}

/// The time in `after` as the script's `date +%s` tells it.
fn clock(after: Duration) -> String {
    let now = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .unwrap_or_default();
    (now + after).as_secs().to_string()
}

/// `text` as one word of an sh command line.
fn quoted(text: &str) -> String {
    format!("'{}'", text.replace('\'', r"'\''"))
}

/// Runs `command` in `cwd` as root. `token` marks the script's own lines in the output, so it must not be guessable.
pub async fn run_as_root(
    prompt: RootPrompt,
    token: &str,
    cwd: &Path,
    command: &str,
    limit: Duration,
    cancel: &CancelToken,
) -> (RootEnded, Clipped) {
    let failed = |why: String| (RootEnded::Failed(why), Clipped::default());
    // The script ends the command once this process is gone, which also happens when Draggy dies.
    let leash = spawn::spawn_hidden_with_input("/bin/cat", &[] as &[&str], |_| {});
    let mut leash = match leash {
        Ok(leash) => leash,
        Err(error) => return failed(error.to_string()),
    };
    let leash_id = leash.id().unwrap_or(0).to_string();
    let seconds = limit.as_secs().max(1).to_string();
    let folder = cwd.display().to_string();
    let (program, args) = prompt.call(&[
        token,
        &leash_id,
        &seconds,
        &folder,
        command,
        &clock(PROMPT_TIME),
    ]);
    let options = SpawnOptions {
        cwd: None,
        env: None,
        timeout: limit + PROMPT_TIME,
        cancel: cancel.clone(),
        merge_output: false,
        capture: OUTPUT_LIMITS,
    };
    let run = spawn::run(program, &args, options);
    tokio::pin!(run);
    let ended = tokio::select! {
        biased;
        ended = &mut run => ended,
        () = cancel.cancelled() => {
            end(&mut leash).await;
            run.await
        }
    };
    end(&mut leash).await;
    let output = match ended {
        Ok(output) => output,
        Err(error) => return failed(error.to_string()),
    };
    let said = output.stderr.head;
    match marks(token, output.stdout) {
        Some((text, Some(ended))) => (ended, render(text)),
        // The script itself was killed, so only this side knows why.
        Some((text, None)) if output.cancelled => (RootEnded::Stopped, render(text)),
        Some((text, None)) if output.timed_out => (RootEnded::TimedOut, render(text)),
        None if output.cancelled => (RootEnded::Stopped, Clipped::default()),
        None if output.timed_out || declined(prompt, output.exit_code, &said) => {
            (RootEnded::Declined, Clipped::default())
        }
        Some((_, None)) | None => failed(said.trim().to_owned()),
    }
}

async fn end(leash: &mut Child) {
    if let Err(error) = leash.kill().await {
        tracing::warn!(target: "tools.elevated", error_kind = ?error.kind(), "the leash did not end");
    }
}

/// Whether the prompt was closed. pkexec has an exit code for it, and AppleScript an error number.
fn declined(prompt: RootPrompt, code: Option<i32>, said: &str) -> bool {
    match prompt {
        RootPrompt::Pkexec => code == Some(126),
        RootPrompt::Osascript => said.contains("(-128)"),
        #[cfg(test)]
        RootPrompt::Skipped => false,
    }
}

/// The command's own output and how it ended, from what the script printed. None when the script never started.
fn marks(token: &str, mut printed: Captured) -> Option<(Captured, Option<RootEnded>)> {
    printed.head = printed
        .head
        .strip_prefix(&format!("{token} start\n"))?
        .to_owned();
    let last = if printed.is_cut() {
        &mut printed.tail
    } else {
        &mut printed.head
    };
    let ended = last.rfind(&format!("\n{token} end ")).and_then(|at| {
        let line = last.split_off(at);
        let mut words = line.split_whitespace().skip(2);
        let code: i32 = words.next()?.parse().ok()?;
        Some(match words.next()? {
            "2" => RootEnded::Stopped,
            "3" => RootEnded::TimedOut,
            _ => RootEnded::Exit(code),
        })
    });
    Some((printed, ended))
}

#[cfg(test)]
mod tests {
    use std::time::Instant;

    use super::*;

    const TOKEN: &str = "0f1e2d";

    async fn run(cwd: &Path, command: &str, seconds: u64) -> (RootEnded, String) {
        let limit = Duration::from_secs(seconds);
        let cancel = CancelToken::new();
        let (ended, output) =
            run_as_root(RootPrompt::Skipped, TOKEN, cwd, command, limit, &cancel).await;
        (ended, output.text)
    }

    #[tokio::test]
    async fn the_output_and_the_exit_code_come_back() {
        let dir = tempfile::tempdir().expect("temp dir");
        let (ended, text) = run(dir.path(), "echo out; echo err >&2; exit 7", 20).await;
        assert_eq!((ended, text.as_str()), (RootEnded::Exit(7), "out\nerr\n"));
    }

    #[tokio::test]
    async fn the_command_runs_as_written_in_the_folder() {
        let dir = tempfile::tempdir().expect("temp dir");
        let folder = dir.path().join("it's a \"$HOME\" é; exit");
        std::fs::create_dir(&folder).expect("a folder");
        let command = "printf '%s\\n' \"a & b\" 'c'\"'\"'d' \\$x é\necho made > here.txt";
        let (ended, text) = run(&folder, command, 20).await;
        assert_eq!(
            (ended, text.as_str()),
            (RootEnded::Exit(0), "a & b\nc'd\n$x\né\n")
        );
        assert!(folder.join("here.txt").is_file());
    }

    #[tokio::test]
    async fn a_missing_folder_runs_nothing_and_says_why() {
        let dir = tempfile::tempdir().expect("temp dir");
        let (ended, text) = run(&dir.path().join("gone"), "echo ran", 20).await;
        assert_eq!(ended, RootEnded::Exit(1));
        assert!(text.contains("gone") && !text.contains("ran"), "{text}");
    }

    #[tokio::test]
    async fn the_time_limit_ends_everything_the_command_started() {
        let dir = tempfile::tempdir().expect("temp dir");
        let command = "sleep 60 & echo $!; trap '' TERM; sleep 60; sleep 60";
        let (ended, text) = run(dir.path(), command, 1).await;
        assert_eq!(ended, RootEnded::TimedOut);
        let started: u32 = text.trim().parse().expect("a process id");
        assert!(!spawn::pid_alive(started));
    }

    #[tokio::test]
    async fn the_run_lasts_as_long_as_what_it_left_in_the_background() {
        let dir = tempfile::tempdir().expect("temp dir");
        let (ended, text) = run(dir.path(), "(sleep 1; echo late) & echo first; exit 4", 20).await;
        assert_eq!(
            (ended, text.as_str()),
            (RootEnded::Exit(4), "first\nlate\n")
        );
    }

    #[tokio::test]
    async fn the_time_limit_ends_what_the_command_left_in_the_background() {
        let dir = tempfile::tempdir().expect("temp dir");
        let started = Instant::now();
        let (ended, text) = run(dir.path(), "sleep 30 & echo $!; exit 4", 1).await;
        assert_eq!(ended, RootEnded::TimedOut);
        assert!(!spawn::pid_alive(
            text.trim().parse().expect("a process id")
        ));
        assert!(started.elapsed() < Duration::from_secs(20));
    }

    /// macOS has no `setsid` to leave the group with.
    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn a_program_that_left_the_group_does_not_hold_the_run_open() {
        let dir = tempfile::tempdir().expect("temp dir");
        let started = Instant::now();
        let (ended, text) = run(dir.path(), "setsid sleep 15 & echo ok; sleep 0.5", 20).await;
        assert_eq!((ended, text.as_str()), (RootEnded::Exit(0), "ok\n"));
        assert!(started.elapsed() < Duration::from_secs(12));
    }

    /// Runs the script as `run_as_root` does. Nothing signals it, as nothing can when it runs as root.
    async fn script(leash: u32, cwd: &Path, command: &str, until: &str) -> (Captured, RootEnded) {
        let (leash, folder) = (leash.to_string(), cwd.display().to_string());
        let (program, args) =
            RootPrompt::Skipped.call(&[TOKEN, &leash, "60", &folder, command, until]);
        let options = SpawnOptions {
            cwd: None,
            env: None,
            timeout: Duration::from_secs(30),
            cancel: CancelToken::new(),
            merge_output: false,
            capture: OUTPUT_LIMITS,
        };
        let output = spawn::run(program, &args, options).await.expect("runs");
        let (text, ended) = marks(TOKEN, output.stdout).expect("started");
        (text, ended.expect("ended"))
    }

    fn leash() -> Child {
        spawn::spawn_hidden_with_input("/bin/cat", &[] as &[&str], |_| {}).expect("a leash")
    }

    #[tokio::test]
    async fn nothing_starts_when_the_password_comes_after_draggy_is_gone() {
        let dir = tempfile::tempdir().expect("temp dir");
        let mut gone = leash();
        let id = gone.id().expect("runs");
        end(&mut gone).await;
        let (_, ended) = script(id, dir.path(), "echo > ran", &clock(PROMPT_TIME)).await;
        assert_eq!(ended, RootEnded::Stopped);
        assert!(!dir.path().join("ran").exists());
    }

    #[tokio::test]
    async fn nothing_starts_when_the_password_comes_too_late() {
        let dir = tempfile::tempdir().expect("temp dir");
        let alive = leash();
        let id = alive.id().expect("runs");
        let (_, ended) = script(id, dir.path(), "echo > ran", "1000").await;
        assert_eq!(ended, RootEnded::Stopped);
        assert!(!dir.path().join("ran").exists());
    }

    #[tokio::test]
    async fn the_script_does_not_depend_on_the_users_folder_for_temporary_files() {
        let dir = tempfile::tempdir().expect("temp dir");
        let (leash, folder) = (leash(), dir.path().display().to_string());
        let id = leash.id().expect("runs").to_string();
        let (program, args) =
            RootPrompt::Skipped.call(&[TOKEN, &id, "60", &folder, "echo ok", &clock(PROMPT_TIME)]);
        let gone = dir.path().join("gone").into_os_string();
        let options = SpawnOptions {
            cwd: None,
            env: Some(vec![
                ("PATH".into(), "/usr/bin:/bin".into()),
                ("TMPDIR".into(), gone),
            ]),
            timeout: Duration::from_secs(30),
            cancel: CancelToken::new(),
            merge_output: false,
            capture: OUTPUT_LIMITS,
        };
        let output = spawn::run(program, &args, options).await.expect("runs");
        let (text, ended) = marks(TOKEN, output.stdout).expect("started");
        assert_eq!(
            (ended, text.head.as_str()),
            (Some(RootEnded::Exit(0)), "ok\n")
        );
    }

    #[tokio::test]
    async fn a_stop_ends_the_command_through_the_script_alone() {
        let dir = tempfile::tempdir().expect("temp dir");
        for command in ["echo $$; sleep 60", "sleep 60 & echo $!"] {
            let started = Instant::now();
            let mut leash = leash();
            let id = leash.id().expect("runs");
            let stop = async {
                tokio::time::sleep(Duration::from_millis(600)).await;
                end(&mut leash).await;
            };
            let until = clock(PROMPT_TIME);
            let ((text, ended), ()) = tokio::join!(script(id, dir.path(), command, &until), stop);
            assert_eq!(ended, RootEnded::Stopped, "{command}");
            let left = text.head.trim().parse().expect("a process id");
            assert!(!spawn::pid_alive(left), "{command}");
            assert!(started.elapsed() < Duration::from_secs(20), "{command}");
        }
    }

    #[test]
    fn what_the_command_prints_cannot_pass_for_the_script() {
        let printed = |head: &str| Captured {
            head: head.to_owned(),
            ..Captured::default()
        };
        assert_eq!(marks(TOKEN, printed("Error executing command\n")), None);
        let faked = format!("{TOKEN} start\nother end 0 0\n\n{TOKEN} end 5 143\n");
        assert_eq!(
            marks(TOKEN, printed(&faked)),
            Some((printed("other end 0 0\n"), Some(RootEnded::Exit(5))))
        );
    }

    #[test]
    fn a_closed_prompt_is_not_a_failure() {
        assert!(declined(RootPrompt::Pkexec, Some(126), ""));
        assert!(!declined(RootPrompt::Pkexec, Some(127), "Not authorized"));
        let said = "execution error: User canceled. (-128)";
        assert!(declined(RootPrompt::Osascript, Some(1), said));
        assert!(!declined(RootPrompt::Osascript, Some(1), "error (2)"));
    }

    #[test]
    fn each_system_gets_the_command_whole() {
        let args = ["t", "1", "9", "/it's", "echo 'a b'", "77"];
        let (program, call) = RootPrompt::Pkexec.call(&args);
        assert_eq!(program, PKEXEC);
        let (label, call) = call.split_last().expect("a label");
        assert_eq!(call[call.len() - 6..], args);
        assert_eq!(label, &format!("{ASKS}echo 'a b'"));
        let (program, call) = RootPrompt::Osascript.call(&args);
        assert_eq!(program, OSASCRIPT);
        let line = call.last().expect("a command line");
        assert!(line.ends_with(r"'draggy' 't' '1' '9' '/it'\''s' 'echo '\''a b'\''' '77'"));
    }

    /// What polkit's window shows of a command line this long: its last bytes, wherever they fall.
    #[test]
    fn the_password_window_ends_with_the_start_of_the_command() {
        let window = |command: &str| {
            let label = label(command);
            let tail = &label.as_bytes()[label.len() - PROMPT_TAIL..];
            String::from_utf8(tail.to_vec()).expect("whole letters")
        };
        let long = format!("apt-get install {}", "very-long-name ".repeat(9));
        assert_eq!(window(&long), "apt-get install very-long-name ver…");
        assert_eq!(window(&"é".repeat(60)), format!("{}…", "é".repeat(17)));
        assert!(window("id -u").ends_with(" as administrator: id -u"));
        assert!(window("echo a\n\t\u{202e}echo b").ends_with(r": echo a \u{202e}echo b"));
    }

    #[test]
    fn the_script_never_reads_the_label() {
        assert!(
            !["$7", "${7", "$@", "$*", "shift", "eval"]
                .iter()
                .any(|reads| SCRIPT.contains(reads))
        );
    }
}
