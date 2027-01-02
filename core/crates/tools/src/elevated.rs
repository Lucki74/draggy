//! One command for an administrator cmd on Windows. The whole command is on cmd's command line, so what the user
//! approves is what runs, and its output comes back through a pipe that this process owns.

use std::path::{Path, PathBuf};

/// ShellExecuteEx only promises about 2,048 characters, and a command that loses its end must not run.
const MAX_ARGS: usize = 2_000;

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum ElevatedError {
    #[error("Put the command on one line, with & between its steps.")]
    SeveralLines,
    #[error("That command is too long to run as administrator. Split it into shorter ones.")]
    TooLong,
}

/// The cmd to start, from System32 as Windows reports it.
pub fn cmd_path() -> PathBuf {
    crate::vm::windows::system_dir().join("cmd.exe")
}

/// The pipe that takes the output of the run with this `token`.
pub fn pipe_name(token: &str) -> String {
    format!(r"\\.\pipe\draggy-{token}")
}

/// What `cmd` gets to run `command` in `cwd` with its output going to `pipe`. An inner cmd runs the command, so that
/// nothing in it can end the redirection of the outer one.
pub fn cmd_args(
    cmd: &Path,
    cwd: &Path,
    command: &str,
    pipe: &str,
) -> Result<String, ElevatedError> {
    if command.contains(['\r', '\n', '\0']) {
        return Err(ElevatedError::SeveralLines);
    }
    // An elevated cmd starts in System32, so a failed `cd` has to end the run.
    let inner = format!(
        "{cmd} /d /e:on /v:off /s /c \"cd /d {folder} || exit 1 & {command}\"",
        cmd = cmd.display(),
        folder = quoted_folder(cwd),
    );
    // cmd reads the code page once for each line, so the outer one sets UTF-8 before the inner one starts.
    let args = format!(
        "/d /e:on /v:off /s /c \"{chcp} 65001 >nul & {inner} > {pipe} 2>&1\"",
        chcp = escaped(&cmd.with_file_name("chcp.com").display().to_string()),
        inner = escaped(&inner),
    );
    if args.encode_utf16().count() > MAX_ARGS {
        return Err(ElevatedError::TooLong);
    }
    Ok(args)
}

/// A folder in quotes. cmd expands `%name%` even there, so each `%` stands between two quoted parts, where no
/// variable's name can form.
fn quoted_folder(folder: &Path) -> String {
    format!("\"{}\"", folder.display().to_string().replace('%', "\"%\""))
}

/// `text` as one cmd passes it on unread. Every character that means something gets a caret, and so does the one after
/// a `%`, which keeps cmd from finding a variable there.
fn escaped(text: &str) -> String {
    let mut out = String::with_capacity(text.len() * 2);
    let mut after_percent = false;
    for ch in text.chars() {
        if after_percent || "()%!^\"<>&|".contains(ch) {
            out.push('^');
        }
        out.push(ch);
        after_percent = ch == '%';
    }
    out
}

/// How many bytes at the end of `bytes` begin a character that the next read finishes.
#[cfg(any(windows, test))]
fn unfinished(bytes: &[u8]) -> usize {
    (1..=bytes.len().min(3))
        .find(|&back| bytes[bytes.len() - back] >= 0xC0)
        .filter(|&back| {
            let length = match bytes[bytes.len() - back] {
                0xF0.. => 4,
                0xE0.. => 3,
                _ => 2,
            };
            length > back
        })
        .unwrap_or(0)
}

#[cfg(windows)]
pub use pipe::OutputPipe;

#[cfg(windows)]
mod pipe {
    use std::io;
    use std::sync::{Arc, Mutex, PoisonError};
    use std::time::Duration;

    use tokio::io::AsyncReadExt as _;
    use tokio::net::windows::named_pipe::{NamedPipeServer, ServerOptions};

    use crate::shell::{Clipped, OUTPUT_LIMITS, render};
    use crate::spawn::Capture;

    /// How long the last output may take once the command has ended. A program it left running keeps the pipe open.
    const DRAIN: Duration = Duration::from_millis(500);

    /// The one end that reads what the elevated command prints. It takes one writer, from this computer.
    #[derive(Debug)]
    pub struct OutputPipe {
        name: String,
        server: NamedPipeServer,
    }

    impl OutputPipe {
        /// `token` has to be unguessable. Fails when a pipe of that name exists.
        pub fn open(token: &str) -> io::Result<Self> {
            let name = super::pipe_name(token);
            let server = ServerOptions::new()
                .first_pipe_instance(true)
                .max_instances(1)
                .access_outbound(false)
                .reject_remote_clients(true)
                .create(&name)?;
            Ok(Self { name, server })
        }

        pub fn name(&self) -> &str {
            &self.name
        }

