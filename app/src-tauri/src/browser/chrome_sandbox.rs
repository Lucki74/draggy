//! Whether the agent's Chrome can start its sandbox here. Draggy never runs Chrome without one, so where it cannot
//! start, the download is not offered and the model gets no browser tools. Only Linux can block it.
//!
//! Before the download there is no Chrome to ask, so a child of Draggy makes the user namespace Chrome's sandbox
//! makes. Once Chrome is installed, Chrome itself is started once per run and its answer wins.

use std::io;
use std::path::Path;

use serde::Serialize;

/// Why Chrome's sandbox cannot start, named by the setting a person can change.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Blocked {
    /// AppArmor's restriction on unprivileged user namespaces, on by default since Ubuntu 23.10.
    AppArmor,
    /// User namespaces are turned off by `user.max_user_namespaces` or `kernel.unprivileged_userns_clone`.
    UsernsOff,
    /// Anything else, such as a container or a confined package that refuses new namespaces.
    Other,
}

/// The kernel settings that say which `Blocked` it is.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Settings {
    pub apparmor_restricts: bool,
    pub userns_off: bool,
}

impl Settings {
    pub fn read() -> Self {
        let number = |name: &str| {
            std::fs::read_to_string(Path::new("/proc/sys").join(name))
                .ok()
                .and_then(|text| text.trim().parse::<u64>().ok())
        };
        Self {
            apparmor_restricts: number("kernel/apparmor_restrict_unprivileged_userns") == Some(1),
            userns_off: number("user/max_user_namespaces") == Some(0)
                || number("kernel/unprivileged_userns_clone") == Some(0),
        }
    }

    pub fn cause(self) -> Blocked {
        if self.userns_off {
            Blocked::UsernsOff
        } else if self.apparmor_restricts {
            Blocked::AppArmor
        } else {
            Blocked::Other
        }
    }
}

/// The probe's answer: the namespace could be made, or the error that stopped it.
pub fn probe_verdict(probe: &io::Result<()>, settings: Settings) -> Option<Blocked> {
    probe.is_err().then(|| settings.cause())
}

/// Chrome's own answer, from what it printed before it quit. `None` when it started.
pub fn launch_verdict(chrome_said: Option<&str>, settings: Settings) -> Option<Blocked> {
    chrome_said
        .filter(|said| is_sandbox_failure(said))
        .map(|_| settings.cause())
}

/// Chrome's words when neither its namespace sandbox nor its setuid one can start.
pub fn is_sandbox_failure(chrome_said: &str) -> bool {
    chrome_said.contains("No usable sandbox") || chrome_said.contains("SUID sandbox")
}

/// Asks Chrome itself when it is installed, and the probe before that.
#[cfg(target_os = "linux")]
pub async fn check(data_dir: &Path, chrome: Option<&Path>) -> Option<Blocked> {
    let settings = Settings::read();
    let blocked = match chrome {
        Some(binary) => launch_verdict(
            linux::start_once(data_dir, binary).await.as_deref(),
            settings,
        ),
        None => probe_verdict(&linux::probe().await, settings),
    };
    tracing::info!(target: "browser.sandbox", "checked: {blocked:?}");
    blocked
}

#[cfg(not(target_os = "linux"))]
pub async fn check(_data_dir: &Path, _chrome: Option<&Path>) -> Option<Blocked> {
    None
}

#[cfg(target_os = "linux")]
mod linux {
    use std::fs;
    use std::io;
    use std::path::Path;
    use std::time::Duration;

    use draggy_tools::spawn::{hidden_command, kill_tree, spawn_hidden_server};

    use crate::browser::chrome_session::{devtools_endpoint, drain, launch_args};

    const CHECK_PROFILE: &str = "sandbox-check";
    const START_WAIT: Duration = Duration::from_secs(15);

