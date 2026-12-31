//! Holds the system awake while the window says a task is running. Only idle sleep is held back: closing
//! a lid or choosing Sleep still sleeps. Each hold ends with the app, however it exits.

use std::sync::Mutex;

static HOLD: Mutex<Option<Hold>> = Mutex::new(None);

/// Takes or drops the hold. Returns whether the system is now held awake.
pub fn set(on: bool) -> bool {
    let mut hold = HOLD
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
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

/// macOS and Linux keep the hold in helpers of the system's own. Dropping them ends the hold, and each
/// also ends with the app.
#[cfg(not(windows))]
struct Hold(#[allow(dead_code)] Vec<tokio::process::Child>);

#[cfg(target_os = "macos")]
impl Hold {
    fn take() -> std::io::Result<Self> {
        // `-w` ends it with the app.
        let pid = std::process::id().to_string();
        let child =
            draggy_tools::spawn::spawn_hidden("/usr/bin/caffeinate", &["-i", "-w", &pid], |_| {})?;
        Ok(Self(vec![child]))
    }
}

#[cfg(all(unix, not(target_os = "macos")))]
impl Hold {
    /// logind's idle lock covers most desktops. GNOME suspends an idle session on its own and only honours
    /// its session manager, so it is asked as well. Neither holds back a Sleep the user chose.
    fn take() -> std::io::Result<Self> {
        // `cat` reads a pipe only the app holds, so it ends with the app and the inhibitor with it.
        let helpers: [(&str, &[&str]); 2] = [
            (
                "systemd-inhibit",
                &[
                    "--what=idle",
                    "--who=Draggy",
                    "--why=A task is running",
                    "--mode=block",
                    "cat",
                ],
            ),
            (
                "gnome-session-inhibit",
                &[
                    "--app-id",
                    "Draggy",
                    "--reason",
                    "A task is running",
                    "--inhibit",
                    "suspend",
                    "cat",
                ],
            ),
        ];
        let mut held = Vec::new();
        let mut failed = None;
        for (program, args) in helpers {
            // An AppImage's libraries would break the system's tool.
            let spawned = draggy_tools::spawn::spawn_hidden_with_input(program, args, |command| {
                command.env_remove("LD_LIBRARY_PATH");
            });
            match spawned {
                Ok(child) => held.push(child),
                Err(error) => failed = Some(error),
            }
        }
        match failed {
            Some(error) if held.is_empty() => Err(error),
            _ => Ok(Self(held)),
        }
    }
}

#[cfg(test)]
mod tests {
    #[tokio::test]
    async fn a_hold_is_taken_once_and_dropped() {
        let held = super::set(true);
        assert_eq!(super::set(true), held);
        assert!(!super::set(false));
    }
}
