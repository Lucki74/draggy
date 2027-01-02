//! Interactive shells on a pseudo-terminal (ConPTY through portable-pty). Each session is minted here; output
//! and exits reach the caller through the callbacks given to `open`.

use std::collections::{BTreeMap, HashMap};
use std::io::{Read, Write};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, LazyLock, Mutex, MutexGuard, PoisonError, mpsc};
#[cfg(unix)]
use std::thread::JoinHandle;
#[cfg(unix)]
use std::time::{Duration, Instant};

use draggy_tools::shells::{PosixRuntime, posix_runtime};
#[cfg(unix)]
use draggy_tools::spawn::STOP_GRACE;
use portable_pty::{ChildKiller, CommandBuilder, MasterPty, PtySize, native_pty_system};
use regex::Regex;

use super::processes::{at_work, processes};
use super::sanitize::Sanitizer;

pub const MAX_SESSIONS: usize = 8;
pub const MAX_WRITE_CHARS: usize = 65_536;
/// How often a terminal whose shell has ended looks whether what it left running has ended too.
#[cfg(unix)]
const LEFT_LOOK: Duration = Duration::from_millis(50);

/// Variables that usually hold a credential. A shell the user types into does not need them.
static SECRET_ENV: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?i)(^|_)(API_?KEY|APIKEY|TOKEN|SECRET|PASSWORD|PASSWD|PRIVATE_?KEY|ACCESS_?KEY|CREDENTIALS?|AUTH)(_|$)|^(ANTHROPIC|OPENAI|GEMINI|GOOGLE_API|AWS_SECRET|AZURE_CLIENT_SECRET|NPM_CONFIG__AUTH)",
    )
    .expect("secret names")
});

pub fn is_secret(name: &str) -> bool {
    SECRET_ENV.is_match(name)
}

struct Session {
    master: Box<dyn MasterPty + Send>,
    /// What to type, in order, for the thread that writes it. A program that does not read holds up only that thread.
    input: mpsc::Sender<Vec<u8>>,
    killer: Box<dyn ChildKiller + Send + Sync>,
    pid: Option<u32>,
    runtime: Option<PosixRuntime>,
    closed: Arc<AtomicBool>,
    /// When `kill` was first asked for.
    #[cfg(unix)]
    stopped: Option<Instant>,
}

type Sessions = Arc<Mutex<HashMap<String, Session>>>;

pub struct Host {
    sessions: Sessions,
    cap: usize,
}

impl Default for Host {
    /// The user's terminals, at most eight at once.
    fn default() -> Self {
        Self {
            sessions: Sessions::default(),
            cap: MAX_SESSIONS,
        }
    }
}

fn lock(sessions: &Sessions) -> MutexGuard<'_, HashMap<String, Session>> {
    sessions.lock().unwrap_or_else(PoisonError::into_inner)
}

/// A terminal size from the renderer: whole numbers within the limits, the default when missing.
pub fn clamp(value: Option<f64>, min: u16, max: u16, fallback: u16) -> u16 {
    match value {
        Some(number) if number.is_finite() => {
            number.round().clamp(f64::from(min), f64::from(max)) as u16
        }
        _ => fallback,
    }
}

fn size(cols: u16, rows: u16) -> PtySize {
    PtySize {
        rows,
        cols,
        pixel_width: 0,
        pixel_height: 0,
    }
}

/// Why a terminal did not open. `Unavailable` means this computer has no pseudo-terminal at all.
#[derive(Debug, PartialEq, Eq)]
pub enum OpenError {
    Unavailable,
    Failed(String),
}

/// A program to start on a terminal, with the whole environment it gets.
pub struct Launch<'a> {
    pub file: &'a Path,
    pub args: &'a [String],
    pub cwd: &'a Path,
    pub env: &'a BTreeMap<String, String>,
    pub cols: u16,
    pub rows: u16,
    /// Leaves out variables that hold a credential, for a shell the user types into.
    pub scrub_secrets: bool,
}

