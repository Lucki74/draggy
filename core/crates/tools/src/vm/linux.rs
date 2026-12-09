//! What a Linux VM needs on disk, how it gets there, and why one cannot start. libkrun ships with the program; the
//! guest's root disk is downloaded only when the user agrees, checked against the SHA-256 pinned in app/scripts.

use std::future::Future;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};

use super::git_guard::Guarded;
use super::krun::{KrunConfig, KrunSandbox};
use super::pool::{IDLE_STOP, Pool};
pub use super::setup::{Download, Status, Unavailable};
use super::setup::{ImageKind, fetch_checked, pinned};
use super::{ExecOutput, ExecRequest, Sandbox, SandboxError, VmConfig};
use crate::spawn::{self, CancelToken, CaptureLimits};

static NEXT_ROOT: AtomicU32 = AtomicU32::new(0);

/// The sandbox's folder under the app data: the root disk and each running VM's copy of it. `lib_dir` is the
/// folder of the libkrun that ships with the program.
#[derive(Debug)]
pub struct Setup {
    dir: PathBuf,
    launcher: Option<PathBuf>,
    lib_dir: Option<PathBuf>,
    kvm: PathBuf,
    /// Where `zstd` is looked for, PATH unless a test sets it.
    path: Option<std::ffi::OsString>,
    /// The pinned root disk, or for tests another file.
    pin: Option<Download>,
    /// Held by an install: a second one, as after a page reload, waits and then finds the disk unpacked.
    installing: tokio::sync::Mutex<()>,
    /// Draggy's documentation that ships with the app, if found.
    docs: Option<PathBuf>,
}

impl Setup {
    pub fn new(dir: PathBuf, launcher: Option<PathBuf>, lib_dir: Option<PathBuf>) -> Self {
        Self {
            dir,
            launcher,
            lib_dir,
            kvm: PathBuf::from("/dev/kvm"),
            path: std::env::var_os("PATH"),
            pin: pinned(ImageKind::Disk),
            installing: tokio::sync::Mutex::new(()),
            docs: None,
        }
    }

    /// Draggy's documentation, which each VM mounts read-only at `GUEST_DOCS` when the folder is there.
    pub fn with_docs(mut self, docs: Option<PathBuf>) -> Self {
        self.docs = docs;
        self
    }

    /// For tests: another device stands in for /dev/kvm.
    pub fn with_kvm(mut self, kvm: PathBuf) -> Self {
        self.kvm = kvm;
        self
    }

    /// For tests: `zstd` is looked for in `path` instead of PATH.
    pub fn with_path(mut self, path: std::ffi::OsString) -> Self {
        self.path = Some(path);
        self
    }

    fn zstd(&self) -> Option<PathBuf> {
        std::env::split_paths(self.path.as_ref()?)
            .filter(|dir| !dir.as_os_str().is_empty())
            .map(|dir| dir.join("zstd"))
            .find(|candidate| candidate.is_file())
    }

    /// The root disk for this machine's architecture, unless none is pinned for it.
    pub fn download(&self) -> Option<Download> {
        self.pin.clone()
    }

    /// For tests: a file of their own stands in for the pinned root disk.
    pub fn with_download(mut self, download: Download) -> Self {
        self.pin = Some(download);
        self
    }

    /// Named after the pinned file, so a new pin is a new download.
    fn root_image(&self, image: &Download) -> PathBuf {
        self.dir.join(image.file.trim_end_matches(".zst"))
    }

    fn runs(&self) -> PathBuf {
        self.dir.join("run")
    }

