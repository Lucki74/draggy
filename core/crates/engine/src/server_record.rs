//! The llama-server Draggy last started, recorded in the data folder, so one that a crash or a force quit left running
//! is stopped at the next start. Only a process whose start time and name still match the record is ever touched.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use draggy_tools::spawn::kill_tree;

const FILE: &str = "llama-server.pid";

/// What the record holds: the server's pid, who it is, and the Draggy process that started it.
#[derive(Debug, PartialEq, Eq)]
struct Record {
    pid: u32,
    identity: String,
    owner: u32,
}

/// This Draggy process. Windows records nothing, so it needs no pid.
fn this_process() -> u32 {
    #[cfg(unix)]
    {
        nix::unistd::getpid().as_raw().unsigned_abs()
    }
    #[cfg(not(unix))]
    {
        0
    }
}

fn file(user_data: &Path) -> PathBuf {
    user_data.join(FILE)
}

fn read(user_data: &Path) -> Option<Record> {
    let text = fs::read_to_string(file(user_data)).ok()?;
    let mut lines = text.lines();
    let pid = lines.next()?.parse().ok()?;
    let owner = lines.next()?.parse().ok()?;
    let identity = lines.next()?.to_owned();
    Some(Record {
        pid,
        identity,
        owner,
    })
}

/// Who a live process is: its start time and name. None once it is gone or a zombie, or where it cannot be read.
async fn identity(pid: u32) -> Option<String> {
    #[cfg(target_os = "linux")]
    {
        let stat = fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
        // The name sits in parentheses and may hold spaces or parentheses; the fields after it are plain.
        let (name, rest) = stat.split_once(" (")?.1.rsplit_once(") ")?;
        let fields: Vec<&str> = rest.split_whitespace().collect();
        if matches!(fields.first(), Some(&("Z" | "X"))) {
            return None;
        }
        // Field 22 of the file, the start time in ticks since boot; `rest` starts at field 3.
        let started = fields.get(19)?;
        Some(format!("{started} {name}"))
    }
    #[cfg(target_os = "macos")]
    {
        let pid = pid.to_string();
        let args = ["-o", "lstart=,comm=", "-p", pid.as_str()];
        let out = draggy_tools::spawn::exec_hidden("/bin/ps", &args, |_| {})
            .await
            .ok()?;
        let text = String::from_utf8_lossy(&out.stdout).trim().to_owned();
        (out.status.success() && !text.is_empty() && !text.ends_with("<defunct>")).then_some(text)
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    {
        // Windows ends every child through the job object, so there is nothing to record.
        let _ = pid;
        None
    }
}

/// Records a server this process just started.
pub async fn remember(user_data: &Path, pid: u32) {
    let Some(identity) = identity(pid).await else {
        return;
    };
    let owner = this_process();
    if let Err(error) = fs::write(file(user_data), format!("{pid}\n{owner}\n{identity}\n")) {
        tracing::debug!(target: "engine.llama", error = %error, "server record not written");
    }
}

/// Drops the record once the server it names has exited.
pub fn forget(user_data: &Path, pid: u32) {
    if read(user_data).is_some_and(|record| record.pid == pid) {
        let _ = fs::remove_file(file(user_data));
    }
}

/// Stops a server an earlier Draggy run left behind, and waits until it is gone. A server of this run, or a process
/// that only reuses the recorded pid, is left alone. Returns whether one was stopped.
pub async fn reap(user_data: &Path) -> bool {
    let Some(record) = read(user_data) else {
        return false;
    };
    if record.owner == this_process() {
        return false;
    }
    let _ = fs::remove_file(file(user_data));
    if identity(record.pid).await.as_deref() != Some(record.identity.as_str()) {
        return false;
    }
    tracing::warn!(target: "engine.llama", pid = record.pid, "stopping a server left by an earlier run");
    kill_tree(record.pid, false).await;
    for _ in 0..50 {
        if identity(record.pid).await.is_none() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    true
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use draggy_tools::spawn::spawn_hidden;

    fn write(user_data: &Path, pid: u32, owner: u32, identity: &str) {
        fs::write(file(user_data), format!("{pid}\n{owner}\n{identity}\n")).unwrap();
    }

    #[tokio::test]
    async fn a_server_left_by_an_earlier_run_is_stopped() {
        let dir = tempfile::tempdir().unwrap();
        let mut orphan = spawn_hidden("sleep", &["30"], |_| {}).unwrap();
        let pid = orphan.id().unwrap();
        remember(dir.path(), pid).await;
        let who = read(dir.path()).expect("recorded").identity;
        // The same record as an earlier Draggy process would have left it.
        write(dir.path(), pid, this_process() + 1, &who);

        assert!(reap(dir.path()).await);
        let status = tokio::time::timeout(Duration::from_secs(5), orphan.wait()).await;
        assert!(
            !status.unwrap().unwrap().success(),
            "the orphan kept running"
        );
        assert!(!file(dir.path()).exists());
    }

    #[tokio::test]
    async fn a_process_that_only_reuses_the_pid_is_left_alone() {
        let dir = tempfile::tempdir().unwrap();
        let mut bystander = spawn_hidden("sleep", &["30"], |_| {}).unwrap();
        let pid = bystander.id().unwrap();
        write(dir.path(), pid, this_process() + 1, "0 llama-server");

        assert!(!reap(dir.path()).await);
        let still = tokio::time::timeout(Duration::from_millis(300), bystander.wait()).await;
        assert!(
            still.is_err(),
            "a process the record did not match was stopped"
        );
        assert!(!file(dir.path()).exists(), "a stale record is dropped");
        bystander.start_kill().unwrap();
    }

    #[tokio::test]
    async fn a_server_of_this_run_is_never_reaped_and_is_forgotten_when_it_exits() {
        let dir = tempfile::tempdir().unwrap();
        let mut ours = spawn_hidden("sleep", &["30"], |_| {}).unwrap();
        let pid = ours.id().unwrap();
        remember(dir.path(), pid).await;

        assert!(!reap(dir.path()).await);
        assert!(file(dir.path()).exists());
        forget(dir.path(), pid + 1);
        assert!(
            file(dir.path()).exists(),
            "another pid's exit dropped the record"
        );
        forget(dir.path(), pid);
        assert!(!file(dir.path()).exists());
        ours.start_kill().unwrap();
    }
}
