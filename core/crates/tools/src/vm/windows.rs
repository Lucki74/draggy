//! What the Windows sandbox needs and how it gets there. WSL is installed once, as administrator, only when the user
//! asks; the pinned image is then downloaded and imported as the user, into the WSL session the user's processes see.

use std::future::Future;
use std::path::{Path, PathBuf};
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
    /// One check at a time, so a command sent during the first check waits for it instead of booting WSL twice.
    checking: tokio::sync::Mutex<()>,
    /// Held by an install: a second one, as after a page reload, waits and then finds the image imported.
    installing: tokio::sync::Mutex<()>,
    /// Draggy's documentation that ships with the app, if found.
    docs: Option<PathBuf>,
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
            checking: tokio::sync::Mutex::new(()),
            installing: tokio::sync::Mutex::new(()),
            docs: None,
        }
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
            (Status::Failed { .. }, at) if at.elapsed() >= RECHECK => None,
            (status, _) => Some(status),
        }
    }

    pub fn forget(&self) {
        if let Ok(mut cached) = self.status.lock() {
            *cached = None;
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
        let answer = self
            .wslc_call(&["image", "inspect", &image], wslc::ANSWER)
            .await;
        match answer {
            Ok(output) if output.success => Status::Ready,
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
        let output = self.wslc_call(&args, wslc::ANSWER).await.ok()?;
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
        std::fs::create_dir_all(&self.dir)?;
        remove_partials(&self.dir);
        let part = match fetch_checked(&self.dir, &fetch, &download).await {
            Ok(part) => part,
            Err(error) => return self.not_installed(error.of_tier(tier)),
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
                    .wslc_call(&["image", "remove", "--force", &name], wslc::ANSWER)
                    .await?;
                if !output.success {
                    return Err(output.text.into());
                }
            }
        }
        remove_partials(&self.dir);
        match std::fs::remove_file(self.requested()) {
            Err(error) if error.kind() != std::io::ErrorKind::NotFound => Err(error.into()),
            _ => Ok(()),
        }
    }

    /// The image is in WSL's own disk, whose use by one image WSL does not report.
    pub fn stored(&self) -> Option<u64> {
        None
    }

    /// Every sandbox container with the process that started it, or None when WSL does not list them.
    async fn containers(&self) -> Option<Vec<(String, u32)>> {
        let args = ["list", "--all", "--format", "json"];
        let listed = self.wslc_call(&args, wslc::ANSWER).await.ok()?;
        listed.success.then(|| container_names(&listed.stdout))
    }

    /// Removes containers left by a Draggy process that is gone, such as one that crashed.
    pub async fn sweep_runs(&self) {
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
                    .wslc_call(&["remove", "--force", &name], wslc::ANSWER)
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
mod tests {
    use super::*;

    const BOGUS_ROOT: &str = "DRAGGY_BOGUS_SYSTEM_ROOT";

    /// Reruns itself with SystemRoot pointing elsewhere, since this edition makes changing the environment unsafe.
    #[tokio::test]
    async fn system32_does_not_follow_system_root() {
        if let Some(bogus) = std::env::var_os(BOGUS_ROOT) {
            let system = Setup::new(PathBuf::new()).system;
            assert!(!system.starts_with(&bogus), "{system:?}");
            // Windows reports the folder in either case, "System32" or "system32".
            let name = system.to_string_lossy().to_lowercase();
            assert!(name.ends_with("system32"), "{system:?}");
            #[cfg(windows)]
            assert!(system.join("cmd.exe").is_file(), "{system:?}");
            return;
        }
        let bogus = tempfile::tempdir().expect("tempdir");
        let me = std::env::current_exe().expect("test binary");
        let args = [
            "vm::windows::tests::system32_does_not_follow_system_root",
            "--exact",
        ];
        let child = spawn::spawn_hidden(&me, &args, |command| {
            command
                .env(BOGUS_ROOT, bogus.path())
                .env("SystemRoot", bogus.path());
        })
        .expect("starts");
        let output = child.wait_with_output().await.expect("runs");
        assert!(output.status.success(), "{output:?}");
        assert!(
            String::from_utf8_lossy(&output.stdout).contains("1 passed"),
            "{output:?}"
        );
    }

    #[test]
    fn the_image_is_named_after_the_pinned_tarball() {
        let setup = Setup::with_dirs(PathBuf::new(), PathBuf::new(), PathBuf::new());
        let image = setup.image().expect("pinned");
        let file = setup.download().expect("pinned").file;
        assert!(
            image.starts_with("draggy-sandbox:standard-trixie-"),
            "{image}"
        );
        assert!(file.ends_with(&format!("{}.tar.zst", &image["draggy-sandbox:".len()..])));
    }

    #[test]
    fn only_containers_named_by_a_pid_are_found() {
        let listed = r#"{"ID":"83fa","Image":"draggy-sandbox:trixie","Names":"draggy-3084-0","State":"running"}
{"ID":"1978","Image":"draggy-sandbox:trixie","Names":"draggy-6988-12","State":"created"}
{"ID":"3e49","Image":"debian","Names":"draggy-net"}
{"ID":"4444","Image":"debian","Names":"draggy-1-2-3,mine,draggy-x-1"}
CONTAINER ID   IMAGE   NAMES draggy-5-5"#;
        assert_eq!(
            container_names(listed),
            [
                ("draggy-3084-0".to_string(), 3084),
                ("draggy-6988-12".to_string(), 6988)
            ]
        );
    }

    #[test]
    fn a_declined_prompt_is_known_by_its_code_in_any_language() {
        let french = "Start-Process : L'opération a été annulée par l'utilisateur.";
        assert_eq!(
            install_failure(Some(DECLINED), french),
            WslSetupError::Declined
        );
        let english = "The operation was canceled by the user.";
        assert_eq!(
            install_failure(Some(1), english),
            WslSetupError::Failed(format!("WSL's installer failed: {english}"))
        );
        let script = elevate_script(Path::new("wsl.exe"), INSTALL_ARGS);
        assert!(
            script.contains("if ($e.NativeErrorCode -eq 1223) { exit 1223 }; throw"),
            "{script}"
        );
    }

    #[test]
    fn the_install_is_elevated_by_full_path_and_an_old_wsl_is_updated() {
        let wsl = Path::new(r"C:\Windows\System32\wsl.exe");
        let install = elevate_script(wsl, INSTALL_ARGS);
        assert!(
            install.contains(r"FileName = 'C:\Windows\System32\wsl.exe'"),
            "{install}"
        );
        assert!(
            install.contains("Arguments = '--install --no-distribution'; Verb = 'runas'"),
            "{install}"
        );
        assert!(
            elevate_script(wsl, UPDATE_ARGS).contains("Arguments = '--update'; Verb = 'runas'")
        );
        assert!(install.contains("WindowStyle = 'Hidden'"), "{install}");
    }

    /// The app's button and the installer run one step: the same `wsl.exe`, arguments, elevation and marker.
    #[test]
    fn the_installer_runs_the_same_wsl_step() {
        let hooks = include_str!("../../../../../app/src-tauri/nsis/hooks.nsi");
        for line in [
            // The gate that keeps updates and silent installs from ever asking for elevation.
            r#"${If} $UpdateMode <> 1"#.to_owned(),
            r#"${AndIf} $PassiveMode <> 1"#.to_owned(),
            r#"${AndIfNot} ${Silent}"#.to_owned(),
            r#"!insertmacro DRAGGY_SETUP_WSL "$PROGRAMFILES64\WSL" "$WINDIR\System32" "$APPDATA\Draggy""#.to_owned(),
            r#"${IfNot} ${FileExists} "${WSL_DIR}\wslc.exe""#.to_owned(),
            format!(r#"StrCpy $0 "{INSTALL_ARGS}""#),
            format!(
                r#"${{IfThen}} ${{FileExists}} "${{WSL_DIR}}\wsl.exe" ${{|}} StrCpy $0 "{UPDATE_ARGS}" ${{|}}"#
            ),
            r#"ExecShellWait "runas" "${SYSTEM_DIR}\wsl.exe" "$0""#.to_owned(),
            r#"${If} ${FileExists} "${WSL_DIR}\wslc.exe""#.to_owned(),
            format!(r#"FileOpen $1 "${{DATA_DIR}}\sandbox\wsl\{REQUESTED}" w"#),
            // Every install, updates and silent ones too, leaves the marker once WSL can run the sandbox.
            r#"!insertmacro DRAGGY_RESUME_SANDBOX "$PROGRAMFILES64\WSL" "$APPDATA\Draggy""#.to_owned(),
        ] {
            assert!(hooks.contains(&line), "hooks.nsi lacks {line}");
        }
    }

    /// Stand-ins for WSL's and Windows' programs: shell scripts under the `.exe` names, each logging its call.
    #[cfg(unix)]
    mod fake {
        use super::*;

        pub struct Machine {
            pub root: tempfile::TempDir,
        }

        impl Machine {
            pub fn new() -> Self {
                let machine = Self {
                    root: tempfile::tempdir().expect("temp dir"),
                };
                for dir in ["wsl", "system/WindowsPowerShell/v1.0", "data"] {
                    std::fs::create_dir_all(machine.root.path().join(dir)).expect("mkdir");
                }
                // No restart waiting.
                machine.program("system/reg.exe", "exit 1");
                machine
            }

            pub fn path(&self, name: &str) -> PathBuf {
                self.root.path().join(name)
            }

            /// Makes `name` a script that logs `name args` to `calls`, then runs `body`. The script is written once and
            /// sources the body, which can change.
            pub fn program(&self, name: &str, body: &str) {
                let path = self.path(name);
                let source = path.with_extension("body");
                std::fs::write(&source, body).expect("writes");
                if path.exists() {
                    return;
                }
                let log = self.path("calls");
                let script = format!(
                    "#!/bin/sh\necho \"$0 $*\" >> '{}'\n. '{}'\n",
                    log.display(),
                    source.display()
                );
                spawn::write_program(&path, &script);
            }

            pub fn calls(&self) -> String {
                std::fs::read_to_string(self.path("calls")).unwrap_or_default()
            }

            pub fn setup(&self) -> Setup {
                Setup::with_dirs(self.path("data"), self.path("wsl"), self.path("system"))
            }
        }
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_check_that_timed_out_is_looked_at_again_after_a_pause() {
        let machine = fake::Machine::new();
        machine.program("wsl/wslc.exe", "exec sleep 30");
        let setup = machine.setup();
        let Status::Failed { error } = setup.status().await else {
            panic!("not failed");
        };
        assert!(error.contains("did not answer"), "{error}");
        machine.program("wsl/wslc.exe", "exit 0");
        assert!(
            matches!(setup.status().await, Status::Failed { .. }),
            "looked again at once"
        );
        tokio::time::sleep(RECHECK).await;
        assert_eq!(setup.status().await, Status::Ready);
        machine.program("wsl/wslc.exe", "exit 1");
        tokio::time::sleep(RECHECK).await;
        assert_eq!(setup.status().await, Status::Ready, "a ready sandbox stays");
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_command_is_refused_at_once_while_wsl_still_hangs() {
        let machine = fake::Machine::new();
        machine.program("wsl/wslc.exe", "exec sleep 30");
        let setup = machine.setup();
        assert!(matches!(setup.status().await, Status::Failed { .. }));
        tokio::time::sleep(RECHECK).await;
        let answer = tokio::time::timeout(Duration::from_secs(2), setup.last()).await;
        assert!(
            matches!(answer, Ok(Status::Failed { .. })),
            "waited for WSL again: {answer:?}"
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn checks_at_the_same_time_ask_wsl_once() {
        let machine = fake::Machine::new();
        machine.program("wsl/wslc.exe", "sleep 1; exit 0");
        let setup = machine.setup();
        let (first, second) = tokio::join!(setup.status(), setup.status());
        assert_eq!((first, second), (Status::Ready, Status::Ready));
        assert_eq!(
            machine.calls().matches("wslc").count(),
            1,
            "{}",
            machine.calls()
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn each_reason_wsl_cannot_run_a_container_is_reported() {
        let machine = fake::Machine::new();
        let bytes = machine.setup().download().expect("pinned").size;
        let status = || async { machine.setup().status().await };
        let needs = |reason| Status::NeedsWsl { reason, bytes };
        assert_eq!(status().await, needs(Unavailable::NoWsl));
        machine.program("wsl/wsl.exe", "exit 0");
        assert_eq!(status().await, needs(Unavailable::WslOld));
        machine.program(
            "wsl/wslc.exe",
            &french_wslc("echo '{\"Repository\":\"debian\",\"Tag\":\"13\"}'"),
        );
        assert_eq!(status().await, Status::Missing { bytes });
        machine.program("wsl/wslc.exe", "exit 0");
        assert_eq!(status().await, Status::Ready);
        machine.program(
            "wsl/wslc.exe",
            "echo 'Error code: HCS_E_SERVICE_NOT_AVAILABLE' >&2; exit 1",
        );
        let unavailable = |reason| Status::Unavailable { reason };
        assert_eq!(status().await, unavailable(Unavailable::NoVirtualization));
        machine.program("system/reg.exe", "exit 0");
        assert_eq!(status().await, unavailable(Unavailable::RestartPending));
        machine.program("system/reg.exe", "exit 1");
        machine.program("wsl/wslc.exe", "echo 'Catastrophic failure' >&2; exit 1");
        assert_eq!(
            status().await,
            Status::Failed {
                error: "Catastrophic failure".into()
            }
        );
        // Every check called wslc by its full path.
        let wslc = machine.path("wsl/wslc.exe");
        for line in machine.calls().lines().filter(|line| line.contains("wslc")) {
            assert!(
                line.starts_with(&format!("{} image ", wslc.display())),
                "{line}"
            );
        }
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_first_call_whose_vm_failed_to_boot_still_finds_the_image() {
        let machine = fake::Machine::new();
        let first = machine.path("first");
        machine.program(
            "wsl/wslc.exe",
            &format!(
                "[ -f '{0}' ] && exit 0; : > '{0}'; echo 'Unspecified error' >&2; echo 'Error code: E_FAIL' >&2; exit 1",
                first.display()
            ),
        );
        assert_eq!(machine.setup().status().await, Status::Ready);
        assert_eq!(machine.calls().lines().count(), 2, "{}", machine.calls());
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_vm_that_never_boots_fails_the_check_without_a_list() {
        let machine = fake::Machine::new();
        machine.program(
            "wsl/wslc.exe",
            "echo 'Unspecified error' >&2; echo 'Error code: E_FAIL' >&2; exit 1",
        );
        let Status::Failed { error } = machine.setup().status().await else {
            panic!("not failed");
        };
        assert!(error.contains("E_FAIL"), "{error}");
        let calls = machine.calls();
        let wslc: Vec<&str> = calls.lines().filter(|line| line.contains("wslc")).collect();
        assert_eq!(wslc.len(), wslc::TRIES as usize, "{calls}");
        assert!(
            wslc.iter().all(|line| line.contains(" image inspect ")),
            "{calls}"
        );
    }

    /// wslc as on French Windows: `image inspect` fails in French, `image list` prints what `list` prints.
    #[cfg(unix)]
    fn french_wslc(list: &str) -> String {
        format!(
            r#"case "$2" in inspect) echo "Image '$3' introuvable."; exit 1;; list) {list};; esac; exit 0"#
        )
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn the_image_is_missing_only_when_a_list_that_works_lacks_it() {
        let machine = fake::Machine::new();
        machine.program("wsl/wsl.exe", "exit 0");
        let setup = machine.setup();
        let image = setup.image().expect("pinned");
        let (repository, tag) = image.split_once(':').expect("tagged");
        let bytes = setup.download().expect("pinned").size;
        let status = || async { machine.setup().status().await };

        machine.program("wsl/wslc.exe", &french_wslc("exit 0"));
        assert_eq!(status().await, Status::Missing { bytes });
        let listed = format!(r#"echo '{{"Repository":"{repository}","Tag":"{tag}"}}'"#);
        machine.program("wsl/wslc.exe", &french_wslc(&listed));
        let failed = Status::Failed {
            error: format!("Image '{image}' introuvable."),
        };
        assert_eq!(status().await, failed, "listed, yet inspect failed");
        machine.program(
            "wsl/wslc.exe",
            &french_wslc("echo 'Доступ запрещён.' >&2; exit 1"),
        );
        assert_eq!(status().await, failed, "the list itself failed");
        machine.program("wsl/wslc.exe", &french_wslc("echo 'REPOSITORY TAG'"));
        assert_eq!(status().await, failed, "a list that is not JSON");
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn the_image_install_never_runs_the_administrator_step() {
        let machine = fake::Machine::new();
        machine.program("system/WindowsPowerShell/v1.0/powershell.exe", "exit 0");
        let fetched = std::sync::atomic::AtomicBool::new(false);
        let error = machine
            .setup()
            .install(|_, _| {
                fetched.store(true, std::sync::atomic::Ordering::SeqCst);
                async { Ok(()) }
            })
            .await
            .expect_err("WSL is missing");
        assert_eq!(error.to_string(), "WSL is not installed yet.");
        assert!(!fetched.into_inner());
        assert!(
            !machine.calls().contains("powershell"),
            "{}",
            machine.calls()
        );
    }

    /// A download of `body` that matches its own pin.
    #[cfg(unix)]
    fn download_of(body: &str) -> Download {
        use sha2::Digest;
        Download {
            url: "https://example.invalid/draggy-sandbox-test-amd64.tar.zst".into(),
            fallbacks: Vec::new(),
            file: "draggy-sandbox-test-amd64.tar.zst".into(),
            size: body.len() as u64,
            sha256: hex::encode(sha2::Sha256::digest(body.as_bytes())),
        }
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn the_image_is_imported_and_its_tarball_deleted() {
        let machine = fake::Machine::new();
        machine.program(
            "wsl/wslc.exe",
            r#"case "$1 $2" in "image inspect") echo "Образ не найден."; exit 1;; "image list") exit 0;; import*) exit 0;; esac"#,
        );
        let fetch = |_: Download, dest: PathBuf| async move { Ok(std::fs::write(dest, "image")?) };
        std::fs::write(machine.path("data").join(REQUESTED), "").expect("writes");
        let setup = machine.setup().with_download(download_of("image"));
        assert!(setup.resume_pending());
        setup.install(fetch).await.expect("imports");
        let tarball = machine
            .path("data")
            .join("draggy-sandbox-test-amd64.tar.zst");
        let import = format!(
            "{} import {} draggy-sandbox:test-amd64",
            machine.path("wsl/wslc.exe").display(),
            tarball.display()
        );
        assert!(
            machine.calls().lines().any(|line| line == import),
            "{}",
            machine.calls()
        );
        assert!(!tarball.exists(), "the tarball is deleted after the import");
        assert!(!setup.resume_pending());
    }

    /// Minimal and Standard published as tarballs of their own names.
    #[cfg(unix)]
    fn tiered(machine: &fake::Machine) -> Setup {
        let tarball = |tier: SandboxTier| Download {
            file: format!(
                "draggy-sandbox-{}-trixie-20261130-amd64.tar.zst",
                tier.as_str()
            ),
            ..download_of(tier.as_str())
        };
        machine.setup().with_images(
            Catalog::only(tarball(SandboxTier::Minimal))
                .with(SandboxTier::Standard, Some(tarball(SandboxTier::Standard))),
        )
    }

    /// WSL that has the images named in `has`, a file of image names, and imports by adding to it.
    #[cfg(unix)]
    fn images_wslc(machine: &fake::Machine) -> PathBuf {
        let has = machine.path("has");
        std::fs::write(&has, "").expect("writes");
        machine.program(
            "wsl/wslc.exe",
            &format!(
                r#"case "$1 $2" in "image inspect") grep -qx "$3" '{0}' && exit 0; echo "not found"; exit 1;; "image list") while read -r name; do echo "{{\"Repository\":\"${{name%%:*}}\",\"Tag\":\"${{name#*:}}\"}}"; done < '{0}';; "image remove") grep -vx "$4" '{0}' > '{0}.new'; mv '{0}.new' '{0}';; import*) echo "$3" >> '{0}';; esac"#,
                has.display()
            ),
        );
        has
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_new_sandbox_imports_standard_and_a_switch_imports_the_chosen_tier() {
        let machine = fake::Machine::new();
        images_wslc(&machine);
        let setup = tiered(&machine);
        assert_eq!(setup.tier(), SandboxTier::Standard);
        assert_eq!(setup.status().await, Status::Missing { bytes: 8 });
        let fetch = |download: Download, dest: PathBuf| async move {
            let body = download
                .file
                .split('-')
                .nth(2)
                .unwrap_or_default()
                .to_owned();
            Ok(std::fs::write(dest, body)?)
        };
        setup.install(fetch).await.expect("imports");
        assert!(
            machine
                .calls()
                .contains("draggy-sandbox:standard-trixie-20261130-amd64"),
            "{}",
            machine.calls()
        );
        assert_eq!(setup.status().await, Status::Ready);
        assert_eq!(
            setup
                .config(VmConfig {
                    project: PathBuf::new(),
                    network: false,
                    vcpus: 1,
                    ram_mib: 512
                })
                .image,
            "draggy-sandbox:standard-trixie-20261130-amd64"
        );

        setup.set_tier(SandboxTier::Minimal).expect("saves");
        assert_eq!(
            setup.status().await,
            Status::Missing { bytes: 7 },
            "asked again after the switch"
        );
        setup.install(fetch).await.expect("imports");
        assert_eq!(setup.tier(), SandboxTier::Minimal);
        assert_eq!(
            setup.image().as_deref(),
            Some("draggy-sandbox:minimal-trixie-20261130-amd64")
        );
        assert_eq!(setup.status().await, Status::Ready);

        let error = setup
            .install_tier(SandboxTier::Full, fetch)
            .await
            .expect_err("refused")
            .to_string();
        assert!(
            error.contains("full sandbox is not published yet"),
            "{error}"
        );
        assert_eq!(setup.tier(), SandboxTier::Minimal, "the choice stays");
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn an_image_from_before_tiers_stays_minimal_once_standard_is_published() {
        let machine = fake::Machine::new();
        let has = images_wslc(&machine);
        std::fs::write(&has, "draggy-sandbox:minimal-trixie-20261130-amd64\n").expect("writes");
        let setup = tiered(&machine);
        assert_eq!(
            setup.status().await,
            Status::Ready,
            "nothing to download again"
        );
        assert_eq!(setup.tier(), SandboxTier::Minimal);
        assert!(machine.path("data").join("tier.json").is_file());
    }

    #[cfg(unix)]
    async fn fetch_tier(download: Download, dest: PathBuf) -> Result<(), SetupError> {
        let body = download
            .file
            .split('-')
            .nth(2)
            .unwrap_or_default()
            .to_owned();
        Ok(std::fs::write(dest, body)?)
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_switch_that_fails_leaves_the_ready_tier_running() {
        let machine = fake::Machine::new();
        images_wslc(&machine);
        let setup = tiered(&machine);
        setup.install(fetch_tier).await.expect("imports");
        let error = setup
            .install_tier(SandboxTier::Minimal, |_, _| async {
                Err("cancelled".into())
            })
            .await
            .expect_err("fails")
            .to_string();
        assert!(error.contains("cancelled"), "{error}");
        assert_eq!(setup.tier(), SandboxTier::Standard);
        assert_eq!(setup.status().await, Status::Ready);
        assert_eq!(
            setup.image().as_deref(),
            Some("draggy-sandbox:standard-trixie-20261130-amd64")
        );

        setup
            .install_tier(SandboxTier::Minimal, fetch_tier)
            .await
            .expect("imports");
        assert_eq!(setup.tier(), SandboxTier::Minimal);
        // Back to an image WSL already has: nothing is downloaded.
        setup
            .install_tier(SandboxTier::Standard, |_, _| async {
                Err("no download".into())
            })
            .await
            .expect("already in WSL");
        assert_eq!(setup.tier(), SandboxTier::Standard);
        assert_eq!(setup.status().await, Status::Ready);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn an_image_from_before_tiers_stays_minimal_across_a_snapshot_bump() {
        let machine = fake::Machine::new();
        let has = images_wslc(&machine);
        std::fs::write(&has, "draggy-sandbox:trixie-20250101-amd64\n").expect("writes");
        let setup = tiered(&machine);
        assert_eq!(
            setup.status().await,
            Status::Missing { bytes: 7 },
            "the new Minimal, not Standard"
        );
        assert_eq!(setup.tier(), SandboxTier::Minimal);
        assert!(machine.path("data").join("tier.json").is_file());
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_removal_deletes_every_sandbox_image_and_no_other() {
        let machine = fake::Machine::new();
        let has = images_wslc(&machine);
        let setup = tiered(&machine);
        let minimal = SandboxTier::Minimal;
        setup
            .install_tier(minimal, fetch_tier)
            .await
            .expect("imports");
        let kept = std::fs::read_to_string(&has).expect("images");
        std::fs::write(
            &has,
            format!("{kept}draggy-sandbox:trixie-20250101-amd64\ndebian:13\n"),
        )
        .expect("writes");
        let cut_off = machine.path("data").join("draggy-sandbox-x.tar.zst");
        std::fs::write(&cut_off, "half").expect("writes");
        setup.remove().await.expect("removes");
        assert_eq!(
            std::fs::read_to_string(&has).expect("images"),
            "debian:13\n"
        );
        assert!(!cut_off.exists());
        assert_eq!(setup.status().await, Status::Missing { bytes: 7 });
        assert_eq!(setup.tier(), SandboxTier::Minimal, "the choice is kept");
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_check_during_a_removal_does_not_leave_the_sandbox_ready() {
        let machine = fake::Machine::new();
        images_wslc(&machine);
        let setup = Arc::new(tiered(&machine));
        setup
            .install_tier(SandboxTier::Minimal, fetch_tier)
            .await
            .expect("imports");
        // The removal pauses before the image goes, with a file to say so.
        let body = std::fs::read_to_string(machine.path("wsl/wslc.body")).expect("body");
        let going = machine.path("going");
        machine.program(
            "wsl/wslc.exe",
            &format!(
                "[ \"$1 $2\" = 'image remove' ] && touch '{}' && sleep 1\n{body}",
                going.display()
            ),
        );
        let removing = tokio::spawn({
            let setup = Arc::clone(&setup);
            async move { setup.remove().await }
        });
        while !going.exists() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert_eq!(setup.status().await, Status::Ready);
        removing.await.expect("joins").expect("removes");
        assert_eq!(setup.status().await, Status::Missing { bytes: 7 });
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn nothing_is_removed_while_a_container_is_left() {
        let machine = fake::Machine::new();
        let has = images_wslc(&machine);
        let setup = tiered(&machine);
        setup
            .install_tier(SandboxTier::Minimal, fetch_tier)
            .await
            .expect("imports");
        let kept = std::fs::read_to_string(&has).expect("images");
        let body = std::fs::read_to_string(machine.path("wsl/wslc.body")).expect("body");
        let ours = spawn::current_pid();
        for list in [
            format!(r#"echo '{{"Names":"draggy-{ours}-0"}}'; exit 0"#),
            "exit 1".to_owned(),
        ] {
            machine.program(
                "wsl/wslc.exe",
                &format!("if [ \"$1\" = list ]; then {list}; fi\n{body}"),
            );
            let error = setup.remove().await.expect_err("refuses").to_string();
            assert!(error.contains("nothing was removed"), "{error}");
            assert_eq!(std::fs::read_to_string(&has).expect("images"), kept);
        }
    }

    /// A resumed setup that fails would otherwise download the image again at every start without asking.
    #[cfg(unix)]
    #[tokio::test]
    async fn a_failed_download_or_import_is_not_resumed_at_the_next_start() {
        let machine = fake::Machine::new();
        machine.program(
            "wsl/wslc.exe",
            r#"case "$1 $2" in "image inspect") echo "not found"; exit 1;; "image list") exit 0;; import*) echo "Access is denied."; exit 1;; esac"#,
        );
        let setup = machine.setup().with_download(download_of("image"));
        let offline = |_: Download, _: PathBuf| async { Err("offline".into()) };
        std::fs::write(machine.path("data").join(REQUESTED), "").expect("writes");
        setup.install(offline).await.expect_err("no download");
        assert!(!setup.resume_pending(), "a failed download");

        let fetch = |_: Download, dest: PathBuf| async move { Ok(std::fs::write(dest, "image")?) };
        std::fs::write(machine.path("data").join(REQUESTED), "").expect("writes");
        let error = setup
            .install(fetch)
            .await
            .expect_err("no import")
            .to_string();
        assert!(error.contains("Access is denied."), "{error}");
        assert!(!setup.resume_pending(), "a failed import");
    }

    /// Two requests at once, as after a page reload during the import: one download and one import serve both.
    #[cfg(unix)]
    #[tokio::test]
    async fn an_install_asked_for_twice_at_once_imports_once() {
        let machine = fake::Machine::new();
        let imported = machine.path("imported");
        machine.program(
            "wsl/wslc.exe",
            &format!(
                r#"case "$1 $2" in "image inspect") [ -f '{0}' ] && exit 0; echo "not found"; exit 1;; "image list") exit 0;; import*) sleep 1; [ -f "$2" ] || {{ echo "Access is denied."; exit 1; }}; : > '{0}';; esac"#,
                imported.display()
            ),
        );
        let fetches = std::sync::atomic::AtomicUsize::new(0);
        let fetch = |_: Download, dest: PathBuf| {
            fetches.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            async move { Ok(std::fs::write(dest, "image")?) }
        };
        let setup = machine.setup().with_download(download_of("image"));
        let (first, second) = tokio::join!(setup.install(fetch), setup.install(fetch));
        assert_eq!((first, second), (Ok(()), Ok(())));
        assert_eq!(fetches.into_inner(), 1);
        let imports = machine
            .calls()
            .lines()
            .filter(|line| line.contains(" import "))
            .count();
        assert_eq!(imports, 1, "{}", machine.calls());
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn wsl_is_installed_elevated_once_and_the_setup_resumes_after() {
        let machine = fake::Machine::new();
        let wslc = machine.path("wsl/wslc.exe");
        machine.program(
            "system/WindowsPowerShell/v1.0/powershell.exe",
            &format!(
                "printf '#!/bin/sh\\nexit 1\\n' > '{0}'; chmod +x '{0}'",
                wslc.display()
            ),
        );
        let setup = machine.setup();
        setup.install_wsl().await.expect("installs");
        let calls = machine.calls();
        let elevated: Vec<&str> = calls
            .lines()
            .filter(|line| line.contains("powershell"))
            .collect();
        assert_eq!(elevated.len(), 1, "{calls}");
        assert!(elevated[0].contains("Verb = 'runas'"), "{calls}");
        assert!(
            elevated[0].contains(&format!("'{}'", machine.path("system/wsl.exe").display())),
            "{calls}"
        );
        assert!(setup.resume_pending());

        let broken = fake::Machine::new();
        broken.program(
            "system/WindowsPowerShell/v1.0/powershell.exe",
            "echo 'Le service ne répond pas.' >&2; exit 1",
        );
        let error = broken.setup().install_wsl().await.expect_err("failed");
        assert_eq!(
            error,
            WslSetupError::Failed("WSL's installer failed: Le service ne répond pas.".into())
        );
        assert!(!broken.setup().resume_pending());
    }

    /// What the elevated step was called with, and a fake that answers `code` and leaves `wslc.exe` when told to.
    #[cfg(unix)]
    async fn elevated_once(
        machine: &fake::Machine,
        code: i32,
        installs: bool,
    ) -> (Vec<(PathBuf, &'static str)>, Result<(), WslSetupError>) {
        let calls = Mutex::new(Vec::new());
        let result = machine
            .setup()
            .install_wsl_with(|wsl, args| {
                calls.lock().expect("lock").push((wsl, args));
                if installs {
                    machine.program("wsl/wslc.exe", "exit 1");
                }
                async move { Ok((Some(code), String::new())) }
            })
            .await;
        (calls.into_inner().expect("lock"), result)
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn the_elevated_step_runs_the_installers_arguments_and_a_no_changes_nothing() {
        let machine = fake::Machine::new();
        let (calls, result) = elevated_once(&machine, DECLINED, false).await;
        assert_eq!(calls, [(machine.path("system/wsl.exe"), INSTALL_ARGS)]);
        assert_eq!(result, Err(WslSetupError::Declined));
        assert!(!machine.setup().resume_pending(), "no marker after a No");

        machine.program("wsl/wsl.exe", "exit 0");
        let (calls, result) = elevated_once(&machine, 0, true).await;
        assert_eq!(calls, [(machine.path("system/wsl.exe"), UPDATE_ARGS)]);
        assert_eq!(result, Ok(()));
        assert!(
            machine.setup().resume_pending(),
            "the import resumes by itself"
        );

        let (calls, result) = elevated_once(&machine, 0, true).await;
        assert!(calls.is_empty(), "WSL is set up, so nothing is elevated");
        assert_eq!(result, Ok(()));
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_failed_install_while_windows_reports_no_internet_says_so() {
        let machine = fake::Machine::new();
        let powershell = "system/WindowsPowerShell/v1.0/powershell.exe";
        for (connectivity, offline) in [
            ("echo LocalNetwork; echo NoTraffic", true),
            ("exit 0", true),
            ("echo NoTraffic; echo Internet", false),
            (
                "echo 'Get-NetConnectionProfile : introuvable' >&2; exit 1",
                false,
            ),
        ] {
            machine.program(powershell, connectivity);
            let (_, result) = elevated_once(&machine, 1, false).await;
            let Err(error) = result else {
                panic!("installed");
            };
            assert_eq!(
                matches!(error, WslSetupError::Offline(_)),
                offline,
                "{connectivity}: {error}"
            );
        }
        assert!(machine.calls().contains("Get-NetConnectionProfile"));
        machine.program(powershell, "exit 0");
        let (_, result) = elevated_once(&machine, DECLINED, false).await;
        assert_eq!(
            result,
            Err(WslSetupError::Declined),
            "a No is not called offline"
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn an_install_that_fails_while_windows_reports_no_internet_keeps_its_own_failure() {
        let machine = fake::Machine::new();
        machine.program(
            "system/WindowsPowerShell/v1.0/powershell.exe",
            "echo LocalNetwork; echo NoTraffic",
        );
        let result = machine
            .setup()
            .install_wsl_with(|_, _| async { Ok((Some(1), "Le service ne répond pas.".into())) })
            .await;
        let Err(error) = result else {
            panic!("installed");
        };
        assert!(
            error
                .to_string()
                .starts_with("WSL's installer failed: Le service ne répond pas."),
            "{error}"
        );
    }

    /// The containers `sweep_runs` removed when Get-Process answers with `processes`.
    #[cfg(unix)]
    async fn swept(processes: &str) -> Vec<String> {
        let machine = fake::Machine::new();
        let ours = spawn::current_pid();
        machine.program(
            "wsl/wslc.exe",
            &format!(
                r#"[ "$1" = list ] && printf '%s\n' '{{"Names":"draggy-{ours}-0"}}' '{{"Names":"draggy-4294967295-3"}}'; exit 0"#
            ),
        );
        machine.program(
            "system/WindowsPowerShell/v1.0/powershell.exe",
            &processes.replace("OURS", &ours.to_string()),
        );
        machine.setup().sweep_runs().await;
        let wslc = machine.path("wsl/wslc.exe");
        machine
            .calls()
            .lines()
            .filter_map(|line| line.strip_prefix(&format!("{} remove --force ", wslc.display())))
            .map(str::to_owned)
            .collect()
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn containers_of_gone_processes_are_swept() {
        assert_eq!(
            swept("printf '0\\r\\n4\\r\\nOURS\\r\\n'").await,
            ["draggy-4294967295-3"]
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn nothing_is_swept_when_the_processes_cannot_be_listed() {
        assert!(swept("echo 'Accès refusé.' >&2; exit 1").await.is_empty());
        assert!(
            swept("echo 4; exit 0").await.is_empty(),
            "a list without this process"
        );
    }
}
