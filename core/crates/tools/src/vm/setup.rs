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
mod tests {
    use super::*;

    const BASE: &str = "https://github.com/Lucki74/draggy/releases";

    #[test]
    fn both_image_files_come_from_this_builds_release_then_the_others() {
        let version = serde_json::from_str::<Package>(PACKAGE)
            .expect("version")
            .version;
        let snapshot = serde_json::from_str::<ImagePin>(IMAGE_PIN)
            .expect("pin")
            .snapshot;
        for (kind, end) in [
            (ImageKind::Disk, ".ext4.zst"),
            (ImageKind::Tarball, ".tar.zst"),
        ] {
            let image = Catalog::pinned(kind)
                .download(SandboxTier::Minimal)
                .expect("pinned");
            assert!(image.file.ends_with(end), "{}", image.file);
            assert!(!image.file.ends_with(".ext4.zst") || kind == ImageKind::Disk);
            let mut urls = vec![image.url];
            urls.extend(image.fallbacks);
            let legacy_release = format!("sandbox-image-{snapshot}");
            assert_eq!(urls, sources(&version, &image.file, &legacy_release));
            assert_eq!(image.sha256.len(), 64);
        }
    }

    #[test]
    fn a_numbered_build_tries_its_own_release_first() {
        assert_eq!(
            sources("3.0.19", "Image", "sandbox-vz-1"),
            [
                format!("{BASE}/download/b-19/Image"),
                format!("{BASE}/latest/download/Image"),
                format!("{BASE}/download/sandbox-vz-1/Image"),
            ]
        );
    }

    #[test]
    fn a_build_without_a_number_starts_at_the_newest_build_then_the_dev_release() {
        for version in ["3.0.0", "dev", ""] {
            assert_eq!(
                sources(version, "Image", "sandbox-vz-1"),
                [
                    format!("{BASE}/latest/download/Image"),
                    format!("{BASE}/download/build-latest-dev/Image"),
                    format!("{BASE}/download/sandbox-vz-1/Image"),
                ],
                "{version}"
            );
        }
    }

    #[test]
    fn a_dev_channel_build_tries_the_dev_release_first() {
        assert_eq!(
            sources("3.0.6-dev.12", "Image", "sandbox-vz-1"),
            [
                format!("{BASE}/download/build-latest-dev/Image"),
                format!("{BASE}/latest/download/Image"),
                format!("{BASE}/download/sandbox-vz-1/Image"),
            ]
        );
    }

    fn sourced(urls: &[&str], body: &[u8]) -> Download {
        Download {
            url: urls[0].to_owned(),
            fallbacks: urls[1..].iter().map(|url| (*url).to_owned()).collect(),
            file: "disk".to_owned(),
            size: body.len() as u64,
            sha256: hex::encode(Sha256::digest(body)),
        }
    }

    async fn fetch_from(
        download: &Download,
        right: &'static [u8],
    ) -> (Result<PathBuf, SetupError>, Vec<String>, tempfile::TempDir) {
        let dir = tempfile::tempdir().expect("dir");
        let asked = std::sync::Mutex::new(Vec::new());
        let fetch = |source: Download, dest: PathBuf| {
            asked.lock().expect("asked").push(source.url.clone());
            async move {
                match source.url.as_str() {
                    "good" => Ok(std::fs::write(&dest, right)?),
                    "wrong" => Ok(std::fs::write(&dest, b"other")?),
                    "cut" => {
                        std::fs::write(&dest, b"di")?;
                        Err(SetupError::Interrupted {
                            detail: "cut: reset".into(),
                        })
                    }
                    "full" => Err(io::Error::from(io::ErrorKind::StorageFull).into()),
                    "stopped" => {
                        std::fs::write(&dest, b"half")?;
                        Err(SetupError::Cancelled)
                    }
                    _ => Err(SetupError::NotPublished { tier: None }),
                }
            }
        };
        let result = fetch_checked(dir.path(), &fetch, download).await;
        (result, asked.into_inner().expect("asked"), dir)
    }

    #[tokio::test]
    async fn a_missing_or_different_file_moves_on_to_the_next_source() {
        let download = sourced(&["own", "wrong", "good", "never"], b"disk");
        let (result, asked, _dir) = fetch_from(&download, b"disk").await;
        let part = result.expect("fetched");
        assert_eq!(std::fs::read(part).expect("read"), b"disk");
        assert_eq!(asked, ["own", "wrong", "good"]);
    }

