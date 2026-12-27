//! What every OS's setup shares: the pinned image of each tier, the chosen tier, the checked download, and why no VM
//! can start.

use std::future::Future;
use std::io::{self, Read};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

const IMAGE_PIN: &str = include_str!("../../../../../app/scripts/sandbox-image-pin.json");
#[cfg(any(target_os = "macos", test))]
const VZ_PIN: &str = include_str!("../../../../../app/scripts/sandbox-vz-pin.json");
const PACKAGE: &str = include_str!("../../../../../app/package.json");
const RELEASES: &str = "https://github.com/Lucki74/draggy/releases";
/// The tier the user chose, beside the images, so the app and the CLI boot the same one.
pub(crate) const TIER_FILE: &str = "tier.json";

#[derive(Deserialize)]
struct Package {
    version: String,
}

#[derive(Deserialize)]
struct Pinned {
    file: String,
    size: u64,
    sha256: String,
}

/// One architecture's build: the rootfs tarball WSL imports and the ext4 disk libkrun boots.
#[derive(Deserialize)]
struct ImageBuild {
    #[serde(flatten)]
    tarball: Pinned,
    disk: Pinned,
}

/// One tier: what it installs and its builds, whose fields stay empty until the tier is published.
#[derive(Deserialize)]
struct TierPin {
    packages: Vec<String>,
    amd64: ImageBuild,
    arm64: ImageBuild,
}

#[derive(Deserialize)]
struct Tiers {
    minimal: TierPin,
    standard: TierPin,
    full: TierPin,
}

#[derive(Deserialize)]
struct ImagePin {
    snapshot: String,
    suite: String,
    tiers: Tiers,
}

impl ImagePin {
    fn tier(&self, tier: SandboxTier) -> &TierPin {
        match tier {
            SandboxTier::Minimal => &self.tiers.minimal,
            SandboxTier::Standard => &self.tiers.standard,
            SandboxTier::Full => &self.tiers.full,
        }
    }
}

/// Which tools the guest image comes with. Minimal is the image from before tiers; Standard and Full add tools.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SandboxTier {
    #[default]
    Minimal,
    Standard,
    Full,
}

impl SandboxTier {
    pub const ALL: [Self; 3] = [Self::Minimal, Self::Standard, Self::Full];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Minimal => "minimal",
            Self::Standard => "standard",
            Self::Full => "full",
        }
    }

    pub fn parse(name: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|tier| tier.as_str().eq_ignore_ascii_case(name.trim()))
    }
}

/// A tier as Setup and Settings show it, read from the pin with no network call.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TierInfo {
    pub id: SandboxTier,
    /// The Debian packages the image is built with, which its `/etc/draggy-tools.json` lists too.
    pub packages: Vec<String>,
    /// The download for this machine, or None while the tier is not published for it.
    pub download_bytes: Option<u64>,
    pub pinned: bool,
}

#[derive(Serialize, Deserialize)]
struct SavedTier {
    tier: SandboxTier,
}

/// A file the vz pin names by its key.
#[cfg(any(target_os = "macos", test))]
#[derive(Deserialize)]
struct Hashed {
    size: u64,
    sha256: String,
}

#[cfg(any(target_os = "macos", test))]
#[derive(Deserialize)]
struct VzBuild {
    #[serde(rename = "Image")]
    kernel: Hashed,
    #[serde(rename = "initramfs.cpio.gz")]
    initramfs: Hashed,
}

#[cfg(any(target_os = "macos", test))]
#[derive(Deserialize)]
struct VzPin {
    release: String,
    arm64: VzBuild,
}

/// What Virtualization.framework boots the root disk with, from the release the vz pin names.
#[cfg(any(target_os = "macos", test))]
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BootFiles {
    pub release: String,
    pub kernel: Download,
    pub initramfs: Download,
}

/// Which of an architecture's pinned files to fetch.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ImageKind {
    Tarball,
    Disk,
}

