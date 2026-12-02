//! What every backend that boots its VM through the `draggy-sandbox` launcher shares: the VM's private folder and the
//! agent's share in it, the git mounts, the proxy's accept loop, and the launcher's log tail.

use std::hash::BuildHasher;
use std::io::{self, Write};
use std::os::unix::fs::DirBuilderExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use tokio::io::{AsyncRead, AsyncReadExt};
use tokio::net::UnixListener;
use tokio::task::JoinSet;

use super::GUEST_PROJECT;
use super::git_guard::GitShare;
use super::proxy::{self, Policy, SystemResolver};
use crate::spawn::Child;

const AGENT: &str = include_str!("agent.py");
/// Enough of the VM's console to explain a failed boot.
const LOG_TAIL: usize = 4096;

/// Where a worktree's repository appears in the guest.
const GUEST_GIT: &str = "/mnt/git";

static NEXT_VM: AtomicU32 = AtomicU32::new(0);

/// The VM's folder, which holds the agent's share and the socket. Dropping it on any path removes it.
pub(super) struct VmDir(pub(super) PathBuf);

impl VmDir {
    /// A new folder in the temp folder, under a name nobody can guess.
    pub(super) fn new() -> io::Result<Self> {
        let name = std::collections::hash_map::RandomState::new()
            .hash_one(NEXT_VM.fetch_add(1, Ordering::Relaxed));
        Self::create(&std::env::temp_dir().join(format!("draggy-vm-{name:016x}")))
    }

    /// Only this user may enter it, and it must be new, so nobody can plant or swap what the guest runs.
    fn create(path: &Path) -> io::Result<Self> {
        std::fs::DirBuilder::new().mode(0o700).create(path)?;
        Ok(Self(path.to_path_buf()))
    }

    /// Makes the agent's share, holding `agent.py`, and returns its path.
    pub(super) fn agent_share(&self) -> io::Result<PathBuf> {
        let agent_dir = self.0.join("agent");
        std::fs::create_dir(&agent_dir)?;
        write_new(&agent_dir.join("agent.py"), AGENT)?;
        Ok(agent_dir)
    }
}

impl Drop for VmDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Serves each connection the guest makes to its proxy port, until the sandbox drops the task.
pub(super) async fn accept(listener: UnixListener) {
    let policy = Policy::default();
    let mut connections = JoinSet::new();
    loop {
        tokio::select! {
            accepted = listener.accept() => match accepted {
                Ok((stream, _)) => {
                    let policy = policy.clone();
                    connections.spawn(async move { proxy::serve(stream, &SystemResolver, &policy).await });
                }
                Err(error) => {
                    // Running out of descriptors fails every accept; pausing keeps that from spinning.
                    tracing::debug!(%error, "the proxy socket failed to accept");
                    tokio::time::sleep(Duration::from_millis(50)).await;
                }
            },
            Some(_) = connections.join_next() => {}
        }
    }
}

/// The agent's mount arguments for the project's git, which the guest gets read-only. A worktree's `.git` file is
/// covered by a copy aimed at the share's place in the guest, read-only too, and a repository inside the project
/// also where it sits, or the project's share would still write it.
pub(super) fn git_mounts(
    git: &GitShare,
    project: &Path,
    agent_dir: &Path,
) -> io::Result<Vec<String>> {
    let Some(inner) = &git.worktree else {
        return Ok(vec![format!("git:{GUEST_PROJECT}/.git")]);
    };
    let pointer = format!("gitdir: {}\n", Path::new(GUEST_GIT).join(inner).display());
    write_new(&agent_dir.join("dotgit"), &pointer)?;
    let mut mounts = vec![
        format!("git:{GUEST_GIT}"),
        format!("/mnt/agent/dotgit:{GUEST_PROJECT}/.git"),
    ];
    if let Ok(relative) = git.folder.strip_prefix(project) {
        let place = Path::new(GUEST_PROJECT).join(relative);
        mounts.push(format!("git:{}", place.display()));
    }
    Ok(mounts)
}

pub(super) fn write_new(path: &Path, text: &str) -> io::Result<()> {
    std::fs::File::create_new(path)?.write_all(text.as_bytes())
}