    pub fn status(&self) -> Status {
        let Some(image) = self.download() else {
            return Status::Unavailable {
                reason: Unavailable::Arch,
            };
        };
        if !self.kvm.exists() {
            return Status::Unavailable {
                reason: Unavailable::NoKvm,
            };
        }
        if std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(&self.kvm)
            .is_err()
        {
            return Status::Unavailable {
                reason: Unavailable::KvmDenied,
            };
        }
        if !self.launcher.as_ref().is_some_and(|path| path.is_file()) {
            return Status::Unavailable {
                reason: Unavailable::NoLauncher,
            };
        }
        if !self
            .lib_dir
            .as_ref()
            .is_some_and(|dir| dir.join("libkrun.so.1").is_file())
        {
            return Status::Unavailable {
                reason: Unavailable::NoLibkrun,
            };
        }
        if self.root_image(&image).is_file() {
            return Status::Ready;
        }
        if self.zstd().is_none() {
            return Status::Unavailable {
                reason: Unavailable::NoZstd,
            };
        }
        Status::Missing { bytes: image.size }
    }

    /// Fetches the root disk with `fetch`, checks its SHA-256 against the pin, then unpacks it. Run it only after
    /// the user agreed to the download.
    pub async fn install<F, Fut>(&self, fetch: F) -> Result<(), String>
    where
        F: Fn(Download, PathBuf) -> Fut,
        Fut: Future<Output = Result<(), String>>,
    {
        let _one_at_a_time = self.installing.lock().await;
        let image = self
            .download()
            .ok_or("The sandbox does not run on this processor.")?;
        let root = self.root_image(&image);
        if root.is_file() {
            return Ok(());
        }
        let zstd = self.zstd().ok_or("zstd is not installed.")?;
        std::fs::create_dir_all(&self.dir).map_err(|error| error.to_string())?;
        let part = fetch_checked(&self.dir, &fetch, &image).await?;
        let unpacking = self.dir.join("root.unpacking");
        let _ = std::fs::remove_file(&unpacking);
        // zstd 1.5.7 writes every zero unless told otherwise; with --sparse the 8 GiB disk takes under 1 GB.
        let result = run_tool(
            &zstd,
            &[
                "-d".as_ref(),
                "-q".as_ref(),
                "--sparse".as_ref(),
                part.as_os_str(),
                "-o".as_ref(),
                unpacking.as_os_str(),
            ],
        )
        .await;
        let _ = std::fs::remove_file(&part);
        if let Err(error) = result {
            let _ = std::fs::remove_file(&unpacking);
            return Err(format!("The root disk could not be unpacked: {error}"));
        }
        std::fs::rename(&unpacking, &root).map_err(|error| error.to_string())?;
        tracing::info!(target: "tools.vm", "sandbox installed");
        Ok(())
    }

    /// Deletes root copies left by VMs of a process that is gone, such as one that crashed.
    pub fn sweep_runs(&self) {
        let Ok(entries) = std::fs::read_dir(self.runs()) else {
            return;
        };
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            let pid = name.split('-').next().unwrap_or_default();
            if !Path::new("/proc").join(pid).exists() {
                let _ = std::fs::remove_file(entry.path());
            }
        }
    }

    /// What a VM for `vm.project` boots with. Call it once `status` is Ready.
    pub fn config(&self, vm: VmConfig) -> LinuxConfig {
        LinuxConfig {
            krun: KrunConfig {
                vm,
                launcher: self.launcher.clone().unwrap_or_default(),
                lib_dir: self.lib_dir.clone().unwrap_or_default(),
                root_disk: self
                    .download()
                    .map(|image| self.root_image(&image))
                    .unwrap_or_default(),
                root_read_only: false,
                docs: self.docs.clone(),
            },
            runs: self.runs(),
        }
    }

    /// A pool whose VMs boot from this setup and stop after five idle minutes, each with the `.git` checks around it.
    pub fn pool(self: Arc<Self>) -> Arc<LinuxPool> {
        Pool::new(IDLE_STOP, move |vm| self.config(vm))
    }
}

async fn run_tool(program: &Path, args: &[&std::ffi::OsStr]) -> Result<(), String> {
    let output = spawn::exec_hidden(program, args, |_| {})
        .await
        .map_err(|error| format!("{}: {error}", program.display()))?;
    if output.status.success() {
        return Ok(());
    }
    Err(format!(
        "{} failed: {}",
        program.display(),
        String::from_utf8_lossy(&output.stderr).trim()
    ))
}