/// One release file to fetch and the hash it must have.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Download {
    pub url: String,
    pub fallbacks: Vec<String>,
    pub file: String,
    pub size: u64,
    pub sha256: String,
}

/// Why a setup did not finish. The app words each reason for people; `Display` is for the log and for programs.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, thiserror::Error)]
#[serde(tag = "reason", rename_all = "camelCase")]
pub enum SetupError {
    /// Every source answered that it has no such file. `tier` names the image that is missing, None another file.
    #[error("{}", tier.map_or_else(|| "A sandbox file is not published yet.".to_owned(), not_published))]
    NotPublished { tier: Option<SandboxTier> },
    /// No source could be reached.
    #[error("{detail}")]
    Offline { detail: String },
    /// The download began and then stopped.
    #[error("{detail}")]
    Interrupted { detail: String },
    /// The server answered with an error other than a missing file.
    #[error("{detail}")]
    Server { status: u16, detail: String },
    #[error("{file} does not match its pinned SHA-256, so it was deleted.")]
    Mismatch { file: String },
    /// `needed` is 0 when the disk filled up during the setup and the size was not worked out.
    #[error("The disk is full. The setup needs {needed} bytes and {free} are free.")]
    DiskFull { needed: u64, free: u64 },
    /// The user stopped the download.
    #[error("The download was stopped.")]
    Cancelled,
    #[error("{detail}")]
    Other { detail: String },
}

impl SetupError {
    /// Names the tier whose image is not published, which only the caller of the download knows.
    pub(crate) fn of_tier(self, tier: SandboxTier) -> Self {
        match self {
            Self::NotPublished { tier: None } => Self::NotPublished { tier: Some(tier) },
            other => other,
        }
    }

    /// An unpack that failed, by the words of the OS or of `zstd`, which is all a finished program leaves.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    pub(crate) fn unpack(error: &str) -> Self {
        if error.contains("No space left on device") {
            return Self::DiskFull { needed: 0, free: 0 };
        }
        Self::from(format!("The root disk could not be unpacked: {error}"))
    }
}

impl From<String> for SetupError {
    fn from(detail: String) -> Self {
        Self::Other { detail }
    }
}

impl From<&str> for SetupError {
    fn from(detail: &str) -> Self {
        Self::from(detail.to_owned())
    }
}

impl From<io::Error> for SetupError {
    fn from(error: io::Error) -> Self {
        match error.kind() {
            io::ErrorKind::StorageFull => Self::DiskFull { needed: 0, free: 0 },
            _ => Self::from(error.to_string()),
        }
    }
}

/// Why no VM can start here. Callers turn each into their own text.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Unavailable {
    /// Neither x86_64 nor arm64, or on macOS not arm64, the only kind a guest kernel is pinned for.
    Arch,
    /// No /dev/kvm: virtualization is off or the machine is itself a VM without nesting.
    NoKvm,
    /// /dev/kvm exists but this user may not open it.
    KvmDenied,
    /// macOS: the hypervisor is not available, as on a Mac that is itself a VM without nested virtualization.
    NoHypervisor,
    /// The draggy-sandbox launcher is not installed next to the program.
    NoLauncher,
    /// macOS: the launcher is installed but did not run, as when Gatekeeper blocks it.
    LauncherBlocked,
    /// libkrun is not installed with the program.
    NoLibkrun,
    /// The root disk still has to be downloaded, and `zstd`, which unpacks it, is not on PATH.
    NoZstd,
    /// Windows: WSL is not installed.
    NoWsl,
    /// Windows: WSL is installed but has no `wslc`, which came in WSL 3.
    WslOld,
    /// Windows: WSL cannot start its VM, because virtualization is off or Virtual Machine Platform is not enabled.
    NoVirtualization,
    /// Windows: WSL was installed and works only after Windows restarts.
    RestartPending,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "state", rename_all = "camelCase")]