/// ConPTY asks where the cursor is when it starts and waits for the answer. Nothing may be listening yet (a
/// background task never has a terminal), so the host answers that first query itself.
const CURSOR_QUERY: &str = "\u{1b}[6n";

fn answer_cursor(sessions: &Sessions, id: &str) {
    if let Some(session) = lock(sessions).get(id) {
        let _ = session.input.send(b"\x1b[1;1R".to_vec());
    }
}

/// The thread that types into one terminal, until its session is gone or the terminal takes no more. It owns the
/// writer, since closing that can wait for the program too.
fn type_into(mut writer: Box<dyn Write + Send>) -> mpsc::Sender<Vec<u8>> {
    let (input, waiting) = mpsc::channel::<Vec<u8>>();
    std::thread::spawn(move || {
        for data in waiting {
            if writer
                .write_all(&data)
                .and_then(|()| writer.flush())
                .is_err()
            {
                break;
            }
        }
    });
    input
}

/// The text in `carry`, leaving only a sequence cut at the end of the read for the next one.
/// A byte that can never be valid becomes U+FFFD instead of holding back everything after it.
fn take_text(carry: &mut Vec<u8>) -> String {
    let mut text = String::new();
    let mut rest: &[u8] = carry;
    loop {
        match std::str::from_utf8(rest) {
            Ok(valid) => {
                text.push_str(valid);
                rest = &[];
                break;
            }
            Err(error) => {
                let (good, after) = rest.split_at(error.valid_up_to());
                text.push_str(std::str::from_utf8(good).unwrap_or_default());
                match error.error_len() {
                    Some(bad) => {
                        text.push(char::REPLACEMENT_CHARACTER);
                        rest = &after[bad..];
                    }
                    None => {
                        rest = after;
                        break;
                    }
                }
            }
        }
    }
    let kept = rest.len();
    carry.drain(..carry.len() - kept);
    text
}

/// A stop ends everything the shell started, through its job or its group; killing the shell alone leaves hidden
/// children. A session is off the list before its shell is collected, so the number is still the shell's.
fn end_tree(pid: Option<u32>) -> bool {
    pid.is_some_and(draggy_tools::spawn::end_now)
}

/// Waits until the shell has ended and nothing holds the terminal any more, with the session still listed: a stop
/// reaches what the shell left running. Not on Windows, where only the session's end closes the console.
#[cfg(unix)]
fn wait_for_leftovers(sessions: &Sessions, id: &str, pid: Option<u32>, reading: &JoinHandle<()>) {
    let Some(pid) = pid else { return };
    draggy_tools::spawn::wait_until_ended(pid);
    let waits = |session: &Session| {
        session
            .stopped
            .is_none_or(|stopped| stopped.elapsed() < STOP_GRACE)
    };
    while !reading.is_finished() && lock(sessions).get(id).is_some_and(waits) {
        std::thread::sleep(LEFT_LOOK);
    }
}

fn failed(error: impl std::fmt::Display) -> OpenError {
    OpenError::Failed(error.to_string())
}

/// Whether the shell edits a line at its prompt. bash and zsh read keys one by one there and give the terminal its
/// line mode back for whatever they run, also for a loop, which starts no program. Plain sh never leaves line mode.
#[cfg(unix)]
fn edits_a_line(session: &Session) -> bool {
    use nix::sys::termios::LocalFlags;
    session
        .master
        .get_termios()
        .is_some_and(|mode| !mode.local_flags.contains(LocalFlags::ICANON))
}

/// Windows has no such mode to read. The page looks at the prompt on the screen instead.
#[cfg(not(unix))]
fn edits_a_line(_session: &Session) -> bool {
    true
}

/// The new session's id and process id.
pub struct Opened {
    pub id: String,
    pub pid: Option<u32>,
}

