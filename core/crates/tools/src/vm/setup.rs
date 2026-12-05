//! What every OS's setup shares: the pinned image, the checked download, and why no VM can start.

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

/// The release job sets the version to `3.0.N` before it builds, so N names this build's `b-N` release.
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
    /// Tried in order when `url` fails or sends other bytes.
    pub fallbacks: Vec<String>,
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
    let old = format!("sandbox-image-{}", pin.snapshot);
    Some(release_file(file.file, file.size, file.sha256, &old))
}

/// Where a sandbox file is fetched from, in order: this build's own release, the newest build release, then
/// `old`, the release that held it before build releases did. Drop `old` once those releases are deleted.
fn sources(version: &str, file: &str, old: &str) -> Vec<String> {
    let own = version
        .rsplit_once('.')
        .and_then(|(_, n)| n.parse::<u64>().ok())
        .filter(|&n| n > 0)
        .map(|n| format!("{RELEASES}/download/b-{n}/{file}"));
    own.into_iter()
        .chain([
            format!("{RELEASES}/latest/download/{file}"),
            format!("{RELEASES}/download/{old}/{file}"),
        ])
        .collect()
}

fn release_file(file: String, size: u64, sha256: String, old: &str) -> Download {
    let version = serde_json::from_str::<Package>(PACKAGE)
        .map(|package| package.version)
        .unwrap_or_default();
    let mut urls = sources(&version, &file, old).into_iter();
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

/// Fetches `download` into `dir` with `fetch` from its `url`, then each fallback, until one gives the pinned SHA-256.
/// A file that does not match is deleted. Returns the checked file, or the first source's error.
pub async fn fetch_checked<F, Fut>(
    dir: &Path,
    fetch: &F,
    download: &Download,
) -> Result<PathBuf, String>
where
    F: Fn(Download, PathBuf) -> Fut,
    Fut: Future<Output = Result<(), String>>,
{
    let mut first = None;
    for url in std::iter::once(&download.url).chain(&download.fallbacks) {
        let source = Download {
            url: url.clone(),
            fallbacks: Vec::new(),
            ..download.clone()
        };
        match fetch_one(dir, fetch, &source).await {
            Ok(part) => return Ok(part),
            Err(error) => {
                tracing::warn!(target: "tools.vm", %url, %error, "sandbox download failed");
                first.get_or_insert(error);
            }
        }
    }
    Err(first.unwrap_or_default())
}

async fn fetch_one<F, Fut>(dir: &Path, fetch: &F, download: &Download) -> Result<PathBuf, String>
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
            let image = pinned(kind).expect("pinned");
            assert!(image.file.ends_with(end), "{}", image.file);
            assert!(!image.file.ends_with(".ext4.zst") || kind == ImageKind::Disk);
            let mut urls = vec![image.url];
            urls.extend(image.fallbacks);
            let old = format!("sandbox-image-{snapshot}");
            assert_eq!(urls, sources(&version, &image.file, &old));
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
    fn a_build_without_a_number_starts_at_the_newest_build() {
        for version in ["3.0.0", "dev", ""] {
            assert_eq!(
                sources(version, "Image", "sandbox-vz-1"),
                [
                    format!("{BASE}/latest/download/Image"),
                    format!("{BASE}/download/sandbox-vz-1/Image"),
                ],
                "{version}"
            );
        }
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

    /// Serves `right` from `good`, other bytes from `wrong`, and fails every other URL; records the order asked.
    async fn fetch_from(
        download: &Download,
        right: &'static [u8],
    ) -> (Result<PathBuf, String>, Vec<String>, tempfile::TempDir) {
        let dir = tempfile::tempdir().expect("dir");
        let asked = std::sync::Mutex::new(Vec::new());
        let fetch = |source: Download, dest: PathBuf| {
            asked.lock().expect("asked").push(source.url.clone());
            async move {
                match source.url.as_str() {
                    "good" => std::fs::write(&dest, right).map_err(|error| error.to_string()),
                    "wrong" => std::fs::write(&dest, b"other").map_err(|error| error.to_string()),
                    url => Err(format!("{url}: 404 Not Found")),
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
    async fn when_every_source_fails_the_first_error_is_reported_and_nothing_is_kept() {
        let download = sourced(&["own", "wrong"], b"disk");
        let (result, asked, dir) = fetch_from(&download, b"disk").await;
        assert_eq!(result.expect_err("fails"), "own: 404 Not Found");
        assert_eq!(asked, ["own", "wrong"]);
        assert!(!dir.path().join("disk.part").exists());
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
    fn the_boot_files_fall_back_to_the_release_the_vz_pin_names() {
        assert_eq!(boot_files().is_some(), std::env::consts::ARCH == "aarch64");
        let boot = vz_pin().expect("pinned");
        assert!(boot.release.starts_with("sandbox-vz-"), "{}", boot.release);
        for (download, file) in [
            (&boot.kernel, "Image"),
            (&boot.initramfs, "initramfs.cpio.gz"),
        ] {
            assert_eq!(
                download.fallbacks.last().expect("old release"),
                &format!("{BASE}/download/{}/{file}", boot.release)
            );
            assert_eq!(download.file, file);
            assert_eq!(download.sha256.len(), 64);
            assert!(download.size > 0);
        }
    }
}