pub enum Status {
    Ready,
    /// The image needs a download the user has to agree to first.
    Missing {
        bytes: u64,
    },
    /// Windows: WSL has to be installed or updated first, as administrator, then Windows restarts. `reason` is
    /// `NoWsl` or `WslOld`; `bytes` is the image download that follows.
    NeedsWsl {
        reason: Unavailable,
        bytes: u64,
    },
    Unavailable {
        reason: Unavailable,
    },
    /// Windows: WSL answered with an error none of the reasons explain.
    Failed {
        error: String,
    },
}

fn arch() -> Option<&'static str> {
    match std::env::consts::ARCH {
        "x86_64" => Some("amd64"),
        "aarch64" => Some("arm64"),
        _ => None,
    }
}

/// Each tier's image of one kind for this machine, as pinned, and the choice between them saved beside the images.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Catalog {
    /// In the order of `SandboxTier::ALL`; a download is None while its tier is not published for this machine.
    entries: Vec<(TierInfo, Option<Download>)>,
}

impl Catalog {
    /// The pin's images of `kind` for this machine's architecture.
    pub fn pinned(kind: ImageKind) -> Self {
        match serde_json::from_str::<ImagePin>(IMAGE_PIN) {
            Ok(pin) => Self::from_pin(&pin, arch(), kind),
            Err(_) => Self {
                entries: Vec::new(),
            },
        }
    }

    fn from_pin(pin: &ImagePin, arch: Option<&str>, kind: ImageKind) -> Self {
        let entries = SandboxTier::ALL
            .into_iter()
            .map(|tier| {
                let download = arch.and_then(|arch| pinned_in(pin, arch, tier, kind));
                let info = TierInfo {
                    id: tier,
                    packages: pin.tier(tier).packages.clone(),
                    download_bytes: download.as_ref().map(|download| download.size),
                    pinned: download.is_some(),
                };
                (info, download)
            })
            .collect();
        Self { entries }
    }

    /// For tests: `tier` is published as `download`, or with None no longer published.
    #[cfg(test)]
    pub(crate) fn with(mut self, tier: SandboxTier, download: Option<Download>) -> Self {
        if let Some((info, entry)) = self.entries.iter_mut().find(|(info, _)| info.id == tier) {
            info.download_bytes = download.as_ref().map(|download| download.size);
            info.pinned = download.is_some();
            *entry = download;
        }
        self
    }

    /// For tests: only Minimal is published, as `download`.
    #[cfg(test)]
    pub(crate) fn only(download: Download) -> Self {
        Self::pinned(ImageKind::Disk)
            .with(SandboxTier::Standard, None)
            .with(SandboxTier::Full, None)
            .with(SandboxTier::Minimal, Some(download))
    }

    /// The image of `tier`, unless it is not published for this machine.
    pub fn download(&self, tier: SandboxTier) -> Option<Download> {
        self.entries
            .iter()
            .find(|(info, _)| info.id == tier)
            .and_then(|(_, download)| download.clone())
    }

    /// Every tier with its packages and, once published for this machine, its download size.
    pub fn tiers(&self) -> Vec<TierInfo> {
        self.entries.iter().map(|(info, _)| info.clone()).collect()
    }

    /// The tier a new sandbox gets: Standard once it is published for this machine, else the first tier that is.
    pub fn default_tier(&self) -> SandboxTier {
        let published = |tier: SandboxTier| self.download(tier).is_some();
        if published(SandboxTier::Standard) {
            return SandboxTier::Standard;
        }
        SandboxTier::ALL
            .into_iter()
            .find(|&tier| published(tier))
            .unwrap_or_default()
    }

    /// The tier saved in `dir`, unless none was or this build does not publish it for this machine.
    pub fn saved(&self, dir: &Path) -> Option<SandboxTier> {
        let text = std::fs::read_to_string(dir.join(TIER_FILE)).ok()?;
        let tier = serde_json::from_str::<SavedTier>(&text).ok()?.tier;
        self.download(tier).is_some().then_some(tier)
    }

