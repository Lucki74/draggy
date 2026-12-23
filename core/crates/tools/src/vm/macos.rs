//! What a macOS VM needs on disk, how it gets there, and why one cannot start. The launcher ships with the program;
//! the root disk, kernel and initramfs are downloaded only when the user agrees, each checked against its pin.

use std::future::Future;
use std::io::{self, BufRead, BufReader, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};

use super::git_guard::Guarded;
use super::pool::{IDLE_STOP, Pool};
use super::setup::{
    BootFiles, Catalog, ImageKind, UNPACKING, boot_files, fetch_checked, has_minimal_disk,
    remove_installed, remove_partials, stored_bytes,
};
pub use super::setup::{Download, SandboxTier, SetupError, Status, TierInfo, Unavailable};
use super::vz::{VzConfig, VzSandbox};
use super::{ExecOutput, ExecRequest, Sandbox, SandboxError, VmConfig};
use crate::spawn::{self, CancelToken, CaptureLimits};

static NEXT_ROOT: AtomicU32 = AtomicU32::new(0);

/// The sandbox's folder under the app data: the root disk, the kernel and initramfs in a folder named after their
/// release, and each running VM's copy of the disk.
#[derive(Debug)]
pub struct Setup {
    dir: PathBuf,
    launcher: Option<PathBuf>,
    /// What answers whether the hypervisor is available, sysctl unless a test sets it.
    sysctl: PathBuf,
    hypervisor: OnceLock<bool>,
    /// Whether the launcher ran, once known; `forget` clears it.
    launches: Mutex<Option<bool>>,
    /// Each tier's pinned root disk, or for tests other files.
    images: Catalog,
    /// Draggy's documentation that ships with the app, if found.
    docs: Option<PathBuf>,
}

/// One pinned file and where it lives once installed.
struct Wanted {
    download: Download,
    path: PathBuf,
    disk: bool,
}

impl Setup {
    pub fn new(dir: PathBuf, launcher: Option<PathBuf>) -> Self {
        Self {
            dir,
            launcher,
            sysctl: PathBuf::from("/usr/sbin/sysctl"),
            hypervisor: OnceLock::new(),
            launches: Mutex::new(None),
            images: Catalog::pinned(ImageKind::Disk),
            docs: None,
        }
    }

    /// For tests: other tiers than the pin's.
    #[cfg(all(test, target_arch = "aarch64"))]
    fn with_images(mut self, images: Catalog) -> Self {
        self.images = images;
        self
    }

    /// Draggy's documentation, which each VM mounts read-only at `GUEST_DOCS` when the folder is there.
    pub fn with_docs(mut self, docs: Option<PathBuf>) -> Self {
        self.docs = docs;
        self
    }

    /// For tests: `program` answers in place of sysctl.
    pub fn with_sysctl(mut self, program: PathBuf) -> Self {
        self.sysctl = program;
        self
    }

    /// Whether macOS lets programs run VMs; a Mac that is itself a VM without nested virtualization does not. Asked
    /// once, since status is read before every command.
    fn hypervisor(&self) -> bool {
        *self.hypervisor.get_or_init(|| {
            let args = ["-n".to_owned(), "kern.hv_support".to_owned()];
            spawn::output_blocking(&self.sysctl.to_string_lossy(), &args)
                .is_ok_and(|output| output.stdout.trim_ascii() == b"1")
        })
    }

    /// Whether macOS lets the launcher run, as it does not when Gatekeeper blocks it: without arguments it only prints
    /// its usage and exits 64. Asked once per run of the program, so a blocked launcher is not started per command.
    fn launches(&self, launcher: &Path) -> bool {
        let mut known = self.launches.lock().unwrap_or_else(PoisonError::into_inner);
        *known.get_or_insert_with(|| {
            let ran = spawn::output_blocking(&launcher.to_string_lossy(), &[]);
            tracing::info!(target: "tools.vm", ?ran, "sandbox launcher checked");
            ran.is_ok_and(|output| output.status.code() == Some(64))
        })
    }

    /// Asks again at the next status whether the launcher runs, as after the user allowed it in System Settings.
    pub fn forget(&self) {
        *self.launches.lock().unwrap_or_else(PoisonError::into_inner) = None;
    }

    /// The chosen tier's root disk, unless this Mac is not Apple silicon, the only kind a kernel is pinned for.
    pub fn download(&self) -> Option<Download> {
        self.download_for(self.tier())
    }

    fn download_for(&self, tier: SandboxTier) -> Option<Download> {
        boot_files()?;
        self.images.download(tier)
    }

    /// The tier set up and booted: the saved one, or Minimal for a disk from before tiers, else the default.
    pub fn tier(&self) -> SandboxTier {
        self.images
            .chosen(&self.dir, |_| has_minimal_disk(&self.dir))
    }

