//! What the Windows sandbox needs and how it gets there. WSL is installed once, as administrator, only when the user
//! asks; the pinned image is then downloaded and imported as the user, into the WSL session the user's processes see.

use std::future::Future;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use super::VmConfig;
use super::git_guard::Guarded;
use super::pool::{IDLE_STOP, Pool};
pub use super::setup::{Download, Status, Unavailable};
use super::setup::{ImageKind, fetch_checked, pinned};
use super::wslc::{self, WslcConfig, WslcSandbox};
use crate::spawn;

pub type WindowsPool = Pool<Guarded<WslcSandbox>>;

/// How long the checks wait for a Windows program.
const PROBE: Duration = Duration::from_secs(90);
/// How long a failed check stands. WSL's VM that failed to boot or answer came back within tens of seconds when tested.
const RECHECK: Duration = Duration::from_secs(if cfg!(test) { 1 } else { 30 });
/// The import of the 153 MB tarball took 100 s on a test machine.
const IMPORT: Duration = Duration::from_secs(30 * 60);
/// Windows keeps this key while an enabled feature, such as Virtual Machine Platform, waits for a restart.
const REBOOT_PENDING: &str =
    r"HKLM\SOFTWARE\Microsoft\Windows\CurrentVersion\Component Based Servicing\RebootPending";
/// Written when the user asked for the whole setup, so the import continues on its own after the restart.
const REQUESTED: &str = "setup-requested";
/// Windows' code for a UAC prompt the user declined (ERROR_CANCELLED), which the install script exits with.
const DECLINED: i32 = 1223;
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
    /// %SystemRoot%\System32, for the inbox `wsl.exe` that installs WSL and the tools the checks run.
    system: PathBuf,
    /// The pinned tarball, or for tests another file.
    pin: Option<Download>,
    status: Mutex<Option<(Status, Instant)>>,
    /// One check at a time, so a command sent during the first check waits for it instead of booting WSL twice.
    checking: tokio::sync::Mutex<()>,
}

impl Setup {
    pub fn new(dir: PathBuf) -> Self {
        let root = std::env::var_os("SystemRoot")
            .map_or_else(|| PathBuf::from(r"C:\Windows"), PathBuf::from);
        Self::with_dirs(dir, wslc::wsl_dir(), root.join("System32"))
    }

    /// For tests: WSL and System32 stand in from other folders.
    pub fn with_dirs(dir: PathBuf, wsl: PathBuf, system: PathBuf) -> Self {
        Self {
            dir,
            wsl,
            system,
            pin: pinned(ImageKind::Tarball),
            status: Mutex::new(None),
            checking: tokio::sync::Mutex::new(()),
        }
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

    /// The image tarball for this machine's architecture, unless none is pinned for it.
    pub fn download(&self) -> Option<Download> {
        self.pin.clone()
    }

    /// For tests: a file of their own stands in for the pinned tarball.
    pub fn with_download(mut self, download: Download) -> Self {
        self.pin = Some(download);
        self
    }

    /// The image's name in WSL, from the pinned file, so a new pin is a new import.
    pub fn image(&self) -> Option<String> {
        let file = self.download()?.file;
        let stem = file.strip_suffix(".tar.zst")?;
        Some(format!(
            "draggy-sandbox:{}",
            stem.strip_prefix("draggy-sandbox-").unwrap_or(stem)
        ))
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
                Some(false) => Status::Missing {
                    bytes: download.size,
                },
                _ => self.failed(output.text).await,
            },
            Err(error) => self.failed(error).await,
        }
    }

    /// Whether WSL lists `image`, or None when its list cannot be read.
    async fn has_image(&self, image: &str) -> Option<bool> {
        let args = ["image", "list", "--format", "json"];
        let output = self.wslc_call(&args, wslc::ANSWER).await.ok()?;
        if !output.success {
            return None;
        }
        let mut found = false;
        for line in output.stdout.lines().filter(|line| !line.trim().is_empty()) {
            let row: serde_json::Value = serde_json::from_str(line).ok()?;
            let name = format!("{}:{}", row["Repository"].as_str()?, row["Tag"].as_str()?);
            found |= name == image;
        }
        Some(found)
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

    /// Installs WSL, or updates one too old for containers, as administrator: Windows shows its UAC prompt. Run it
    /// only after the user agreed; Windows then needs a restart, after which `install` imports the image.
    pub async fn install_wsl(&self) -> Result<(), String> {
        self.forget();
        let Status::NeedsWsl { reason, .. } = self.status().await else {
            return Ok(());
        };
        std::fs::create_dir_all(&self.dir).map_err(|error| error.to_string())?;
        std::fs::write(self.requested(), "").map_err(|error| error.to_string())?;
        let script = elevate_script(&self.system.join("wsl.exe"), reason);
        let args = ["-NoProfile", "-NonInteractive", "-Command", &script];
        let output = run(&self.powershell(), &args, IMPORT).await;
        self.forget();
        let output = output.inspect_err(|_| {
            let _ = std::fs::remove_file(self.requested());
        })?;
        if !output.success {
            let _ = std::fs::remove_file(self.requested());
            return Err(install_failure(output.code, &output.text));
        }
        if !self.wslc().is_file() {
            return Err("WSL's installer finished, but WSL containers are still missing.".into());
        }
        tracing::info!(target: "tools.vm", "wsl installed");
        Ok(())
    }

    /// Downloads the image with `fetch`, checks its SHA-256 against the pin and imports it into the user's WSL
    /// session. Never runs the administrator step: WSL must be set up already.
    pub async fn install<F, Fut>(&self, fetch: F) -> Result<(), String>
    where
        F: Fn(Download, PathBuf) -> Fut,
        Fut: Future<Output = Result<(), String>>,
    {
        self.forget();
        match self.status().await {
            Status::Ready => return self.done(),
            Status::Missing { .. } => {}
            Status::NeedsWsl { .. } => return Err("WSL is not installed yet.".into()),
            Status::Unavailable { reason } => {
                return Err(format!("The sandbox cannot start here ({reason:?})."));
            }
            Status::Failed { error } => return Err(error),
        }
        let (Some(download), Some(image)) = (self.download(), self.image()) else {
            return Err("The sandbox does not run on this processor.".into());
        };
        std::fs::create_dir_all(&self.dir).map_err(|error| error.to_string())?;
        let part = fetch_checked(&self.dir, &fetch, &download).await?;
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
            Ok(output) if output.success => self.done(),
            Ok(output) => Err(format!("The image could not be imported: {}", output.text)),
            Err(error) => Err(format!("The image could not be imported: {error}")),
        }
    }

    fn done(&self) -> Result<(), String> {
        let _ = std::fs::remove_file(self.requested());
        tracing::info!(target: "tools.vm", "sandbox installed");
        Ok(())
    }

    /// Removes containers left by a Draggy process that is gone, such as one that crashed.
    pub async fn sweep_runs(&self) {
        let args = ["list", "--all", "--format", "json"];
        let listed = match self.wslc_call(&args, wslc::ANSWER).await {
            Ok(listed) if listed.success => listed,
            _ => return,
        };
        let names = container_names(&listed.stdout);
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
        }
    }

    /// A pool whose containers start from this setup and stop after five idle minutes, each with the `.git` checks
    /// around it.
    pub fn pool(self: Arc<Self>) -> Arc<WindowsPool> {
        Pool::new(IDLE_STOP, move |vm| self.config(vm))
    }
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