pub type LinuxPool = Pool<Guarded<LinuxVm>>;

#[derive(Clone, Debug)]
pub struct LinuxConfig {
    pub krun: KrunConfig,
    /// Where each VM's own copy of the root disk goes; next to the image, so a reflink copy is possible.
    pub runs: PathBuf,
}

impl AsRef<VmConfig> for LinuxConfig {
    fn as_ref(&self) -> &VmConfig {
        &self.krun.vm
    }
}

/// A VM's copy of the root disk, deleted with the VM, so nothing the guest wrote outside the project survives.
struct RootCopy(PathBuf);

impl Drop for RootCopy {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

/// A libkrun VM booted from its own throwaway copy of the root disk.
pub struct LinuxVm {
    vm: KrunSandbox,
    _root: RootCopy,
}

impl Sandbox for LinuxVm {
    type Config = LinuxConfig;

    async fn start(mut config: LinuxConfig) -> Result<Self, SandboxError> {
        let boot = |error: String| SandboxError::Boot(error);
        std::fs::create_dir_all(&config.runs).map_err(|error| boot(error.to_string()))?;
        let root = RootCopy(config.runs.join(format!(
            "{}-{}.ext4",
            spawn::current_pid(),
            NEXT_ROOT.fetch_add(1, Ordering::Relaxed)
        )));
        run_tool(
            Path::new("cp"),
            &[
                "--reflink=auto".as_ref(),
                "--sparse=always".as_ref(),
                config.krun.root_disk.as_os_str(),
                root.0.as_os_str(),
            ],
        )
        .await
        .map_err(boot)?;
        config.krun.root_disk = root.0.clone();
        config.krun.root_read_only = false;
        let vm = KrunSandbox::start(config.krun).await?;
        Ok(Self { vm, _root: root })
    }

    async fn exec(
        &self,
        request: &ExecRequest,
        cancel: &CancelToken,
        limits: CaptureLimits,
    ) -> Result<ExecOutput, SandboxError> {
        self.vm.exec(request, cancel, limits).await
    }

