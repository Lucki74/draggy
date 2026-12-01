//! The Linux backend: a libkrun VM booting the sandbox image. libkrun takes over the process that enters the VM,
//! so the launcher (`draggy-sandbox --krun`, app/sandbox) runs it as a child and core holds no unsafe code.

use std::io;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use tokio::io::{AsyncRead, AsyncReadExt};
use tokio::net::UnixStream;

use super::{ExecOutput, ExecRequest, Sandbox, SandboxError, VmConfig, guest_request, wire};
use crate::spawn::{self, CancelToken, CaptureLimits, Child};

const AGENT: &str = include_str!("agent.py");
const AGENT_PORT: u32 = 1100;
const BOOT_TIMEOUT: Duration = Duration::from_secs(20);
/// Enough of the VM's console to explain a failed boot.
const LOG_TAIL: usize = 4096;
/// Mounts the agent's share and runs it. It goes on the kernel command line, so it stays one short line.
const BOOTSTRAP: &str = "import ctypes,os;l=ctypes.CDLL(None);l.mount(b'tmpfs',b'/mnt',b'tmpfs',0,0);os.mkdir('/mnt/agent');l.mount(b'agent',b'/mnt/agent',b'virtiofs',0,0);exec(open('/mnt/agent/agent.py').read())";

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
    dir: PathBuf,
    socket: PathBuf,
}

impl Sandbox for KrunSandbox {
    type Config = KrunConfig;

    async fn start(config: KrunConfig) -> Result<Self, SandboxError> {
        let boot = |error: io::Error| SandboxError::Boot(error.to_string());
        let dir = std::env::temp_dir().join(format!(
            "draggy-vm-{}-{}",
            spawn::current_pid(),
            NEXT_VM.fetch_add(1, Ordering::Relaxed)
        ));
        let agent_dir = dir.join("agent");
        std::fs::create_dir_all(&agent_dir).map_err(boot)?;
        std::fs::write(agent_dir.join("agent.py"), AGENT).map_err(boot)?;
        let socket = dir.join("agent.sock");
        let spec = serde_json::json!({
            "lib_dir": config.lib_dir,
            "root_disk": config.root_disk,
            "root_read_only": config.root_read_only,
            "vcpus": config.vm.vcpus,
            "ram_mib": config.vm.ram_mib,
            "project": config.vm.project,
            "agent_dir": agent_dir,
            "socket": socket,
            "port": AGENT_PORT,
            "network": config.vm.network,
            "exec": "/usr/bin/python3",
            "args": ["-c", BOOTSTRAP, AGENT_PORT.to_string()],
            "env": ["PATH=/usr/bin:/bin"],
        })
        .to_string();
        let mut child = spawn::spawn_hidden(&config.launcher, &["--krun", spec.as_str()], |_| {})
            .map_err(boot)?;
        let log = Arc::new(Mutex::new(String::new()));
        // The console must be drained, or a full pipe stalls the VM.
        if let Some(pipe) = child.stdout.take() {
            tokio::spawn(keep_tail(pipe, log.clone()));
        }
        if let Some(pipe) = child.stderr.take() {
            tokio::spawn(keep_tail(pipe, log.clone()));
        }
        let mut vm = Self { child, dir, socket };
        let started = Instant::now();
        while started.elapsed() < BOOT_TIMEOUT {
            if let Ok(Some(status)) = vm.child.try_wait() {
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
        let request = guest_request(request)?;
        let stream = UnixStream::connect(&self.socket)
            .await
            .map_err(SandboxError::Agent)?;
        wire::run(stream, &request, cancel, limits).await
    }

    async fn stop(mut self) {
        if let Some(pid) = self.child.id() {
            spawn::kill_tree(pid, false).await;
        }
        let _ = self.child.wait().await;
    }
}

impl KrunSandbox {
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
}

impl Drop for KrunSandbox {
    fn drop(&mut self) {
        // The child kills itself on drop; only the share folder and socket are left to remove.
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

async fn keep_tail<R: AsyncRead + Unpin>(mut pipe: R, log: Arc<Mutex<String>>) {
    let mut buffer = vec![0u8; 8192];
    while let Ok(count) = pipe.read(&mut buffer).await {
        if count == 0 {
            break;
        }
        if let Ok(mut text) = log.lock() {
            text.push_str(&String::from_utf8_lossy(&buffer[..count]));
            if text.len() > LOG_TAIL {
                let mut cut = text.len() - LOG_TAIL;
                while !text.is_char_boundary(cut) {
                    cut += 1;
                }
                text.drain(..cut);
            }
        }
    }
}
