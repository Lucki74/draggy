//! Windows jobs for the children Draggy starts. Each child gets a job of its own, so a stop ends everything the child
//! started, including a process it starts while the stop runs. Those jobs sit inside one app-wide job that Windows
//! closes when Draggy's process ends, however it ends, and that job then ends the children, so a crash or a kill from
//! Task Manager leaves no llama-server, sd-server or shell running. Neither job lets a process break away.

#[cfg(windows)]
pub fn install() {
    use std::collections::BTreeMap;
    use std::sync::{Mutex, MutexGuard, OnceLock, PoisonError};
    use windows::Win32::Foundation::{CloseHandle, HANDLE};
    use windows::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, TH32CS_SNAPTHREAD, THREADENTRY32, Thread32First, Thread32Next,
    };
    use windows::Win32::System::JobObjects::{
        AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
        JOBOBJECT_BASIC_ACCOUNTING_INFORMATION, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
        JobObjectBasicAccountingInformation, JobObjectBasicProcessIdList,
        JobObjectExtendedLimitInformation, QueryInformationJobObject, SetInformationJobObject,
        TerminateJobObject,
    };
    use windows::Win32::System::Threading::{
        OpenProcess, OpenThread, PROCESS_SET_QUOTA, PROCESS_TERMINATE, ResumeThread,
        THREAD_SUSPEND_RESUME, TerminateProcess,
    };
    use windows::core::PCWSTR;

    static APP_JOB: OnceLock<Option<usize>> = OnceLock::new();
    /// Each child's own job by its pid, until the job is ended or has no process left.
    static JOBS: Mutex<BTreeMap<u32, usize>> = Mutex::new(BTreeMap::new());

    fn handle(raw: usize) -> HANDLE {
        HANDLE(raw as *mut _)
    }

    fn jobs() -> MutexGuard<'static, BTreeMap<u32, usize>> {
        JOBS.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn app_job() -> Option<HANDLE> {
        let raw = *APP_JOB.get_or_init(|| {
            // SAFETY: the job handle is created here and kept open for the life of the process on purpose, since
            // closing it is what ends the children. The limits struct lives for the call.
            unsafe {
                let job = CreateJobObjectW(None, PCWSTR::null()).ok()?;
                let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
                limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
                let set = SetInformationJobObject(
                    job,
                    JobObjectExtendedLimitInformation,
                    std::ptr::addr_of!(limits).cast(),
                    std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
                );
                if set.is_err() {
                    let _ = CloseHandle(job);
                    return None;
                }
                Some(job.0 as usize)
            }
        });
        raw.map(handle)
    }

    fn has_processes(job: HANDLE) -> bool {
        let mut info = JOBOBJECT_BASIC_ACCOUNTING_INFORMATION::default();
        // SAFETY: `job` is a handle this module holds open; `info` lives for the call.
        let asked = unsafe {
            QueryInformationJobObject(
                Some(job),
                JobObjectBasicAccountingInformation,
                std::ptr::addr_of_mut!(info).cast(),
                std::mem::size_of::<JOBOBJECT_BASIC_ACCOUNTING_INFORMATION>() as u32,
                None,
            )
        };
        asked.is_err() || info.ActiveProcesses > 0
    }

    fn keep(pid: u32, job: HANDLE) {
        let mut jobs = jobs();
        jobs.retain(|_, raw| {
            let live = has_processes(handle(*raw));
            if !live {
                // SAFETY: the handle leaves the map here and is closed once.
                let _ = unsafe { CloseHandle(handle(*raw)) };
            }
            live
        });
        if let Some(old) = jobs.insert(pid, job.0 as usize) {
            // SAFETY: as above.
            let _ = unsafe { CloseHandle(handle(old)) };
        }
    }

    /// Puts the child in the app-wide job, then in a new job of its own, which Windows nests inside the first.
    fn join_jobs(pid: u32) {
        // SAFETY: the process handle is opened, used and closed here; the child's job handle goes to the map or is
        // closed. Joining is best effort.
        unsafe {
            let Ok(process) = OpenProcess(PROCESS_SET_QUOTA | PROCESS_TERMINATE, false, pid) else {
                return;
            };
            if let Some(job) = app_job() {
                let _ = AssignProcessToJobObject(job, process);
            }
            if let Ok(job) = CreateJobObjectW(None, PCWSTR::null()) {
                if AssignProcessToJobObject(job, process).is_ok() {
                    keep(pid, job);
                } else {
                    let _ = CloseHandle(job);
                }
            }
            let _ = CloseHandle(process);
        }
    }

    /// The standard library keeps no handle to a child's first thread, so it is found by the pid that owns it.
    fn resume(pid: u32) -> bool {
        let mut resumed = false;
        // SAFETY: the snapshot and thread handles are opened and closed here; `entry` lives across the calls.
        unsafe {
            let Ok(snapshot) = CreateToolhelp32Snapshot(TH32CS_SNAPTHREAD, 0) else {
                return false;
            };
            let mut entry = THREADENTRY32 {
                dwSize: std::mem::size_of::<THREADENTRY32>() as u32,
                ..Default::default()
            };
            let mut more = Thread32First(snapshot, &raw mut entry).is_ok();
            while more {
                if entry.th32OwnerProcessID == pid
                    && let Ok(thread) = OpenThread(THREAD_SUSPEND_RESUME, false, entry.th32ThreadID)
                {
                    resumed |= ResumeThread(thread) != u32::MAX;
                    let _ = CloseHandle(thread);
                }
                more = Thread32Next(snapshot, &raw mut entry).is_ok();
            }
            let _ = CloseHandle(snapshot);
        }
        resumed
    }

    fn adopt(pid: u32, suspended: bool) {
        join_jobs(pid);
        if suspended && !resume(pid) {
            tracing::warn!(target: "proc.job", "a suspended child could not be resumed; ending it");
            // SAFETY: the process handle is opened, used and closed here.
            unsafe {
                if let Ok(process) = OpenProcess(PROCESS_TERMINATE, false, pid) {
                    let _ = TerminateProcess(process, 1);
                    let _ = CloseHandle(process);
                }
            }
        }
    }

    fn end(pid: u32) -> bool {
        let Some(raw) = jobs().remove(&pid) else {
            return false;
        };
        // SAFETY: the handle left the map above and is closed once. Exit code 1 is what taskkill /F leaves.
        unsafe {
            let ended = TerminateJobObject(handle(raw), 1).is_ok();
            let _ = CloseHandle(handle(raw));
            ended
        }
    }

    /// JOBOBJECT_BASIC_PROCESS_ID_LIST with room for more than its one pid. Windows refuses when that is too little.
    #[repr(C)]
    struct Members {
        assigned: u32,
        listed: u32,
        pids: [usize; 256],
    }

    fn members(pid: u32) -> Option<Vec<u32>> {
        // Held for the call, so that nobody closes the handle meanwhile.
        let jobs = jobs();
        let job = handle(*jobs.get(&pid)?);
        let mut list = Members {
            assigned: 0,
            listed: 0,
            pids: [0; 256],
        };
        // SAFETY: `job` stays open while the map is locked; `list` lives for the call and has the layout asked for.
        unsafe {
            QueryInformationJobObject(
                Some(job),
                JobObjectBasicProcessIdList,
                std::ptr::addr_of_mut!(list).cast(),
                std::mem::size_of::<Members>() as u32,
                None,
            )
        }
        .ok()?;
        let listed = list.pids.get(..list.listed as usize)?;
        Some(listed.iter().map(|pid| *pid as u32).collect())
    }

    draggy_tools::spawn::set_adopter(draggy_tools::spawn::Adopter {
        adopt,
        end,
        members,
    });
}

