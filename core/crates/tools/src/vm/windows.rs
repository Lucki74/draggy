//! What the Windows sandbox needs and how it gets there. WSL is installed once, as administrator, only when the user
//! asks; the pinned image is then downloaded and imported as the user, into the WSL session the user's processes see.

use std::future::Future;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use super::VmConfig;
use super::git_guard::Guarded;
use super::pool::{IDLE_STOP, Pool};
use super::setup::{Catalog, ImageKind, fetch_checked, names_minimal, remove_partials};
pub use super::setup::{Download, SandboxTier, SetupError, Status, TierInfo, Unavailable};
use super::wslc::{self, WslcConfig, WslcSandbox};
use crate::spawn;

pub type WindowsPool = Pool<Guarded<WslcSandbox>>;

/// How long the checks wait for a Windows program.
const PROBE: Duration = Duration::from_secs(90);
/// How long a failed check stands. WSL's VM that failed to boot or answer came back within tens of seconds when tested.
const RECHECK: Duration = Duration::from_secs(if cfg!(test) { 4 } else { 30 });
/// The import of the 153 MB tarball took 100 s on a test machine.
const IMPORT: Duration = Duration::from_secs(30 * 60);
/// Windows keeps this key while an enabled feature, such as Virtual Machine Platform, waits for a restart.
const REBOOT_PENDING: &str =
    r"HKLM\SOFTWARE\Microsoft\Windows\CurrentVersion\Component Based Servicing\RebootPending";
/// Written when the user asked for the whole setup, so the import continues on its own after the restart.
const REQUESTED: &str = "setup-requested";
/// Written when the user removed the sandbox or stopped its download. The installer's `nsis/hooks.nsi` then leaves no
/// REQUESTED, so an update does not download it again.
const TURNED_DOWN: &str = "setup-declined";
/// Windows' code for a UAC prompt the user declined (ERROR_CANCELLED), which the install script exits with.
pub const DECLINED: i32 = 1223;
/// What `wsl.exe` runs with as administrator, here and in the installer's `nsis/hooks.nsi`; a test compares the two.
pub const INSTALL_ARGS: &str = "--install --no-distribution";
/// The same for a WSL too old for containers.
pub const UPDATE_ARGS: &str = "--update";
/// What WSL says when it cannot start its VM. The second came, measured, with Virtual Machine Platform off.
const NO_VIRTUALIZATION: [&str; 3] = [
    "HCS_E_HYPERV_NOT_INSTALLED",
    "HCS_E_SERVICE_NOT_AVAILABLE",
    "0x80370102",
];

#[derive(Debug)]
pub struct Setup {
    /// The download folder and the setup's marker, under the app data.
    dir: PathBuf,
    /// %ProgramFiles%\WSL, where WSL 3 puts `wsl.exe` and `wslc.exe`.
    wsl: PathBuf,
    /// System32, for the inbox `wsl.exe` that installs WSL and the tools the checks run.
    system: PathBuf,
    /// Each tier's pinned tarball, or for tests other files.
    images: Catalog,
    status: Mutex<Option<(Status, Instant)>>,
    /// The user looked at the sandbox or wants it, so WSL is asked even when nothing was set up from here.
    asked: AtomicBool,
    /// One check at a time, so a command sent during the first check waits for it instead of booting WSL twice.
    checking: tokio::sync::Mutex<()>,
    /// Held by an install: a second one, as after a page reload, waits and then finds the image imported.
    installing: tokio::sync::Mutex<()>,
    /// Draggy's documentation that ships with the app, if found.
    docs: Option<PathBuf>,
    /// How long one wslc call may take, except the import.
    answer_timeout: Duration,
    /// How long a failed check stands.
    recheck_pause: Duration,
}

impl Setup {
    pub fn new(dir: PathBuf) -> Self {
        Self::with_dirs(dir, wslc::wsl_dir(), system_dir())
    }