/// PowerShell that starts WSL's install elevated, so Windows shows its UAC prompt, and passes its exit code on. A
/// declined prompt exits with DECLINED from the error's code: Start-Process would drop the code, and the words vary.
fn elevate_script(wsl: &Path, reason: Unavailable) -> String {
    let args = if reason == Unavailable::WslOld {
        "--update"
    } else {
        "--install --no-distribution"
    };
    format!(
        "$s = New-Object Diagnostics.ProcessStartInfo -Property @{{ FileName = '{}'; Arguments = '{args}'; \
         Verb = 'runas'; UseShellExecute = $true }}; try {{ $p = [Diagnostics.Process]::Start($s) }} \
         catch {{ $e = $_.Exception; while ($e -and $e -isnot [ComponentModel.Win32Exception]) {{ $e = $e.InnerException }}; \
         if ($e.NativeErrorCode -eq {DECLINED}) {{ exit {DECLINED} }}; throw }}; $p.WaitForExit(); exit $p.ExitCode",
        wsl.display().to_string().replace('\'', "''")
    )
}

/// Why the elevated install failed, from its exit code: Windows words the declined prompt in the user's language.
fn install_failure(code: Option<i32>, said: &str) -> String {
    if code == Some(DECLINED) {
        "Windows did not get administrator rights, so WSL was not installed.".into()
    } else {
        format!("WSL's installer failed: {said}")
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_image_is_named_after_the_pinned_tarball() {
        let setup = Setup::with_dirs(PathBuf::new(), PathBuf::new(), PathBuf::new());
        let image = setup.image().expect("pinned");
        let file = setup.download().expect("pinned").file;
        assert!(image.starts_with("draggy-sandbox:trixie-"), "{image}");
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
            "Windows did not get administrator rights, so WSL was not installed."
        );
        let english = "The operation was canceled by the user.";
        assert_eq!(
            install_failure(Some(1), english),
            format!("WSL's installer failed: {english}")
        );
        let script = elevate_script(Path::new("wsl.exe"), Unavailable::NoWsl);
        assert!(
            script.contains("if ($e.NativeErrorCode -eq 1223) { exit 1223 }; throw"),
            "{script}"
        );
    }

    #[test]
    fn the_install_is_elevated_by_full_path_and_an_old_wsl_is_updated() {
        let wsl = Path::new(r"C:\Windows\System32\wsl.exe");
        let install = elevate_script(wsl, Unavailable::NoWsl);
        assert!(
            install.contains(r"FileName = 'C:\Windows\System32\wsl.exe'"),
            "{install}"
        );
        assert!(
            install.contains("Arguments = '--install --no-distribution'; Verb = 'runas'"),
            "{install}"
        );
        assert!(
            elevate_script(wsl, Unavailable::WslOld)
                .contains("Arguments = '--update'; Verb = 'runas'")
        );
    }

    /// Stand-ins for WSL's and Windows' programs: shell scripts under the `.exe` names, each logging its call.
    #[cfg(unix)]
    mod fake {
        use super::*;
        use std::os::unix::fs::PermissionsExt;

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
            /// sources the body, since running a file just written can fail with "Text file busy" in parallel tests.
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
                std::fs::write(&path, script).expect("writes");
                std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755))
                    .expect("chmod");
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
        assert_eq!(error, "WSL is not installed yet.");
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
        let fetch = |_: Download, dest: PathBuf| async move {
            std::fs::write(dest, "image").map_err(|error| error.to_string())
        };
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
        assert_eq!(error, "WSL's installer failed: Le service ne répond pas.");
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
