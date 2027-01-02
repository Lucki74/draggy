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
mod tests;
