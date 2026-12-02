//! The Linux backend: a libkrun VM booting the sandbox image. libkrun takes over the process that enters the VM,
//! so the launcher (`draggy-sandbox --krun`, app/sandbox) runs it as a child and core holds no unsafe code.

use std::hash::BuildHasher;
use std::io::{self, Write};
use std::os::unix::fs::DirBuilderExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use tokio::io::{AsyncRead, AsyncReadExt};
use tokio::net::{UnixListener, UnixStream};
use tokio::task::JoinSet;

use super::proxy::{self, Policy, SystemResolver};
use super::{
    ExecOutput, ExecRequest, GUEST_PROJECT, PROXY_ENV, Sandbox, SandboxError, VmConfig,
    guest_request, wire,
};
use crate::spawn::{self, CancelToken, CaptureLimits, Child};

const AGENT: &str = include_str!("agent.py");
const AGENT_PORT: u32 = 1100;
/// The guest's relay connects here, and libkrun carries each connection to the host's proxy socket.
const PROXY_PORT: u32 = 1101;
const BOOT_TIMEOUT: Duration = Duration::from_secs(20);
/// Enough of the VM's console to explain a failed boot.
const LOG_TAIL: usize = 4096;
/// Mounts the agent's share and runs it. It goes on the kernel command line, so it stays one short line.
const BOOTSTRAP: &str = "import ctypes,os;l=ctypes.CDLL(None);l.mount(b'tmpfs',b'/mnt',b'tmpfs',0,0);os.mkdir('/mnt/agent');l.mount(b'agent',b'/mnt/agent',b'virtiofs',0,0);exec(open('/mnt/agent/agent.py').read())";

/// Where a worktree's repository appears in the guest.
const GUEST_GIT: &str = "/mnt/git";

static NEXT_VM: AtomicU32 = AtomicU32::new(0);

/// Where the pieces come from. Nothing ships them yet, so the caller names each one.
#[derive(Clone, Debug)]
pub struct KrunConfig {
    pub vm: VmConfig,
    /// The `draggy-sandbox` launcher.
    pub launcher: PathBuf,
    /// Holds libkrun.so.1 and libkrunfw.so.5.
    pub lib_dir: PathBuf,
    /// The sandbox image as an ext4 file. A writable disk must not be shared by two VMs at once.
    pub root_disk: PathBuf,
    pub root_read_only: bool,
}

pub struct KrunSandbox {
    child: Child,
    socket: PathBuf,
    network: bool,
    /// The proxy's accept loop when the network is on. Dropping it ends the loop and every connection it serves.
    _proxy: JoinSet<()>,
    dir: VmDir,
}

impl Sandbox for KrunSandbox {
    type Config = KrunConfig;

