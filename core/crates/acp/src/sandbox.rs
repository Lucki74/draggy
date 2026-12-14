//! The command sandbox for `draggy acp`: the same one the app uses, in the same data folder, set up by the app.
//! A libkrun VM on Linux, a Virtualization.framework VM on macOS, a WSL container on Windows.

use std::future::Future;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use draggy_tools::app_data;
use draggy_tools::shell::{CommandOutput, CommandRequest, ShellError, run_in_vm};
use draggy_tools::vm::git_guard::GitGuard;
#[cfg(target_os = "linux")]
use draggy_tools::vm::linux::{LinuxPool as HostPool, Setup};
#[cfg(target_os = "macos")]
use draggy_tools::vm::macos::{MacPool as HostPool, Setup};
use draggy_tools::vm::setup::{SandboxTier, Status, TierInfo, Unavailable};
#[cfg(windows)]
use draggy_tools::vm::windows::{Setup, WindowsPool as HostPool};
use tokio::runtime::Handle;

use crate::session::Notices;

/// The VM a session's commands go to.
#[derive(Clone)]
pub struct Vm {
    vms: Arc<Vms>,
    network: bool,
    notices: Notices,
    /// The packages of the tier the VM boots, for the prompt.
    tools: Vec<String>,
}

/// The session's pool. Stopped through it when the session ends, so each VM's session closes with its last git scan.
struct Vms {
    pool: Arc<HostPool>,
    runtime: Handle,
}

impl Drop for Vms {
    fn drop(&mut self) {
        block_on(&self.runtime, self.pool.stop_all());
    }
}

/// Waits for `future` on `runtime`, also from inside one of its tasks.
fn block_on<F: Future>(runtime: &Handle, future: F) -> F::Output {
    if Handle::try_current().is_ok() {
        tokio::task::block_in_place(|| runtime.block_on(future))
    } else {
        runtime.block_on(future)
    }
}

impl Vm {
    /// The Debian packages the VM's image comes with, so the prompt names them as the app's does.
    pub fn tools(&self) -> &[String] {
        &self.tools
    }

    pub async fn run(
        &self,
        project: &Path,
        request: CommandRequest,
    ) -> Result<CommandOutput, ShellError> {
        let result = run_in_vm(&self.vms.pool, project, self.network, request, None).await;
        self.notices
            .git(&GitGuard::global().notice_settled(project).await);
        result
    }
}

impl draggy_agent_tools::CommandRunner for Vm {
    fn run(
        &self,
        root: &Path,
        request: CommandRequest,
        _live: draggy_agent_tools::commands::Live,
    ) -> draggy_agent_tools::commands::RunFuture<'_> {
        let root = root.to_path_buf();
        Box::pin(async move {
            Vm::run(self, &root, request)
                .await
                .map(draggy_agent_tools::commands::Ran::ended)
        })
    }
}