/// Output must be drained, or a full pipe stalls the process. The tasks end when the pipes close.
pub(super) fn drain(
    child: &mut Child,
    log: &Arc<Mutex<String>>,
) -> Vec<tokio::task::JoinHandle<()>> {
    let stdout = child
        .stdout
        .take()
        .map(|pipe| tokio::spawn(keep_tail(pipe, log.clone())));
    let stderr = child
        .stderr
        .take()
        .map(|pipe| tokio::spawn(keep_tail(pipe, log.clone())));
    stdout.into_iter().chain(stderr).collect()
}

async fn keep_tail<R: AsyncRead + Unpin>(mut pipe: R, log: Arc<Mutex<String>>) {
    let mut buffer = vec![0u8; 8192];
    let mut cut = Vec::new();
    loop {
        let chunk = match pipe.read(&mut buffer).await {
            Ok(0) | Err(_) if cut.is_empty() => break,
            Ok(0) | Err(_) => String::from_utf8_lossy(&std::mem::take(&mut cut)).into_owned(),
            Ok(count) => super::decode_split(&mut cut, &buffer[..count]),
        };
        if let Ok(mut text) = log.lock() {
            text.push_str(&chunk);
            if text.len() > LOG_TAIL {
                let mut start = text.len() - LOG_TAIL;
                while !text.is_char_boundary(start) {
                    start += 1;
                }
                text.drain(..start);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_vm_folder_is_private_and_never_reused() {
        use std::os::unix::fs::PermissionsExt;
        let parent = tempfile::tempdir().expect("temp dir");
        let path = parent.path().join("vm");
        let dir = VmDir::create(&path).expect("created");
        let mode = std::fs::metadata(&path)
            .expect("exists")
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o700);
        let error = VmDir::create(&path)
            .err()
            .expect("an existing folder is refused");
        assert_eq!(error.kind(), io::ErrorKind::AlreadyExists);
        drop(dir);
        assert!(!path.exists());
    }

    #[test]
    fn a_planted_agent_is_never_written_through() {
        let dir = tempfile::tempdir().expect("temp dir");
        let target = dir.path().join("target");
        std::os::unix::fs::symlink(&target, dir.path().join("agent.py")).expect("symlink");
        assert!(write_new(&dir.path().join("agent.py"), AGENT).is_err());
        assert!(!target.exists());
    }

    #[test]
    fn a_git_folder_is_mounted_over_the_project_copy() {
        let project = tempfile::tempdir().expect("temp dir");
        let share = GitShare {
            folder: project.path().join(".git"),
            worktree: None,
        };
        assert_eq!(
            git_mounts(&share, project.path(), project.path()).expect("mounts"),
            ["git:/mnt/project/.git"]
        );
    }

    #[test]
    fn a_worktree_mounts_its_whole_repository_and_a_pointer_into_it() {
        let share = GitShare {
            folder: PathBuf::from("/repo/.git"),
            worktree: Some(PathBuf::from("worktrees/wt")),
        };
        let agent_dir = tempfile::tempdir().expect("temp dir");
        let mounts = git_mounts(&share, Path::new("/project"), agent_dir.path()).expect("mounts");
        assert_eq!(
            mounts,
            ["git:/mnt/git", "/mnt/agent/dotgit:/mnt/project/.git"]
        );
        let copy = std::fs::read_to_string(agent_dir.path().join("dotgit")).expect("copy");
        assert_eq!(copy, "gitdir: /mnt/git/worktrees/wt\n");
    }

    #[test]
    fn a_repository_inside_the_project_is_covered_where_it_sits_too() {
        let share = GitShare {
            folder: PathBuf::from("/project/store"),
            worktree: Some(PathBuf::new()),
        };
        let agent_dir = tempfile::tempdir().expect("temp dir");
        let mounts = git_mounts(&share, Path::new("/project"), agent_dir.path()).expect("mounts");
        assert_eq!(
            mounts,
            [
                "git:/mnt/git",
                "/mnt/agent/dotgit:/mnt/project/.git",
                "git:/mnt/project/store"
            ]
        );
    }
}