/// `pty-` and 16 hex characters, minted here so the renderer never names a session.
fn new_id() -> Result<String, String> {
    let mut bytes = [0u8; 8];
    getrandom::fill(&mut bytes).map_err(|error| error.to_string())?;
    Ok(format!(
        "pty-{}",
        bytes
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect::<String>()
    ))
}

impl Host {
    /// Opens a shell in `cwd`. `on_data` gets sanitized text, `on_exit` the exit code, once, and only when the
    /// session was not closed by the caller.
    pub fn open(
        &self,
        launch: &Launch<'_>,
        on_data: impl Fn(&str, &str) + Send + 'static,
        on_exit: impl Fn(&str, i64) + Send + 'static,
    ) -> Result<Opened, OpenError> {
        if lock(&self.sessions).len() >= self.cap {
            return Err(OpenError::Failed(format!(
                "At most {MAX_SESSIONS} terminals can be open at once."
            )));
        }
        let pair = native_pty_system()
            .openpty(size(launch.cols, launch.rows))
            .map_err(|_| OpenError::Unavailable)?;
        let mut command = CommandBuilder::new(launch.file);
        command.args(launch.args);
        command.cwd(launch.cwd);
        command.env_clear();
        for (name, value) in launch
            .env
            .iter()
            .filter(|(name, _)| !(launch.scrub_secrets && is_secret(name)))
            .filter(|(name, _)| !draggy_tools::spawn::withheld_from_children(name))
        {
            command.env(name, value);
        }
        let mut child = pair.slave.spawn_command(command).map_err(failed)?;
        drop(pair.slave);
        let pid = child.process_id();
        draggy_tools::spawn::adopt(pid);

        let reader = pair.master.try_clone_reader().map_err(failed)?;
        let writer = pair.master.take_writer().map_err(failed)?;
        let id = new_id().map_err(OpenError::Failed)?;

        let closed = Arc::new(AtomicBool::new(false));
        let killer = child.clone_killer();
        lock(&self.sessions).insert(
            id.clone(),
            Session {
                master: pair.master,
                input: type_into(writer),
                killer,
                pid,
                runtime: posix_runtime(launch.file),
                closed: Arc::clone(&closed),
                #[cfg(unix)]
                stopped: None,
            },
        );

        let reply = id.clone();
        let sessions = Arc::clone(&self.sessions);
        let (reader_id, reader_closed) = (id.clone(), Arc::clone(&closed));
        let reader_sessions = Arc::clone(&self.sessions);
        let reading = std::thread::spawn(move || {
            let mut reader = reader;
            let mut sanitizer = Sanitizer::default();
            let mut carry: Vec<u8> = Vec::new();
            let mut buffer = [0u8; 8192];
            let mut answered = false;
            loop {
                match reader.read(&mut buffer) {
                    Ok(0) | Err(_) => break,
                    Ok(read) => {
                        carry.extend_from_slice(&buffer[..read]);
                        let mut text = take_text(&mut carry);
                        if !answered && text.contains(CURSOR_QUERY) {
                            answered = true;
                            text = text.replacen(CURSOR_QUERY, "", 1);
                            answer_cursor(&reader_sessions, &reader_id);
                        }
                        let clean = sanitizer.feed(&text);
                        if !clean.is_empty() && !reader_closed.load(Ordering::Relaxed) {
                            on_data(&reader_id, &clean);
                        }
                    }
                }
            }
        });
        std::thread::spawn(move || {
            #[cfg(unix)]
            let stopped = {
                wait_for_leftovers(&sessions, &id, pid, &reading);
                let session = lock(&sessions).remove(&id);
                session.is_some_and(|session| session.stopped.is_some())
            };
            let code = child
                .wait()
                .map_or(-1, |status| i64::from(status.exit_code()));
            // ConPTY ends the output only once the console closes, so the exit drops the session first.
            #[cfg(not(unix))]
            let stopped = {
                // Off the list first: closing the console can take a while, and other terminals need the list.
                let session = lock(&sessions).remove(&id);
                drop(session);
                false
            };
            // A program that left the group can hold the terminal open after a stop.
            if !stopped {
                let _ = reading.join();
            }
            if !closed.swap(true, Ordering::Relaxed) {
                on_exit(&id, code);
            }
        });
        Ok(Opened { id: reply, pid })
    }

