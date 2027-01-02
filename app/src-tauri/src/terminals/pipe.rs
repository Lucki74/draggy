//! A command on plain pipes, hidden: for the sandbox launcher, and for computers without ConPTY.

use std::collections::BTreeMap;
use std::io;
use std::path::Path;
use std::sync::Arc;
use std::time::Instant;

use draggy_tools::spawn::{
    CancelToken, LEFT_GRACE, STOP_GRACE, end_watched, ended, hidden_command, spawn_command,
};
use tokio::io::{AsyncRead, AsyncReadExt};

/// The most one read of a pipe takes.
pub(super) const READ_BYTES: usize = 8192;

/// What to start. `verbatim` arguments reach the program as written (cmd's quoted command line).
pub struct PipeLaunch<'a> {
    pub file: &'a Path,
    pub args: &'a [String],
    pub verbatim: bool,
    pub cwd: &'a Path,
    pub env: &'a BTreeMap<String, String>,
}

/// How a piped process ended: its exit code, or the error that kept it from finishing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PipeExit {
    pub code: Option<i64>,
    pub error: Option<String>,
}

/// A running piped process. `kill` stops it and everything it started; the exit is still reported.
#[derive(Clone)]
pub struct Pipe {
    pub pid: Option<u32>,
    stop: CancelToken,
}

impl Pipe {
    pub fn kill(&self) {
        self.stop.cancel();
    }
}

/// Starts the process. `on_chunk` gets stdout and stderr as text as it arrives; `on_exit` runs once, after the
/// last chunk.
pub fn spawn(
    launch: &PipeLaunch<'_>,
    on_chunk: impl Fn(&str) + Send + Sync + 'static,
    on_exit: impl FnOnce(PipeExit) + Send + 'static,
) -> io::Result<Pipe> {
    spawn_watched(launch, on_chunk, || {}, on_exit)
}

/// `spawn` for a caller that wants to know when the command itself has ended but a program it started runs on.
/// `on_left` runs then, once; `kill` still ends that program, and `on_exit` runs when it has ended.
pub fn spawn_watched(
    launch: &PipeLaunch<'_>,
    on_chunk: impl Fn(&str) + Send + Sync + 'static,
    on_left: impl FnOnce() + Send + 'static,
    on_exit: impl FnOnce(PipeExit) + Send + 'static,
) -> io::Result<Pipe> {
    let no_args: [&str; 0] = [];
    let mut command = if launch.verbatim {
        hidden_command(launch.file, &no_args, |command| {
            for arg in launch.args {
                #[cfg(windows)]
                command.raw_arg(arg);
                #[cfg(not(windows))]
                command.arg(arg);
            }
        })
    } else {
        hidden_command(launch.file, launch.args, |_| {})
    };
    command.current_dir(launch.cwd).env_clear().envs(launch.env);
    crate::proc_log::spawned(&launch.file.to_string_lossy(), launch.args);
    let mut child = spawn_command(command)?;
    let pid = child.id();
    let stop = CancelToken::new();
    let on_chunk = Arc::new(on_chunk);
    let mut readers: Vec<_> = [
        child
            .stdout
            .take()
            .map(|out| read_into(out, Arc::clone(&on_chunk))),
        child
            .stderr
            .take()
            .map(|err| read_into(err, Arc::clone(&on_chunk))),
    ]
    .into_iter()
    .flatten()
    .collect();
    let token = stop.clone();
    tauri::async_runtime::spawn(async move {
        let mut on_left = Some(on_left);
        let (mut has_ended, mut stopped) = (false, false);
        // Set once the command has ended or was stopped: how much longer its output is waited for.
        let mut patience: Option<Instant> = None;
        while !has_ended || !readers.is_empty() {
            let out_of_patience = async move {
                match patience {
                    Some(at) => tokio::time::sleep_until(at.into()).await,
                    None => std::future::pending().await,
                }
            };
            tokio::select! {
                () = ended(&mut child), if !has_ended => {
                    has_ended = true;
                    let grace = if stopped { STOP_GRACE } else { LEFT_GRACE };
                    patience = Some(Instant::now() + grace);
                }
                () = read_to_end(&mut readers), if !readers.is_empty() => {}
                () = token.cancelled(), if !stopped => {
                    stopped = true;
                    patience = Some(Instant::now() + STOP_GRACE);
                    if let Some(pid) = pid {
                        end_watched(pid, has_ended).await;
                    }
                    if !has_ended {
                        let _ = child.start_kill();
                    }
                }
                () = out_of_patience, if has_ended => {
                    if stopped {
                        break;
                    }
                    patience = None;
                    if let Some(on_left) = on_left.take() {
                        on_left();
                    }
                }
            }
        }
        // A program that left the group can hold the output open after a stop.
        for reader in readers {
            reader.abort();
        }
        // Only now is the child collected and its number free for others.
        let status = child.wait().await;
        on_exit(match status {
            Ok(status) => PipeExit {
                code: status.code().map(i64::from),
                error: None,
            },
            Err(error) => PipeExit {
                code: None,
                error: Some(error.to_string()),
            },
        });
    });
    Ok(Pipe { pid, stop })
}