    #[tokio::test]
    async fn when_every_source_fails_a_mismatch_is_reported_over_a_404_and_nothing_is_kept() {
        let download = sourced(&["own", "wrong", "gone"], b"disk");
        let (result, asked, dir) = fetch_from(&download, b"disk").await;
        assert_eq!(
            result.expect_err("fails").to_string(),
            "disk does not match its pinned SHA-256, so it was deleted."
        );
        assert_eq!(asked, ["own", "wrong", "gone"]);
        assert!(!dir.path().join("disk.part").exists());
    }

    #[tokio::test]
    async fn a_download_the_user_stopped_tries_no_other_source_and_leaves_no_part() {
        let download = sourced(&["stopped", "good"], b"disk");
        let (result, asked, dir) = fetch_from(&download, b"disk").await;
        assert_eq!(result.expect_err("stops"), SetupError::Cancelled);
        assert_eq!(asked, ["stopped"]);
        assert!(!dir.path().join("disk.part").exists());
    }

    #[tokio::test]
    async fn a_file_no_source_has_is_not_published() {
        let download = sourced(&["own", "gone"], b"disk");
        let (result, _, _dir) = fetch_from(&download, b"disk").await;
        assert_eq!(
            result.expect_err("fails"),
            SetupError::NotPublished { tier: None }
        );
    }

    #[tokio::test]
    async fn a_source_that_failed_is_reported_over_ones_that_lack_the_file_and_leaves_no_part() {
        let download = sourced(&["own", "cut", "gone"], b"disk");
        let (result, asked, dir) = fetch_from(&download, b"disk").await;
        assert_eq!(
            result.expect_err("fails"),
            SetupError::Interrupted {
                detail: "cut: reset".into()
            }
        );
        assert_eq!(asked, ["own", "cut", "gone"], "the next sources are asked");
        assert!(!dir.path().join("disk.part").exists());
    }

    #[tokio::test]
    async fn a_full_disk_ends_the_download_at_once() {
        let download = sourced(&["full", "good"], b"disk");
        let (result, asked, _dir) = fetch_from(&download, b"disk").await;
        assert!(matches!(result, Err(SetupError::DiskFull { .. })));
        assert_eq!(asked, ["full"]);
    }

    /// The renderer words each reason from this fixture's JSON; settings tests on the TypeScript side read the same.
    #[test]
    fn each_reason_reaches_the_renderer_as_the_shared_fixture_says() {
        let reasons = [
            SetupError::NotPublished {
                tier: Some(SandboxTier::Standard),
            },
            SetupError::NotPublished { tier: None },
            SetupError::Offline {
                detail: "dns".into(),
            },
            SetupError::Interrupted {
                detail: "reset".into(),
            },
            SetupError::Server {
                status: 503,
                detail: "busy".into(),
            },
            SetupError::Mismatch {
                file: "disk".into(),
            },
            SetupError::DiskFull {
                needed: 6_000_000_000,
                free: 1_000_000_000,
            },
            SetupError::DiskFull { needed: 0, free: 0 },
            SetupError::from("zstd broke"),
        ];
        let raw = include_str!("../../../../../shared/fixtures/sandbox/setup-failures.json");
        let fixture: serde_json::Value = serde_json::from_str(raw).expect("parses");
        let cases = fixture["cases"].as_array().expect("cases");
        assert_eq!(cases.len(), reasons.len());
        for (case, reason) in cases.iter().zip(reasons) {
            assert_eq!(
                serde_json::to_value(reason).expect("json"),
                case["failure"],
                "{}",
                case["name"]
            );
        }
    }

    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn removal_deletes_only_the_setups_own_files() {
        let dir = tempfile::tempdir().expect("dir");
        let own = [
            "draggy-sandbox-standard-trixie-20261130-arm64.ext4",
            "draggy-sandbox-trixie-20261130-arm64.ext4.zst.part",
            "root.unpacking",
        ];
        for name in own
            .iter()
            .chain(&["install.lock", "notes.txt", "tier.json"])
        {
            std::fs::write(dir.path().join(name), "x").expect("writes");
        }
        let boot = dir.path().join("sandbox-vz-20261130T000000Z-1");
        std::fs::create_dir(&boot).expect("mkdir");
        std::fs::write(boot.join("Image"), vec![1u8; 1 << 20]).expect("writes");
        std::fs::create_dir(dir.path().join("run")).expect("mkdir");
        std::fs::write(dir.path().join("run/1-0.ext4"), vec![1u8; 4 << 20]).expect("writes");
        let stored = stored_bytes(dir.path());
        assert!((1 << 20..3 << 20).contains(&stored), "{stored}");
        remove_installed(dir.path()).expect("removes");
        let mut left: Vec<String> = std::fs::read_dir(dir.path())
            .expect("reads")
            .flatten()
            .map(|entry| entry.file_name().to_string_lossy().into_owned())
            .collect();
        left.sort();
        assert_eq!(left, ["install.lock", "notes.txt", "run", "tier.json"]);
        std::fs::remove_file(dir.path().join("install.lock")).expect("removes");
        std::fs::remove_file(dir.path().join("notes.txt")).expect("removes");
        assert_eq!(stored_bytes(dir.path()), 0, "the saved tier is not counted");
        remove_installed(dir.path()).expect("nothing left is fine");
        remove_installed(&dir.path().join("none")).expect("no folder is fine");
    }

