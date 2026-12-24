//! The macOS backend: a VM booted by Apple's Virtualization framework. The framework needs an entitlement, so the
//! launcher (`draggy-sandbox --vz`, app/sandbox) runs it as a child and this crate forbids unsafe code.

use std::io;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use tokio::net::{UnixListener, UnixStream};
use tokio::task::{JoinHandle, JoinSet};

use super::git_guard;
use super::launch::{VmDir, accept, drain, git_mounts, write_new};
use super::{
    ExecOutput, ExecRequest, GUEST_DOCS, PROXY_ENV, Sandbox, SandboxError, VmConfig, docs_share,
    guest_request, wire,
};
use crate::spawn::{self, CancelToken, CaptureLimits, Child};

const AGENT_PORT: u32 = 1100;
/// The guest's relay connects here, and the launcher carries each connection to the host's proxy socket.
const PROXY_PORT: u32 = 1101;
const BOOT_TIMEOUT: Duration = Duration::from_secs(20);
/// How long a failed start waits for the launcher's output pipes to close.
const LOG_WAIT: Duration = Duration::from_secs(2);

/// Where the pieces come from. Nothing ships them yet, so the caller names each one.
#[derive(Clone, Debug)]
pub struct VzConfig {
    pub vm: VmConfig,
    /// The `draggy-sandbox` launcher, signed with app/sandbox/vz.entitlements.
    pub launcher: PathBuf,
    /// An arm64 Linux kernel `Image`.
    pub kernel: PathBuf,
    /// The initramfs whose `/init` mounts the root disk and runs the agent.
    pub initramfs: PathBuf,
    /// The sandbox image as an ext4 file. A writable disk must not be shared by two VMs at once.
    pub root_disk: PathBuf,
    pub root_read_only: bool,
    /// Draggy's documentation, shared read-only when it is there.
    pub docs: Option<PathBuf>,
}

impl AsRef<VmConfig> for VzConfig {
    fn as_ref(&self) -> &VmConfig {
        &self.vm
    }
}

pub struct VzSandbox {
    child: Child,
    socket: PathBuf,
    network: bool,
    /// The proxy's accept loop when the network is on. Dropping it ends the loop and every connection it serves.
    _proxy: JoinSet<()>,
    dir: VmDir,
}

impl Sandbox for VzSandbox {
    type Config = VzConfig;

    async fn start(config: VzConfig) -> Result<Self, SandboxError> {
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
        // What Linux passes the agent on its command line; pid1.py in the guest reads it from the share.
        let mut agent_args = vec![AGENT_PORT.to_string(), proxy_port.to_string()];
        if let Some(git) = &git {
            let project = config.vm.project.canonicalize().map_err(boot)?;
            agent_args.extend(git_mounts(git, &project, &agent_dir).map_err(boot)?);
        }
        let docs = docs_share(config.docs.as_deref());
        if docs.is_some() {
            agent_args.push(format!("docs:{GUEST_DOCS}"));
        }
        let args = serde_json::to_string(&agent_args).map_err(|error| boot(error.into()))?;
        write_new(&agent_dir.join("args.json"), &args).map_err(boot)?;
        let spec = serde_json::json!({
            "kernel": config.kernel,
            "initramfs": config.initramfs,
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
            "proxy": proxy_spec,
        })
        .to_string();
        let mut child = spawn::hidden_command(&config.launcher, &["--vz", spec.as_str()], |_| {})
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
                // The launcher can exit before its last words are read, so the pipes must close first.
                let tail = tail(drained, &log).await;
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
        let tail = tail(drained, &log).await;
        Err(SandboxError::Boot(format!(
            "the guest agent did not answer: {tail}"
        )))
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
        let stream = UnixStream::connect(&self.socket)
            .await
            .map_err(|error| SandboxError::Gone(error.to_string()))?;
        wire::run(stream, &request, output, cancel, limits).await
    }

    async fn stop(mut self) {
        // The framework's VM process ends with the launcher.
        if let Some(pid) = self.child.id() {
            spawn::kill_tree(pid, false).await;
        }
        let _ = self.child.wait().await;
    }
}

