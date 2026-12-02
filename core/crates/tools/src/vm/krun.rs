//! The Linux backend: a libkrun VM booting the sandbox image. libkrun takes over the process that enters the VM,
//! so the launcher (`draggy-sandbox --krun`, app/sandbox) runs it as a child and core holds no unsafe code.

use std::ffi::OsStr;
use std::hash::BuildHasher;
use std::io::{self, Write};
use std::os::unix::fs::DirBuilderExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use tokio::io::{AsyncRead, AsyncReadExt};
use tokio::net::UnixStream;

use super::git_guard::{self, GitShare};
use super::{
    ExecOutput, ExecRequest, GUEST_PROJECT, Sandbox, SandboxError, VmConfig, guest_request, wire,
};
use crate::spawn::{self, CancelToken, CaptureLimits, Child};

const AGENT: &str = include_str!("agent.py");
const AGENT_PORT: u32 = 1100;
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
    /// The passt binary, which network on needs. passt is GPL, so it ships as its own executable, never linked.
    pub passt: Option<PathBuf>,
}

impl AsRef<VmConfig> for KrunConfig {
    fn as_ref(&self) -> &VmConfig {
        &self.vm
    }
}

pub struct KrunSandbox {
    child: Child,
    passt: Option<Child>,
    socket: PathBuf,
    _dir: VmDir,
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
        write_share(&agent_dir, config.vm.network).map_err(boot)?;
        let git = git_guard::inspect(&config.vm.project).map_err(SandboxError::Boot)?;
        let mut args = vec!["-c".to_string(), BOOTSTRAP.into(), AGENT_PORT.to_string()];
        if let Some(git) = &git {
            let project = config.vm.project.canonicalize().map_err(boot)?;
            args.extend(git_mounts(git, &project, &agent_dir).map_err(boot)?);
        }
        let socket = dir.0.join("agent.sock");
        let log = Arc::new(Mutex::new(String::new()));
        let (passt, net) = if config.vm.network {
            // Only the packaged passt has the AppArmor profile Ubuntu 23.10+ requires, so a bundled copy would not start.
            let passt = config
                .passt
                .clone()
                .unwrap_or_else(|| PathBuf::from(SYSTEM_PASST));
            if !passt.is_file() {
                return Err(SandboxError::Boot(format!(
                    "Network on needs the passt package ({SYSTEM_PASST} is missing); install it with your package manager"
                )));
            }
            // A connected pair, not a listening socket: the passt AppArmor profile on Ubuntu 26.04 denies accept().
            let (ours, theirs) = std::os::unix::net::UnixStream::pair().map_err(boot)?;
            (Some(start_passt(&passt, theirs, &log)?), Some(ours))
        } else {
            (None, None)
        };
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
            "net": net.is_some(),
            "exec": "/usr/bin/python3",
            "args": args,
            "env": ["PATH=/usr/bin:/bin"],
        })
        .to_string();
        let mut child =
            spawn_with_stdin(&config.launcher, &["--krun", spec.as_str()], net).map_err(boot)?;
        let drained = drain(&mut child, &log);
        let mut vm = Self {
            child,
            passt,
            socket,
            _dir: dir,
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
        let request = guest_request(request)?;
        let stream = self.connect().await.map_err(SandboxError::Agent)?;
        wire::run(stream, &request, output, cancel, limits).await
    }

    async fn stop(mut self) {
        if let Some(pid) = self.child.id() {
            spawn::kill_tree(pid, false).await;
        }
        let _ = self.child.wait().await;
        if let Some(mut passt) = self.passt.take() {
            if let Some(pid) = passt.id() {
                spawn::kill_tree(pid, false).await;
            }
            let _ = passt.wait().await;
        }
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

    /// passt's pid when the network is on, for the same tests.
    pub fn passt_pid(&self) -> Option<u32> {
        self.passt.as_ref().and_then(|passt| passt.id())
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

/// Where distributions install passt together with its AppArmor profile.
const SYSTEM_PASST: &str = "/usr/bin/passt";

/// Where the guest sends DNS queries; passt forwards them to the host's first nameserver, even a loopback one.
const DNS_FORWARD: &str = "169.254.1.53";

/// What the agent reads at boot. resolv.conf goes in only with the network on, so network off has no DNS.
fn write_share(agent_dir: &Path, network: bool) -> io::Result<()> {
    write_new(&agent_dir.join("agent.py"), AGENT)?;
    if network {
        write_new(
            &agent_dir.join("resolv.conf"),
            &format!("nameserver {DNS_FORWARD}\n"),
        )?;
    }
    Ok(())
}

/// The agent's mount arguments for the project's git, which the guest gets read-only. A worktree's `.git` file is
/// covered by a copy aimed at the share's place in the guest, read-only too, and a repository inside the project
/// also where it sits, or the project's share would still write it.
fn git_mounts(git: &GitShare, project: &Path, agent_dir: &Path) -> io::Result<Vec<String>> {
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

fn write_new(path: &Path, text: &str) -> io::Result<()> {
    std::fs::File::create_new(path)?.write_all(text.as_bytes())
}

fn passt_args() -> [&'static str; 10] {
    [
        "--foreground",
        "--one-off",
        "--fd",
        "0",
        "--map-host-loopback",
        "none",
        "--map-guest-addr",
        "none",
        "--dns-forward",
        DNS_FORWARD,
    ]
}

/// Starts passt on its end of the VM's network pair. Mapping no host address closes only the host's loopback addresses,
/// 127.0.0.0/8 and ::1; the guest reaches everything else the host can, as `VmConfig::network` says.
fn start_passt(
    passt: &Path,
    end: std::os::unix::net::UnixStream,
    log: &Arc<Mutex<String>>,
) -> Result<Child, SandboxError> {
    let mut child = spawn_with_stdin(passt, &passt_args(), Some(end))
        .map_err(|error| SandboxError::Boot(format!("passt did not start: {error}")))?;
    drain(&mut child, log);
    Ok(child)
}

/// Hands `stdin` to the child as fd 0, the one descriptor a child inherits without unsafe code.
fn spawn_with_stdin<S: AsRef<OsStr>>(
    program: &Path,
    args: &[S],
    stdin: Option<std::os::unix::net::UnixStream>,
) -> io::Result<Child> {
    let mut command = spawn::hidden_command(program, args, |_| {});
    if let Some(stdin) = stdin {
        command.stdin(std::os::fd::OwnedFd::from(stdin));
    }
    let child = command.spawn()?;
    spawn::adopt(child.id());
    Ok(child)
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
    fn passt_forwards_dns_to_the_address_the_guest_is_given() {
        let args = passt_args();
        let forward = args
            .windows(2)
            .find(|pair| pair[0] == "--dns-forward")
            .map(|pair| pair[1]);
        assert_eq!(forward, Some(DNS_FORWARD));
        let dir = tempfile::tempdir().expect("temp dir");
        write_share(dir.path(), true).expect("writes");
        let resolv = std::fs::read_to_string(dir.path().join("resolv.conf")).expect("shared");
        assert_eq!(resolv, format!("nameserver {DNS_FORWARD}\n"));
    }

    #[test]
    fn network_off_shares_no_resolver() {
        let dir = tempfile::tempdir().expect("temp dir");
        write_share(dir.path(), false).expect("writes");
        assert!(dir.path().join("agent.py").is_file());
        assert!(!dir.path().join("resolv.conf").exists());
    }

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
        assert!(write_share(dir.path(), false).is_err());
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
            passt: None,
        };
        let error = KrunSandbox::start(config).await.err().expect("no VM");
        assert!(error.to_string().contains("last words"), "{error}");
    }
}
