//! What a Linux VM needs on disk, how it gets there, and why one cannot start. libkrun and the guest image are
//! downloaded only when the user agrees, each checked against the SHA-256 pinned in app/scripts.

use std::future::Future;
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use super::krun::{KrunConfig, KrunSandbox, SYSTEM_PASST};
use super::pool::{IDLE_STOP, Pool};
use super::{ExecOutput, ExecRequest, Sandbox, SandboxError, VmConfig};
use crate::spawn::{self, CancelToken, CaptureLimits};

const IMAGE_PIN: &str = include_str!("../../../../../app/scripts/sandbox-image-pin.json");
const KRUN_PIN: &str = include_str!("../../../../../app/scripts/sandbox-krun-pin.json");
const RELEASES: &str = "https://github.com/Lucki74/draggy/releases/download";
/// The root disk's size. The file is sparse, so only what the guest writes takes space.
const ROOT_SIZE: &str = "4G";
/// mke2fs reads the image tarball itself from 1.47.1; distributions keep it in sbin, often off a user's PATH.
const MKE2FS: [&str; 3] = ["/usr/sbin/mke2fs", "/sbin/mke2fs", "mke2fs"];

static NEXT_ROOT: AtomicU32 = AtomicU32::new(0);

#[derive(Deserialize)]
struct Pinned {
    file: String,
    size: u64,
    sha256: String,
}

#[derive(Deserialize)]
struct Version {
    version: String,
}

#[derive(Deserialize)]
struct ImagePin {
    snapshot: String,
    amd64: Pinned,
    arm64: Pinned,
}

#[derive(Deserialize)]
struct KrunPin {
    libkrun: Version,
    libkrunfw: Version,
    amd64: Pinned,
    arm64: Pinned,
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
    /// Neither x86_64 nor arm64.
    Arch,
    /// No /dev/kvm: virtualization is off or the machine is itself a VM without nesting.
    NoKvm,
    /// /dev/kvm exists but this user may not open it.
    KvmDenied,
    /// The draggy-sandbox launcher is not installed next to the program.
    NoLauncher,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "state", rename_all = "camelCase")]
pub enum Status {
    Ready,
    /// Setup needs a download the user has to agree to first.
    Missing {
        image: bool,
        libkrun: bool,
        bytes: u64,
    },
    Unavailable {
        reason: Unavailable,
    },
}

/// The sandbox's folder under the app data: libkrun, the root disk, and each running VM's copy of it.
#[derive(Clone, Debug)]
pub struct Setup {
    dir: PathBuf,
    launcher: Option<PathBuf>,
    kvm: PathBuf,
}

impl Setup {
    pub fn new(dir: PathBuf, launcher: Option<PathBuf>) -> Self {
        Self {
            dir,
            launcher,
            kvm: PathBuf::from("/dev/kvm"),
        }
    }

    /// For tests: another device stands in for /dev/kvm.
    pub fn with_kvm(mut self, kvm: PathBuf) -> Self {
        self.kvm = kvm;
        self
    }

