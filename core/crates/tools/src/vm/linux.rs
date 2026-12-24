//! What a Linux VM needs on disk, how it gets there, and why one cannot start. libkrun ships with the program; the
//! guest's root disk is downloaded only when the user agrees, checked against the SHA-256 pinned in app/scripts.

use std::future::Future;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};

use super::git_guard::Guarded;
use super::krun::{KrunConfig, KrunSandbox};
use super::pool::{IDLE_STOP, Pool};
use super::setup::{
    Catalog, ImageKind, UNPACKING, fetch_checked, has_minimal_disk, remove_installed,
    remove_partials, stored_bytes,
};
pub use super::setup::{Download, SandboxTier, SetupError, Status, TierInfo, Unavailable};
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
    /// Each tier's pinned root disk, or for tests other files.
    images: Catalog,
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
            images: Catalog::pinned(ImageKind::Disk),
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

    /// The root disk of the chosen tier for this machine's architecture, unless none is pinned for it.
    pub fn download(&self) -> Option<Download> {
        self.images.download(self.tier())
    }

    /// For tests: a file of their own stands in for the pinned root disk, the only tier published.
    #[cfg(test)]
    pub fn with_download(mut self, download: Download) -> Self {
        self.images = Catalog::only(download);
        self
    }

    /// For tests: other tiers than the pin's.
    #[cfg(test)]
    fn with_images(mut self, images: Catalog) -> Self {
        self.images = images;
        self
    }

    /// The tier set up and booted: the saved one, or Minimal for a disk from before tiers of any pin, else the default.
    pub fn tier(&self) -> SandboxTier {
        self.images
            .chosen(&self.dir, |_| has_minimal_disk(&self.dir))
    }

    /// Every tier with its packages and download size, read from the pin.
    pub fn tiers(&self) -> Vec<TierInfo> {
        self.images.tiers()
    }

    /// Makes `tier` the one to set up and boot, without downloading anything. An unpublished tier is refused.
    pub fn set_tier(&self, tier: SandboxTier) -> Result<(), SetupError> {
        self.images.save(&self.dir, tier)
    }

    /// Downloads and unpacks `tier`, and only then saves it, so a ready sandbox keeps booting its tier until the new
    /// one is in place, and still does when the download fails. Run it only after the user agreed to the download.
    pub async fn install_tier<F, Fut>(&self, tier: SandboxTier, fetch: F) -> Result<(), SetupError>
    where
        F: Fn(Download, PathBuf) -> Fut,
        Fut: Future<Output = Result<(), SetupError>>,
    {
        self.images.check(tier)?;
        self.install_as(Some(tier), fetch).await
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
    pub async fn install<F, Fut>(&self, fetch: F) -> Result<(), SetupError>
    where
        F: Fn(Download, PathBuf) -> Fut,
        Fut: Future<Output = Result<(), SetupError>>,
    {
        self.install_as(None, fetch).await
    }

    /// `install` of `tier`, or of the chosen tier with None.
    async fn install_as<F, Fut>(
        &self,
        tier: Option<SandboxTier>,
        fetch: F,
    ) -> Result<(), SetupError>
    where
        F: Fn(Download, PathBuf) -> Fut,
        Fut: Future<Output = Result<(), SetupError>>,
    {
        let _one_at_a_time = self.installing.lock().await;
        let tier = tier.unwrap_or_else(|| self.tier());
        let image = self
            .images
            .download(tier)
            .ok_or("The sandbox does not run on this processor.")?;
        let root = self.root_image(&image);
        if root.is_file() {
            return self.images.save(&self.dir, tier);
        }
        let zstd = self.zstd().ok_or("zstd is not installed.")?;
        std::fs::create_dir_all(&self.dir)?;
        remove_partials(&self.dir);
        let part = fetch_checked(&self.dir, &fetch, &image)
            .await
            .map_err(|error| error.of_tier(tier))?;
        let unpacking = self.dir.join(UNPACKING);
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
            return Err(SetupError::unpack(&error));
        }
        std::fs::rename(&unpacking, &root)?;
        self.images.save(&self.dir, tier)?;
        self.remove_other_images(&root);
        tracing::info!(target: "tools.vm", tier = tier.as_str(), "sandbox installed");
        Ok(())
    }

    /// Deletes the downloaded sandbox and the saved tier, so the next setup starts over.
    pub async fn remove(&self) -> Result<(), SetupError> {
        let _one_at_a_time = self.installing.lock().await;
        // An image from before tiers has no saved one, and its tier would be forgotten with it.
        let _ = self.images.save(&self.dir, self.tier());
        remove_installed(&self.dir)
    }

    /// The disk space the downloaded sandbox takes.
    pub fn stored(&self) -> Option<u64> {
        Some(stored_bytes(&self.dir))
    }

    /// Deletes the disks of other tiers and earlier pins, found by the names only this code gives them. A VM boots
    /// from its own copy, so one running now keeps working.
    fn remove_other_images(&self, keep: &Path) {
        let Ok(entries) = std::fs::read_dir(&self.dir) else {
            return;
        };
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if entry.path() != keep
                && name.starts_with("draggy-sandbox-")
                && name.ends_with(".ext4")
            {
                let _ = std::fs::remove_file(entry.path());
            }
        }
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
                async move { Ok(std::fs::write(&dest, format!("not {}", download.file))?) }
            })
            .await
            .expect_err("refused")
            .to_string();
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
            async move { Ok(std::fs::write(dest, "disk")?) }
        };
        let (first, second) = tokio::join!(setup.install(fetch), setup.install(fetch));
        assert_eq!((first, second), (Ok(()), Ok(())));
        assert_eq!(fetches.into_inner(), 1);
        let unpacked = std::fs::read_to_string(&unpacks).unwrap_or_default();
        assert_eq!(unpacked.lines().count(), 1);
        assert_eq!(setup.status(), Status::Ready);
    }

    /// A disk of `tier` whose download holds `body`.
    fn disk(tier: SandboxTier, body: &str) -> Download {
        use sha2::Digest;
        Download {
            url: format!("https://example.invalid/{}.ext4.zst", tier.as_str()),
            fallbacks: Vec::new(),
            file: format!(
                "draggy-sandbox-{}-trixie-20261130-amd64.ext4.zst",
                tier.as_str()
            ),
            size: body.len() as u64,
            sha256: hex::encode(sha2::Sha256::digest(body.as_bytes())),
        }
    }

    /// A setup with Minimal and Standard published as small files, and a zstd that copies.
    fn tiered(dir: &Path) -> Setup {
        let setup = setup(dir, true).with_images(
            Catalog::only(disk(SandboxTier::Minimal, "minimal")).with(
                SandboxTier::Standard,
                Some(disk(SandboxTier::Standard, "standard")),
            ),
        );
        spawn::write_program(
            &dir.join("bin").join("zstd"),
            "#!/bin/sh\ncp \"$4\" \"$6\"\n",
        );
        setup
    }

    async fn fetch_body(download: Download, dest: PathBuf) -> Result<(), SetupError> {
        let body = download
            .url
            .rsplit('/')
            .next()
            .unwrap_or_default()
            .trim_end_matches(".ext4.zst")
            .to_owned();
        Ok(std::fs::write(dest, body)?)
    }

    #[tokio::test]
    async fn a_new_sandbox_gets_standard_and_a_switch_keeps_only_the_chosen_disk() {
        let dir = tempfile::tempdir().expect("temp dir");
        let setup = tiered(dir.path());
        assert_eq!(setup.tier(), SandboxTier::Standard);
        assert_eq!(setup.status(), Status::Missing { bytes: 8 });
        setup.install(fetch_body).await.expect("installs");
        assert_eq!(setup.status(), Status::Ready);
        let standard = dir
            .path()
            .join("vm/draggy-sandbox-standard-trixie-20261130-amd64.ext4");
        assert_eq!(
            std::fs::read_to_string(&standard).expect("unpacked"),
            "standard"
        );
        assert_eq!(setup.config(vm_config(dir.path())).krun.root_disk, standard);

        setup.set_tier(SandboxTier::Minimal).expect("saves");
        assert_eq!(
            setup.status(),
            Status::Missing { bytes: 7 },
            "chosen, not yet downloaded"
        );
        setup
            .install_tier(SandboxTier::Minimal, fetch_body)
            .await
            .expect("installs");
        assert_eq!(setup.tier(), SandboxTier::Minimal);
        assert_eq!(setup.status(), Status::Ready);
        assert!(!standard.exists(), "the other tier's disk is deleted");
        assert!(
            dir.path()
                .join("vm/draggy-sandbox-minimal-trixie-20261130-amd64.ext4")
                .is_file()
        );
    }

    #[tokio::test]
    async fn an_unpublished_tier_is_refused_without_a_download() {
        let dir = tempfile::tempdir().expect("temp dir");
        let setup = tiered(dir.path());
        let fetched = std::sync::atomic::AtomicUsize::new(0);
        let fetch = |download: Download, dest: PathBuf| {
            fetched.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            fetch_body(download, dest)
        };
        let error = setup
            .install_tier(SandboxTier::Full, fetch)
            .await
            .expect_err("refused")
            .to_string();
        assert!(
            error.contains("full sandbox is not published yet"),
            "{error}"
        );
        assert_eq!(fetched.into_inner(), 0);
        assert_eq!(setup.tier(), SandboxTier::Standard, "the choice stays");
        let tiers = setup.tiers();
        assert_eq!(
            tiers
                .iter()
                .map(|tier| (tier.id, tier.pinned))
                .collect::<Vec<_>>(),
            [
                (SandboxTier::Minimal, true),
                (SandboxTier::Standard, true),
                (SandboxTier::Full, false)
            ]
        );
    }

    #[tokio::test]
    async fn a_disk_from_before_tiers_stays_minimal_once_standard_is_published() {
        let dir = tempfile::tempdir().expect("temp dir");
        let setup = tiered(dir.path());
        std::fs::create_dir_all(dir.path().join("vm")).expect("mkdir");
        std::fs::write(
            dir.path()
                .join("vm/draggy-sandbox-minimal-trixie-20261130-amd64.ext4"),
            "old",
        )
        .expect("writes");
        assert_eq!(setup.tier(), SandboxTier::Minimal);
        assert_eq!(setup.status(), Status::Ready, "nothing to download again");
        setup
            .install(|_, _| async { Err("no download".into()) })
            .await
            .expect("already there");
        assert!(
            dir.path().join("vm/tier.json").is_file(),
            "the tier it has is now saved"
        );
    }

    #[tokio::test]
    async fn a_switch_that_fails_leaves_the_ready_tier_booting() {
        let dir = tempfile::tempdir().expect("temp dir");
        let setup = tiered(dir.path());
        setup.install(fetch_body).await.expect("installs");
        let standard = setup.config(vm_config(dir.path())).krun.root_disk;
        let during = std::sync::Mutex::new(Vec::new());
        let error = setup
            .install_tier(SandboxTier::Minimal, |_, _| {
                during
                    .lock()
                    .expect("log")
                    .push((setup.status(), setup.tier()));
                async { Err("cancelled".into()) }
            })
            .await
            .expect_err("fails")
            .to_string();
        assert!(error.contains("cancelled"), "{error}");
        assert_eq!(
            during.into_inner().expect("log"),
            [(Status::Ready, SandboxTier::Standard)],
            "the old tier runs commands while the new one downloads"
        );
        assert_eq!(setup.tier(), SandboxTier::Standard);
        assert_eq!(setup.status(), Status::Ready);
        assert_eq!(setup.config(vm_config(dir.path())).krun.root_disk, standard);
        assert!(standard.is_file());
    }

    #[tokio::test]
    async fn a_disk_from_before_tiers_stays_minimal_across_a_snapshot_bump() {
        let dir = tempfile::tempdir().expect("temp dir");
        let setup = tiered(dir.path());
        std::fs::create_dir_all(dir.path().join("vm")).expect("mkdir");
        std::fs::write(
            dir.path()
                .join("vm/draggy-sandbox-trixie-20250101-amd64.ext4"),
            "old",
        )
        .expect("writes");
        assert_eq!(setup.tier(), SandboxTier::Minimal);
        assert_eq!(
            setup.status(),
            Status::Missing { bytes: 7 },
            "the new Minimal, not Standard"
        );
        setup.install(fetch_body).await.expect("installs");
        assert_eq!(setup.tier(), SandboxTier::Minimal);
        assert!(
            !dir.path()
                .join("vm/draggy-sandbox-trixie-20250101-amd64.ext4")
                .exists()
        );
    }

    fn vm_config(dir: &Path) -> VmConfig {
        VmConfig {
            project: dir.join("project"),
            network: false,
            vcpus: 1,
            ram_mib: 512,
        }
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