/// Waits for the readers and drops each that is done, so a wait that is cut short can go on where it was.
async fn read_to_end(readers: &mut Vec<tauri::async_runtime::JoinHandle<()>>) {
    while let Some(reader) = readers.last_mut() {
        let _ = reader.await;
        readers.pop();
    }
}

fn read_into<R, F>(mut pipe: R, on_chunk: Arc<F>) -> tauri::async_runtime::JoinHandle<()>
where
    R: AsyncRead + Unpin + Send + 'static,
    F: Fn(&str) + Send + Sync + 'static,
{
    tauri::async_runtime::spawn(async move {
        let mut carry: Vec<u8> = Vec::new();
        let mut buffer = vec![0u8; READ_BYTES];
        loop {
            match pipe.read(&mut buffer).await {
                Ok(0) | Err(_) => break,
                Ok(read) => {
                    carry.extend_from_slice(&buffer[..read]);
                    let complete = match std::str::from_utf8(&carry) {
                        Ok(_) => carry.len(),
                        Err(error) if error.error_len().is_some() => carry.len(),
                        Err(error) => error.valid_up_to(),
                    };
                    let text = decode(&carry[..complete]);
                    carry.drain(..complete);
                    if !text.is_empty() {
                        on_chunk(&text);
                    }
                }
            }
        }
        if !carry.is_empty() {
            on_chunk(&decode(&carry));
        }
    })
}

/// Native Windows tools such as taskkill write in the OEM code page (850 on a French system), not UTF-8. Bytes that are
/// not UTF-8 are read in that code page there, so "réservés" does not arrive as "r\u{FFFD}serv\u{FFFD}s".
fn decode(bytes: &[u8]) -> String {
    if let Ok(text) = std::str::from_utf8(bytes) {
        return text.to_owned();
    }
    #[cfg(windows)]
    if let Some(text) = oem_text(bytes) {
        return text;
    }
    String::from_utf8_lossy(bytes).into_owned()
}