    /// Every tier with its packages and download size, read from the pin. None is published for an Intel Mac, which
    /// has no guest kernel.
    pub fn tiers(&self) -> Vec<TierInfo> {
        let mut tiers = self.images.tiers();
        if boot_files().is_none() {
            for tier in &mut tiers {
                tier.download_bytes = None;
                tier.pinned = false;
            }
        }
        tiers
    }

    /// Makes `tier` the one to set up and boot, without downloading anything. An unpublished tier is refused rather
    /// than set up as Minimal, and so is every tier on an Intel Mac.
    pub fn set_tier(&self, tier: SandboxTier) -> Result<(), SetupError> {
        if boot_files().is_none() {
            return Err(SetupError::NotPublished { tier: Some(tier) });
        }
        self.images.save(&self.dir, tier)
    }

    /// Downloads and unpacks `tier`, and only then saves it, so a ready sandbox keeps booting its tier until the new
    /// one is in place, and still does when the download fails. Run it only after the user agreed to the download.
    pub async fn install_tier<F, Fut>(&self, tier: SandboxTier, fetch: F) -> Result<(), SetupError>
    where
        F: Fn(Download, PathBuf) -> Fut,
        Fut: Future<Output = Result<(), SetupError>>,
    {
        if self.download_for(tier).is_none() {
            return Err(SetupError::NotPublished { tier: Some(tier) });
        }
        self.install_as(Some(tier), fetch).await
    }

    /// Named after the pinned file, so a new pin is a new download.
    fn root_image(&self, image: &Download) -> PathBuf {
        self.dir.join(image.file.trim_end_matches(".zst"))
    }

    fn boot_dir(&self, boot: &BootFiles) -> PathBuf {
        self.dir.join(&boot.release)
    }

    fn runs(&self) -> PathBuf {
        self.dir.join("run")
    }

    /// The three files a VM of the chosen tier boots from, or None on an Intel Mac.
    fn wanted(&self) -> Option<[Wanted; 3]> {
        self.wanted_for(self.tier())
    }

    fn wanted_for(&self, tier: SandboxTier) -> Option<[Wanted; 3]> {
        let boot = boot_files()?;
        let image = self.download_for(tier)?;
        let boot_dir = self.boot_dir(&boot);
        Some([
            Wanted {
                path: boot_dir.join(&boot.kernel.file),
                download: boot.kernel,
                disk: false,
            },
            Wanted {
                path: boot_dir.join(&boot.initramfs.file),
                download: boot.initramfs,
                disk: false,
            },
            Wanted {
                path: self.root_image(&image),
                download: image,
                disk: true,
            },
        ])
    }

    pub fn status(&self) -> Status {
        let Some(wanted) = self.wanted() else {
            return Status::Unavailable {
                reason: Unavailable::Arch,
            };
        };
        if !self.hypervisor() {
            return Status::Unavailable {
                reason: Unavailable::NoHypervisor,
            };
        }
        let Some(launcher) = self.launcher.as_ref().filter(|path| path.is_file()) else {
            return Status::Unavailable {
                reason: Unavailable::NoLauncher,
            };
        };
        let bytes: u64 = wanted
            .iter()
            .filter(|file| !file.path.is_file())
            .map(|file| file.download.size)
            .sum();
        if bytes > 0 {
            return Status::Missing { bytes };
        }
        if !self.launches(launcher) {
            return Status::Unavailable {
                reason: Unavailable::LauncherBlocked,
            };
        }
        Status::Ready
    }