    /// The tier to set up and boot: the saved one, else Minimal when `has_minimal` finds an image from before tiers,
    /// so an existing sandbox is not downloaded again, else the default.
    pub fn chosen(&self, dir: &Path, has_minimal: impl FnOnce(&Download) -> bool) -> SandboxTier {
        if let Some(saved) = self.saved(dir) {
            return saved;
        }
        let default = self.default_tier();
        match self.download(SandboxTier::Minimal) {
            Some(minimal) if default != SandboxTier::Minimal && has_minimal(&minimal) => {
                SandboxTier::Minimal
            }
            _ => default,
        }
    }

    /// Saves `tier` in `dir` as the one to set up and boot. A tier with no image here is refused rather than set up
    /// as another.
    pub fn save(&self, dir: &Path, tier: SandboxTier) -> Result<(), SetupError> {
        self.check(tier)?;
        std::fs::create_dir_all(dir)?;
        let body = serde_json::to_string(&SavedTier { tier }).map_err(|error| error.to_string())?;
        let part = dir.join(format!("{TIER_FILE}.part"));
        std::fs::write(&part, body)?;
        std::fs::rename(&part, dir.join(TIER_FILE)).map_err(|error| {
            let _ = std::fs::remove_file(&part);
            error.into()
        })
    }

    /// Refuses a tier with no image here, before anything is downloaded or saved.
    pub fn check(&self, tier: SandboxTier) -> Result<(), SetupError> {
        match self.download(tier) {
            Some(_) => Ok(()),
            None => Err(SetupError::NotPublished { tier: Some(tier) }),
        }
    }
}

/// Whether an image name, after `draggy-sandbox-` or `draggy-sandbox:`, is Minimal's under any pin. Minimal kept the
/// name from before tiers, so only the other tiers' prefixes rule a name out.
pub(crate) fn names_minimal(rest: &str) -> bool {
    !rest.is_empty()
        && [SandboxTier::Standard, SandboxTier::Full]
            .iter()
            .all(|tier| !rest.starts_with(&format!("{}-", tier.as_str())))
}

/// Whether `dir` holds a Minimal disk of any pin, as one from before tiers does after a snapshot bump, so that
/// sandbox stays Minimal instead of getting the new default.
#[cfg(any(target_os = "linux", target_os = "macos", test))]
pub(crate) fn has_minimal_disk(dir: &Path) -> bool {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return false;
    };
    entries.flatten().any(|entry| {
        let name = entry.file_name().to_string_lossy().into_owned();
        entry.path().is_file()
            && name
                .strip_prefix("draggy-sandbox-")
                .and_then(|rest| rest.strip_suffix(".ext4"))
                .is_some_and(names_minimal)
    })
}

fn not_published(tier: SandboxTier) -> String {
    format!(
        "The {} sandbox is not published yet for this computer, so nothing was downloaded.",
        tier.as_str()
    )
}

fn pinned_in(pin: &ImagePin, arch: &str, tier: SandboxTier, kind: ImageKind) -> Option<Download> {
    let entry = pin.tier(tier);
    let build = if arch == "amd64" {
        &entry.amd64
    } else {
        &entry.arm64
    };
    let file = match kind {
        ImageKind::Tarball => &build.tarball,
        ImageKind::Disk => &build.disk,
    };
    if file.file.is_empty() || file.sha256.is_empty() {
        return None;
    }
    let legacy_release = format!("sandbox-image-{}", pin.snapshot);
    Some(release_file(
        file.file.clone(),
        file.size,
        file.sha256.clone(),
        &legacy_release,
    ))
}