/// On Linux each server Draggy starts gets SIGTERM from the kernel when Draggy dies, however it dies, so a crash or a
/// force quit leaves no llama-server holding its port and memory.
#[cfg(target_os = "linux")]
pub fn install() {
    draggy_tools::spawn::set_server_armer(arm_server);
}

#[cfg(target_os = "linux")]
fn arm_server(command: &mut tokio::process::Command) {
    let parent = std::process::id();
    // SAFETY: the hook calls only prctl and getppid and allocates nothing, so it is sound between fork and exec.
    unsafe {
        command.pre_exec(move || draggy_tools::spawn::die_with_parent(parent));
    }
}

#[cfg(target_os = "macos")]
pub fn install() {}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use std::time::{Duration, Instant};

    use draggy_tools::spawn::{spawn_hidden, spawn_hidden_server};

    /// Whether a pid names no running process: gone, or a zombie nobody reaped yet.
    fn ended(pid: u32) -> bool {
        let Ok(stat) = std::fs::read_to_string(format!("/proc/{pid}/stat")) else {
            return true;
        };
        let state = stat.rsplit_once(") ").map(|(_, rest)| rest.trim_start());
        state.is_some_and(|rest| rest.starts_with('Z') || rest.starts_with('X'))
    }

    #[tokio::test]
    async fn a_server_dies_with_the_process_that_started_it() {
        const NAME: &str = "child_job::tests::a_server_dies_with_the_process_that_started_it";
        // Run again as its own child, this test plays Draggy: it starts a server, writes its pid and waits to be killed.
        if let Some(path) = std::env::var_os("DRAGGY_TEST_SERVER_PARENT") {
            super::install();
            let server = spawn_hidden_server("sleep", &["60"], |_| {}).expect("server starts");
            let pid = server.id().unwrap_or(0);
            std::fs::write(path, format!("{pid}\n")).expect("write pid");
            tokio::time::sleep(Duration::from_secs(60)).await;
            return;
        }
        let exe = std::env::current_exe().expect("test binary");
        let dir = tempfile::tempdir().expect("tempdir");
        let pid_file = dir.path().join("server.pid");
        let args = ["--exact", NAME, "--test-threads=1"];
        let mut parent = spawn_hidden(&exe, &args, |command| {
            command.env("DRAGGY_TEST_SERVER_PARENT", &pid_file);
        })
        .expect("parent starts");
        let deadline = Instant::now() + Duration::from_secs(20);
        let server = loop {
            let written = std::fs::read_to_string(&pid_file).unwrap_or_default();
            if let Some(pid) = written.strip_suffix('\n') {
                break pid.parse::<u32>().expect("pid");
            }
            assert!(
                Instant::now() < deadline,
                "the parent never named its server"
            );
            tokio::time::sleep(Duration::from_millis(50)).await;
        };
        assert!(server > 0 && !ended(server));

        parent.start_kill().expect("kill");
        parent.wait().await.expect("wait");
        let deadline = Instant::now() + Duration::from_secs(5);
        while !ended(server) && Instant::now() < deadline {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        let survived = !ended(server);
        if survived {
            draggy_tools::spawn::kill_tree(server, false).await;
        }
        assert!(!survived, "the server outlived the process that started it");
    }
}
