//! Holds the system awake while the window says a task is running. Only idle sleep is held back: closing
//! a lid or choosing Sleep still sleeps. Each hold ends with the app, however it exits.

use std::sync::Mutex;

static HOLD: Mutex<Option<Hold>> = Mutex::new(None);

/// Takes or drops the hold. Returns whether the system is now held awake.
pub fn set(on: bool) -> bool {
    let mut hold = HOLD.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    if !on {
        *hold = None;
    } else if hold.is_none() {
        *hold = Hold::take()
            .inspect_err(|error| tracing::warn!("the system was not held awake: {error}"))
            .ok();
    }
    hold.is_some()
}

/// Windows ties the request to the thread that made it, so one thread keeps it until the sender drops.
#[cfg(windows)]
struct Hold(#[allow(dead_code)] std::sync::mpsc::Sender<()>);

#[cfg(windows)]
impl Hold {
    fn take() -> std::io::Result<Self> {
        use windows_sys::Win32::System::Power::{
            ES_CONTINUOUS, ES_SYSTEM_REQUIRED, SetThreadExecutionState,
        };
        let (release, released) = std::sync::mpsc::channel::<()>();
        std::thread::Builder::new()
            .name("keep-awake".into())
            .spawn(move || {
                // SAFETY: the call takes flags only and changes this thread's own state.
                unsafe { SetThreadExecutionState(ES_CONTINUOUS | ES_SYSTEM_REQUIRED) };
                let _ = released.recv();
                // SAFETY: as above.
                unsafe { SetThreadExecutionState(ES_CONTINUOUS) };
            })?;
        Ok(Self(release))
    }
}

/// macOS and Linux keep the hold in a helper of the system's own.
#[cfg(not(windows))]
struct Hold(std::process::Child);

#[cfg(not(windows))]
impl Hold {
    fn take() -> std::io::Result<Self> {
        use std::process::{Command, Stdio};
        #[cfg(target_os = "macos")]
        let mut command = {
            // `-w` ends it with the app.
            let mut command = Command::new("/usr/bin/caffeinate");
            command.args(["-i", "-w", &std::process::id().to_string()]);
            command
        };
        #[cfg(not(target_os = "macos"))]
        let mut command = {
            // `cat` reads a pipe only the app holds, so it ends with the app and the inhibitor with it.
            let mut command = Command::new("systemd-inhibit");
            command.args([
                "--what=idle:sleep",
                "--who=Draggy",
                "--why=A task is running",
                "--mode=block",
                "cat",
            ]);
            // An AppImage's libraries would break the system's tool.
            command.env_remove("LD_LIBRARY_PATH");
            command
        };
        command
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map(Self)
    }
}

#[cfg(not(windows))]
impl Drop for Hold {
    fn drop(&mut self) {
        // Closing the pipe ends `cat`, so systemd-inhibit leaves no child behind.
        drop(self.0.stdin.take());
        #[cfg(target_os = "macos")]
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_hold_is_taken_once_and_dropped() {
        let held = super::set(true);
        assert_eq!(super::set(true), held);
        assert!(!super::set(false));
    }
}
