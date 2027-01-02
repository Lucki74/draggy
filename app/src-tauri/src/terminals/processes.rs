//! The processes on this computer, to tell a shell at its prompt from one at work.

use draggy_tools::shells::PosixRuntime;

pub(super) struct Process {
    pub pid: u32,
    pub parent: u32,
    pub name: String,
}

/// Started by many a .bashrc. They hold keys, show nothing and outlive the shell, so ending it loses nothing of them.
const AGENTS: [&str; 2] = ["ssh-agent", "gpg-agent"];

/// Whether the shell runs a program, in front or in the background. When unclear it does, so nobody ends one
/// believing it idle. `job` holds what the shell's Windows job contains.
pub(super) fn at_work(
    shell: u32,
    runtime: Option<PosixRuntime>,
    processes: &[Process],
    job: Option<&[u32]>,
) -> bool {
    let named = |one: &Process, names: &[&str]| {
        let name = one.name.to_ascii_lowercase();
        names.contains(&name.strip_suffix(".exe").unwrap_or(&name))
    };
    let mut started = processes.iter().filter(|one| one.parent == shell);
    let bash = match runtime {
        None => return started.next().is_some(),
        Some(PosixRuntime::Beside) => shell,
        // Git's launcher only waits for the one bash it started, which is the shell the user types into.
        Some(PosixRuntime::Below) => match (started.next(), started.next()) {
            (Some(inner), None) if named(inner, &["bash", "sh"]) => inner.pid,
            _ => return true,
        },
    };
    // This bash forks itself to start a program, and the fork ends once the program runs. The program's parent is
    // then gone, so bash seems to have no child. The job still holds them all.
    let Some(job) = job.filter(|job| job.contains(&bash)) else {
        return true;
    };
    job.iter()
        .filter(|pid| **pid != shell && **pid != bash)
        .any(|pid| {
            let known = processes.iter().find(|one| one.pid == *pid);
            !known.is_some_and(|one| named(one, &AGENTS))
        })
}

/// Every running process. None when the system does not say. One that has ended but that its shell has not cleared
/// away yet (state Z) is left out.
#[cfg(unix)]
pub(super) fn processes() -> Option<Vec<Process>> {
    let args = [
        "-A", "-o", "pid=", "-o", "ppid=", "-o", "stat=", "-o", "comm=",
    ]
    .map(String::from);
    let out = draggy_tools::spawn::output_blocking("ps", &args).ok()?;
    let processes: Vec<Process> = String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter_map(|line| {
            let mut fields = line.split_whitespace();
            let pid = fields.next()?.parse().ok()?;
            let parent = fields.next()?.parse().ok()?;
            let ended = fields.next()?.starts_with('Z');
            let name = fields.next().unwrap_or_default().to_owned();
            (!ended).then_some(Process { pid, parent, name })
        })
        .collect();
    (out.status.success() && !processes.is_empty()).then_some(processes)
}