    /// For tests: WSL and System32 stand in from other folders.
    pub fn with_dirs(dir: PathBuf, wsl: PathBuf, system: PathBuf) -> Self {
        Self {
            dir,
            wsl,
            system,
            images: Catalog::pinned(ImageKind::Tarball),
            status: Mutex::new(None),
            asked: AtomicBool::new(false),
            checking: tokio::sync::Mutex::new(()),
            installing: tokio::sync::Mutex::new(()),
            docs: None,
            answer_timeout: wslc::ANSWER,
            recheck_pause: RECHECK,
        }
    }

    /// For tests whose WSL hangs: other waits than ANSWER and RECHECK.
    #[cfg(all(test, unix))]
    fn with_waits(mut self, answer_timeout: Duration, recheck_pause: Duration) -> Self {
        self.answer_timeout = answer_timeout;
        self.recheck_pause = recheck_pause;
        self
    }

    /// Draggy's documentation, which each VM mounts read-only at `GUEST_DOCS` when the folder is there.
    pub fn with_docs(mut self, docs: Option<PathBuf>) -> Self {
        self.docs = docs;
        self
    }

    fn wslc(&self) -> PathBuf {
        self.wsl.join("wslc.exe")
    }

    /// Every call here is safe to repeat: a check, a removal, or an import that only replaces the image's tag.
    async fn wslc_call(&self, args: &[&str], limit: Duration) -> Result<Ran, String> {
        wslc::call(&self.wslc(), args, limit).await.map(Ran::from)
    }

    fn powershell(&self) -> PathBuf {
        self.system
            .join("WindowsPowerShell")
            .join("v1.0")
            .join("powershell.exe")
    }

    fn requested(&self) -> PathBuf {
        self.dir.join(REQUESTED)
    }

    /// The image tarball of the chosen tier for this machine's architecture, unless none is pinned for it.
    pub fn download(&self) -> Option<Download> {
        self.images.download(self.tier())
    }

    /// For tests: a file of their own stands in for the pinned tarball, the only tier published.
    #[cfg(test)]
    pub fn with_download(mut self, download: Download) -> Self {
        self.images = Catalog::only(download);
        self
    }

    /// For tests: other tiers than the pin's, which only the fake WSL of Unix test runs uses.
    #[cfg(all(test, unix))]
    fn with_images(mut self, images: Catalog) -> Self {
        self.images = images;
        self
    }

    /// The image's name in WSL, from the pinned file, so a new pin or tier is a new import.
    pub fn image(&self) -> Option<String> {
        image_of(&self.download()?)
    }

    /// The tier set up and booted: the saved one, else the default. `check` keeps an image from before tiers as
    /// Minimal, since only WSL knows it is there.
    pub fn tier(&self) -> SandboxTier {
        self.images.chosen(&self.dir, |_| false)
    }

    /// Every tier with its packages and download size, read from the pin.
    pub fn tiers(&self) -> Vec<TierInfo> {
        self.images.tiers()
    }

    /// Makes `tier` the one to set up and boot, without downloading anything. An unpublished tier is refused.
    pub fn set_tier(&self, tier: SandboxTier) -> Result<(), SetupError> {
        self.images.save(&self.dir, tier)?;
        self.forget();
        Ok(())
    }

    /// Imports `tier`, and only then saves it, so a ready sandbox keeps running its tier until the new image is in
    /// WSL, and still does when the download fails. Run it only after the user agreed to the download.
    pub async fn install_tier<F, Fut>(&self, tier: SandboxTier, fetch: F) -> Result<(), SetupError>
    where
        F: Fn(Download, PathBuf) -> Fut,
        Fut: Future<Output = Result<(), SetupError>>,
    {
        self.images.check(tier)?;
        self.install_as(Some(tier), fetch).await
    }

    /// What is set up, checked once per process, or again once a failure is RECHECK old; `forget` makes the next
    /// call check again.
    pub async fn status(&self) -> Status {
        let _one_at_a_time = self.checking.lock().await;
        if let Some(status) = self.cached() {
            return status;
        }
        let status = self.check().await;
        if let Ok(mut cached) = self.status.lock() {
            *cached = Some((status.clone(), Instant::now()));
        }
        status
    }