    async fn stop(self) {
        self.vm.stop().await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A setup in `dir` whose launcher and libkrun exist when `installed`.
    fn setup(dir: &Path, installed: bool) -> Setup {
        let launcher_path = dir.join("draggy-sandbox");
        let lib_dir = dir.join("krun");
        if installed {
            std::fs::write(&launcher_path, "").expect("writes");
            std::fs::create_dir_all(&lib_dir).expect("mkdir");
            std::fs::write(lib_dir.join("libkrun.so.1"), "").expect("writes");
        }
        // /dev/null opens read-write for anyone, so it stands in for a usable /dev/kvm.
        let bin = dir.join("bin");
        std::fs::create_dir_all(&bin).expect("mkdir");
        std::fs::write(bin.join("zstd"), "").expect("writes");
        Setup::new(dir.join("vm"), Some(launcher_path), Some(lib_dir))
            .with_kvm(PathBuf::from("/dev/null"))
            .with_path(bin.into_os_string())
    }

    #[test]
    fn each_reason_a_vm_cannot_start_is_reported() {
        let dir = tempfile::tempdir().expect("temp dir");
        let missing_kvm = setup(dir.path(), true).with_kvm(dir.path().join("no-kvm"));
        assert_eq!(
            missing_kvm.status(),
            Status::Unavailable {
                reason: Unavailable::NoKvm
            }
        );
        let denied = dir.path().join("kvm");
        std::fs::write(&denied, "").expect("writes");
        std::fs::set_permissions(&denied, std::os::unix::fs::PermissionsExt::from_mode(0o400))
            .expect("chmod");
        assert_eq!(
            setup(dir.path(), true).with_kvm(denied).status(),
            Status::Unavailable {
                reason: Unavailable::KvmDenied
            }
        );
        let bare = tempfile::tempdir().expect("temp dir");
        assert_eq!(
            setup(bare.path(), false).status(),
            Status::Unavailable {
                reason: Unavailable::NoLauncher
            }
        );
        std::fs::write(bare.path().join("draggy-sandbox"), "").expect("writes");
        assert_eq!(
            setup(bare.path(), false).status(),
            Status::Unavailable {
                reason: Unavailable::NoLibkrun
            }
        );
        let image = setup(dir.path(), true).download().expect("pinned");
        assert_eq!(
            setup(dir.path(), true).status(),
            Status::Missing { bytes: image.size }
        );
        let no_zstd = dir.path().join("empty");
        assert_eq!(
            setup(dir.path(), true)
                .with_path(no_zstd.into_os_string())
                .status(),
            Status::Unavailable {
                reason: Unavailable::NoZstd
            }
        );
    }

    #[tokio::test]
    async fn a_download_that_does_not_match_its_pin_is_deleted_and_refused() {
        let dir = tempfile::tempdir().expect("temp dir");
        let setup = setup(dir.path(), true);
        let fetched = std::sync::Mutex::new(Vec::new());
        let error = setup
            .install(|download, dest| {
                fetched.lock().expect("log").push(dest.clone());
                async move {
                    std::fs::write(&dest, format!("not {}", download.file))
                        .map_err(|error| error.to_string())
                }
            })
            .await
            .expect_err("refused");
        assert!(
            error.contains("does not match its pinned SHA-256"),
            "{error}"
        );
        let fetched = fetched.into_inner().expect("log");
        let sources = 1 + setup.download().expect("pinned").fallbacks.len();
        assert_eq!(fetched.len(), sources, "each source is tried once");
        assert!(!fetched[0].exists(), "the bad file is deleted");
        assert!(matches!(setup.status(), Status::Missing { .. }));
    }

    /// Two requests at once, as after a page reload during the setup: one download and one unpack serve both.
    #[tokio::test]
    async fn an_install_asked_for_twice_at_once_unpacks_once() {
        use sha2::Digest;
        let dir = tempfile::tempdir().expect("temp dir");
        let unpacks = dir.path().join("unpacks");
        let zstd = dir.path().join("bin").join("zstd");
        let script = format!(
            "#!/bin/sh\necho x >> '{}'\nsleep 1\ncp \"$4\" \"$6\"\n",
            unpacks.display()
        );
        let setup = setup(dir.path(), true).with_download(Download {
            url: "https://example.invalid/root.ext4.zst".into(),
            fallbacks: Vec::new(),
            file: "root.ext4.zst".into(),
            size: 4,
            sha256: hex::encode(sha2::Sha256::digest(b"disk")),
        });
        spawn::write_program(&zstd, &script);
        let fetches = std::sync::atomic::AtomicUsize::new(0);
        let fetch = |_: Download, dest: PathBuf| {
            fetches.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            async move { std::fs::write(dest, "disk").map_err(|error| error.to_string()) }
        };
        let (first, second) = tokio::join!(setup.install(fetch), setup.install(fetch));
        assert_eq!((first, second), (Ok(()), Ok(())));
        assert_eq!(fetches.into_inner(), 1);
        let unpacked = std::fs::read_to_string(&unpacks).unwrap_or_default();
        assert_eq!(unpacked.lines().count(), 1);
        assert_eq!(setup.status(), Status::Ready);
    }

    #[test]
    fn root_copies_of_a_gone_process_are_swept() {
        let dir = tempfile::tempdir().expect("temp dir");
        let setup = setup(dir.path(), true);
        std::fs::create_dir_all(setup.runs()).expect("mkdir");
        let ours = setup
            .runs()
            .join(format!("{}-0.ext4", spawn::current_pid()));
        let gone = setup.runs().join(format!("{}-0.ext4", u32::MAX));
        std::fs::write(&ours, "").expect("writes");
        std::fs::write(&gone, "").expect("writes");
        setup.sweep_runs();
        assert!(ours.exists());
        assert!(!gone.exists());
    }
}