/// Every running process. None when the system does not say.
#[cfg(windows)]
pub(super) fn processes() -> Option<Vec<Process>> {
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW,
        TH32CS_SNAPPROCESS,
    };

    let mut processes = Vec::new();
    // SAFETY: the snapshot handle is opened and closed here; `entry` lives across the calls.
    unsafe {
        let snapshot = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0).ok()?;
        let mut entry = PROCESSENTRY32W {
            dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32,
            ..Default::default()
        };
        let mut more = Process32FirstW(snapshot, &raw mut entry).is_ok();
        while more {
            let name = entry.szExeFile.split(|unit| *unit == 0).next();
            processes.push(Process {
                pid: entry.th32ProcessID,
                parent: entry.th32ParentProcessID,
                name: String::from_utf16_lossy(name.unwrap_or_default()),
            });
            more = Process32NextW(snapshot, &raw mut entry).is_ok();
        }
        let _ = CloseHandle(snapshot);
    }
    (!processes.is_empty()).then_some(processes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use PosixRuntime::{Below, Beside};

    const DRAGGY: u32 = 10;
    const SHELL: u32 = 20;
    const INNER: u32 = 21;
    const PROGRAM: u32 = 30;
    /// The fork that started a program and is gone since.
    const GONE: u32 = 99;

    fn table(rows: &[(u32, u32, &str)]) -> Vec<Process> {
        let row = |&(pid, parent, name): &(u32, u32, &str)| Process {
            pid,
            parent,
            name: name.to_owned(),
        };
        rows.iter().map(row).collect()
    }

    /// Git's launcher with its inner bash, then `more`. The job holds them all.
    fn git_bash(more: &[(u32, u32, &str)]) -> bool {
        let mut rows = vec![(SHELL, DRAGGY, "bash.exe"), (INNER, SHELL, "bash.exe")];
        rows.extend(more);
        let job: Vec<u32> = rows.iter().map(|row| row.0).collect();
        // A program of somebody else, outside the job.
        rows.push((40, GONE, "sleep.exe"));
        at_work(SHELL, Some(Below), &table(&rows), Some(&job))
    }

    #[test]
    fn git_bash_is_idle_while_its_launcher_only_holds_the_inner_bash() {
        assert!(!git_bash(&[]));
    }

    #[test]
    fn git_bash_is_at_work_when_its_inner_bash_runs_something() {
        assert!(git_bash(&[(PROGRAM, INNER, "node.exe")]), "a child");
        assert!(git_bash(&[(PROGRAM, INNER, "bash.exe")]), "a subshell");
        assert!(
            git_bash(&[(PROGRAM, GONE, "sleep.exe")]),
            "a program whose parent, the fork, is gone"
        );
        assert!(
            git_bash(&[(PROGRAM, SHELL, "bash.exe")]),
            "two children under the launcher"
        );
    }

    #[test]
    fn a_key_agent_alone_is_no_work() {
        assert!(!git_bash(&[(PROGRAM, GONE, "ssh-agent.exe")]));
        assert!(git_bash(&[
            (PROGRAM, GONE, "ssh-agent.exe"),
            (31, GONE, "vim.exe")
        ]));
    }

    #[test]
    fn git_bash_counts_as_at_work_when_the_system_does_not_tell_enough() {
        let whole = table(&[(SHELL, DRAGGY, "bash.exe"), (INNER, SHELL, "bash.exe")]);
        let git = |processes: &[Process], job| at_work(SHELL, Some(Below), processes, job);
        assert!(!git(&whole, Some(&[SHELL, INNER])));
        assert!(git(&whole, None), "no job");
        assert!(git(&whole, Some(&[SHELL])), "the inner bash escaped it");
        assert!(
            git(&whole, Some(&[SHELL, INNER, PROGRAM])),
            "started after the list of processes was read"
        );
        assert!(
            git(&whole[..1], Some(&[SHELL])),
            "the inner bash is gone or not there yet"
        );
        let other = table(&[(SHELL, DRAGGY, "bash.exe"), (INNER, SHELL, "vim.exe")]);
        assert!(git(&other, Some(&[SHELL, INNER])), "not a bash");
    }

    #[test]
    fn a_plain_bash_with_a_child_bash_is_at_work() {
        let bash = |more: &[(u32, u32, &str)]| {
            let mut rows = vec![(SHELL, DRAGGY, "bash.exe")];
            rows.extend(more);
            let job: Vec<u32> = rows.iter().map(|row| row.0).collect();
            at_work(SHELL, Some(Beside), &table(&rows), Some(&job))
        };
        assert!(!bash(&[]));
        assert!(bash(&[(INNER, SHELL, "bash.exe")]), "a subshell");
        assert!(bash(&[(PROGRAM, GONE, "sleep.exe")]));
    }

    #[test]
    fn any_other_shell_is_at_work_when_it_has_a_child_also_a_bash() {
        for shell in ["cmd.exe", "powershell.exe", "pwsh.exe", "zsh"] {
            let idle = table(&[(SHELL, DRAGGY, shell), (PROGRAM, DRAGGY, "node.exe")]);
            assert!(!at_work(SHELL, None, &idle, None), "{shell}");
            let busy = table(&[(SHELL, DRAGGY, shell), (INNER, SHELL, "bash.exe")]);
            assert!(at_work(SHELL, None, &busy, None), "{shell}");
        }
    }
}