    fn arch() -> Option<&'static str> {
        match std::env::consts::ARCH {
            "x86_64" => Some("amd64"),
            "aarch64" => Some("arm64"),
            _ => None,
        }
    }

    /// libkrun's tarball, then the image's, for this machine's architecture.
    pub fn downloads(&self) -> Option<(Download, Download)> {
        let arch = Self::arch()?;
        let krun: KrunPin = serde_json::from_str(KRUN_PIN).ok()?;
        let image: ImagePin = serde_json::from_str(IMAGE_PIN).ok()?;
        let krun_tag = format!(
            "sandbox-krun-{}-{}",
            krun.libkrun.version, krun.libkrunfw.version
        );
        let image_tag = format!("sandbox-image-{}", image.snapshot);
        let pick = |pin: KrunPin| {
            if arch == "amd64" {
                pin.amd64
            } else {
                pin.arm64
            }
        };
        let pick_image = |pin: ImagePin| {
            if arch == "amd64" {
                pin.amd64
            } else {
                pin.arm64
            }
        };
        let download = |tag: &str, pinned: Pinned| Download {
            url: format!("{RELEASES}/{tag}/{}", pinned.file),
            file: pinned.file,
            size: pinned.size,
            sha256: pinned.sha256,
        };
        Some((
            download(&krun_tag, pick(krun)),
            download(&image_tag, pick_image(image)),
        ))
    }

    /// Named after the pinned file, so a new pin is a new download.
    fn lib_dir(&self, krun: &Download) -> PathBuf {
        self.dir.join(krun.file.trim_end_matches(".tar.zst"))
    }

    fn root_image(&self, image: &Download) -> PathBuf {
        self.dir
            .join(format!("{}.ext4", image.file.trim_end_matches(".tar.zst")))
    }

    fn runs(&self) -> PathBuf {
        self.dir.join("run")
    }

    pub fn status(&self) -> Status {
        let Some((krun, image)) = self.downloads() else {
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
        let libkrun = !self.lib_dir(&krun).join("libkrun.so.1").is_file();
        let image_missing = !self.root_image(&image).is_file();
        if !libkrun && !image_missing {
            return Status::Ready;
        }
        let bytes = [(libkrun, krun.size), (image_missing, image.size)]
            .iter()
            .filter(|(missing, _)| *missing)
            .map(|(_, size)| size)
            .sum();
        Status::Missing {
            image: image_missing,
            libkrun,
            bytes,
        }
    }

    /// Whether network on can work: it needs the system passt, which carries the AppArmor profile it runs under.
    pub fn network_available() -> bool {
        Path::new(SYSTEM_PASST).is_file()
    }

    /// Fetches whatever is missing with `fetch`, checks each file's SHA-256 against its pin, then unpacks libkrun and
    /// turns the image into the root disk. Run it only after the user agreed to the download.
    pub async fn install<F, Fut>(&self, fetch: F) -> Result<(), String>
    where
        F: Fn(Download, PathBuf) -> Fut,
        Fut: Future<Output = Result<(), String>>,
    {
        let (krun, image) = self
            .downloads()
            .ok_or("The sandbox does not run on this processor.")?;
        std::fs::create_dir_all(&self.dir).map_err(|error| error.to_string())?;
        let lib_dir = self.lib_dir(&krun);
        if !lib_dir.join("libkrun.so.1").is_file() {
            let part = self.fetch_checked(&fetch, &krun).await?;
            let unpacking = self.dir.join("krun.unpacking");
            let _ = std::fs::remove_dir_all(&unpacking);
            std::fs::create_dir_all(&unpacking).map_err(|error| error.to_string())?;
            let result = run_tool(
                Path::new("tar"),
                &[
                    "--zstd".as_ref(),
                    "-xf".as_ref(),
                    part.as_os_str(),
                    "-C".as_ref(),
                    unpacking.as_os_str(),
                ],
            )
            .await
            .map_err(|error| format!("libkrun could not be unpacked: {error}"));
            let _ = std::fs::remove_file(&part);
            result?;
            let _ = std::fs::remove_dir_all(&lib_dir);
            std::fs::rename(&unpacking, &lib_dir).map_err(|error| error.to_string())?;
        }
        let root = self.root_image(&image);
        if !root.is_file() {
            let part = self.fetch_checked(&fetch, &image).await?;
            let building = self.dir.join("root.building");
            let _ = std::fs::remove_file(&building);
            let mut failure = String::new();
            for mke2fs in MKE2FS {
                let args: [&std::ffi::OsStr; 7] = [
                    "-q".as_ref(),
                    "-t".as_ref(),
                    "ext4".as_ref(),
                    "-d".as_ref(),
                    part.as_os_str(),
                    building.as_os_str(),
                    ROOT_SIZE.as_ref(),
                ];
                match run_tool(Path::new(mke2fs), &args).await {
                    Ok(()) => {
                        failure.clear();
                        break;
                    }
                    Err(error) => failure = error,
                }
            }
            let _ = std::fs::remove_file(&part);
            if !failure.is_empty() {
                let _ = std::fs::remove_file(&building);
                return Err(format!(
                    "The root disk could not be built. It needs mke2fs from e2fsprogs 1.47.1 or later. {failure}"
                ));
            }
            std::fs::rename(&building, &root).map_err(|error| error.to_string())?;
        }
        tracing::info!(target: "tools.vm", "sandbox installed");
        Ok(())
    }

    async fn fetch_checked<F, Fut>(&self, fetch: &F, download: &Download) -> Result<PathBuf, String>
    where
        F: Fn(Download, PathBuf) -> Fut,
        Fut: Future<Output = Result<(), String>>,
    {
        let part = self.dir.join(format!("{}.part", download.file));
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
        let (krun, image) = self.downloads().unzip();
        LinuxConfig {
            krun: KrunConfig {
                vm,
                launcher: self.launcher.clone().unwrap_or_default(),
                lib_dir: krun.map(|krun| self.lib_dir(&krun)).unwrap_or_default(),
                root_disk: image
                    .map(|image| self.root_image(&image))
                    .unwrap_or_default(),
                root_read_only: false,
                passt: None,
            },
            runs: self.runs(),
        }
    }

    /// A pool whose VMs boot from this setup and stop after five idle minutes.
    pub fn pool(self: Arc<Self>) -> Arc<Pool<LinuxVm>> {
        Pool::new(IDLE_STOP, move |vm| self.config(vm))
    }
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

#[derive(Clone, Debug)]
pub struct LinuxConfig {
    pub krun: KrunConfig,
    /// Where each VM's own copy of the root disk goes; next to the image, so a reflink copy is possible.
    pub runs: PathBuf,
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

    fn setup(dir: &Path, launcher: bool) -> Setup {
        let launcher_path = dir.join("draggy-sandbox");
        if launcher {
            std::fs::write(&launcher_path, "").expect("writes");
        }
        // /dev/null opens read-write for anyone, so it stands in for a usable /dev/kvm.
        Setup::new(dir.join("vm"), Some(launcher_path)).with_kvm(PathBuf::from("/dev/null"))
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
        let (krun, image) = setup(dir.path(), true).downloads().expect("pinned");
        assert_eq!(
            setup(dir.path(), true).status(),
            Status::Missing {
                image: true,
                libkrun: true,
                bytes: krun.size + image.size
            }
        );
    }

    #[test]
    fn downloads_come_from_the_pinned_releases() {
        let dir = tempfile::tempdir().expect("temp dir");
        let (krun, image) = setup(dir.path(), true).downloads().expect("pinned");
        assert!(
            krun.url
                .starts_with("https://github.com/Lucki74/draggy/releases/download/sandbox-krun-"),
            "{}",
            krun.url
        );
        assert!(image.url.ends_with(&image.file));
        assert_eq!(image.sha256.len(), 64);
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
        assert_eq!(fetched.len(), 1, "stops at the first bad file");
        assert!(!fetched[0].exists(), "the bad file is deleted");
        assert!(matches!(setup.status(), Status::Missing { .. }));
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