    #[test]
    fn the_image_is_named_after_its_suite_and_snapshot_day() {
        let (name, suite) = image_name().expect("pinned");
        assert!(name.starts_with(&format!("{suite}-")), "{name}");
        assert!(
            Catalog::pinned(ImageKind::Disk)
                .download(SandboxTier::Minimal)
                .expect("pinned")
                .file
                .contains(&name),
            "{name}"
        );
    }

    #[test]
    fn the_boot_files_fall_back_to_the_release_the_vz_pin_names() {
        assert_eq!(boot_files().is_some(), std::env::consts::ARCH == "aarch64");
        let boot = vz_pin().expect("pinned");
        assert!(boot.release.starts_with("sandbox-vz-"), "{}", boot.release);
        for (download, file) in [
            (&boot.kernel, "Image"),
            (&boot.initramfs, "initramfs.cpio.gz"),
        ] {
            assert_eq!(
                download.fallbacks.last().expect("legacy release"),
                &format!("{BASE}/download/{}/{file}", boot.release)
            );
            assert_eq!(download.file, file);
            assert_eq!(download.sha256.len(), 64);
            assert!(download.size > 0);
        }
    }

    fn real_pin() -> ImagePin {
        serde_json::from_str(IMAGE_PIN).expect("pin")
    }

    fn made_up(tier: SandboxTier, size: u64) -> Download {
        Download {
            url: format!("https://example.invalid/{}.ext4.zst", tier.as_str()),
            fallbacks: Vec::new(),
            file: format!(
                "draggy-sandbox-{}-trixie-20261130-amd64.ext4.zst",
                tier.as_str()
            ),
            size,
            sha256: "b".repeat(64),
        }
    }

    #[test]
    fn minimal_keeps_the_files_published_before_tiers() {
        for kind in [ImageKind::Disk, ImageKind::Tarball] {
            let image = Catalog::pinned(kind)
                .download(SandboxTier::Minimal)
                .expect("pinned");
            assert!(
                image.file.starts_with("draggy-sandbox-trixie-"),
                "{}",
                image.file
            );
        }
        let pin = real_pin();
        let minimal = &pin.tiers.minimal;
        for (file, sha256) in [
            (
                &minimal.amd64.tarball,
                "e9b2fb11b4ce168cc51289fdbabe814cb6046a0e7ec86f95b17b1b4109683768",
            ),
            (
                &minimal.amd64.disk,
                "35b18453ec0510a4c6f8a4c6e0ad670a6fdf5b1e59d83c2ac9dfdc9e1f7a6407",
            ),
            (
                &minimal.arm64.tarball,
                "f96c063c082e1ffc04ffa32c057a85ab9bd0f0aa66c1914f82376860fab19383",
            ),
            (
                &minimal.arm64.disk,
                "3c26be4858e9b0abd04573ca94ae7f55a69a5eab9609b8261e350767f82505e6",
            ),
        ] {
            assert_eq!(file.sha256, sha256, "{}", file.file);
        }
    }