#[cfg(windows)]
fn oem_text(bytes: &[u8]) -> Option<String> {
    use windows_sys::Win32::Globalization::{CP_OEMCP, MultiByteToWideChar};
    let len = i32::try_from(bytes.len()).ok()?;
    // SAFETY: the input pointer and length describe `bytes`; the first call writes nothing and returns the size needed.
    let needed =
        unsafe { MultiByteToWideChar(CP_OEMCP, 0, bytes.as_ptr(), len, std::ptr::null_mut(), 0) };
    let mut wide = vec![0u16; usize::try_from(needed).ok().filter(|size| *size > 0)?];
    // SAFETY: `wide` holds exactly `needed` units, the size the first call asked for.
    let written =
        unsafe { MultiByteToWideChar(CP_OEMCP, 0, bytes.as_ptr(), len, wide.as_mut_ptr(), needed) };
    wide.truncate(usize::try_from(written).ok().filter(|size| *size > 0)?);
    Some(String::from_utf16_lossy(&wide))
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;
    use std::sync::Mutex;
    use std::sync::mpsc;
    use std::time::Duration;

    fn cmd(line: &str) -> (std::path::PathBuf, Vec<String>) {
        let file = std::env::var("ComSpec").unwrap_or_else(|_| "cmd.exe".into());
        (
            file.into(),
            vec!["/d".into(), "/s".into(), "/c".into(), format!("\"{line}\"")],
        )
    }

    #[test]
    fn reads_oem_output_in_the_oem_code_page() {
        // 0x82 is "é" in both code page 437 and 850.
        assert_eq!(decode(b"r\x82serv\x82s"), "réservés");
        assert_eq!(decode("déjà".as_bytes()), "déjà");
    }

    #[test]
    fn streams_output_then_reports_the_exit_code() {
        let (file, args) = cmd("echo one & echo two 1>&2 & exit 4");
        let env: BTreeMap<String, String> = crate::env_vars().collect();
        let cwd = std::env::temp_dir();
        let launch = PipeLaunch {
            file: &file,
            args: &args,
            verbatim: true,
            cwd: &cwd,
            env: &env,
        };
        let seen = Arc::new(Mutex::new(String::new()));
        let sink = Arc::clone(&seen);
        let (tx, rx) = mpsc::channel();
        spawn(
            &launch,
            move |chunk| sink.lock().expect("sink").push_str(chunk),
            move |exit| drop(tx.send(exit)),
        )
        .expect("spawn");
        let exit = rx.recv_timeout(Duration::from_secs(20)).expect("exit");
        assert_eq!(
            exit,
            PipeExit {
                code: Some(4),
                error: None
            }
        );
        let output = seen.lock().expect("output").clone();
        assert!(
            output.contains("one") && output.contains("two"),
            "{output:?}"
        );
    }

    /// Starts `line` in cmd, stops it after `wait` and returns how long the stop took to report, end of file included.
    fn stop_after(line: &str, wait: Duration) -> (PipeExit, Duration) {
        crate::child_job::install();
        let (file, args) = cmd(line);
        let env: BTreeMap<String, String> = crate::env_vars().collect();
        let cwd = std::env::temp_dir();
        let launch = PipeLaunch {
            file: &file,
            args: &args,
            verbatim: true,
            cwd: &cwd,
            env: &env,
        };
        let (tx, rx) = mpsc::channel();
        let pipe = spawn(&launch, |_| {}, move |exit| drop(tx.send(exit))).expect("spawn");
        std::thread::sleep(wait);
        let stopped = std::time::Instant::now();
        pipe.kill();
        let exit = rx
            .recv_timeout(Duration::from_secs(10))
            .expect("the stop reports within 10 s, so nothing holds the output pipe");
        (exit, stopped.elapsed())
    }

    /// A ping argument that marks this test's pings, so the count below sees no other test's.
    fn marker(offset: u32) -> u32 {
        1_000 + (std::process::id() % 20_000) * 4 + offset
    }

    fn pings_left(marker: u32) -> usize {
        let query = format!(
            "@(Get-CimInstance Win32_Process -Filter \"Name='PING.EXE'\" | Where-Object CommandLine -like '*-w {marker} *').Count"
        );
        let args = ["-NoProfile", "-Command", query.as_str()];
        let output = tauri::async_runtime::block_on(draggy_tools::spawn::exec_hidden(
            "powershell",
            &args,
            |_| {},
        ))
        .expect("powershell runs");
        let text = String::from_utf8_lossy(&output.stdout);
        text.trim()
            .parse()
            .unwrap_or_else(|_| panic!("count: {text:?}"))
    }

    #[test]
    fn kill_stops_a_long_command_and_still_reports_it() {
        let mark = marker(0);
        let (exit, _) = stop_after(
            &format!("ping -n 30 -w {mark} 127.0.0.1 > nul"),
            Duration::ZERO,
        );
        assert_ne!(exit.code, Some(0));
        assert_eq!(pings_left(mark), 0);
    }

    #[test]
    fn kill_ends_the_child_a_command_started() {
        let mark = marker(1);
        let (exit, took) = stop_after(
            &format!("ping -n 60 -w {mark} 127.0.0.1 > nul"),
            Duration::from_millis(500),
        );
        assert_ne!(exit.code, Some(0));
        assert_eq!(pings_left(mark), 0);
        assert!(took < Duration::from_secs(5), "{took:?}");
    }

    #[test]
    fn kill_ends_children_started_while_it_runs() {
        // Taskkill only sees the processes that exist when it runs, so a command that keeps starting children beats it.
        let mark = marker(2);
        let (exit, took) = stop_after(
            &format!("for /L %i in (1,1,300) do @start /b ping -n 60 -w {mark} 127.0.0.1 > nul"),
            Duration::from_millis(300),
        );
        assert_ne!(exit.code, Some(0));
        assert_eq!(pings_left(mark), 0);
        assert!(took < Duration::from_secs(5), "{took:?}");
    }
}