    /// Keystrokes and pastes from the user. Only text within the size limit, for a live session. Does not wait for the
    /// program to read them.
    pub fn write(&self, id: &str, data: &str) -> bool {
        if data.len() > MAX_WRITE_CHARS {
            return false;
        }
        lock(&self.sessions)
            .get(id)
            .is_some_and(|session| session.input.send(data.as_bytes().to_vec()).is_ok())
    }

    pub fn resize(&self, id: &str, cols: u16, rows: u16) -> bool {
        lock(&self.sessions)
            .get(id)
            .is_some_and(|session| session.master.resize(size(cols, rows)).is_ok())
    }

    /// A host without the cap, for background tasks, which have their own limit per chat.
    pub fn uncapped() -> Self {
        Self {
            sessions: Sessions::default(),
            cap: usize::MAX,
        }
    }

    /// Kills a session's process; its exit is still reported, as for any other exit.
    pub fn kill(&self, id: &str) -> bool {
        lock(&self.sessions).get_mut(id).is_some_and(|session| {
            #[cfg(unix)]
            session.stopped.get_or_insert_with(Instant::now);
            end_tree(session.pid) || session.killer.kill().is_ok()
        })
    }

    /// Ends one session. Its exit is not reported to the caller.
    pub fn close(&self, id: &str) -> bool {
        let mut sessions = lock(&self.sessions);
        let Some(mut session) = sessions.remove(id) else {
            return false;
        };
        session.closed.store(true, Ordering::Relaxed);
        // Closing a tab ends the shell only, as before, so a program started from it keeps running. Under the lock,
        // since the shell is collected once its session is off the list.
        let _ = session.killer.kill();
        drop(sessions);
        true
    }

    /// Kills every shell before the app exits.
    pub fn stop_all(&self) {
        let mut sessions = lock(&self.sessions);
        let mut closing: Vec<Session> = sessions.drain().map(|(_, session)| session).collect();
        for session in &mut closing {
            session.closed.store(true, Ordering::Relaxed);
            let _ = session.killer.kill();
        }
        drop(sessions);
    }

    /// The sessions whose shell is at work: it runs a program, in front or in the background, or a command of its
    /// own. Where the system does not say, a session counts, so nobody ends one believing it idle.
    pub fn busy(&self) -> Vec<String> {
        let shells: Vec<_> = lock(&self.sessions)
            .iter()
            .map(|(id, session)| {
                let waits = edits_a_line(session);
                (id.clone(), session.pid, session.runtime, waits)
            })
            .collect();
        if shells.is_empty() {
            return Vec::new();
        }
        let processes = processes();
        shells
            .into_iter()
            .filter(|(_, pid, runtime, waits)| match (&processes, pid) {
                (Some(processes), Some(pid)) => {
                    let job = runtime.and_then(|_| draggy_tools::spawn::job_members(*pid));
                    !waits || at_work(*pid, *runtime, processes, job.as_deref())
                }
                _ => true,
            })
            .map(|(id, ..)| id)
            .collect()
    }