    /// For a command: the last answer, a failure even once it is RECHECK old, so WSL that hangs refuses the command
    /// at once instead of holding it and its Stop for a whole check. Checks only when nothing is known yet.
    pub async fn last(&self) -> Status {
        let known = self.status.lock().ok().and_then(|cached| cached.clone());
        match known {
            Some((status, _)) => status,
            None => self.status().await,
        }
    }

    fn cached(&self) -> Option<Status> {
        match self.status.lock().ok()?.clone()? {
            (Status::Failed { .. }, at) if at.elapsed() >= self.recheck_pause => None,
            (status, _) => Some(status),
        }
    }

    pub fn forget(&self) {
        if let Ok(mut cached) = self.status.lock() {
            *cached = None;
        }
    }

    /// Whether a setup ever began here. Only a setup, a chosen tier or the installer's WSL step makes the folder.
    fn begun(&self) -> bool {
        self.dir.is_dir()
    }

    /// Lets the checks ask WSL, whose answer boots its VM, although no setup began here.
    pub fn ask(&self) {
        if !self.asked.swap(true, Ordering::SeqCst) && !self.begun() {
            self.forget();
        }
    }

    /// Whether the user asked for the setup and only the import is left, as after the restart WSL needs.
    pub fn resume_pending(&self) -> bool {
        self.requested().is_file()
    }

    async fn check(&self) -> Status {
        let (Some(download), Some(image)) = (self.download(), self.image()) else {
            return Status::Unavailable {
                reason: Unavailable::Arch,
            };
        };
        if !self.wslc().is_file() {
            let reason = if self.wsl.join("wsl.exe").is_file() {
                Unavailable::WslOld
            } else {
                Unavailable::NoWsl
            };
            return Status::NeedsWsl {
                reason,
                bytes: download.size,
            };
        }
        let begun = self.begun();
        // Any question boots WSL's VM, so someone who never set the sandbox up is not made to wait for one.
        if !begun && !self.asked.load(Ordering::SeqCst) {
            return Status::Missing {
                bytes: download.size,
            };
        }
        let answer = self
            .wslc_call(&["image", "inspect", &image], self.answer_timeout)
            .await;
        match answer {
            Ok(output) if output.success => {
                // An image from an earlier data folder: noted, so the next start knows of it without this question.
                if !begun && let Err(error) = self.images.save(&self.dir, self.tier()) {
                    tracing::debug!(target: "tools.vm", %error, "tier not saved");
                }
                Status::Ready
            }
            // The list would only wait for the same boot again.
            Ok(output) if wslc::boot_failed(&output.text) => self.failed(output.text).await,
            // WSL words "not found" in the user's language, so a list that works and lacks the image decides.
            Ok(output) => match self.has_image(&image).await {
                Some(false) => self.missing(download.size).await,
                _ => self.failed(output.text).await,
            },
            Err(error) => self.failed(error).await,
        }
    }

    /// Missing, unless no tier was ever saved and WSL has a Minimal image of any pin, as from before tiers: that
    /// sandbox stays Minimal, ready when the image is this pin's.
    async fn missing(&self, bytes: u64) -> Status {
        if self.images.saved(&self.dir).is_none()
            && self.tier() != SandboxTier::Minimal
            && let Some(minimal) = self.images.download(SandboxTier::Minimal)
            && let Some(image) = image_of(&minimal)
            && let Some(names) = self.images_listed().await
            && names.iter().any(|name| {
                name.strip_prefix("draggy-sandbox:")
                    .is_some_and(names_minimal)
            })
            && self.images.save(&self.dir, SandboxTier::Minimal).is_ok()
        {
            return if names.contains(&image) {
                Status::Ready
            } else {
                Status::Missing {
                    bytes: minimal.size,
                }
            };
        }
        Status::Missing { bytes }
    }

    /// Whether WSL lists `image`, or None when its list cannot be read.
    async fn has_image(&self, image: &str) -> Option<bool> {
        Some(self.images_listed().await?.iter().any(|name| name == image))
    }