    #[test]
    fn each_tier_lists_its_packages_and_only_a_published_one_has_a_size() {
        for arch in ["amd64", "arm64"] {
            for kind in [ImageKind::Disk, ImageKind::Tarball] {
                let tiers = Catalog::from_pin(&real_pin(), Some(arch), kind).tiers();
                assert_eq!(
                    tiers.iter().map(|tier| tier.id).collect::<Vec<_>>(),
                    SandboxTier::ALL
                );
                for tier in &tiers {
                    assert_eq!(tier.download_bytes.is_some(), tier.pinned, "{:?}", tier.id);
                    assert!(
                        tier.packages.iter().any(|name| name == "git"),
                        "{:?}",
                        tier.id
                    );
                }
                assert!(tiers[0].pinned);
                let has =
                    |index: usize, name: &str| tiers[index].packages.iter().any(|p| p == name);
                assert!(!has(0, "ffmpeg") && has(1, "ffmpeg") && has(2, "ffmpeg"));
                assert!(has(1, "pandoc") && has(1, "python3-pandas"));
                assert!(!has(1, "libreoffice-writer-nogui") && has(2, "libreoffice-writer-nogui"));
                // Node comes from the pinned tarball in /usr/local, which would hide Debian's on PATH.
                for name in ["nodejs", "npm"] {
                    assert!(!has(1, name) && !has(2, name), "{name}");
                }
            }
        }
        let nowhere = Catalog::from_pin(&real_pin(), None, ImageKind::Disk);
        assert!(nowhere.tiers().iter().all(|tier| !tier.pinned));
        assert_eq!(nowhere.default_tier(), SandboxTier::Minimal);
    }

    #[test]
    fn standard_is_the_default_once_published_and_full_never_is() {
        let pin = real_pin();
        let catalog = Catalog::from_pin(&pin, Some("amd64"), ImageKind::Disk)
            .with(SandboxTier::Standard, None)
            .with(SandboxTier::Full, None);
        assert_eq!(catalog.default_tier(), SandboxTier::Minimal);
        let full = catalog
            .clone()
            .with(SandboxTier::Full, Some(made_up(SandboxTier::Full, 900)));
        assert_eq!(full.default_tier(), SandboxTier::Minimal);
        let standard = full.with(
            SandboxTier::Standard,
            Some(made_up(SandboxTier::Standard, 400)),
        );
        assert_eq!(standard.default_tier(), SandboxTier::Standard);
        assert_eq!(standard.tiers()[1].download_bytes, Some(400));
        let only_full = Catalog::from_pin(&pin, Some("amd64"), ImageKind::Disk)
            .with(SandboxTier::Minimal, None)
            .with(SandboxTier::Standard, None)
            .with(SandboxTier::Full, Some(made_up(SandboxTier::Full, 900)));
        assert_eq!(
            only_full.default_tier(),
            SandboxTier::Full,
            "the first published one"
        );
    }

    #[test]
    fn the_real_pin_publishes_every_tier_and_a_new_sandbox_gets_standard() {
        for arch in ["amd64", "arm64"] {
            for kind in [ImageKind::Disk, ImageKind::Tarball] {
                let catalog = Catalog::from_pin(&real_pin(), Some(arch), kind);
                assert!(catalog.tiers().iter().all(|tier| tier.pinned), "{arch}");
                assert_eq!(catalog.default_tier(), SandboxTier::Standard, "{arch}");
            }
        }
    }

    #[test]
    fn a_published_tier_has_its_own_files_and_the_same_fallbacks() {
        let mut pin = real_pin();
        pin.tiers.full.arm64.disk = Pinned {
            file: "draggy-sandbox-full-trixie-20261209-arm64.ext4.zst".into(),
            size: 400,
            sha256: "b".repeat(64),
        };
        let full = Catalog::from_pin(&pin, Some("arm64"), ImageKind::Disk)
            .download(SandboxTier::Full)
            .expect("pinned");
        assert_eq!(
            full.file,
            "draggy-sandbox-full-trixie-20261209-arm64.ext4.zst"
        );
        assert_eq!(
            full.fallbacks.last().expect("legacy release"),
            &format!(
                "{BASE}/download/sandbox-image-20261209T000000Z/{}",
                full.file
            )
        );
        // A tier named for one architecture only is not published for the other.
        assert!(
            Catalog::from_pin(&pin, Some("amd64"), ImageKind::Disk)
                .download(SandboxTier::Full)
                .is_none_or(|download| download.sha256 != "b".repeat(64))
        );
        // A file with no hash yet is not published.
        pin.tiers.full.arm64.disk.sha256.clear();
        assert!(
            Catalog::from_pin(&pin, Some("arm64"), ImageKind::Disk)
                .download(SandboxTier::Full)
                .is_none()
        );
    }