fn sources(version: &str, file: &str, legacy_release: &str) -> Vec<String> {
    // A dev channel build's pins can be newer than the newest build release, so it reads the dev release first.
    // A local build has no release of its own and may carry a pin from main that only the dev release has yet.
    let dev = format!("{RELEASES}/download/build-latest-dev/{file}");
    let (own, next) = match build_number(version) {
        Some(n) => (Some(format!("{RELEASES}/download/b-{n}/{file}")), None),
        None if version.contains("-dev.") => (Some(dev), None),
        None => (None, Some(dev)),
    };
    own.into_iter()
        .chain([format!("{RELEASES}/latest/download/{file}")])
        .chain(next)
        .chain([format!("{RELEASES}/download/{legacy_release}/{file}")])
        .collect()
}

/// The release job sets the version to `3.0.N`; a development build's 0 and a dev channel `3.0.N-dev.R` have no release.
fn build_number(version: &str) -> Option<u64> {
    let (_, n) = version
        .split_once('-')
        .map_or(version, |_| "")
        .rsplit_once('.')?;
    n.parse().ok().filter(|&n| n > 0)
}

fn release_file(file: String, size: u64, sha256: String, legacy_release: &str) -> Download {
    let version = serde_json::from_str::<Package>(PACKAGE)
        .map(|package| package.version)
        .unwrap_or_default();
    let mut urls = sources(&version, &file, legacy_release).into_iter();
    Download {
        url: urls.next().unwrap_or_default(),
        fallbacks: urls.collect(),
        file,
        size,
        sha256,
    }
}

/// The pinned image's name, like `trixie-20261130`, and its Debian suite.
pub fn image_name() -> Option<(String, String)> {
    let pin: ImagePin = serde_json::from_str(IMAGE_PIN).ok()?;
    let day = pin.snapshot.get(..8)?;
    Some((format!("{}-{day}", pin.suite), pin.suite))
}

/// The pinned kernel and initramfs, which exist only for arm64.
#[cfg(any(target_os = "macos", test))]
pub fn boot_files() -> Option<BootFiles> {
    (arch()? == "arm64").then(vz_pin).flatten()
}

#[cfg(any(target_os = "macos", test))]
fn vz_pin() -> Option<BootFiles> {
    let pin: VzPin = serde_json::from_str(VZ_PIN).ok()?;
    let download = |file: &str, hashed: Hashed| {
        release_file(file.to_owned(), hashed.size, hashed.sha256, &pin.release)
    };
    Some(BootFiles {
        kernel: download("Image", pin.arm64.kernel),
        initramfs: download("initramfs.cpio.gz", pin.arm64.initramfs),
        release: pin.release,
    })
}

/// The free space a setup needs for an image of `download` bytes: the download and what it unpacks to beside it.
pub fn space_needed(download: u64) -> u64 {
    // Measured: APFS stores 4.6 GB of the 8 GiB disk whatever the tier, and other systems up to 5.5 times the download.
    let unpacked = if cfg!(target_os = "macos") {
        4_600_000_000
    } else {
        download.saturating_mul(6)
    };
    download.saturating_add(unpacked)
}

/// Deletes what a setup that was cut off left in `dir`, so a stopped download does not keep its space. Call it with the
/// install's lock held.
pub(crate) fn remove_partials(dir: &Path) {
    for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        // WSL imports the tarball under its own name, which stays when Draggy quits during the import.
        let tarball = name.starts_with("draggy-sandbox-") && name.ends_with(".tar.zst");
        if name.ends_with(".zst.part") || name == UNPACKING || tarball {
            let _ = std::fs::remove_file(entry.path());
        }
    }
}

/// Where a root disk is unpacked before it gets its name.
pub(crate) const UNPACKING: &str = "root.unpacking";

/// Deletes the disks and kernels in `dir`, found by the names only this code gives them. A running VM boots from its
/// own copy, so it keeps working. The saved tier stays, so the next setup downloads the tools the user picked.
#[cfg(any(target_os = "linux", target_os = "macos"))]
pub(crate) fn remove_installed(dir: &Path) -> Result<(), SetupError> {
    remove_partials(dir);
    for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let (path, name) = (entry.path(), entry.file_name());
        let name = name.to_string_lossy();
        if name.starts_with("sandbox-vz-") && path.is_dir() {
            std::fs::remove_dir_all(&path)?;
        } else if name.starts_with("draggy-sandbox-") && name.ends_with(".ext4") {
            std::fs::remove_file(&path)?;
        }
    }
    Ok(())
}

