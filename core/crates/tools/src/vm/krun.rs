//! The Linux backend: a libkrun VM booting the sandbox image. libkrun takes over the process that enters the VM,
//! so the launcher (`draggy-sandbox --krun`, app/sandbox) runs it as a child and this crate forbids unsafe code.

use std::io;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use tokio::net::{UnixListener, UnixStream};
use tokio::task::JoinSet;

use super::git_guard;
use super::launch::{VmDir, accept, drain, git_mounts};
use super::{
    ExecOutput, ExecRequest, GUEST_DOCS, PROXY_ENV, Sandbox, SandboxError, VmConfig, docs_share,
    guest_request, wire,
};
use crate::spawn::{self, CancelToken, CaptureLimits, Child};

const AGENT_PORT: u32 = 1100;
/// The guest's relay connects here, and libkrun carries each connection to the host's proxy socket.
const PROXY_PORT: u32 = 1101;
const BOOT_TIMEOUT: Duration = Duration::from_secs(20);
/// Mounts the agent's share and runs it. It goes on the kernel command line, so it stays one short line.
const BOOTSTRAP: &str = "import ctypes,os;l=ctypes.CDLL(None);l.mount(b'tmpfs',b'/mnt',b'tmpfs',0,0);os.mkdir('/mnt/agent');l.mount(b'agent',b'/mnt/agent',b'virtiofs',0,0);exec(open('/mnt/agent/agent.py').read())";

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
    /// Draggy's documentation, shared read-only when it is there.
    pub docs: Option<PathBuf>,
}

impl AsRef<VmConfig> for KrunConfig {
    fn as_ref(&self) -> &VmConfig {
        &self.vm
    }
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
        let dir = VmDir::new().map_err(boot)?;
        let agent_dir = dir.agent_share().map_err(boot)?;
        let git = git_guard::inspect(&config.vm.project).map_err(SandboxError::Boot)?;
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
            let project = config.vm.project.canonicalize().map_err(boot)?;
            agent_args.extend(git_mounts(git, &project, &agent_dir).map_err(boot)?);
        }
        let docs = docs_share(config.docs.as_deref());
        if docs.is_some() {
            agent_args.push(format!("docs:{GUEST_DOCS}"));
        }
        let spec = serde_json::json!({
            "lib_dir": config.lib_dir,
            "root_disk": config.root_disk,
            "root_read_only": config.root_read_only,
            "vcpus": config.vm.vcpus,
            "ram_mib": config.vm.ram_mib,
            "project": config.vm.project,
            "git": git.as_ref().map(|git| &git.folder),
            "docs": docs,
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
        // Nothing was sent yet, so a VM that died since its last run costs a boot instead of a failed command.
        let stream = self
            .connect()
            .await
            .map_err(|error| SandboxError::Gone(error.to_string()))?;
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

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_failed_boot_reports_the_launchers_last_words() {
        let dir = tempfile::tempdir().expect("temp dir");
        let launcher = dir.path().join("launcher");
        // The message lands after the exit, as when the drain has not read it yet.
        crate::spawn::write_program(
            &launcher,
            "#!/bin/sh\n(sleep 0.3; echo last words >&2) &\nexit 65\n",
        );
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
            docs: None,
        };
        let error = KrunSandbox::start(config).await.err().expect("no VM");
        assert!(error.to_string().contains("last words"), "{error}");
    }

    /// The spec the launcher got, from a stand-in that saves it and then fails the boot.
    async fn spec_with_docs(docs: Option<PathBuf>) -> serde_json::Value {
        let dir = tempfile::tempdir().expect("temp dir");
        let copy = dir.path().join("spec.json");
        let launcher = dir.path().join("launcher");
        let script = format!(
            "#!/bin/sh\nprintf '%s' \"$2\" > '{}'\nexit 65\n",
            copy.display()
        );
        crate::spawn::write_program(&launcher, &script);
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
            docs,
        };
        let _ = KrunSandbox::start(config).await.err().expect("no VM");
        serde_json::from_str(&std::fs::read_to_string(&copy).expect("saved")).expect("JSON")
    }

    #[tokio::test]
    async fn the_docs_are_shared_read_only_when_they_are_there() {
        let docs = tempfile::tempdir().expect("temp dir");
        let spec = spec_with_docs(Some(docs.path().into())).await;
        let real = docs.path().canonicalize().expect("exists");
        assert_eq!(spec["docs"], serde_json::json!(real));
        let args = spec["args"].as_array().expect("args");
        assert_eq!(
            args.last(),
            Some(&serde_json::json!("docs:/mnt/draggy-docs"))
        );
    }

    #[tokio::test]
    async fn a_vm_without_docs_boots_without_the_share() {
        let dir = tempfile::tempdir().expect("temp dir");
        for docs in [None, Some(dir.path().join("missing"))] {
            let spec = spec_with_docs(docs).await;
            assert_eq!(spec["docs"], serde_json::Value::Null);
            let args = spec["args"].as_array().expect("args");
            assert!(
                !args
                    .iter()
                    .any(|arg| arg.as_str().is_some_and(|a| a.starts_with("docs:")))
            );
        }
    }
}