    #[test]
    fn a_minimal_disk_of_any_pin_is_found_and_other_tiers_are_not() {
        let dir = tempfile::tempdir().expect("dir");
        assert!(!has_minimal_disk(dir.path()));
        assert!(!has_minimal_disk(&dir.path().join("none")));
        for name in [
            "draggy-sandbox-standard-trixie-20261130-amd64.ext4",
            "draggy-sandbox-full-forky-20270601-arm64.ext4",
            "draggy-sandbox-trixie-20261130-amd64.ext4.zst",
            "root.unpacking",
            "tier.json",
        ] {
            std::fs::write(dir.path().join(name), "").expect("writes");
        }
        std::fs::create_dir(dir.path().join("draggy-sandbox-trixie-20250101-amd64.ext4"))
            .expect("mkdir");
        assert!(!has_minimal_disk(dir.path()));
        std::fs::write(
            dir.path().join("draggy-sandbox-forky-20270601-arm64.ext4"),
            "",
        )
        .expect("writes");
        assert!(
            has_minimal_disk(dir.path()),
            "an older or newer pin's Minimal"
        );
        assert!(names_minimal("trixie-20261130-amd64"));
        assert!(!names_minimal("standard-trixie-20261130-amd64"));
        assert!(!names_minimal(""));
    }

    #[test]
    fn a_tier_is_parsed_by_name_only() {
        assert_eq!(
            SandboxTier::parse(" Standard "),
            Some(SandboxTier::Standard)
        );
        assert_eq!(SandboxTier::parse("full"), Some(SandboxTier::Full));
        assert_eq!(SandboxTier::parse("office"), None);
        assert_eq!(
            serde_json::to_value(SandboxTier::Minimal).expect("json"),
            serde_json::json!("minimal")
        );
    }

    #[test]
    fn the_choice_is_saved_and_an_unpublished_tier_is_refused() {
        let dir = tempfile::tempdir().expect("dir");
        let catalog = Catalog::pinned(ImageKind::Disk)
            .with(
                SandboxTier::Standard,
                Some(made_up(SandboxTier::Standard, 400)),
            )
            .with(SandboxTier::Full, None);
        assert_eq!(catalog.saved(dir.path()), None);
        assert_eq!(catalog.chosen(dir.path(), |_| false), SandboxTier::Standard);
        catalog
            .save(dir.path(), SandboxTier::Minimal)
            .expect("saves");
        assert_eq!(catalog.chosen(dir.path(), |_| false), SandboxTier::Minimal);
        assert!(!dir.path().join("tier.json.part").exists());

        let refused = catalog
            .save(dir.path(), SandboxTier::Full)
            .expect_err("refused")
            .to_string();
        assert!(
            refused.contains("full sandbox is not published yet"),
            "{refused}"
        );
        assert_eq!(
            catalog.saved(dir.path()),
            Some(SandboxTier::Minimal),
            "the choice stays"
        );

        // Saved by a build that published Full: this one has no image for it, so the default boots instead.
        std::fs::write(dir.path().join("tier.json"), r#"{"tier":"full"}"#).expect("writes");
        assert_eq!(catalog.saved(dir.path()), None);
        assert_eq!(catalog.chosen(dir.path(), |_| false), SandboxTier::Standard);
        std::fs::write(dir.path().join("tier.json"), "not json").expect("writes");
        assert_eq!(catalog.saved(dir.path()), None);
    }

    #[test]
    fn an_image_from_before_tiers_stays_minimal_only_when_nothing_was_saved() {
        let dir = tempfile::tempdir().expect("dir");
        let catalog = Catalog::pinned(ImageKind::Disk).with(
            SandboxTier::Standard,
            Some(made_up(SandboxTier::Standard, 400)),
        );
        let chosen = catalog.chosen(dir.path(), |minimal| {
            minimal.file.starts_with("draggy-sandbox-trixie-")
        });
        assert_eq!(chosen, SandboxTier::Minimal);
        catalog
            .save(dir.path(), SandboxTier::Standard)
            .expect("saves");
        assert_eq!(
            catalog.chosen(dir.path(), |_| panic!(
                "a saved choice is not second-guessed"
            )),
            SandboxTier::Standard
        );
        // With only Minimal published there is nothing to keep it from, so nothing is looked at.
        let fresh = tempfile::tempdir().expect("dir");
        let only_minimal = catalog
            .with(SandboxTier::Standard, None)
            .with(SandboxTier::Full, None);
        assert_eq!(
            only_minimal.chosen(fresh.path(), |_| panic!("not asked")),
            SandboxTier::Minimal
        );
    }
}