    pub fn count(&self) -> usize {
        lock(&self.sessions).len()
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_bad_byte_is_replaced_and_a_cut_sequence_waits() {
        let mut carry = b"ok\xffgo\xe2\x82".to_vec();
        assert_eq!(super::take_text(&mut carry), "ok\u{fffd}go");
        assert_eq!(carry, b"\xe2\x82");
        carry.push(0xac);
        assert_eq!(super::take_text(&mut carry), "\u{20ac}");
        assert!(carry.is_empty());
    }

    use super::*;
    use std::sync::mpsc;
    use std::time::Duration;

    #[test]
    fn sizes_are_held_to_the_limits() {
        assert_eq!(clamp(None, 2, 500, 80), 80);
        assert_eq!(clamp(Some(f64::NAN), 2, 500, 80), 80);
        assert_eq!(clamp(Some(1.0), 2, 500, 80), 2);
        assert_eq!(clamp(Some(9999.0), 1, 200, 24), 200);
        assert_eq!(clamp(Some(120.4), 2, 500, 80), 120);
    }

    #[test]
    fn ids_are_minted_with_sixteen_hex_characters() {
        let id = new_id().expect("id");
        assert_eq!(id.len(), 20);
        assert!(id.starts_with("pty-"));
        assert!(id[4..].chars().all(|c| c.is_ascii_hexdigit()));
        assert_ne!(id, new_id().expect("id"));
    }

    #[test]
    fn credentials_are_recognised_by_name() {
        for name in [
            "OPENAI_API_KEY",
            "GITHUB_TOKEN",
            "DB_PASSWORD",
            "anthropic_x",
            "AWS_SECRET_ACCESS_KEY",
        ] {
            assert!(is_secret(name), "{name}");
        }
        for name in ["PATH", "TOKENIZERS_PARALLELISM", "HOME", "AUTHOR"] {
            assert!(!is_secret(name), "{name}");
        }
    }

    #[cfg(windows)]
    #[test]
    fn runs_a_command_reports_its_exit_once_and_drops_secrets() {
        let host = Host::default();
        let cmd = std::env::var("ComSpec").unwrap_or_else(|_| "cmd.exe".into());
        let args = vec![
            "/d".to_string(),
            "/c".to_string(),
            "echo [%DG_TEST_TOKEN%] & exit 3".to_string(),
        ];
        let mut env: BTreeMap<String, String> = crate::env_vars().collect();
        env.insert("DG_TEST_TOKEN".into(), "leak".into());
        let cwd = std::env::temp_dir();
        let launch = Launch {
            file: Path::new(&cmd),
            args: &args,
            cwd: &cwd,
            env: &env,
            cols: 80,
            rows: 24,
            scrub_secrets: true,
        };
        let (data_tx, data_rx) = mpsc::channel();
        let (exit_tx, exit_rx) = mpsc::channel();
        let opened = host
            .open(
                &launch,
                move |_, data| {
                    let _ = data_tx.send(data.to_owned());
                },
                move |_, code| {
                    let _ = exit_tx.send(code);
                },
            )
            .expect("open");
        assert_eq!(exit_rx.recv_timeout(Duration::from_secs(20)), Ok(3));
        let output: String = data_rx.try_iter().collect();
        assert!(output.contains("[%DG_TEST_TOKEN%]"), "{output:?}");
        assert!(!output.contains(CURSOR_QUERY));
        assert!(!output.contains("leak"));
        assert!(exit_rx.recv_timeout(Duration::from_millis(200)).is_err());
        assert!(!host.write(&opened.id, "x"));
        assert_eq!(host.count(), 0);
    }

    #[cfg(unix)]
    #[test]
    fn a_terminal_does_not_inherit_the_variable_the_app_set_for_itself() {
        draggy_tools::spawn::withhold_from_children("DRAGGY_TEST_APP_ONLY");
        let host = Host::default();
        let args = vec![
            "-c".to_string(),
            r#"printf '[%s|%s]' "$DRAGGY_TEST_APP_ONLY" "$DRAGGY_TEST_USER""#.to_string(),
        ];
        let env = BTreeMap::from([
            ("DRAGGY_TEST_APP_ONLY".to_string(), "1".to_string()),
            ("DRAGGY_TEST_USER".to_string(), "1".to_string()),
        ]);
        let cwd = std::env::temp_dir();
        let launch = Launch {
            file: Path::new("/bin/sh"),
            args: &args,
            cwd: &cwd,
            env: &env,
            cols: 80,
            rows: 24,
            scrub_secrets: false,
        };
        let (data_tx, data_rx) = mpsc::channel();
        let (exit_tx, exit_rx) = mpsc::channel();
        host.open(
            &launch,
            move |_, data| {
                let _ = data_tx.send(data.to_owned());
            },
            move |_, code| {
                let _ = exit_tx.send(code);
            },
        )
        .expect("open");
        assert_eq!(exit_rx.recv_timeout(Duration::from_secs(20)), Ok(0));
        let output: String = data_rx.try_iter().collect();
        assert!(output.contains("[|1]"), "{output:?}");
    }

    #[cfg(unix)]
    #[test]
    fn a_shell_is_busy_only_while_something_runs_in_it() {
        let host = Host::default();
        assert!(host.busy().is_empty());
        let env: BTreeMap<String, String> = crate::env_vars().collect();
        let cwd = std::env::temp_dir();
        let launch = Launch {
            file: Path::new("/bin/bash"),
            args: &["--noprofile".to_string(), "--norc".to_string()],
            cwd: &cwd,
            env: &env,
            cols: 80,
            rows: 24,
            scrub_secrets: false,
        };
        let opened = host.open(&launch, |_, _| {}, |_, _| {}).expect("open");
        let becomes = |busy: bool| {
            let wanted = if busy {
                vec![opened.id.clone()]
            } else {
                vec![]
            };
            (0..100).any(|_| {
                std::thread::sleep(Duration::from_millis(50));
                host.busy() == wanted
            })
        };
        assert!(becomes(false), "at its prompt");
        host.write(&opened.id, "sleep 60\n");
        assert!(becomes(true), "a program in front");
        host.write(&opened.id, "\u{3}");
        assert!(becomes(false), "stopped with Ctrl+C");
        host.write(&opened.id, "while :; do :; done\n");
        assert!(becomes(true), "a loop, which starts no program");
        host.write(&opened.id, "\u{3}");
        assert!(becomes(false), "the loop stopped");
        host.write(&opened.id, "half a comm");
        assert!(becomes(false), "a line not sent yet");
        host.write(&opened.id, "\u{15}sleep 60 &\n");
        assert!(becomes(true), "a program in the background");
        host.write(&opened.id, "kill $!\n");
        assert!(becomes(false), "ended");
        host.close(&opened.id);
        assert!(host.busy().is_empty());
    }

    #[cfg(windows)]
    #[test]
    fn git_bash_is_busy_only_while_something_runs_in_it() {
        use draggy_tools::shells;
        crate::child_job::install();
        let bash = shells::git_root(&shells::Env::system())
            .map(|root| root.join("bin").join("bash.exe"))
            .filter(|file| posix_runtime(file) == Some(PosixRuntime::Below));
        let Some(bash) = bash else {
            // The CI runner has it, so a green check there means the test ran.
            assert!(std::env::var_os("CI").is_none(), "no Git Bash found");
            eprintln!("skipped: Git for Windows with its bin\\bash.exe is not installed here");
            return;
        };
        let host = Host::default();
        let mut env: BTreeMap<String, String> = crate::env_vars().collect();
        env.insert("TERM".into(), "xterm-256color".into());
        let cwd = std::env::temp_dir();
        let launch = Launch {
            file: &bash,
            args: &shells::interactive_args("bash"),
            cwd: &cwd,
            env: &env,
            cols: 80,
            rows: 24,
            scrub_secrets: true,
        };
        let opened = host.open(&launch, |_, _| {}, |_, _| {}).expect("open");
        // Its answer has to last: starting a program makes any shell look busy for a moment.
        let stays = |busy: bool| {
            let mut same = 0;
            (0..300).any(|_| {
                std::thread::sleep(Duration::from_millis(100));
                same = if host.busy().is_empty() == busy {
                    0
                } else {
                    same + 1
                };
                same == 15
            })
        };
        let seen = || {
            let job = opened.pid.and_then(draggy_tools::spawn::job_members);
            let all = processes().unwrap_or_default().into_iter();
            all.filter(|one| job.iter().flatten().any(|pid| *pid == one.pid))
                .map(|one| format!("{} started by {}: {}", one.pid, one.parent, one.name))
                .collect::<Vec<_>>()
        };
        assert!(stays(false), "at its prompt: {:?}", seen());
        host.write(&opened.id, "sleep 120\r");
        assert!(stays(true), "a program in front: {:?}", seen());
        host.write(&opened.id, "\u{3}");
        assert!(stays(false), "stopped with Ctrl+C: {:?}", seen());
        host.write(&opened.id, "sleep 120 &\r");
        assert!(stays(true), "a program in the background: {:?}", seen());
        host.write(&opened.id, "kill $!\r");
        assert!(stays(false), "ended: {:?}", seen());
        assert!(host.kill(&opened.id));
    }

    #[test]
    fn refuses_oversized_input_and_unknown_ids() {
        let host = Host::default();
        assert!(!host.write("pty-none", "ls"));
        assert!(!host.write("pty-none", &"x".repeat(MAX_WRITE_CHARS + 1)));
        assert!(!host.resize("pty-none", 80, 24));
        assert!(!host.close("pty-none"));
    }

    #[cfg(unix)]
    fn open_sh(host: &Host, line: &str) -> (Opened, mpsc::Receiver<String>) {
        let env: BTreeMap<String, String> = crate::env_vars().collect();
        let launch = Launch {
            file: Path::new("/bin/sh"),
            args: &["-c".to_owned(), line.to_owned()],
            cwd: &std::env::temp_dir(),
            env: &env,
            cols: 80,
            rows: 24,
            scrub_secrets: true,
        };
        let (tx, rx) = mpsc::channel();
        let opened = host.open(
            &launch,
            move |_, data| drop(tx.send(data.to_owned())),
            |_, _| {},
        );
        (opened.unwrap_or_else(|error| panic!("{error:?}")), rx)
    }

    /// Reads what a terminal prints until `word` is in it.
    #[cfg(unix)]
    fn read_until(output: &mpsc::Receiver<String>, word: &str) {
        let mut seen = String::new();
        while !seen.contains(word) {
            let piece = output.recv_timeout(Duration::from_secs(20));
            seen.push_str(&piece.unwrap_or_else(|_| panic!("no {word:?} in {seen:?}")));
        }
    }

    /// The program in one terminal reads nothing, so a long paste into it fills the terminal and has to wait.
    #[cfg(unix)]
    #[test]
    fn a_program_that_does_not_read_holds_up_no_other_terminal_and_no_quit() {
        let host = Arc::new(Host::default());
        let (deaf, said) = open_sh(&host, "stty -echo; trap '' HUP; echo ready; exec sleep 60");
        let (other, answers) = open_sh(
            &host,
            "stty -echo; echo ready; read x; echo got-$x; sleep 60",
        );
        read_until(&said, "ready");
        read_until(&answers, "ready");

        let (done, finished) = mpsc::channel();
        let typing = Arc::clone(&host);
        std::thread::spawn(move || {
            let paste = "a line of pasted text\n".repeat(2_900);
            for _ in 0..4 {
                assert!(typing.write(&deaf.id, &paste));
            }
            assert!(typing.write(&other.id, "one"));
            assert!(typing.write(&other.id, "two\n"));
            read_until(&answers, "got-onetwo");
            assert!(typing.resize(&other.id, 100, 30));
            typing.stop_all();
            let _ = done.send(deaf.pid);
        });
        let pid = finished.recv_timeout(Duration::from_secs(20));
        let pid = pid.expect("nothing waits for the program that does not read");
        // It ignores the end of its terminal, so the test ends it.
        assert!(draggy_tools::spawn::end_now(pid.expect("a number")));
    }
}