/// The space the files in `dir` take. A running VM's copy in `run` is left out: on APFS it shares the image's blocks.
/// So is the saved tier, which stays after a removal.
#[cfg(any(target_os = "linux", target_os = "macos"))]
pub(crate) fn stored_bytes(dir: &Path) -> u64 {
    use std::os::unix::fs::MetadataExt;
    let entries = std::fs::read_dir(dir).into_iter().flatten().flatten();
    entries
        .filter(|entry| entry.file_name() != "run" && entry.file_name() != TIER_FILE)
        .filter_map(|entry| Some((entry.path(), entry.metadata().ok()?)))
        .map(|(path, stat)| {
            if stat.is_dir() {
                stored_bytes(&path)
            } else {
                stat.blocks() * 512
            }
        })
        .sum()
}

pub async fn fetch_checked<F, Fut>(
    dir: &Path,
    fetch: &F,
    download: &Download,
) -> Result<PathBuf, SetupError>
where
    F: Fn(Download, PathBuf) -> Fut,
    Fut: Future<Output = Result<(), SetupError>>,
{
    let mut failure = None;
    let mut mismatched = false;
    for url in std::iter::once(&download.url).chain(&download.fallbacks) {
        let source = Download {
            url: url.clone(),
            fallbacks: Vec::new(),
            ..download.clone()
        };
        match fetch_one(dir, fetch, &source).await {
            Ok(Some(part)) => return Ok(part),
            Ok(None) => {
                tracing::warn!(target: "tools.vm", %url, "sandbox download does not match its pin");
                mismatched = true;
            }
            // Stopped by the user, so the next source is not tried either.
            Err(SetupError::Cancelled) => return Err(SetupError::Cancelled),
            Err(error) => {
                tracing::warn!(target: "tools.vm", %url, %error, "sandbox download failed");
                if matches!(error, SetupError::DiskFull { .. }) {
                    return Err(error);
                }
                // A source that lacks the file says less than one that could not be asked.
                if !matches!(error, SetupError::NotPublished { .. }) {
                    failure.get_or_insert(error);
                }
            }
        }
    }
    // A file that came but was wrong says more than another source's 404.
    if mismatched {
        return Err(SetupError::Mismatch {
            file: download.file.clone(),
        });
    }
    Err(failure.unwrap_or(SetupError::NotPublished { tier: None }))
}

/// `None` when the file came but did not match its pin, and was deleted.
async fn fetch_one<F, Fut>(
    dir: &Path,
    fetch: &F,
    download: &Download,
) -> Result<Option<PathBuf>, SetupError>
where
    F: Fn(Download, PathBuf) -> Fut,
    Fut: Future<Output = Result<(), SetupError>>,
{
    let part = dir.join(format!("{}.part", download.file));
    let _ = std::fs::remove_file(&part);
    if let Err(error) = fetch(download.clone(), part.clone()).await {
        // What came of a download that failed is never used, and it can be hundreds of megabytes.
        let _ = std::fs::remove_file(&part);
        return Err(error);
    }
    let path = part.clone();
    let hash = tokio::task::spawn_blocking(move || sha256_file(&path))
        .await
        .map_err(|error| error.to_string())??;
    if hash != download.sha256 {
        let _ = std::fs::remove_file(&part);
        return Ok(None);
    }
    Ok(Some(part))
}

fn sha256_file(path: &Path) -> io::Result<String> {
    let mut file = std::fs::File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buffer = vec![0u8; 1 << 20];
    loop {
        let count = file.read(&mut buffer)?;
        if count == 0 {
            return Ok(hex::encode(hasher.finalize()));
        }
        hasher.update(&buffer[..count]);
    }
}

#[cfg(test)]
mod tests;