    /// Fetches each missing file with `fetch`, checks its SHA-256 against the pin, then unpacks the root disk. Run it
    /// only after the user agreed to the download.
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
        let _lock = self.lock().await?;
        // Read once the lock is held, or an install that waited for a switch would bring the tier before back.
        let tier = tier.unwrap_or_else(|| self.tier());
        let wanted = self
            .wanted_for(tier)
            .ok_or("The sandbox does not run on this processor.")?;
        remove_partials(&self.dir);
        let keep: Vec<PathBuf> = wanted.iter().map(|file| file.path.clone()).collect();
        for file in wanted {
            if file.path.is_file() {
                continue;
            }
            let part = fetch_checked(&self.dir, &fetch, &file.download)
                .await
                .map_err(|error| {
                    if file.disk {
                        error.of_tier(tier)
                    } else {
                        error
                    }
                })?;
            if !file.disk {
                if let Some(parent) = file.path.parent() {
                    std::fs::create_dir_all(parent)?;
                }
                std::fs::rename(&part, &file.path)?;
                continue;
            }
            let unpacking = self.dir.join(UNPACKING);
            let from = part.clone();
            let to = unpacking.clone();
            let result = tokio::task::spawn_blocking(move || unpack_sparse(&from, &to))
                .await
                .map_err(|error| error.to_string())
                .and_then(|result| result.map_err(|error| error.to_string()));
            let _ = std::fs::remove_file(&part);
            if let Err(error) = result {
                let _ = std::fs::remove_file(&unpacking);
                return Err(SetupError::unpack(&error));
            }
            std::fs::rename(&unpacking, &file.path)?;
        }
        self.images.save(&self.dir, tier)?;
        self.remove_old_pins(&keep);
        tracing::info!(target: "tools.vm", tier = tier.as_str(), "sandbox installed");
        Ok(())
    }

    /// The app and the CLI may use the folder at once, so the second waits here, then finds it as the first left it.
    async fn lock(&self) -> Result<std::fs::File, SetupError> {
        std::fs::create_dir_all(&self.dir)?;
        let lock = self.dir.join("install.lock");
        let file = tokio::task::spawn_blocking(move || {
            let file = std::fs::File::create(lock)?;
            file.lock().map(|()| file)
        })
        .await
        .map_err(|error| error.to_string())??;
        Ok(file)
    }

    /// Deletes the downloaded sandbox and the saved tier, so the next setup starts over.
    pub async fn remove(&self) -> Result<(), SetupError> {
        let _lock = self.lock().await?;
        // An image from before tiers has no saved one, and its tier would be forgotten with it.
        let _ = self.images.save(&self.dir, self.tier());
        remove_installed(&self.dir)
    }

    /// The disk space the downloaded sandbox takes.
    pub fn stored(&self) -> Option<u64> {
        Some(stored_bytes(&self.dir))
    }

    /// Deletes the disks and kernel folders of earlier pins and other tiers, found by the names only this code gives
    /// them. A VM boots from its own clone, so one running now keeps working.
    fn remove_old_pins(&self, keep: &[PathBuf]) {
        let Ok(entries) = std::fs::read_dir(&self.dir) else {
            return;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let name = entry.file_name().to_string_lossy().into_owned();
            if keep
                .iter()
                .any(|kept| kept == &path || kept.parent() == Some(&path))
            {
                continue;
            }
            if name.starts_with("draggy-sandbox-") && name.ends_with(".ext4") {
                let _ = std::fs::remove_file(&path);
            } else if name.starts_with("sandbox-vz-") && path.is_dir() {
                let _ = std::fs::remove_dir_all(&path);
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
            if !pid.parse().is_ok_and(alive) {
                let _ = std::fs::remove_file(entry.path());
            }
        }
    }

    /// What a VM for `vm.project` boots with. Call it once `status` is Ready.
    pub fn config(&self, vm: VmConfig) -> MacConfig {
        let boot = boot_files();
        let boot_file = |pick: fn(&BootFiles) -> &Download| {
            boot.as_ref()
                .map(|boot| self.boot_dir(boot).join(&pick(boot).file))
                .unwrap_or_default()
        };
        MacConfig {
            vz: VzConfig {
                vm,
                launcher: self.launcher.clone().unwrap_or_default(),
                kernel: boot_file(|boot| &boot.kernel),
                initramfs: boot_file(|boot| &boot.initramfs),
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
    pub fn pool(self: Arc<Self>) -> Arc<MacPool> {
        Pool::new(IDLE_STOP, move |vm| self.config(vm))
    }
}

/// Whether process `pid` still runs; one of another user still counts.
fn alive(pid: i32) -> bool {
    use nix::errno::Errno;
    pid > 0
        && !matches!(
            nix::sys::signal::kill(nix::unistd::Pid::from_raw(pid), None),
            Err(Errno::ESRCH)
        )
}

/// Sparseness is decided per block of this size, APFS's own.
const BLOCK: usize = 4096;

/// Decodes the zstd file `from` into `to`, skipping blocks of zeros, so the 8 GiB disk takes about what it holds.
fn unpack_sparse(from: &Path, to: &Path) -> io::Result<()> {
    let mut input = BufReader::new(std::fs::File::open(from)?);
    let mut output = std::fs::File::create(to)?;
    let mut buffer = vec![0u8; 256 * BLOCK];
    let mut length = 0u64;
    // A zstd file may hold several frames one after another.
    while !input.fill_buf()?.is_empty() {
        let mut frame = ruzstd::decoding::StreamingDecoder::new(&mut input)
            .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
        loop {
            let count = read_full(&mut frame, &mut buffer)?;
            if count == 0 {
                break;
            }
            for block in buffer[..count].chunks(BLOCK) {
                if block.iter().all(|&byte| byte == 0) {
                    output.seek(SeekFrom::Current(block.len() as i64))?;
                } else {
                    output.write_all(block)?;
                }
            }
            length += count as u64;
        }
    }
    // Trailing zeros were only skipped, so the length is set here.
    output.set_len(length)?;
    output.sync_all()
}

fn read_full(reader: &mut impl Read, buffer: &mut [u8]) -> io::Result<usize> {
    let mut filled = 0;
    while filled < buffer.len() {
        match reader.read(&mut buffer[filled..]) {
            Ok(0) => break,
            Ok(count) => filled += count,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            Err(error) => return Err(error),
        }
    }
    Ok(filled)
}

pub type MacPool = Pool<Guarded<MacVm>>;

#[derive(Clone, Debug)]
pub struct MacConfig {
    pub vz: VzConfig,
    /// Where each VM's own copy of the root disk goes; next to the image, so the copy is an APFS clone.
    pub runs: PathBuf,
}

impl AsRef<VmConfig> for MacConfig {
    fn as_ref(&self) -> &VmConfig {
        &self.vz.vm
    }
}

/// A VM's copy of the root disk, deleted with the VM, so nothing the guest wrote outside the project survives.
struct RootCopy(PathBuf);

impl Drop for RootCopy {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

/// A Virtualization.framework VM booted from its own throwaway copy of the root disk.
pub struct MacVm {
    vm: VzSandbox,
    _root: RootCopy,
}

impl Sandbox for MacVm {
    type Config = MacConfig;

    async fn start(mut config: MacConfig) -> Result<Self, SandboxError> {
        let boot = |error: String| SandboxError::Boot(error);
        std::fs::create_dir_all(&config.runs).map_err(|error| boot(error.to_string()))?;
        let root = RootCopy(config.runs.join(format!(
            "{}-{}.ext4",
            spawn::current_pid(),
            NEXT_ROOT.fetch_add(1, Ordering::Relaxed)
        )));
        let (from, to) = (config.vz.root_disk.clone(), root.0.clone());
        // std's copy clones on APFS, so it takes no time and no space until the guest writes.
        tokio::task::spawn_blocking(move || std::fs::copy(&from, &to))
            .await
            .map_err(|error| boot(error.to_string()))?
            .map_err(|error| boot(format!("{}: {error}", config.vz.root_disk.display())))?;
        config.vz.root_disk = root.0.clone();
        config.vz.root_read_only = false;
        let vm = VzSandbox::start(config.vz).await?;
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

    /// A program in `dir` that prints `answer` as sysctl would.
    fn sysctl(dir: &Path, answer: &str) -> PathBuf {
        let program = dir.join(format!("sysctl-{answer}"));
        spawn::write_program(&program, &format!("#!/bin/sh\necho {answer}\n"));
        program
    }

    /// A setup in `dir` on a Mac with the hypervisor, whose launcher exists when `installed` and runs as the real one
    /// does without arguments.
    fn setup(dir: &Path, installed: bool) -> Setup {
        let launcher = dir.join("draggy-sandbox");
        if installed {
            spawn::write_program(&launcher, "#!/bin/sh\nexit 64\n");
        }
        Setup::new(dir.join("vm"), Some(launcher)).with_sysctl(sysctl(dir, "1"))
    }

    #[test]
    fn each_reason_a_vm_cannot_start_is_reported() {
        let unavailable = |reason| Status::Unavailable { reason };
        let bare = tempfile::tempdir().expect("temp dir");
        let no_launcher = setup(bare.path(), false);
        let installed = tempfile::tempdir().expect("temp dir");
        let in_a_vm = setup(installed.path(), true).with_sysctl(sysctl(installed.path(), "0"));
        let no_sysctl = setup(installed.path(), true).with_sysctl(installed.path().join("none"));
        if boot_files().is_none() {
            // An Intel Mac, which no kernel is pinned for, whatever else it lacks.
            assert!(no_launcher.download().is_none());
            for setup in [&no_launcher, &in_a_vm, &no_sysctl] {
                assert_eq!(setup.status(), unavailable(Unavailable::Arch));
            }
            return;
        }
        assert_eq!(no_launcher.status(), unavailable(Unavailable::NoLauncher));
        assert_eq!(
            Setup::new(bare.path().join("vm"), None)
                .with_sysctl(sysctl(bare.path(), "1"))
                .status(),
            unavailable(Unavailable::NoLauncher)
        );
        assert_eq!(in_a_vm.status(), unavailable(Unavailable::NoHypervisor));
        assert_eq!(no_sysctl.status(), unavailable(Unavailable::NoHypervisor));
        let neither = setup(bare.path(), false).with_sysctl(sysctl(bare.path(), "0"));
        assert_eq!(
            neither.status(),
            unavailable(Unavailable::NoHypervisor),
            "the hypervisor is named first"
        );
    }

    #[test]
    fn the_hypervisor_is_asked_once() {
        let dir = tempfile::tempdir().expect("temp dir");
        let asked = dir.path().join("asked");
        let program = dir.path().join("sysctl-counted");
        let script = format!("#!/bin/sh\necho >> '{}'\necho 1\n", asked.display());
        spawn::write_program(&program, &script);
        let setup = setup(dir.path(), true).with_sysctl(program);
        for _ in 0..3 {
            setup.status();
        }
        let times = std::fs::read_to_string(&asked).map_or(0, |text| text.lines().count());
        assert_eq!(times, usize::from(boot_files().is_some()));
    }

    // Intel Macs have no pinned kernel, so the files below exist only on Apple silicon.
    #[cfg(target_arch = "aarch64")]
    #[test]
    fn missing_counts_only_what_is_still_to_download() {
        let dir = tempfile::tempdir().expect("temp dir");
        let setup = setup(dir.path(), true);
        let [kernel, initramfs, disk] = setup.wanted().expect("pinned on Apple silicon");
        let all = kernel.download.size + initramfs.download.size + disk.download.size;
        assert_eq!(setup.status(), Status::Missing { bytes: all });
        for file in [&kernel, &initramfs] {
            std::fs::create_dir_all(file.path.parent().expect("folder")).expect("mkdir");
            std::fs::write(&file.path, "").expect("writes");
        }
        assert_eq!(
            setup.status(),
            Status::Missing {
                bytes: disk.download.size
            }
        );
        std::fs::write(&disk.path, "").expect("writes");
        assert_eq!(setup.status(), Status::Ready);
        let config = setup.config(VmConfig {
            project: dir.path().into(),
            network: false,
            vcpus: 1,
            ram_mib: 512,
        });
        assert_eq!(
            [config.vz.kernel, config.vz.initramfs, config.vz.root_disk],
            [kernel.path, initramfs.path, disk.path]
        );
    }

    /// Gatekeeper kills a blocked program before it runs. Commands then ask first instead of each trying the VM.
    #[cfg(target_arch = "aarch64")]
    #[test]
    fn a_launcher_macos_does_not_let_run_is_reported_once() {
        let dir = tempfile::tempdir().expect("temp dir");
        let started = dir.path().join("started");
        let launcher = dir.path().join("blocked");
        let script = format!("#!/bin/sh\necho >> '{}'\nkill -9 $$\n", started.display());
        spawn::write_program(&launcher, &script);
        let setup =
            Setup::new(dir.path().join("vm"), Some(launcher)).with_sysctl(sysctl(dir.path(), "1"));
        assert!(
            matches!(setup.status(), Status::Missing { .. }),
            "not started before the download"
        );
        assert!(!started.exists());
        for file in setup.wanted().expect("pinned") {
            std::fs::create_dir_all(file.path.parent().expect("folder")).expect("mkdir");
            std::fs::write(&file.path, "").expect("writes");
        }
        for _ in 0..3 {
            assert_eq!(
                setup.status(),
                Status::Unavailable {
                    reason: Unavailable::LauncherBlocked
                }
            );
        }
        let times = std::fs::read_to_string(&started)
            .expect("started")
            .lines()
            .count();
        assert_eq!(times, 1, "started once, not per status read");
    }

    /// After the user allows the launcher, the notice's Try again asks once more instead of waiting for a restart.
    #[cfg(target_arch = "aarch64")]
    #[test]
    fn a_forgotten_launcher_check_is_asked_again() {
        let dir = tempfile::tempdir().expect("temp dir");
        let started = dir.path().join("started");
        let launcher = dir.path().join("allowed-later");
        let script = format!(
            "#!/bin/sh\necho >> '{0}'\n[ \"$(wc -l < '{0}')\" -gt 1 ] && exit 64\nkill -9 $$\n",
            started.display()
        );
        spawn::write_program(&launcher, &script);
        let setup =
            Setup::new(dir.path().join("vm"), Some(launcher)).with_sysctl(sysctl(dir.path(), "1"));
        for file in setup.wanted().expect("pinned") {
            std::fs::create_dir_all(file.path.parent().expect("folder")).expect("mkdir");
            std::fs::write(&file.path, "").expect("writes");
        }
        let blocked = Status::Unavailable {
            reason: Unavailable::LauncherBlocked,
        };
        assert_eq!(setup.status(), blocked);
        assert_eq!(setup.status(), blocked, "the first answer is kept");
        setup.forget();
        assert_eq!(setup.status(), Status::Ready);
        assert_eq!(setup.status(), Status::Ready);
        let times = std::fs::read_to_string(&started)
            .expect("started")
            .lines()
            .count();
        assert_eq!(times, 2, "started again only after forget");
    }

    #[cfg(target_arch = "aarch64")]
    #[test]
    fn a_new_kernel_release_is_a_new_download() {
        let dir = tempfile::tempdir().expect("temp dir");
        let setup = setup(dir.path(), true);
        let [kernel, ..] = setup.wanted().expect("pinned");
        let boot = boot_files().expect("pinned");
        assert_eq!(
            kernel.path,
            dir.path().join("vm").join(&boot.release).join("Image")
        );
    }

    #[cfg(target_arch = "aarch64")]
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
        assert_eq!(
            fetched.len(),
            sources,
            "the install stops at the first bad file, after each of its sources"
        );
        assert!(!fetched[0].exists(), "the bad file is deleted");
        assert!(matches!(setup.status(), Status::Missing { .. }));
    }

    /// Two processes can install into the folder at once, so one install must not write over the other's files.
    #[cfg(target_arch = "aarch64")]
    #[tokio::test]
    async fn two_installs_at_once_take_turns() {
        use std::sync::atomic::AtomicUsize;
        let dir = tempfile::tempdir().expect("temp dir");
        let setup = setup(dir.path(), true);
        let (busy, most) = (AtomicUsize::new(0), AtomicUsize::new(0));
        let fetch = |download: Download, dest: PathBuf| {
            let (busy, most) = (&busy, &most);
            async move {
                most.fetch_max(busy.fetch_add(1, Ordering::SeqCst) + 1, Ordering::SeqCst);
                tokio::time::sleep(std::time::Duration::from_millis(300)).await;
                busy.fetch_sub(1, Ordering::SeqCst);
                Ok(std::fs::write(&dest, format!("not {}", download.file))?)
            }
        };
        let other = self::setup(dir.path(), true);
        let (first, second) = tokio::join!(setup.install(&fetch), other.install(&fetch));
        assert!(
            first.is_err() && second.is_err(),
            "both files fail their pin"
        );
        assert_eq!(most.load(Ordering::SeqCst), 1, "one download at a time");
    }

    /// A setup asked for while a switch runs, as after a page reload, must not bring the tier before back.
    #[cfg(target_arch = "aarch64")]
    #[tokio::test]
    async fn an_install_that_waited_for_a_switch_keeps_the_new_tier() {
        use sha2::Digest;
        let dir = tempfile::tempdir().expect("temp dir");
        let packed = ruzstd::encoding::compress_to_vec(
            &b"standard disk"[..],
            ruzstd::encoding::CompressionLevel::Fastest,
        );
        let standard = Download {
            url: "https://example.invalid/standard".into(),
            fallbacks: Vec::new(),
            file: "draggy-sandbox-standard-trixie-20261130-arm64.ext4.zst".into(),
            size: packed.len() as u64,
            sha256: hex::encode(sha2::Sha256::digest(&packed)),
        };
        let setup = setup(dir.path(), true).with_images(
            Catalog::pinned(ImageKind::Disk).with(SandboxTier::Standard, Some(standard)),
        );
        setup.set_tier(SandboxTier::Minimal).expect("saves");
        for file in setup.wanted().expect("pinned") {
            std::fs::create_dir_all(file.path.parent().expect("folder")).expect("mkdir");
            std::fs::write(&file.path, "").expect("writes");
        }
        let switch = setup.install_tier(SandboxTier::Standard, |_, dest: PathBuf| {
            let packed = packed.clone();
            async move {
                tokio::time::sleep(std::time::Duration::from_millis(300)).await;
                Ok(std::fs::write(dest, packed)?)
            }
        });
        let waiting = async {
            tokio::time::sleep(std::time::Duration::from_millis(100)).await;
            setup
                .install(|_, _| async { Err("the tier before was fetched".into()) })
                .await
        };
        let (switched, waited) = tokio::join!(switch, waiting);
        assert_eq!((switched, waited), (Ok(()), Ok(())));
        assert_eq!(setup.tier(), SandboxTier::Standard);
        assert_eq!(setup.status(), Status::Ready);
    }

    /// The default was pinned before any release carried it: the setup names that tier, and the one the user then picks
    /// goes on with the files already here.
    #[cfg(target_arch = "aarch64")]
    #[tokio::test]
    async fn an_unpublished_tier_is_named_and_another_can_be_set_up_then_removed() {
        use sha2::Digest;
        let dir = tempfile::tempdir().expect("temp dir");
        let packed = ruzstd::encoding::compress_to_vec(
            &b"minimal disk"[..],
            ruzstd::encoding::CompressionLevel::Fastest,
        );
        let minimal = Download {
            url: "https://example.invalid/minimal".into(),
            fallbacks: Vec::new(),
            file: "draggy-sandbox-trixie-20261130-arm64.ext4.zst".into(),
            size: packed.len() as u64,
            sha256: hex::encode(sha2::Sha256::digest(&packed)),
        };
        let setup = setup(dir.path(), true).with_images(
            Catalog::pinned(ImageKind::Disk).with(SandboxTier::Minimal, Some(minimal)),
        );
        let [kernel, initramfs, _] = setup.wanted().expect("pinned");
        for file in [&kernel, &initramfs] {
            std::fs::create_dir_all(file.path.parent().expect("folder")).expect("mkdir");
            std::fs::write(&file.path, "").expect("writes");
        }
        let vm = dir.path().join("vm");
        std::fs::write(vm.join("draggy-sandbox-full-old.ext4.zst.part"), "cut off")
            .expect("writes");
        let missing =
            |_: Download, _: PathBuf| async { Err(SetupError::NotPublished { tier: None }) };
        let error = setup.install(missing).await.expect_err("not published");
        let standard = Some(SandboxTier::Standard);
        assert_eq!(error, SetupError::NotPublished { tier: standard });
        assert!(!vm.join("draggy-sandbox-full-old.ext4.zst.part").exists());
        assert_eq!(
            setup.tier(),
            SandboxTier::Standard,
            "nothing else was picked"
        );

        setup
            .install_tier(SandboxTier::Minimal, |_, dest: PathBuf| {
                let packed = packed.clone();
                async move { Ok(std::fs::write(dest, packed)?) }
            })
            .await
            .expect("installs");
        assert_eq!(setup.status(), Status::Ready);
        assert!(setup.stored().is_some_and(|bytes| bytes > 0));
        setup.remove().await.expect("removes");
        assert!(matches!(setup.status(), Status::Missing { .. }));
        assert_eq!(setup.tier(), SandboxTier::Minimal, "the choice is kept");
    }

    /// Each pin names its own disk and kernel folder, so an install drops those of earlier pins and nothing else.
    #[cfg(target_arch = "aarch64")]
    #[tokio::test]
    async fn an_install_deletes_the_files_of_earlier_pins() {
        let dir = tempfile::tempdir().expect("temp dir");
        let setup = setup(dir.path(), true);
        setup.set_tier(SandboxTier::Minimal).expect("saves");
        let wanted = setup.wanted().expect("pinned");
        for file in &wanted {
            std::fs::create_dir_all(file.path.parent().expect("folder")).expect("mkdir");
            std::fs::write(&file.path, "").expect("writes");
        }
        let vm = dir.path().join("vm");
        let old_disk = vm.join("draggy-sandbox-trixie-20250101-arm64.ext4");
        let old_boot = vm.join("sandbox-vz-20250101T000000Z-1");
        let others = [
            vm.join("notes.ext4"),
            vm.join("run"),
            vm.join("sandbox-vz-notes"),
        ];
        std::fs::create_dir_all(&old_boot).expect("mkdir");
        std::fs::write(old_boot.join("Image"), "").expect("writes");
        std::fs::write(&old_disk, "").expect("writes");
        std::fs::write(&others[0], "").expect("writes");
        std::fs::create_dir_all(&others[1]).expect("mkdir");
        std::fs::write(&others[2], "").expect("writes");
        setup
            .install(|_, _| async { Err("nothing is missing".into()) })
            .await
            .expect("installed");
        assert!(
            !old_disk.exists() && !old_boot.exists(),
            "earlier pins are deleted"
        );
        for file in wanted.iter().map(|file| &file.path).chain(&others) {
            assert!(file.exists(), "{} is kept", file.display());
        }
        assert_eq!(setup.status(), Status::Ready);
    }

    /// A switch to a published tier downloads only its disk, saves the choice and drops the other tier's disk.
    #[cfg(target_arch = "aarch64")]
    #[tokio::test]
    async fn a_switch_downloads_the_chosen_tier_and_deletes_the_other_disk() {
        use sha2::Digest;
        let dir = tempfile::tempdir().expect("temp dir");
        let packed = ruzstd::encoding::compress_to_vec(
            &b"standard disk"[..],
            ruzstd::encoding::CompressionLevel::Fastest,
        );
        let standard = Download {
            url: "https://example.invalid/standard".into(),
            fallbacks: Vec::new(),
            file: "draggy-sandbox-standard-trixie-20261130-arm64.ext4.zst".into(),
            size: packed.len() as u64,
            sha256: hex::encode(sha2::Sha256::digest(&packed)),
        };
        let setup = setup(dir.path(), true).with_images(
            Catalog::pinned(ImageKind::Disk)
                .with(SandboxTier::Standard, Some(standard))
                .with(SandboxTier::Full, None),
        );
        assert_eq!(
            setup.tier(),
            SandboxTier::Standard,
            "the default once published"
        );
        setup.set_tier(SandboxTier::Minimal).expect("saves");
        let minimal = setup.wanted().expect("pinned");
        for file in &minimal {
            std::fs::create_dir_all(file.path.parent().expect("folder")).expect("mkdir");
            std::fs::write(&file.path, "").expect("writes");
        }
        assert_eq!(setup.status(), Status::Ready);

        let refused = setup
            .set_tier(SandboxTier::Full)
            .expect_err("unpublished")
            .to_string();
        assert!(
            refused.contains("full sandbox is not published yet"),
            "{refused}"
        );
        assert_eq!(setup.tier(), SandboxTier::Minimal, "the choice stays");

        let failed = setup
            .install_tier(SandboxTier::Standard, |_, _| async {
                Err("cancelled".into())
            })
            .await
            .expect_err("fails")
            .to_string();
        assert!(failed.contains("cancelled"), "{failed}");
        assert_eq!(
            setup.tier(),
            SandboxTier::Minimal,
            "a failed switch keeps the tier"
        );
        assert_eq!(setup.status(), Status::Ready);

        let fetched = std::sync::Mutex::new(Vec::new());
        setup
            .install_tier(
                SandboxTier::Standard,
                |download: Download, dest: PathBuf| {
                    fetched.lock().expect("log").push(download.file.clone());
                    let packed = packed.clone();
                    async move { Ok(std::fs::write(dest, packed)?) }
                },
            )
            .await
            .expect("installs");
        assert_eq!(
            fetched.into_inner().expect("log"),
            ["draggy-sandbox-standard-trixie-20261130-arm64.ext4.zst"],
            "the kernel and initramfs are not downloaded again"
        );
        assert_eq!(setup.tier(), SandboxTier::Standard);
        assert_eq!(setup.status(), Status::Ready);
        let [.., disk] = setup.wanted().expect("pinned");
        assert_eq!(
            std::fs::read(&disk.path).expect("unpacked"),
            b"standard disk"
        );
        assert!(!minimal[2].path.exists(), "the Minimal disk is deleted");
        assert!(minimal[0].path.exists(), "the kernel stays");
    }

    /// An Intel Mac has no guest kernel, so no tier is offered there, Minimal included.
    #[cfg(not(target_arch = "aarch64"))]
    #[test]
    fn an_intel_mac_publishes_no_tier() {
        let dir = tempfile::tempdir().expect("temp dir");
        let setup = setup(dir.path(), true);
        assert!(
            setup
                .tiers()
                .iter()
                .all(|tier| !tier.pinned && tier.download_bytes.is_none())
        );
        let refused = setup
            .set_tier(SandboxTier::Minimal)
            .expect_err("refused")
            .to_string();
        assert!(refused.contains("not published yet"), "{refused}");
        assert!(!dir.path().join("vm/tier.json").exists());
    }

    #[test]
    fn root_copies_of_a_gone_process_are_swept() {
        let dir = tempfile::tempdir().expect("temp dir");
        let setup = setup(dir.path(), true);
        std::fs::create_dir_all(setup.runs()).expect("mkdir");
        let ours = setup
            .runs()
            .join(format!("{}-0.ext4", spawn::current_pid()));
        let gone = setup.runs().join(format!("{}-0.ext4", i32::MAX));
        // launchd runs as root, so this user may not signal it, yet it is alive.
        let roots = setup.runs().join("1-0.ext4");
        for file in [&ours, &gone, &roots] {
            std::fs::write(file, "").expect("writes");
        }
        setup.sweep_runs();
        assert!(ours.exists());
        assert!(roots.exists(), "another user's process counts as alive");
        assert!(!gone.exists());
    }

    #[test]
    fn the_disk_unpacks_whole_and_sparse() {
        use std::os::unix::fs::MetadataExt;
        let dir = tempfile::tempdir().expect("temp dir");
        // 64 MiB of zeros with data at the start, in the middle and in the last byte.
        let mut disk = vec![0u8; 64 << 20];
        disk[..5].copy_from_slice(b"start");
        disk[(32 << 20) + 7] = 1;
        *disk.last_mut().expect("bytes") = 2;
        let packed = dir.path().join("disk.zst");
        let frame = || {
            ruzstd::encoding::compress_to_vec(
                &disk[..],
                ruzstd::encoding::CompressionLevel::Fastest,
            )
        };
        // Two frames back to back, as a multi-frame file has them.
        std::fs::write(&packed, [frame(), frame()].concat()).expect("writes");
        let unpacked = dir.path().join("disk.ext4");
        unpack_sparse(&packed, &unpacked).expect("unpacks");
        let bytes = std::fs::read(&unpacked).expect("reads");
        assert_eq!(bytes.len(), disk.len() * 2);
        assert!(
            bytes == [&disk[..], &disk[..]].concat(),
            "the bytes come back"
        );
        let stored = std::fs::metadata(&unpacked).expect("stat").blocks() * 512;
        assert!(stored < 1 << 20, "{stored} bytes stored for a sparse disk");
    }

    #[test]
    fn a_disk_that_ends_in_zeros_keeps_its_length() {
        let dir = tempfile::tempdir().expect("temp dir");
        let mut disk = vec![0u8; 4 << 20];
        disk[..4].copy_from_slice(b"data");
        let packed = dir.path().join("disk.zst");
        let frame = ruzstd::encoding::compress_to_vec(
            &disk[..],
            ruzstd::encoding::CompressionLevel::Fastest,
        );
        std::fs::write(&packed, frame).expect("writes");
        let unpacked = dir.path().join("disk.ext4");
        unpack_sparse(&packed, &unpacked).expect("unpacks");
        assert!(
            std::fs::read(&unpacked).expect("reads") == disk,
            "the bytes come back"
        );
    }

    #[test]
    fn a_damaged_disk_is_refused() {
        let dir = tempfile::tempdir().expect("temp dir");
        let packed = dir.path().join("disk.zst");
        std::fs::write(&packed, b"not zstd at all").expect("writes");
        assert!(unpack_sparse(&packed, &dir.path().join("disk.ext4")).is_err());
    }
}
