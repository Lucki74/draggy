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
        JobObjectBasicAccountingInformation, JobObjectExtendedLimitInformation,
        QueryInformationJobObject, SetInformationJobObject, TerminateJobObject,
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

    draggy_tools::spawn::set_adopter(draggy_tools::spawn::Adopter { adopt, end });
}

#[cfg(not(windows))]
pub fn install() {}