    /// Every image WSL lists, as `repository:tag`, or None when its list cannot be read.
    async fn images_listed(&self) -> Option<Vec<String>> {
        let args = ["image", "list", "--format", "json"];
        let output = self.wslc_call(&args, self.answer_timeout).await.ok()?;
        if !output.success {
            return None;
        }
        let mut names = Vec::new();
        for line in output.stdout.lines().filter(|line| !line.trim().is_empty()) {
            let row: serde_json::Value = serde_json::from_str(line).ok()?;
            names.push(format!(
                "{}:{}",
                row["Repository"].as_str()?,
                row["Tag"].as_str()?
            ));
        }
        Some(names)
    }

    /// Why WSL answered with an error: a restart it still waits for, no virtualization, or its own words.
    async fn failed(&self, error: String) -> Status {
        let reason = if self.restart_pending().await {
            Some(Unavailable::RestartPending)
        } else if NO_VIRTUALIZATION.iter().any(|mark| error.contains(mark)) {
            Some(Unavailable::NoVirtualization)
        } else {
            None
        };
        match reason {
            Some(reason) => Status::Unavailable { reason },
            None => Status::Failed { error },
        }
    }

    async fn restart_pending(&self) -> bool {
        let reg = self.system.join("reg.exe");
        run(&reg, &["query", REBOOT_PENDING], PROBE)
            .await
            .is_ok_and(|output| output.success)
    }

    /// Installs WSL, or updates one too old for containers, as administrator through PowerShell: Windows shows its
    /// UAC prompt. Run it only after the user agreed.
    pub async fn install_wsl(&self) -> Result<(), WslSetupError> {
        let powershell = self.powershell();
        self.install_wsl_with(|wsl, args| async move {
            let script = elevate_script(&wsl, args);
            let ran = run(
                &powershell,
                &["-NoProfile", "-NonInteractive", "-Command", &script],
                IMPORT,
            )
            .await?;
            Ok((ran.code, ran.text))
        })
        .await
    }

