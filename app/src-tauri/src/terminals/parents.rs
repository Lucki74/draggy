//! Which processes on this computer have started another one, to tell a shell at its prompt from one at work.

use std::collections::HashSet;

/// The pid of every process with a child. None when the system does not say. A child that has ended but that
/// its shell has not cleared away yet (state Z) does not count.
#[cfg(unix)]
pub(super) fn parents() -> Option<HashSet<u32>> {
    let args = ["-A", "-o", "ppid=", "-o", "stat="].map(String::from);
    let out = draggy_tools::spawn::output_blocking("ps", &args).ok()?;
    let parents: HashSet<u32> = String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter_map(|line| line.trim().split_once(' '))
        .filter(|(_, state)| !state.trim_start().starts_with('Z'))
        .filter_map(|(parent, _)| parent.parse().ok())
        .collect();
    (out.status.success() && !parents.is_empty()).then_some(parents)
}

/// The pid of every process with a child. None when the system does not say.
#[cfg(windows)]
pub(super) fn parents() -> Option<HashSet<u32>> {
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW,
        TH32CS_SNAPPROCESS,
    };

    let mut parents = HashSet::new();
    // SAFETY: the snapshot handle is opened and closed here; `entry` lives across the calls.
    unsafe {
        let snapshot = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0).ok()?;
        let mut entry = PROCESSENTRY32W {
            dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32,
            ..Default::default()
        };
        let mut more = Process32FirstW(snapshot, &raw mut entry).is_ok();
        while more {
            parents.insert(entry.th32ParentProcessID);
            more = Process32NextW(snapshot, &raw mut entry).is_ok();
        }
        let _ = CloseHandle(snapshot);
    }
    (!parents.is_empty()).then_some(parents)
}