impl VzSandbox {
    async fn ping(&self) -> io::Result<()> {
        // The launcher accepts before the guest listens, so only an answer proves the agent is up.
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

/// The console tail once both pipes have closed, or after LOG_WAIT if something else still holds them.
async fn tail(drained: Vec<JoinHandle<()>>, log: &Mutex<String>) -> String {
    let _ = tokio::time::timeout(LOG_WAIT, async {
        for task in drained {
            let _ = task.await;
        }
    })
    .await;
    log.lock().map(|text| text.clone()).unwrap_or_default()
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
        let config = VzConfig {
            vm: VmConfig {
                project: dir.path().into(),
                network: false,
                vcpus: 1,
                ram_mib: 512,
            },
            launcher,
            kernel: PathBuf::new(),
            initramfs: PathBuf::new(),
            root_disk: PathBuf::new(),
            root_read_only: true,
            docs: None,
        };
        let error = VzSandbox::start(config).await.err().expect("no VM");
        assert!(error.to_string().contains("last words"), "{error}");
    }

    #[tokio::test]
    async fn the_agent_gets_its_arguments_in_its_share() {
        let dir = tempfile::tempdir().expect("temp dir");
        let project = dir.path().join("project");
        std::fs::create_dir_all(project.join(".git")).expect("git folder");
        std::fs::write(project.join(".git/HEAD"), "ref: refs/heads/main\n").expect("HEAD");
        let copy = dir.path().join("args.json");
        // Stands in for the launcher: copies the args file from the spec's agent folder, then fails the boot.
        let script = format!(
            "#!/bin/sh\nagent=$(printf '%s' \"$2\" | sed 's/.*\"agent_dir\":\"\\([^\"]*\\)\".*/\\1/')\ncp \"$agent/args.json\" '{}'\nexit 65\n",
            copy.display()
        );
        let launcher = dir.path().join("launcher");
        crate::spawn::write_program(&launcher, &script);
        let config = VzConfig {
            vm: VmConfig {
                project,
                network: true,
                vcpus: 1,
                ram_mib: 512,
            },
            launcher,
            kernel: PathBuf::new(),
            initramfs: PathBuf::new(),
            root_disk: PathBuf::new(),
            root_read_only: true,
            docs: None,
        };
        let _ = VzSandbox::start(config).await.err().expect("no VM");
        let args: Vec<String> =
            serde_json::from_str(&std::fs::read_to_string(&copy).expect("copied")).expect("JSON");
        assert_eq!(args, ["1100", "1101", "git:/mnt/project/.git"]);
    }

    #[tokio::test]
    async fn the_docs_are_shared_read_only_when_they_are_there() {
        let dir = tempfile::tempdir().expect("temp dir");
        let docs = dir.path().join("docs");
        std::fs::create_dir(&docs).expect("docs folder");
        let (args, spec) = (dir.path().join("args.json"), dir.path().join("spec.json"));
        // Stands in for the launcher: saves the spec and the agent's arguments, then fails the boot.
        let script = format!(
            "#!/bin/sh\nprintf '%s' \"$2\" > '{}'\nagent=$(printf '%s' \"$2\" | sed 's/.*\"agent_dir\":\"\\([^\"]*\\)\".*/\\1/')\ncp \"$agent/args.json\" '{}'\nexit 65\n",
            spec.display(),
            args.display()
        );
        let launcher = dir.path().join("launcher");
        crate::spawn::write_program(&launcher, &script);
        let config = VzConfig {
            vm: VmConfig {
                project: dir.path().join("project"),
                network: false,
                vcpus: 1,
                ram_mib: 512,
            },
            launcher,
            kernel: PathBuf::new(),
            initramfs: PathBuf::new(),
            root_disk: PathBuf::new(),
            root_read_only: true,
            docs: Some(docs.clone()),
        };
        std::fs::create_dir(&config.vm.project).expect("project");
        let _ = VzSandbox::start(config).await.err().expect("no VM");
        let read = |path: &PathBuf| -> serde_json::Value {
            serde_json::from_str(&std::fs::read_to_string(path).expect("saved")).expect("JSON")
        };
        assert_eq!(
            read(&args),
            serde_json::json!(["1100", "0", "docs:/mnt/draggy-docs"])
        );
        let real = docs.canonicalize().expect("exists");
        assert_eq!(read(&spec)["docs"], serde_json::json!(real));
    }
}
