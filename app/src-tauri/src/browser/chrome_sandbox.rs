//! Whether the agent's Chrome can start its sandbox here, which only Linux can block. Draggy never runs Chrome without
//! one, so a short-lived child makes the namespaces Chrome's sandbox makes, and Chrome itself is never started to check.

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

/// The probe's answer: the namespaces could be made, or the error that stopped it.
pub fn probe_verdict(probe: &io::Result<()>, settings: Settings) -> Option<Blocked> {
    let error = probe.as_ref().err()?;
    // Only a refused namespace is down to the settings. A slow or failed fork says nothing about them.
    let refused = matches!(
        error.kind(),
        io::ErrorKind::PermissionDenied | io::ErrorKind::StorageFull | io::ErrorKind::InvalidInput
    );
    Some(if refused {
        settings.cause()
    } else {
        Blocked::Other
    })
}

/// Chrome's words when neither its namespace sandbox nor its setuid one can start.
pub fn is_sandbox_failure(chrome_said: &str) -> bool {
    chrome_said.contains("No usable sandbox") || chrome_said.contains("SUID sandbox")
}

/// The probe's answer. Off Linux nothing can block the sandbox, so nothing is started.
#[cfg(target_os = "linux")]
pub async fn check() -> Option<Blocked> {
    let blocked = probe_verdict(&linux::probe().await, Settings::read());
    tracing::info!(target: "browser.sandbox", "probed: {blocked:?}");
    blocked
}

#[cfg(not(target_os = "linux"))]
pub async fn check() -> Option<Blocked> {
    None
}

#[cfg(target_os = "linux")]
mod linux {
    use std::io;
    use std::time::Duration;

    use draggy_tools::spawn::{hidden_command, spawn_command};

    /// The probe makes three writes and exits; a child that takes longer is dropped, which kills it.
    const PROBE_WAIT: Duration = Duration::from_secs(5);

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
        let mut child = spawn_command(command)?;
        let status = tokio::time::timeout(PROBE_WAIT, child.wait())
            .await
            .map_err(|_| io::Error::from(io::ErrorKind::TimedOut))??;
        if status.success() {
            Ok(())
        } else {
            Err(io::Error::other(format!("the probe ended with {status}")))
        }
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
    fn a_probe_that_timed_out_or_could_not_fork_is_not_blamed_on_the_settings() {
        for kind in [
            io::ErrorKind::TimedOut,
            io::ErrorKind::OutOfMemory,
            io::ErrorKind::WouldBlock,
        ] {
            assert_eq!(
                probe_verdict(&Err(kind.into()), UBUNTU),
                Some(Blocked::Other)
            );
        }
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