    /// In a child of Draggy, which runs under the same AppArmor label as the Chrome it would start: a new user,
    /// PID and network namespace with the ID maps written, as Chrome's namespace sandbox does.
    pub async fn probe() -> io::Result<()> {
        // SAFETY: getuid and getgid cannot fail and touch no memory.
        let (uid, gid) = unsafe { (libc::getuid(), libc::getgid()) };
        let writes = [
            (c"/proc/self/setgroups", "deny".to_owned()),
            (c"/proc/self/uid_map", format!("{uid} {uid} 1")),
            (c"/proc/self/gid_map", format!("{gid} {gid} 1")),
        ];
        let mut command = hidden_command("/bin/true", &[] as &[&str], |_| {});
        // SAFETY: between fork and exec the hook only makes system calls on memory prepared before the fork, and it
        // ends the child itself, so `/bin/true` is never run.
        unsafe {
            command.pre_exec(move || {
                let flags = libc::CLONE_NEWUSER | libc::CLONE_NEWPID | libc::CLONE_NEWNET;
                if libc::unshare(flags) != 0 {
                    return Err(io::Error::last_os_error());
                }
                for (path, text) in &writes {
                    let fd = libc::open(path.as_ptr(), libc::O_WRONLY | libc::O_CLOEXEC);
                    if fd < 0 {
                        return Err(io::Error::last_os_error());
                    }
                    let written = libc::write(fd, text.as_ptr().cast(), text.len());
                    libc::close(fd);
                    if written < 0 {
                        return Err(io::Error::last_os_error());
                    }
                }
                libc::_exit(0)
            });
        }
        let status = command.spawn()?.wait().await?;
        if status.success() {
            Ok(())
        } else {
            Err(io::Error::other(format!("the probe ended with {status}")))
        }
    }

    /// Starts the installed Chrome with the agent's flags and a throwaway profile, then stops it. Returns what it
    /// printed when it quit before DevTools answered; `None` when it started or did not answer in time.
    pub async fn start_once(data_dir: &Path, binary: &Path) -> Option<String> {
        let profile = data_dir.join("browser").join(CHECK_PROFILE);
        let _ = fs::remove_dir_all(&profile);
        fs::create_dir_all(&profile).ok()?;
        let said = match spawn_hidden_server(binary, &launch_args(&profile), |_| {}) {
            Ok(mut child) => {
                if let Some(stdout) = child.stdout.take() {
                    tokio::spawn(drain(stdout));
                }
                let said = match child.stderr.take() {
                    Some(stderr) => tokio::time::timeout(START_WAIT, devtools_endpoint(stderr))
                        .await
                        .ok()
                        .and_then(Result::err),
                    None => None,
                };
                if let Some(pid) = child.id() {
                    kill_tree(pid, false).await;
                }
                let _ = child.wait().await;
                said
            }
            Err(error) => {
                tracing::warn!(target: "browser.sandbox", "Chrome did not start: {error}");
                None
            }
        };
        let _ = fs::remove_dir_all(&profile);
        said
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const UBUNTU: Settings = Settings {
        apparmor_restricts: true,
        userns_off: false,
    };

    #[test]
    fn a_probe_that_works_blocks_nothing_whatever_the_settings() {
        assert_eq!(probe_verdict(&Ok(()), UBUNTU), None);
    }

    #[test]
    fn a_refused_probe_is_named_by_the_setting_behind_it() {
        let refused = Err(io::Error::from(io::ErrorKind::PermissionDenied));
        assert_eq!(probe_verdict(&refused, UBUNTU), Some(Blocked::AppArmor));
        let off = Settings {
            apparmor_restricts: true,
            userns_off: true,
        };
        assert_eq!(probe_verdict(&refused, off), Some(Blocked::UsernsOff));
        assert_eq!(
            probe_verdict(&refused, Settings::default()),
            Some(Blocked::Other)
        );
    }

    #[test]
    fn chrome_s_own_answer_wins_over_the_settings() {
        let said = "[1:1:FATAL:zygote_host_impl_linux.cc(145)] No usable sandbox! If you are running on Ubuntu 23.10+\n";
        assert_eq!(launch_verdict(Some(said), UBUNTU), Some(Blocked::AppArmor));
        assert_eq!(launch_verdict(None, UBUNTU), None);
        let library = "chrome: error while loading shared libraries: libnss3.so\n";
        assert_eq!(launch_verdict(Some(library), UBUNTU), None);
        let setuid = "The SUID sandbox helper binary was found, but is not configured correctly.";
        assert_eq!(
            launch_verdict(Some(setuid), Settings::default()),
            Some(Blocked::Other)
        );
    }

    #[test]
    fn the_cause_serialises_as_the_renderer_reads_it() {
        let names: Vec<_> = [Blocked::AppArmor, Blocked::UsernsOff, Blocked::Other]
            .iter()
            .map(|cause| serde_json::to_value(cause).unwrap())
            .collect();
        assert_eq!(names, ["appArmor", "usernsOff", "other"]);
    }
}