    /// The installer's WSL step: `elevate` runs `wsl.exe` with these arguments as administrator. As there, `wslc.exe`
    /// decides whether it worked, and the marker lets the import finish by itself after a restart.
    pub async fn install_wsl_with<E, Fut>(&self, elevate: E) -> Result<(), WslSetupError>
    where
        E: FnOnce(PathBuf, &'static str) -> Fut,
        Fut: Future<Output = Result<(Option<i32>, String), String>>,
    {
        self.forget();
        let Status::NeedsWsl { reason, .. } = self.status().await else {
            return Ok(());
        };
        let args = if reason == Unavailable::WslOld {
            UPDATE_ARGS
        } else {
            INSTALL_ARGS
        };
        std::fs::create_dir_all(&self.dir)
            .map_err(|error| WslSetupError::Failed(error.to_string()))?;
        std::fs::write(self.requested(), "")
            .map_err(|error| WslSetupError::Failed(error.to_string()))?;
        let ended = elevate(self.system.join("wsl.exe"), args).await;
        self.forget();
        if self.wslc().is_file() {
            tracing::info!(target: "tools.vm", "wsl installed");
            return Ok(());
        }
        let _ = std::fs::remove_file(self.requested());
        let code = ended.as_ref().ok().and_then(|(code, _)| *code);
        let failure = match ended {
            Ok((code, said)) => install_failure(code, &said),
            Err(error) => WslSetupError::Failed(error),
        };
        // The elevated wsl.exe's own words cannot be read back, so Windows' connectivity names the usual cause.
        if !matches!(code, Some(0 | DECLINED)) && self.offline().await {
            return Err(WslSetupError::Offline(failure.to_string()));
        }
        Err(failure)
    }

    /// Whether Windows reports no internet on any network, which WSL's installer needs. A failed reading is not offline.
    async fn offline(&self) -> bool {
        let script = "Get-NetConnectionProfile | ForEach-Object { $_.IPv4Connectivity; $_.IPv6Connectivity }";
        let args = ["-NoProfile", "-NonInteractive", "-Command", script];
        run(&self.powershell(), &args, PROBE)
            .await
            .is_ok_and(|output| {
                output.success && !output.stdout.lines().any(|line| line.trim() == "Internet")
            })
    }

    /// Downloads the image with `fetch`, checks its SHA-256 against the pin and imports it into the user's WSL
    /// session. Never runs the administrator step: WSL must be set up already.
    pub async fn install<F, Fut>(&self, fetch: F) -> Result<(), SetupError>
    where
        F: Fn(Download, PathBuf) -> Fut,
        Fut: Future<Output = Result<(), SetupError>>,
    {
        self.install_as(None, fetch).await
    }

    /// `install` of `tier`, or of the chosen tier with None. A switch from a ready tier checks WSL for the new image,
    /// since the status names only the tier saved.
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
        self.ask();
        // Even a setup that fails here has begun, so the next start asks WSL and can say why.
        std::fs::create_dir_all(&self.dir)?;
        let _ = std::fs::remove_file(self.dir.join(TURNED_DOWN));
        self.forget();
        let status = self.status().await;
        let chosen = self.tier();
        let tier = tier.unwrap_or(chosen);
        match status {
            Status::Ready if tier == chosen => return self.done(tier),
            Status::Ready | Status::Missing { .. } => {}
            Status::NeedsWsl { .. } => return Err("WSL is not installed yet.".into()),
            Status::Unavailable { reason } => {
                return Err(format!("The sandbox cannot start here ({reason:?}).").into());
            }
            Status::Failed { error } => return Err(error.into()),
        }
        let download = self.images.download(tier);
        let (Some(image), Some(download)) = (download.as_ref().and_then(image_of), download) else {
            return Err("The sandbox does not run on this processor.".into());
        };
        if tier != chosen && self.has_image(&image).await == Some(true) {
            return self.done(tier);
        }
        remove_partials(&self.dir);
        let part = match fetch_checked(&self.dir, &fetch, &download).await {
            Ok(part) => part,
            Err(error) => {
                // A stopped switch leaves the sandbox that is set up, so it turns nothing down.
                if error == SetupError::Cancelled
                    && status != Status::Ready
                    && let Err(error) = self.turn_down()
                {
                    tracing::warn!(target: "tools.vm", %error, "the stopped setup was not noted");
                }
                return self.not_installed(error.of_tier(tier));
            }
        };
        let tarball = self.dir.join(&download.file);
        let result = match std::fs::rename(&part, &tarball) {
            Ok(()) => {
                let path = tarball.to_string_lossy();
                self.wslc_call(&["import", &path, &image], IMPORT).await
            }
            Err(error) => Err(error.to_string()),
        };
        let _ = std::fs::remove_file(&part);
        let _ = std::fs::remove_file(&tarball);
        self.forget();
        match result {
            Ok(output) if output.success => self.done(tier),
            Ok(output) => self
                .not_installed(format!("The image could not be imported: {}", output.text).into()),
            Err(error) => {
                self.not_installed(format!("The image could not be imported: {error}").into())
            }
        }
    }

    /// Notes that the user does not want the sandbox, until a setup they start takes the note away.
    fn turn_down(&self) -> std::io::Result<()> {
        std::fs::create_dir_all(&self.dir)?;
        std::fs::write(self.dir.join(TURNED_DOWN), "")
    }

    /// A failed download or import drops the resume marker, so the next start asks first instead of downloading again.
    fn not_installed(&self, error: SetupError) -> Result<(), SetupError> {
        let _ = std::fs::remove_file(self.requested());
        Err(error)
    }

    /// Saves the tier that is set up, so a later default does not replace it. An earlier tier's image stays in WSL.
    fn done(&self, tier: SandboxTier) -> Result<(), SetupError> {
        let _ = std::fs::remove_file(self.requested());
        self.images.save(&self.dir, tier)?;
        self.forget();
        tracing::info!(target: "tools.vm", tier = tier.as_str(), "sandbox installed");
        Ok(())
    }

    /// Deletes every sandbox image from WSL. WSL itself stays, and so does the saved tier for the next setup.
    pub async fn remove(&self) -> Result<(), SetupError> {
        let _one_at_a_time = self.installing.lock().await;
        self.forget();
        let removed = self.remove_images().await;
        // A check during the removal may have found an image that is gone now.
        let _no_check_running = self.checking.lock().await;
        self.forget();
        removed
    }

