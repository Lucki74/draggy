//! What every OS's setup shares: the pinned image, the checked download, and why no VM can start.

use std::future::Future;
use std::io::{self, Read};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

const IMAGE_PIN: &str = include_str!("../../../../../app/scripts/sandbox-image-pin.json");
#[cfg(any(target_os = "macos", test))]
const VZ_PIN: &str = include_str!("../../../../../app/scripts/sandbox-vz-pin.json");
const RELEASES: &str = "https://github.com/Lucki74/draggy/releases/download";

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

#[derive(Deserialize)]
struct ImagePin {
    snapshot: String,
    suite: String,
    amd64: ImageBuild,
    arm64: ImageBuild,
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
    pub file: String,
    pub size: u64,
    pub sha256: String,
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

/// The pinned image file of `kind` for this machine's architecture, unless none is pinned for it.
pub fn pinned(kind: ImageKind) -> Option<Download> {
    let arch = arch()?;
    let pin: ImagePin = serde_json::from_str(IMAGE_PIN).ok()?;
    let build = if arch == "amd64" {
        pin.amd64
    } else {
        pin.arm64
    };
    let file = match kind {
        ImageKind::Tarball => build.tarball,
        ImageKind::Disk => build.disk,
    };
    if file.file.is_empty() {
        return None;
    }
    Some(Download {
        url: format!("{RELEASES}/sandbox-image-{}/{}", pin.snapshot, file.file),
        file: file.file,
        size: file.size,
        sha256: file.sha256,
    })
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
    let download = |file: &str, hashed: Hashed| Download {
        url: format!("{RELEASES}/{}/{file}", pin.release),
        file: file.to_owned(),
        size: hashed.size,
        sha256: hashed.sha256,
    };
    Some(BootFiles {
        kernel: download("Image", pin.arm64.kernel),
        initramfs: download("initramfs.cpio.gz", pin.arm64.initramfs),
        release: pin.release,
    })
}

/// Fetches `download` into `dir` with `fetch` and checks its SHA-256 against the pin. A file that does not match is
/// deleted. Returns the checked file.
pub async fn fetch_checked<F, Fut>(
    dir: &Path,
    fetch: &F,
    download: &Download,
) -> Result<PathBuf, String>
where
    F: Fn(Download, PathBuf) -> Fut,
    Fut: Future<Output = Result<(), String>>,
{
    let part = dir.join(format!("{}.part", download.file));
    let _ = std::fs::remove_file(&part);
    fetch(download.clone(), part.clone()).await?;
    let path = part.clone();
    let hash = tokio::task::spawn_blocking(move || sha256_file(&path))
        .await
        .map_err(|error| error.to_string())?
        .map_err(|error| error.to_string())?;
    if hash != download.sha256 {
        let _ = std::fs::remove_file(&part);
        tracing::warn!(target: "tools.vm", file = %download.file, "download does not match its pin");
        return Err(format!(
            "{} does not match its pinned SHA-256, so it was deleted.",
            download.file
        ));
    }
    Ok(part)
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

    #[test]
    fn both_files_come_from_the_pinned_releases() {
        for (kind, end) in [
            (ImageKind::Disk, ".ext4.zst"),
            (ImageKind::Tarball, ".tar.zst"),
        ] {
            let image = pinned(kind).expect("pinned");
            assert!(
                image.url.starts_with(
                    "https://github.com/Lucki74/draggy/releases/download/sandbox-image-"
                ),
                "{}",
                image.url
            );
            assert!(image.url.ends_with(end), "{}", image.url);
            assert!(!image.file.ends_with(".ext4.zst") || kind == ImageKind::Disk);
            assert_eq!(image.sha256.len(), 64);
        }
    }

    #[test]
    fn the_image_is_named_after_its_suite_and_snapshot_day() {
        let (name, suite) = image_name().expect("pinned");
        assert!(name.starts_with(&format!("{suite}-")), "{name}");
        assert!(
            pinned(ImageKind::Disk)
                .expect("pinned")
                .file
                .contains(&name),
            "{name}"
        );
    }

    #[test]
    fn the_boot_files_come_from_the_release_the_vz_pin_names() {
        assert_eq!(boot_files().is_some(), std::env::consts::ARCH == "aarch64");
        let boot = vz_pin().expect("pinned");
        assert!(boot.release.starts_with("sandbox-vz-"), "{}", boot.release);
        for (download, file) in [
            (&boot.kernel, "Image"),
            (&boot.initramfs, "initramfs.cpio.gz"),
        ] {
            assert_eq!(
                download.url,
                format!(
                    "https://github.com/Lucki74/draggy/releases/download/{}/{file}",
                    boot.release
                )
            );
            assert_eq!(download.file, file);
            assert_eq!(download.sha256.len(), 64);
            assert!(download.size > 0);
        }
    }
}