    async fn start(config: KrunConfig) -> Result<Self, SandboxError> {
        let boot = |error: io::Error| SandboxError::Boot(error.to_string());
        let name = std::collections::hash_map::RandomState::new()
            .hash_one(NEXT_VM.fetch_add(1, Ordering::Relaxed));
        let dir = VmDir::create(&std::env::temp_dir().join(format!("draggy-vm-{name:016x}")))
            .map_err(boot)?;
        let agent_dir = dir.0.join("agent");
        std::fs::create_dir(&agent_dir).map_err(boot)?;
        write_new(&agent_dir.join("agent.py"), AGENT).map_err(boot)?;
        let git = GitShare::find(&config.vm.project).map_err(SandboxError::Boot)?;
        let socket = dir.0.join("agent.sock");
        let log = Arc::new(Mutex::new(String::new()));
        let mut proxy = JoinSet::new();
        let mut proxy_spec = serde_json::Value::Null;
        let mut proxy_port = 0;
        if config.vm.network {
            let path = dir.0.join("proxy.sock");
            proxy.spawn(accept(UnixListener::bind(&path).map_err(boot)?));
            proxy_spec = serde_json::json!({"port": PROXY_PORT, "socket": path});
            proxy_port = PROXY_PORT;
        }
        let mut agent_args = vec![
            "-c".to_string(),
            BOOTSTRAP.into(),
            AGENT_PORT.to_string(),
            proxy_port.to_string(),
        ];
        if let Some(git) = &git {
            agent_args.extend(git.mounts(&agent_dir).map_err(boot)?);
        }
        let spec = serde_json::json!({
            "lib_dir": config.lib_dir,
            "root_disk": config.root_disk,
            "root_read_only": config.root_read_only,
            "vcpus": config.vm.vcpus,
            "ram_mib": config.vm.ram_mib,
            "project": config.vm.project,
            "git": git.as_ref().map(|git| &git.folder),
            "agent_dir": agent_dir,
            "socket": socket,
            "port": AGENT_PORT,
            "parent": spawn::current_pid(),
            "proxy": proxy_spec,
            "exec": "/usr/bin/python3",
            "args": agent_args,
            "env": ["PATH=/usr/bin:/bin"],
        })
        .to_string();
        let mut child = spawn::hidden_command(&config.launcher, &["--krun", spec.as_str()], |_| {})
            .spawn()
            .map_err(boot)?;
        spawn::adopt(child.id());
        let drained = drain(&mut child, &log);
        let mut vm = Self {
            child,
            socket,
            network: config.vm.network,
            _proxy: proxy,
            dir,
        };
        let started = Instant::now();
        while started.elapsed() < BOOT_TIMEOUT {
            if let Ok(Some(status)) = vm.child.try_wait() {
                // The exit can be seen before the drain has read the launcher's last message.
                for task in drained {
                    let _ = task.await;
                }
                let tail = log.lock().map(|text| text.clone()).unwrap_or_default();
                return Err(SandboxError::Boot(format!(
                    "the VM exited with {status}: {tail}"
                )));
            }
            if vm.ping().await.is_ok() {
                return Ok(vm);
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        vm.stop().await;
        Err(SandboxError::Boot("the guest agent did not answer".into()))
    }

    async fn exec(
        &self,
        request: &ExecRequest,
        cancel: &CancelToken,
        limits: CaptureLimits,
    ) -> Result<ExecOutput, SandboxError> {
        let output = request.output.as_ref();
        let mut request = guest_request(request)?;
        if self.network {
            // First, so a variable the run sets itself wins.
            let proxy = PROXY_ENV.map(|(name, value)| (name.to_string(), value.to_string()));
            request.env.splice(0..0, proxy);
        }
        let stream = self.connect().await.map_err(SandboxError::Agent)?;
        wire::run(stream, &request, output, cancel, limits).await
    }

    async fn stop(mut self) {
        if let Some(pid) = self.child.id() {
            spawn::kill_tree(pid, false).await;
        }
        let _ = self.child.wait().await;
    }
}

impl KrunSandbox {
    /// libkrun listens with a backlog of 5, and a non-blocking connect to a full backlog fails at once, so bursts retry.
    async fn connect(&self) -> io::Result<UnixStream> {
        let started = Instant::now();
        loop {
            match UnixStream::connect(&self.socket).await {
                Err(error)
                    if error.kind() == io::ErrorKind::WouldBlock
                        && started.elapsed() < BOOT_TIMEOUT =>
                {
                    tokio::time::sleep(Duration::from_millis(5)).await;
                }
                result => return result,
            }
        }
    }

    async fn ping(&self) -> io::Result<()> {
        // libkrun listens on the socket before the guest does, so only an answer proves the agent is up.
        let mut stream = UnixStream::connect(&self.socket).await?;
        tokio::time::timeout(Duration::from_millis(500), wire::ping(&mut stream))
            .await
            .map_err(|_| io::Error::from(io::ErrorKind::TimedOut))?
    }

    /// The launcher's pid, for tests that check nothing outlives a stop.
    pub fn pid(&self) -> Option<u32> {
        self.child.id()
    }

    /// The host end of the guest's proxy port, for tests that check a stop closes it.
    pub fn proxy_socket(&self) -> Option<PathBuf> {
        self.network.then(|| self.dir.0.join("proxy.sock"))
    }
}

/// Serves each connection the guest makes to its proxy port, until the sandbox drops the task.
async fn accept(listener: UnixListener) {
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

/// The VM's folder, which holds the agent's share and the socket. Dropping it on any path removes it.
struct VmDir(PathBuf);

impl VmDir {
    /// Only this user may enter it, and it must be new, so nobody can plant or swap what the guest runs.
    fn create(path: &Path) -> io::Result<Self> {
        std::fs::DirBuilder::new().mode(0o700).create(path)?;
        Ok(Self(path.to_path_buf()))
    }
}

impl Drop for VmDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// The project's git folder, which the guest gets read-only: git on the host runs hooks and commands named in it.
#[derive(Debug, PartialEq)]
struct GitShare {
    /// The host folder shared under the tag `git`.
    folder: PathBuf,
    /// For a worktree's `.git` file, the same pointer aimed at the share's place in the guest.
    pointer: Option<String>,
}

impl GitShare {
    /// Follows a `.git` file to the folder holding the whole repository, so read-only git commands work.
    fn find(project: &Path) -> Result<Option<Self>, String> {
        let dot_git = project.join(".git");
        let refuse = |why: &str| {
            format!(
                "{} {why}, so the sandbox cannot share it read-only",
                dot_git.display()
            )
        };
        let kind = match std::fs::symlink_metadata(&dot_git) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(refuse(&error.to_string())),
            Ok(meta) => meta.file_type(),
        };
        if kind.is_dir() {
            return Ok(Some(Self {
                folder: dot_git,
                pointer: None,
            }));
        }
        if !kind.is_file() {
            return Err(refuse("is a link or a special file"));
        }
        let text = std::fs::read_to_string(&dot_git).map_err(|error| refuse(&error.to_string()))?;
        let target = text
            .strip_prefix("gitdir:")
            .map(|rest| project.join(rest.trim()))
            .ok_or_else(|| refuse("has no gitdir line"))?;
        let gitdir = target
            .canonicalize()
            .map_err(|error| refuse(&error.to_string()))?;
        let folder = match std::fs::read_to_string(gitdir.join("commondir")) {
            Ok(common) => gitdir.join(common.trim()).canonicalize(),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(gitdir.clone()),
            Err(error) => Err(error),
        }
        .map_err(|error| refuse(&error.to_string()))?;
        let inner = gitdir
            .strip_prefix(&folder)
            .map_err(|_| refuse("points outside its repository"))?;
        let pointer = format!("gitdir: {}\n", Path::new(GUEST_GIT).join(inner).display());
        Ok(Some(Self {
            folder,
            pointer: Some(pointer),
        }))
    }

    /// The agent's mount arguments. A worktree's pointer is covered by a copy in the agent share, which is read-only too.
    fn mounts(&self, agent_dir: &Path) -> io::Result<Vec<String>> {
        let Some(pointer) = &self.pointer else {
            return Ok(vec![format!("git:{GUEST_PROJECT}/.git")]);
        };
        write_new(&agent_dir.join("dotgit"), pointer)?;
        Ok(vec![
            format!("git:{GUEST_GIT}"),
            format!("/mnt/agent/dotgit:{GUEST_PROJECT}/.git"),
        ])
    }
}

fn write_new(path: &Path, text: &str) -> io::Result<()> {
    std::fs::File::create_new(path)?.write_all(text.as_bytes())
}

/// Output must be drained, or a full pipe stalls the process. The tasks end when the pipes close.
fn drain(child: &mut Child, log: &Arc<Mutex<String>>) -> Vec<tokio::task::JoinHandle<()>> {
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
    fn a_project_without_git_shares_nothing_more() {
        let project = tempfile::tempdir().expect("temp dir");
        assert_eq!(GitShare::find(project.path()), Ok(None));
    }

    #[test]
    fn a_git_folder_is_shared_where_it_is() {
        let project = tempfile::tempdir().expect("temp dir");
        std::fs::create_dir(project.path().join(".git")).expect("folder");
        let share = GitShare::find(project.path())
            .expect("found")
            .expect("shared");
        assert_eq!(share.folder, project.path().join(".git"));
        assert_eq!(
            share.mounts(project.path()).expect("mounts"),
            ["git:/mnt/project/.git"]
        );
    }

    #[test]
    fn a_worktree_shares_its_whole_repository_and_a_pointer_into_it() {
        let main = tempfile::tempdir().expect("temp dir");
        let gitdir = main.path().join(".git/worktrees/wt");
        std::fs::create_dir_all(&gitdir).expect("gitdir");
        std::fs::write(gitdir.join("commondir"), "../..\n").expect("commondir");
        let project = tempfile::tempdir().expect("temp dir");
        std::fs::write(
            project.path().join(".git"),
            format!("gitdir: {}\n", gitdir.display()),
        )
        .expect("pointer");
        let share = GitShare::find(project.path())
            .expect("found")
            .expect("shared");
        assert_eq!(
            share.folder,
            main.path().join(".git").canonicalize().expect("real path")
        );
        let agent_dir = tempfile::tempdir().expect("temp dir");
        let mounts = share.mounts(agent_dir.path()).expect("mounts");
        assert_eq!(
            mounts,
            ["git:/mnt/git", "/mnt/agent/dotgit:/mnt/project/.git"]
        );
        let copy = std::fs::read_to_string(agent_dir.path().join("dotgit")).expect("copy");
        assert_eq!(copy, "gitdir: /mnt/git/worktrees/wt\n");
    }

    #[test]
    fn a_git_link_or_a_pointer_that_leads_nowhere_is_refused() {
        let project = tempfile::tempdir().expect("temp dir");
        std::os::unix::fs::symlink(project.path(), project.path().join(".git")).expect("link");
        assert!(GitShare::find(project.path()).is_err());
        let project = tempfile::tempdir().expect("temp dir");
        std::fs::write(project.path().join(".git"), "gitdir: missing\n").expect("pointer");
        assert!(GitShare::find(project.path()).is_err());
        std::fs::write(project.path().join(".git"), "something else\n").expect("pointer");
        assert!(GitShare::find(project.path()).is_err());
    }

    #[tokio::test]
    async fn a_failed_boot_reports_the_launchers_last_words() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().expect("temp dir");
        let launcher = dir.path().join("launcher");
        // The message lands after the exit, as when the drain has not read it yet.
        std::fs::write(
            &launcher,
            "#!/bin/sh\n(sleep 0.3; echo last words >&2) &\nexit 65\n",
        )
        .expect("script");
        std::fs::set_permissions(&launcher, std::fs::Permissions::from_mode(0o755)).expect("mode");
        let config = KrunConfig {
            vm: VmConfig {
                project: dir.path().into(),
                network: false,
                vcpus: 1,
                ram_mib: 512,
            },
            launcher,
            lib_dir: PathBuf::new(),
            root_disk: PathBuf::new(),
            root_read_only: true,
        };
        let error = KrunSandbox::start(config).await.err().expect("no VM");
        assert!(error.to_string().contains("last words"), "{error}");
    }
}