        /// Waits for `run` and returns its result with everything printed meanwhile, cut as other commands' output is.
        pub async fn collect<T>(mut self, run: impl Future<Output = T>) -> (T, Clipped) {
            let capture = Arc::new(Mutex::new(Capture::new(OUTPUT_LIMITS)));
            let sink = Arc::clone(&capture);
            let mut reader = tokio::spawn(async move {
                self.server.connect().await?;
                let push = |bytes: &[u8]| {
                    sink.lock()
                        .unwrap_or_else(PoisonError::into_inner)
                        .push(&String::from_utf8_lossy(bytes));
                };
                let mut buffer = vec![0; 64 * 1024];
                let mut kept = 0;
                loop {
                    let read = self.server.read(&mut buffer[kept..]).await;
                    let Ok(read @ 1..) = read else {
                        push(&buffer[..kept]);
                        return read.map(|_| ());
                    };
                    let end = kept + read;
                    kept = super::unfinished(&buffer[..end]);
                    push(&buffer[..end - kept]);
                    buffer.copy_within(end - kept..end, 0);
                }
            });
            let ended = run.await;
            if tokio::time::timeout(DRAIN, &mut reader).await.is_err() {
                reader.abort();
            }
            let captured = std::mem::replace(
                &mut *capture.lock().unwrap_or_else(PoisonError::into_inner),
                Capture::new(OUTPUT_LIMITS),
            );
            (ended, render(captured.finish()))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PIPE: &str = r"\\.\pipe\draggy-test";

    fn args(cwd: &str, command: &str) -> Result<String, ElevatedError> {
        cmd_args(
            Path::new(r"C:\Windows\System32\cmd.exe"),
            Path::new(cwd),
            command,
            PIPE,
        )
    }

    #[test]
    fn the_command_is_on_the_command_line_and_its_output_goes_to_the_pipe() {
        let args = args(r"C:\work", "sc query spooler").expect("fits");
        assert!(args.contains("sc query spooler"), "{args}");
        assert!(
            args.ends_with(r#"^" > \\.\pipe\draggy-test 2>&1""#),
            "{args}"
        );
    }

    #[test]
    fn nothing_in_the_command_is_left_for_the_outer_cmd() {
        assert_eq!(
            escaped(r#"echo "a" & (b) | c > d ^ %PATH% 5%"#),
            r#"echo ^"a^" ^& ^(b^) ^| c ^> d ^^ ^%^PATH^%^ 5^%"#
        );
    }

    #[test]
    fn a_command_on_several_lines_or_too_long_is_refused() {
        for command in ["echo a\necho b", "echo a\recho b"] {
            assert_eq!(args(r"C:\work", command), Err(ElevatedError::SeveralLines));
        }
        assert_eq!(
            args(r"C:\work", &"x".repeat(MAX_ARGS)),
            Err(ElevatedError::TooLong)
        );
    }

    #[test]
    fn a_character_split_over_two_reads_waits_for_its_end() {
        for text in ["é", "Привет", "日本", "a😀"] {
            for cut in 0..=text.len() {
                let (start, _) = text.as_bytes().split_at(cut);
                let whole = (0..=cut)
                    .rev()
                    .find(|&at| text.is_char_boundary(at))
                    .unwrap_or(0);
                assert_eq!(unfinished(start), cut - whole, "{text} at {cut}");
            }
        }
        // Another code page is no reason to hold anything back for long.
        assert_eq!(unfinished(&[0x8e, 0xa0, 0xa7]), 0);
    }

    /// The same cmd and arguments, only without the administrator rights.
    #[cfg(windows)]
    async fn run(cwd: &Path, command: &str) -> (Option<i32>, String) {
        use std::os::windows::process::CommandExt as _;
        use std::sync::atomic::{AtomicU32, Ordering};

        static RUNS: AtomicU32 = AtomicU32::new(0);
        let token = format!(
            "test-{}-{}",
            crate::spawn::current_pid(),
            RUNS.fetch_add(1, Ordering::Relaxed)
        );
        let pipe = OutputPipe::open(&token).expect("a pipe");
        let cmd = cmd_path();
        let args = cmd_args(&cmd, cwd, command, pipe.name()).expect("fits");
        let child = async {
            crate::spawn::spawn_hidden(&cmd, &[] as &[&str], |child| {
                child.as_std_mut().raw_arg(&args);
            })
            .expect("starts")
            .wait_with_output()
            .await
            .expect("runs")
        };
        let (ended, output) = pipe.collect(child).await;
        (ended.status.code(), output.text)
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn the_output_and_the_exit_code_come_back() {
        let dir = tempfile::tempdir().expect("temp dir");
        let (code, text) = run(dir.path(), "echo out & echo err 1>&2 & exit 7").await;
        assert_eq!(code, Some(7), "{text}");
        assert_eq!(text.replace(' ', ""), "out\r\nerr\r\n");
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn special_characters_reach_the_command_unchanged() {
        let dir = tempfile::tempdir().expect("temp dir");
        let (code, text) = run(
            dir.path(),
            r#"echo "a & b" ^& c) (d ^> e 100% done é & echo [%OS%] | findstr Windows & echo last"#,
        )
        .await;
        let lines: Vec<&str> = text.lines().map(str::trim_end).collect();
        assert_eq!(
            lines,
            [r#""a & b" & c) (d > e 100% done é"#, "[Windows_NT]", "last"],
            "{code:?}"
        );
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn it_runs_in_the_folder_whatever_its_name() {
        let dir = tempfile::tempdir().expect("temp dir");
        for name in [
            "plain",
            "a & b (c), d;e=f^g !h",
            "100% %OS% done",
            "Проекты é",
        ] {
            let folder = dir.path().join(name);
            std::fs::create_dir(&folder).expect("a folder");
            let (code, text) = run(&folder, "echo made>here.txt").await;
            assert_eq!((code, text.as_str()), (Some(0), ""), "{name}");
            assert!(folder.join("here.txt").is_file(), "{name}");
        }
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn a_missing_folder_ends_the_run_and_says_why() {
        let dir = tempfile::tempdir().expect("temp dir");
        let (code, text) = run(&dir.path().join("gone"), "echo ran").await;
        assert_eq!(code, Some(1));
        assert!(!text.contains("ran"), "{text}");
        assert!(!text.is_empty());
    }
}
