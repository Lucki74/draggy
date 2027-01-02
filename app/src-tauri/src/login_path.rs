//! Apps opened from Finder or a desktop launcher get a bare PATH without Homebrew or ~/.local/bin, so commands, MCP
//! servers and git would not be found. The PATH of the person's own shell replaces it.

use std::ffi::OsString;
use std::io::Read;
use std::os::unix::process::CommandExt;
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{RecvTimeoutError, Sender, channel};
use std::time::{Duration, Instant};

/// How long the start of the app may wait for the shell.
const LIMIT: Duration = Duration::from_secs(3);

/// Stands on both sides of the PATH, since a profile may print a greeting of its own.
const MARK: &str = "__draggy_path__";

/// Asked at the same time, best first. Many people set their PATH in a file only an interactive shell reads.
const WAYS: [&[&str]; 2] = [&["-i", "-l", "-c"], &["-l", "-c"]];

pub fn adopt() {
    let shell = std::env::var_os("SHELL").unwrap_or_else(|| "/bin/sh".into());
    if let Some(path) = read(&[shell], LIMIT) {
        // SAFETY: runs first in run(), before any other thread reads the environment.
        unsafe { std::env::set_var("PATH", path) };
    }
}

/// The PATH the shell has once its profiles ran. Every shell is ended when this returns, also one that hangs.
fn read(shell: &[OsString], limit: Duration) -> Option<String> {
    let until = Instant::now() + limit;
    let (tx, rx) = channel();
    let mut shells = Vec::new();
    for (way, args) in WAYS.iter().enumerate() {
        if let Ok(child) = start(shell, args) {
            shells.push(listen(child, way, tx.clone()));
        }
    }
    drop(tx);
    let mut quiet = None;
    let found = loop {
        match rx.recv_timeout(until.saturating_duration_since(Instant::now())) {
            Ok((0, Some(path))) => break Some(path),
            Ok((_, path)) => quiet = quiet.or(path),
            Err(RecvTimeoutError::Timeout | RecvTimeoutError::Disconnected) => break quiet,
        }
    };
    for shell in shells {
        end(shell);
    }
    found
}

/// Starts the shell without input and in a session of its own, so it can't ask anything or take over a terminal.
fn start(shell: &[OsString], args: &[&str]) -> std::io::Result<Child> {
    let (program, before) = shell.split_first().ok_or(std::io::ErrorKind::NotFound)?;
    let mut command = Command::new(program);
    command
        .args(before)
        .args(args)
        .arg(format!("printf '%s%s%s' {MARK} \"$PATH\" {MARK}"))
        // Oh My Zsh would otherwise update itself here, where nobody sees it.
        .env("DISABLE_AUTO_UPDATE", "true")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    for (name, _) in std::env::vars_os() {
        if name
            .to_str()
            .is_some_and(draggy_tools::spawn::withheld_from_children)
        {
            command.env_remove(name);
        }
    }
    // SAFETY: the hook calls only setsid and allocates nothing, so it is sound between fork and exec.
    unsafe {
        command.pre_exec(|| match libc::setsid() {
            -1 => Err(std::io::Error::last_os_error()),
            _ => Ok(()),
        });
    }
    command.spawn()
}

/// Sends the PATH as soon as it is complete: a program the profile left running may keep the output open for good.
fn listen(mut child: Child, way: usize, tx: Sender<(usize, Option<String>)>) -> Child {
    let stdout = child.stdout.take();
    std::thread::spawn(move || {
        let mut said = Vec::new();
        let mut part = [0_u8; 4096];
        let mut path = None;
        if let Some(mut stdout) = stdout {
            while path.is_none()
                && let Ok(count @ 1..) = stdout.read(&mut part)
            {
                said.extend_from_slice(&part[..count]);
                path = between_marks(&said);
            }
        }
        let _ = tx.send((way, path));
    });
    child
}

fn between_marks(said: &[u8]) -> Option<String> {
    let said = String::from_utf8_lossy(said);
    let (_, rest) = said.split_once(MARK)?;
    let (path, _) = rest.split_once(MARK)?;
    (!path.is_empty()).then(|| path.to_owned())
}

fn end(mut shell: Child) {
    // The shell leads its session, and it is not waited for before this, so the number is still its own.
    if let Ok(group) = i32::try_from(shell.id()) {
        // SAFETY: a plain system call on the group this process started.
        unsafe { libc::killpg(group, libc::SIGKILL) };
    }
    std::thread::spawn(move || {
        let _ = shell.wait();
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A shell whose interactive profile is `rc`: it prints a greeting, and knows /usr/bin only without one.
    fn shell(dir: &std::path::Path, rc: &str) -> Vec<OsString> {
        let script = dir.join("shell.sh");
        let text = format!(
            "PATH=/quiet:/usr/bin:/bin\necho Welcome\nif [ \"$1\" = -i ]; then\n{rc}\nfi\n\
             for last; do :; done\neval \"$last\"\necho Bye\n"
        );
        std::fs::write(&script, text).expect("script");
        vec!["/bin/sh".into(), script.into()]
    }

    fn asked(rc: &str) -> (Option<String>, Duration) {
        let dir = tempfile::tempdir().expect("tempdir");
        let begun = Instant::now();
        let path = read(&shell(dir.path(), rc), Duration::from_secs(5));
        (path, begun.elapsed())
    }

    #[test]
    fn the_path_an_interactive_shell_sets_is_found_between_what_its_profile_prints() {
        let (path, _) = asked("PATH=/from/rc:$PATH; echo 'Good morning'");
        assert_eq!(path.as_deref(), Some("/from/rc:/quiet:/usr/bin:/bin"));
    }

    #[test]
    fn a_profile_that_asks_something_gets_no_answer_and_goes_on() {
        let (path, took) = asked("read answer; PATH=/asked:$answer");
        assert_eq!(path.as_deref(), Some("/asked:"));
        assert!(took < Duration::from_secs(5));
    }

    #[test]
    fn a_profile_that_ends_the_shell_leaves_the_quiet_one() {
        let (path, took) = asked("exit 3");
        assert_eq!(path.as_deref(), Some("/quiet:/usr/bin:/bin"));
        assert!(took < Duration::from_secs(5));
    }

    #[test]
    fn a_profile_that_leaves_a_program_running_does_not_hold_up_the_answer() {
        let (path, took) = asked("sleep 60 &\nPATH=/with/helper");
        assert_eq!(path.as_deref(), Some("/with/helper"));
        assert!(took < Duration::from_secs(5));
    }

    #[test]
    fn a_profile_that_hangs_is_ended_at_the_limit_and_leaves_the_quiet_one() {
        let dir = tempfile::tempdir().expect("tempdir");
        let note = dir.path().join("pid");
        let rc = format!("echo $$ > '{}'\nsleep 60", note.display());
        let begun = Instant::now();
        let path = read(&shell(dir.path(), &rc), Duration::from_secs(2));
        assert_eq!(path.as_deref(), Some("/quiet:/usr/bin:/bin"));
        assert!(begun.elapsed() < Duration::from_secs(10));

        let pid = std::fs::read_to_string(note).expect("the shell ran");
        let pid = pid.trim().parse().expect("a number");
        while draggy_tools::spawn::pid_alive(pid) {
            assert!(begun.elapsed() < Duration::from_secs(20), "still running");
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    #[test]
    fn a_shell_that_is_not_there_changes_nothing() {
        assert_eq!(read(&["/no/such/shell".into()], LIMIT), None);
    }
}