#[cfg(all(test, unix))]
pub(super) mod left_tests {
    use super::*;
    use draggy_tools::spawn::pid_alive;
    use std::sync::mpsc;
    use std::time::Duration;

    /// Far past anything a slow machine needs, and well under what the program that is left would run.
    const SOON: Duration = Duration::from_secs(20);

    /// Whether the program ends. A killed one closes its output a moment before its number is gone.
    pub fn is_gone(pid: u32) -> bool {
        let started = Instant::now();
        while pid_alive(pid) && started.elapsed() < SOON {
            std::thread::sleep(Duration::from_millis(10));
        }
        !pid_alive(pid)
    }

    #[derive(Debug, PartialEq)]
    enum Told {
        Text(String),
        Left,
        Exit(PipeExit),
    }

    fn sh(line: &str) -> (Pipe, mpsc::Receiver<Told>) {
        let (tx, rx) = mpsc::channel();
        let (text, left) = (tx.clone(), tx.clone());
        let env: BTreeMap<String, String> = crate::env_vars().collect();
        let launch = PipeLaunch {
            file: Path::new("/bin/sh"),
            args: &["-c".to_owned(), line.to_owned()],
            verbatim: false,
            cwd: &std::env::temp_dir(),
            env: &env,
        };
        let pipe = tauri::async_runtime::block_on(async {
            spawn_watched(
                &launch,
                move |chunk| drop(text.send(Told::Text(chunk.to_owned()))),
                move || drop(left.send(Told::Left)),
                move |exit| drop(tx.send(Told::Exit(exit))),
            )
        });
        (pipe.expect("starts"), rx)
    }

    #[test]
    fn a_stop_reaches_what_the_command_left_running() {
        let (pipe, told) = sh("sleep 60 & echo $!");
        let Ok(Told::Text(pid)) = told.recv_timeout(SOON) else {
            panic!("no output");
        };
        let pid: u32 = pid.trim().parse().expect("the program's number");
        assert_eq!(told.recv_timeout(SOON), Ok(Told::Left));
        assert!(pid_alive(pid));
        pipe.kill();
        // Its exit code stays the command's own.
        let exit = PipeExit {
            code: Some(0),
            error: None,
        };
        assert_eq!(told.recv_timeout(SOON), Ok(Told::Exit(exit)));
        assert!(is_gone(pid));
    }

    #[test]
    fn a_command_that_leaves_nothing_only_ends() {
        let (_pipe, told) = sh("exit 3");
        let exit = PipeExit {
            code: Some(3),
            error: None,
        };
        assert_eq!(told.recv_timeout(SOON), Ok(Told::Exit(exit)));
        assert!(told.recv().is_err());
    }
}