    async fn remove_images(&self) -> Result<(), SetupError> {
        if self.wslc().is_file() {
            // `draggy acp` runs containers of its own, and a container whose stop failed is still there.
            self.sweep_runs().await;
            let left = self
                .containers()
                .await
                .ok_or("WSL did not list its containers, so nothing was removed.")?;
            if !left.is_empty() {
                return Err("The sandbox is still in use, so nothing was removed. Stop its commands or restart Draggy, then try again.".into());
            }
            let names = self
                .images_listed()
                .await
                .ok_or("WSL did not list its images, so nothing was removed.")?;
            for name in names {
                if !name.starts_with("draggy-sandbox:") {
                    continue;
                }
                let output = self
                    .wslc_call(&["image", "remove", "--force", &name], self.answer_timeout)
                    .await?;
                if !output.success {
                    return Err(output.text.into());
                }
            }
        }
        remove_partials(&self.dir);
        let unmarked = match std::fs::remove_file(self.requested()) {
            Err(error) if error.kind() != std::io::ErrorKind::NotFound => Err(error),
            _ => Ok(()),
        };
        // On a full disk the note fails, and a marker left behind would download the sandbox again.
        let noted = self.turn_down();
        unmarked.and(noted)?;
        Ok(())
    }

    /// The image is in WSL's own disk, whose use by one image WSL does not report.
    pub fn stored(&self) -> Option<u64> {
        None
    }

    /// Every sandbox container with the process that started it, or None when WSL does not list them.
    async fn containers(&self) -> Option<Vec<(String, u32)>> {
        let args = ["list", "--all", "--format", "json"];
        let listed = self.wslc_call(&args, self.answer_timeout).await.ok()?;
        listed.success.then(|| container_names(&listed.stdout))
    }

    /// Removes containers left by a Draggy process that is gone, such as one that crashed.
    pub async fn sweep_runs(&self) {
        // No setup, no containers, and the list alone would boot WSL's VM.
        if !self.begun() {
            return;
        }
        let names = self.containers().await.unwrap_or_default();
        if names.is_empty() {
            return;
        }
        // Without the list of running processes, any container could belong to one, so none is removed.
        let Some(alive) = self.process_ids().await else {
            return;
        };
        for (name, pid) in names {
            if !alive.contains(&pid) {
                tracing::info!(target: "tools.vm", %name, "leftover container removed");
                let _ = self
                    .wslc_call(&["remove", "--force", &name], self.answer_timeout)
                    .await;
            }
        }
    }

    /// Every running process's id, or None when the list cannot be read or lacks this process. Get-Process works
    /// with the restricted tokens that make `tasklist` answer "Access denied".
    async fn process_ids(&self) -> Option<Vec<u32>> {
        let args = [
            "-NoProfile",
            "-NonInteractive",
            "-Command",
            "(Get-Process).Id",
        ];
        let output = run(&self.powershell(), &args, PROBE).await.ok()?;
        let ids: Vec<u32> = output
            .stdout
            .lines()
            .filter_map(|line| line.trim().parse().ok())
            .collect();
        (output.success && ids.contains(&spawn::current_pid())).then_some(ids)
    }

    /// What a container for `vm.project` starts with.
    pub fn config(&self, vm: VmConfig) -> WslcConfig {
        WslcConfig {
            vm,
            image: self.image().unwrap_or_default(),
            docs: self.docs.clone(),
        }
    }

    /// A pool whose containers start from this setup and stop after five idle minutes, each with the `.git` checks
    /// around it.
    pub fn pool(self: Arc<Self>) -> Arc<WindowsPool> {
        Pool::new(IDLE_STOP, move |vm| self.config(vm))
    }
}

/// An image's name in WSL, from its tarball's name.
fn image_of(download: &Download) -> Option<String> {
    let stem = download.file.strip_suffix(".tar.zst")?;
    Some(format!(
        "draggy-sandbox:{}",
        stem.strip_prefix("draggy-sandbox-").unwrap_or(stem)
    ))
}

/// What a program that ran to the end said. `text` has both streams, since wslc prints some errors to stdout.
struct Ran {
    success: bool,
    code: Option<i32>,
    stdout: String,
    text: String,
}