/// `DRAGGY_SANDBOX_LAUNCHER`, else the launcher that ships with this program or with the installed app.
#[cfg(any(target_os = "linux", target_os = "macos"))]
fn launcher() -> Option<PathBuf> {
    if let Some(path) =
        std::env::var_os("DRAGGY_SANDBOX_LAUNCHER").filter(|value| !value.is_empty())
    {
        return Some(PathBuf::from(path));
    }
    launcher_for(&std::env::current_exe().ok()?, &installed())
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
fn launcher_for(program: &Path, installed: &[PathBuf]) -> Option<PathBuf> {
    Some(sandbox_dir(program, installed)?.join("draggy-sandbox"))
}

/// The launcher's folder: next to the program, else in the app resources found from the program's real path, so a
/// link in /usr/local/bin works too, else in the app installed in its usual place, for a draggy downloaded on its own
/// as an editor's agent registry does. Without a launcher anywhere, the program's own folder, which the error names.
#[cfg(any(target_os = "linux", target_os = "macos"))]
fn sandbox_dir(program: &Path, installed: &[PathBuf]) -> Option<PathBuf> {
    let here = program.canonicalize().ok()?.parent()?.to_path_buf();
    let found = std::iter::once(here.clone())
        .chain(
            beside(&here)
                .into_iter()
                .chain(installed.iter().cloned())
                .map(|resources| resources.join("sandbox")),
        )
        .find(|dir| dir.join("draggy-sandbox").exists());
    Some(found.unwrap_or(here))
}

/// `DRAGGY_KRUN_LIB_DIR`, else the `krun` folder beside the launcher.
#[cfg(target_os = "linux")]
fn lib_dir() -> Option<PathBuf> {
    if let Some(path) = std::env::var_os("DRAGGY_KRUN_LIB_DIR").filter(|value| !value.is_empty()) {
        return Some(PathBuf::from(path));
    }
    Some(launcher()?.parent()?.join("krun"))
}

/// The app's resource folders a program in `here` ships in: Draggy.app's Contents/Resources on macOS, lib/Draggy
/// beside the packages' /usr/bin on Linux, the install folder above bin on Windows.
fn beside(here: &Path) -> Vec<PathBuf> {
    let Some(install) = here.parent() else {
        return Vec::new();
    };
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    let resources = vec![
        install.join("Resources"),
        install.join("lib").join("Draggy"),
    ];
    #[cfg(windows)]
    let resources = vec![install.to_path_buf()];
    resources
}

/// The resource folders of the app installed in its usual places.
fn installed() -> Vec<PathBuf> {
    #[cfg(target_os = "macos")]
    let places = {
        let bundle = Path::new("Applications/Draggy.app/Contents/Resources");
        let home = std::env::var_os("HOME").filter(|value| !value.is_empty());
        std::iter::once(Path::new("/").join(bundle))
            .chain(home.map(|home| PathBuf::from(home).join(bundle)))
            .collect()
    };
    #[cfg(target_os = "linux")]
    let places = vec![
        PathBuf::from("/usr/lib/Draggy"),
        PathBuf::from("/usr/local/lib/Draggy"),
    ];
    #[cfg(windows)]
    let places = std::env::var_os("LOCALAPPDATA")
        .filter(|value| !value.is_empty())
        .map(|local| PathBuf::from(local).join("Draggy"))
        .into_iter()
        .collect();
    places
}

/// Draggy's documentation the app ships, which the VM mounts read-only; None without the app.
fn docs() -> Option<PathBuf> {
    docs_for(&std::env::current_exe().ok()?, &installed())
}

/// From the program's real path, the docs in the app resources it ships in, else in the installed app's.
fn docs_for(program: &Path, installed: &[PathBuf]) -> Option<PathBuf> {
    let here = program.canonicalize().ok()?.parent()?.to_path_buf();
    beside(&here)
        .into_iter()
        .chain(installed.iter().cloned())
        .map(|resources| resources.join("docs"))
        .find(|docs| docs.is_dir())
}

fn setup() -> Result<Setup, String> {
    let dir = app_data::data_dir(std::env::var_os("APPDATA"))?.join("sandbox");
    #[cfg(target_os = "linux")]
    let setup = Setup::new(dir.join("vm"), launcher(), lib_dir());
    #[cfg(target_os = "macos")]
    let setup = Setup::new(dir.join("vm"), launcher());
    #[cfg(windows)]
    let setup = Setup::new(dir.join("wsl"));
    Ok(setup.with_docs(docs()))
}

/// Linux and macOS look at files; Windows asks WSL, which takes the runtime.
fn current(setup: &Setup, runtime: &Handle) -> Status {
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    {
        let _ = runtime;
        setup.status()
    }
    #[cfg(windows)]
    block_on(runtime, setup.status())
}

fn megabytes(bytes: u64) -> u64 {
    bytes.div_ceil(1_000_000)
}

/// Why commands cannot go to the VM, in words for the editor.
fn reason(status: &Status) -> String {
    match status {
        Status::Ready => String::new(),
        Status::Missing { bytes } => format!(
            "the sandbox is not set up yet; the Draggy app downloads it ({} MB)",
            megabytes(*bytes)
        ),
        Status::NeedsWsl { reason, bytes } => format!(
            "{}; the Draggy app sets it up, which needs administrator rights and a restart, then downloads the sandbox ({} MB)",
            unavailable(*reason),
            megabytes(*bytes)
        ),
        Status::Unavailable { reason } => unavailable(*reason),
        Status::Failed { error } => format!("WSL failed: {error}"),
    }
}

fn unavailable(reason: Unavailable) -> String {
    match reason {
        Unavailable::Arch => "the sandbox does not run on this processor".to_owned(),
        Unavailable::NoKvm => {
            "/dev/kvm is missing; turn on virtualization in the firmware settings".to_owned()
        }
        Unavailable::KvmDenied => {
            "this user cannot open /dev/kvm; add yourself to the kvm group".to_owned()
        }
        Unavailable::NoHypervisor => {
            "virtualization is not available on this Mac; it may itself be a VM without nested virtualization"
                .to_owned()
        }
        Unavailable::LauncherBlocked => {
            "macOS did not let draggy-sandbox start; run draggy again to try once more".to_owned()
        }
        Unavailable::NoLauncher => {
            "draggy-sandbox is neither next to draggy nor in an installed Draggy app; set DRAGGY_SANDBOX_LAUNCHER to it".to_owned()
        }
        Unavailable::NoLibkrun => {
            "libkrun is not in a krun folder beside draggy-sandbox; set DRAGGY_KRUN_LIB_DIR to its folder"
                .to_owned()
        }
        Unavailable::NoZstd => {
            "the sandbox is not set up yet, and zstd, which unpacks its download, is not installed"
                .to_owned()
        }
        Unavailable::NoWsl => "WSL is not installed".to_owned(),
        Unavailable::WslOld => "WSL is too old for containers".to_owned(),
        Unavailable::NoVirtualization => {
            "WSL cannot start its VM; turn on virtualization in the firmware settings and Virtual Machine Platform in Windows features"
                .to_owned()
        }
        Unavailable::RestartPending => {
            "WSL works once Windows restarts; restart, then set up the sandbox in the Draggy app"
                .to_owned()
        }
    }
}

/// The project's VM, already booting, or the reason commands run on this computer instead.
pub fn open(
    runtime: &Handle,
    project: &Path,
    network: bool,
    notices: Notices,
) -> Result<Vm, String> {
    let setup = setup()?;
    let status = current(&setup, runtime);
    if status != Status::Ready {
        return Err(reason(&status));
    }
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    setup.sweep_runs();
    let tools = tier_tools(&setup.tiers(), setup.tier());
    let _inside = runtime.enter();
    let setup = Arc::new(setup);
    let pool = Arc::clone(&setup).pool();
    pool.watch_idle();
    // Booting while the model thinks keeps the first command from waiting for it.
    let booting = Arc::clone(&pool);
    let folder = project.to_path_buf();
    // A boot that fails here fails again at the first command, which reports it.
    runtime.spawn(async move {
        #[cfg(windows)]
        setup.sweep_runs().await;
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        drop(setup);
        let _ = booting.prepare(&folder, network).await;
    });
    Ok(Vm {
        vms: Arc::new(Vms {
            pool,
            runtime: runtime.clone(),
        }),
        network,
        notices,
        tools,
    })
}

/// The packages of `tier`, or none when the pin does not name it.
fn tier_tools(tiers: &[TierInfo], tier: SandboxTier) -> Vec<String> {
    tiers
        .iter()
        .find(|info| info.id == tier)
        .map(|info| info.packages.clone())
        .unwrap_or_default()
}

#[cfg(all(test, any(target_os = "linux", target_os = "macos")))]
mod tests {
    use super::*;

    /// The CLI inside Draggy.app, started through a link as from /usr/local/bin, finds the launcher in the bundle.
    #[test]
    fn a_linked_cli_in_the_app_finds_the_bundled_launcher() {
        let dir = tempfile::tempdir().expect("temp dir");
        let contents = dir.path().join("Draggy.app/Contents");
        let program = contents.join("MacOS/draggy");
        let bundled = contents.join("Resources/sandbox/draggy-sandbox");
        for file in [&program, &bundled] {
            std::fs::create_dir_all(file.parent().expect("folder")).expect("mkdir");
            std::fs::write(file, "").expect("writes");
        }
        let link = dir.path().join("draggy");
        std::os::unix::fs::symlink(&program, &link).expect("link");
        let found = launcher_for(&link, &[]).expect("found");
        assert_eq!(
            found.canonicalize().expect("exists"),
            bundled.canonicalize().expect("exists")
        );
        // A launcher next to the program, as in a build folder, comes first.
        let beside = contents.join("MacOS/draggy-sandbox");
        std::fs::write(&beside, "").expect("writes");
        assert_eq!(
            launcher_for(&link, &[]).expect("found"),
            beside.canonicalize().expect("exists")
        );
    }

    /// /usr/bin/draggy from the .deb and .rpm, and usr/bin/draggy in the AppImage, keep the launcher and libkrun in
    /// lib/Draggy/sandbox, where the app's resources go. A link to the program finds the same folder.
    #[test]
    fn the_packaged_cli_finds_the_launcher_in_the_apps_lib_folder() {
        let dir = tempfile::tempdir().expect("temp dir");
        let usr = dir.path().join("usr");
        let program = usr.join("bin/draggy");
        let sandbox = usr.join("lib/Draggy/sandbox");
        for file in [&program, &sandbox.join("draggy-sandbox")] {
            std::fs::create_dir_all(file.parent().expect("folder")).expect("mkdir");
            std::fs::write(file, "").expect("writes");
        }
        let link = dir.path().join("draggy");
        std::os::unix::fs::symlink(&program, &link).expect("link");
        for started in [&program, &link] {
            let found = sandbox_dir(started, &[]).expect("found");
            assert_eq!(
                found.canonicalize().expect("exists"),
                sandbox.canonicalize().expect("exists")
            );
        }
        // Without a launcher anywhere, the error names the program's own folder.
        std::fs::remove_file(sandbox.join("draggy-sandbox")).expect("rm");
        assert_eq!(
            sandbox_dir(&link, &[]).expect("found"),
            usr.join("bin").canonicalize().expect("exists")
        );
    }

    /// The packaged CLI finds the docs the app installed, through a link too, and runs without them when they are gone.
    #[cfg(target_os = "linux")]
    #[test]
    fn the_packaged_cli_finds_the_apps_docs() {
        let dir = tempfile::tempdir().expect("temp dir");
        let usr = dir.path().join("usr");
        let program = usr.join("bin/draggy");
        let docs = usr.join("lib/Draggy/docs");
        std::fs::create_dir_all(program.parent().expect("folder")).expect("mkdir");
        std::fs::write(&program, "").expect("writes");
        std::fs::create_dir_all(docs.join("en")).expect("mkdir");
        let link = dir.path().join("draggy");
        std::os::unix::fs::symlink(&program, &link).expect("link");
        let real = docs.canonicalize().expect("exists");
        assert_eq!(docs_for(&program, &[]), Some(real.clone()));
        assert_eq!(docs_for(&link, &[]), Some(real));
        std::fs::remove_dir_all(&docs).expect("rm");
        assert_eq!(docs_for(&link, &[]), None);
    }
    /// A draggy an editor downloaded into a folder of its own uses the launcher, libkrun and docs of the installed app,
    /// unless a launcher ships next to it.
    #[test]
    fn a_downloaded_cli_uses_the_installed_apps_launcher_and_docs() {
        let dir = tempfile::tempdir().expect("temp dir");
        let program = dir.path().join("editor/agents/draggy/draggy");
        let app = dir.path().join("lib/Draggy");
        let launcher = app.join("sandbox/draggy-sandbox");
        for file in [&program, &launcher] {
            std::fs::create_dir_all(file.parent().expect("folder")).expect("mkdir");
            std::fs::write(file, "").expect("writes");
        }
        std::fs::create_dir_all(app.join("docs/en")).expect("mkdir");
        let installed = [dir.path().join("missing"), app.clone()];
        assert_eq!(launcher_for(&program, &installed).expect("found"), launcher);
        assert_eq!(docs_for(&program, &installed), Some(app.join("docs")));
        // Without the app the error names the program's own folder, and the VM gets no docs.
        let here = program
            .parent()
            .expect("folder")
            .canonicalize()
            .expect("exists");
        assert_eq!(sandbox_dir(&program, &[]), Some(here.clone()));
        assert_eq!(docs_for(&program, &[]), None);
        // A launcher next to the program comes before the installed app's.
        std::fs::write(here.join("draggy-sandbox"), "").expect("writes");
        assert_eq!(sandbox_dir(&program, &installed), Some(here));
    }

    /// The places the app installs to: Draggy.app in /Applications or ~/Applications, lib/Draggy from the packages.
    #[test]
    fn the_installed_app_is_looked_for_where_it_installs() {
        let places = installed();
        #[cfg(target_os = "linux")]
        assert_eq!(
            places,
            [
                PathBuf::from("/usr/lib/Draggy"),
                PathBuf::from("/usr/local/lib/Draggy")
            ]
        );
        #[cfg(target_os = "macos")]
        assert_eq!(
            places.first(),
            Some(&PathBuf::from(
                "/Applications/Draggy.app/Contents/Resources"
            ))
        );
    }
}