impl From<spawn::Finished> for Ran {
    fn from(output: spawn::Finished) -> Self {
        let stdout = String::from_utf8_lossy(&output.stdout).into_owned();
        let stderr = String::from_utf8_lossy(&output.stderr);
        let text = format!("{} {}", stderr.trim(), stdout.trim())
            .trim()
            .to_string();
        Self {
            success: output.status.success(),
            code: output.status.code(),
            stdout,
            text,
        }
    }
}

/// Runs `program` to the end, or gives up after `limit`.
async fn run(program: &Path, args: &[&str], limit: Duration) -> Result<Ran, String> {
    wslc::run_within(program, args, limit).await.map(Ran::from)
}

/// PowerShell that starts WSL's install elevated and hidden, so Windows shows its UAC prompt and no console, and passes
/// its exit code on. A declined prompt exits with DECLINED: Start-Process would drop the code, and the words vary.
fn elevate_script(wsl: &Path, args: &str) -> String {
    format!(
        "$s = New-Object Diagnostics.ProcessStartInfo -Property @{{ FileName = '{}'; Arguments = '{args}'; \
         Verb = 'runas'; UseShellExecute = $true; WindowStyle = 'Hidden' }}; try {{ $p = [Diagnostics.Process]::Start($s) }} \
         catch {{ $e = $_.Exception; while ($e -and $e -isnot [ComponentModel.Win32Exception]) {{ $e = $e.InnerException }}; \
         if ($e.NativeErrorCode -eq {DECLINED}) {{ exit {DECLINED} }}; throw }}; $p.WaitForExit(); exit $p.ExitCode",
        wsl.display().to_string().replace('\'', "''")
    )
}

/// Why WSL's step did not set it up.
#[derive(Debug, PartialEq, Eq)]
pub enum WslSetupError {
    /// The user answered No at the UAC prompt.
    Declined,
    /// It failed, with this error, while Windows reported no internet, which WSL's installer downloads WSL from.
    Offline(String),
    Failed(String),
}

impl std::fmt::Display for WslSetupError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Declined => {
                f.write_str("Windows did not get administrator rights, so WSL was not installed.")
            }
            Self::Offline(error) => write!(
                f,
                "{error} Windows reports no internet connection, which WSL's installer needs to download WSL."
            ),
            Self::Failed(error) => f.write_str(error),
        }
    }
}

/// Why the elevated install failed, from its exit code: Windows words the declined prompt in the user's language.
fn install_failure(code: Option<i32>, said: &str) -> WslSetupError {
    match code {
        Some(DECLINED) => WslSetupError::Declined,
        Some(0) => WslSetupError::Failed(
            "WSL's installer finished, but WSL containers are still missing.".into(),
        ),
        _ => WslSetupError::Failed(format!("WSL's installer failed: {said}")),
    }
}

/// Containers named `draggy-<pid>-<n>` in `wslc list --format json` output, one object per line, with the pid of
/// the process that started each.
fn container_names(listed: &str) -> Vec<(String, u32)> {
    listed
        .lines()
        .filter_map(|line| serde_json::from_str::<serde_json::Value>(line).ok())
        .filter_map(|row| row["Names"].as_str().map(str::to_owned))
        .flat_map(|names| names.split(',').map(str::to_owned).collect::<Vec<_>>())
        .filter_map(|name| {
            let mut parts = name.strip_prefix("draggy-")?.split('-');
            let pid = parts.next()?.parse().ok()?;
            let _: u32 = parts.next()?.parse().ok()?;
            parts.next().is_none().then_some((name.clone(), pid))
        })
        .collect()
}

/// System32 as Windows reports it. SystemRoot is the user's to change, and the UAC prompt must name the real `wsl.exe`.
pub(crate) fn system_dir() -> PathBuf {
    #[cfg(windows)]
    if let Some(dir) = known_folders::get_known_folder_path(known_folders::KnownFolder::System) {
        return dir;
    }
    PathBuf::from(r"C:\Windows\System32")
}

#[cfg(test)]
mod tests;
