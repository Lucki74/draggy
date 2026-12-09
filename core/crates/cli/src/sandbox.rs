//! The command sandbox for the CLI: the same one the app uses, in the same data folder, set up with
//! `draggy sandbox install`. A libkrun VM on Linux, a Virtualization.framework VM on macOS, a WSL container on Windows.

use std::future::Future;
use std::io::{BufRead, Read};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use draggy_tools::app_data;
use draggy_tools::shell::{CommandOutput, CommandRequest, ShellError, run_in_vm};
use draggy_tools::vm::git_guard::GitGuard;
#[cfg(target_os = "linux")]
use draggy_tools::vm::linux::{LinuxPool as HostPool, Setup};
#[cfg(target_os = "macos")]
use draggy_tools::vm::macos::{MacPool as HostPool, Setup};
use draggy_tools::vm::setup::{Download, SandboxTier, Status, TierInfo, Unavailable};
#[cfg(windows)]
use draggy_tools::vm::windows::{Setup, WindowsPool as HostPool};
use tokio::runtime::Handle;

use crate::run::Notices;

/// The VM a run's commands go to.
#[derive(Clone)]
pub struct Vm {
    vms: Arc<Vms>,
    network: bool,
    notices: Notices,
    /// The packages of the tier the VM boots, for the prompt.
    tools: Vec<String>,
}

/// The run's pool. Stopped through it when the run ends, so each VM's session closes with its last git scan.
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

/// `DRAGGY_SANDBOX_LAUNCHER`, else the launcher that ships with this program.
#[cfg(any(target_os = "linux", target_os = "macos"))]
fn launcher() -> Option<PathBuf> {
    if let Some(path) =
        std::env::var_os("DRAGGY_SANDBOX_LAUNCHER").filter(|value| !value.is_empty())
    {
        return Some(PathBuf::from(path));
    }
    launcher_for(&std::env::current_exe().ok()?)
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
fn launcher_for(program: &Path) -> Option<PathBuf> {
    Some(sandbox_dir(program)?.join("draggy-sandbox"))
}

/// The launcher's folder, found from the program's real path so a link in /usr/local/bin works too: next to the
/// program, else Draggy.app's Contents/Resources/sandbox, else lib/Draggy/sandbox beside the packages' /usr/bin.
#[cfg(any(target_os = "linux", target_os = "macos"))]
fn sandbox_dir(program: &Path) -> Option<PathBuf> {
    let here = program.canonicalize().ok()?.parent()?.to_path_buf();
    let packaged = ["../Resources/sandbox", "../lib/Draggy/sandbox"].map(|dir| here.join(dir));
    let found = std::iter::once(here.clone())
        .chain(packaged)
        .find(|dir| dir.join("draggy-sandbox").exists());
    Some(found.unwrap_or(here))
}

/// `DRAGGY_KRUN_LIB_DIR`, else the `krun` folder beside the launcher.
#[cfg(target_os = "linux")]
fn lib_dir() -> Option<PathBuf> {
    if let Some(path) = std::env::var_os("DRAGGY_KRUN_LIB_DIR").filter(|value| !value.is_empty()) {
        return Some(PathBuf::from(path));
    }
    Some(sandbox_dir(&std::env::current_exe().ok()?)?.join("krun"))
}

/// Draggy's documentation the app ships beside this program, which the VM mounts read-only; None without the app.
fn docs() -> Option<PathBuf> {
    docs_for(&std::env::current_exe().ok()?)
}

/// From the program's real path: the app's resources are Contents/Resources on macOS, lib/Draggy beside the packages'
/// /usr/bin on Linux, and the folder above bin on Windows.
fn docs_for(program: &Path) -> Option<PathBuf> {
    let install = program
        .canonicalize()
        .ok()?
        .parent()?
        .parent()?
        .to_path_buf();
    #[cfg(target_os = "macos")]
    let docs = install.join("Resources").join("docs");
    #[cfg(target_os = "linux")]
    let docs = install.join("lib").join("Draggy").join("docs");
    #[cfg(windows)]
    let docs = install.join("docs");
    docs.is_dir().then_some(docs)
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

/// Why commands cannot go to the VM, in words for the terminal.
fn reason(status: &Status) -> String {
    match status {
        Status::Ready => String::new(),
        Status::Missing { bytes } => format!(
            "the sandbox is not set up yet; `draggy sandbox install` downloads it ({} MB)",
            megabytes(*bytes)
        ),
        Status::NeedsWsl { reason, bytes } => format!(
            "{}; `draggy sandbox install` sets it up, which needs administrator rights and a restart, then downloads the sandbox ({} MB)",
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
            "draggy-sandbox is not next to draggy; set DRAGGY_SANDBOX_LAUNCHER to it".to_owned()
        }
        Unavailable::NoLibkrun => {
            "libkrun is not in a krun folder next to draggy; set DRAGGY_KRUN_LIB_DIR to its folder"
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
            "WSL works once Windows restarts; restart, then run `draggy sandbox install` again"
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

fn runtime() -> Result<tokio::runtime::Runtime, String> {
    tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .map_err(|error| format!("Could not start the runtime: {error}"))
}

/// Where commands run once the sandbox is set up.
const READY: &str = if cfg!(windows) {
    "The sandbox is set up. Commands run in a WSL container that sees only the project folder, except in yolo."
} else {
    "The sandbox is set up. Commands run in a VM that sees only the project folder, except in yolo."
};

/// Where commands run until then. The CLI finds no shell on a stock Windows, so there it runs none.
const NOT_READY: &str = if cfg!(windows) {
    "The CLI runs no commands until the sandbox is set up"
} else {
    "Commands run on this computer"
};

/// `draggy sandbox`: what is set up and what is not, and the tier's pre-loaded tools.
pub fn status() -> u8 {
    let read = setup().and_then(|setup| {
        let status = current(&setup, runtime()?.handle());
        Ok((status, setup.tier(), setup.tiers()))
    });
    match read {
        Ok((status, tier, tiers)) => {
            if status == Status::Ready {
                println!("{READY}");
            } else {
                println!("{NOT_READY}: {}.", reason(&status));
            }
            if let Some(info) = tiers.iter().find(|info| info.id == tier) {
                println!(
                    "Tier: {}, with {}.",
                    tier.as_str(),
                    info.packages.join(", ")
                );
            }
            0
        }
        Err(error) => {
            eprintln!("draggy: {error}");
            1
        }
    }
}

/// `draggy sandbox tier`: every tier with its download, or with `tier` that one picked for the next install.
pub fn tier(tier: Option<SandboxTier>) -> u8 {
    let picked = setup().and_then(|setup| {
        if let Some(tier) = tier {
            setup.set_tier(tier)?;
        }
        Ok(tier_lines(&setup.tiers(), setup.tier()))
    });
    match picked {
        Ok(lines) => {
            println!("{lines}");
            if tier.is_some() {
                println!("`draggy sandbox install` downloads it unless it is set up already.");
            }
            0
        }
        Err(error) => {
            eprintln!("draggy: {error}");
            1
        }
    }
}

/// One line per tier: its name, its download or that it is not published, the chosen one marked, then its tools.
fn tier_lines(tiers: &[TierInfo], chosen: SandboxTier) -> String {
    tiers
        .iter()
        .map(|info| {
            let size = info.download_bytes.map_or_else(
                || "not published yet".to_owned(),
                |bytes| format!("{} MB", megabytes(bytes)),
            );
            let mark = if info.id == chosen { "*" } else { " " };
            format!(
                "{mark} {:<9}{size:<18}{}",
                info.id.as_str(),
                info.packages.join(", ")
            )
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// `draggy sandbox install`: on Windows first WSL, when the user says yes, then the image; elsewhere the image.
/// Files come from the releases or from `from`, a folder of the same files. `tier` is picked first, if given.
pub fn install(from: Option<&Path>, tier: Option<SandboxTier>) -> u8 {
    match install_steps(from, tier, &mut std::io::stdin().lock()) {
        Ok(message) => {
            println!("{message}");
            0
        }
        Err(error) => {
            eprintln!("draggy: {error}");
            1
        }
    }
}

fn install_steps(
    from: Option<&Path>,
    tier: Option<SandboxTier>,
    answers: &mut dyn BufRead,
) -> Result<String, String> {
    let setup = setup()?;
    let runtime = runtime()?;
    let from = from.map(Path::to_path_buf);
    let get = |download: Download, dest: PathBuf| {
        let from = from.clone();
        async move {
            eprintln!(
                "Getting {} ({} MB)",
                download.file,
                megabytes(download.size)
            );
            tokio::task::spawn_blocking(move || fetch(&download, &dest, from.as_deref()))
                .await
                .map_err(|error| error.to_string())?
        }
    };
    let mut status = current(&setup, runtime.handle());
    // A ready sandbox keeps its tier until the new one is in place. Otherwise the choice is saved before WSL's step,
    // so a tier that is not published asks nothing and installs nothing.
    match tier {
        Some(tier) if status == Status::Ready && tier != setup.tier() => {
            runtime.block_on(setup.install_tier(tier, get))?;
            return Ok(format!(
                "The sandbox is set up, with the {} tier.",
                tier.as_str()
            ));
        }
        Some(tier) if status != Status::Ready => {
            setup.set_tier(tier)?;
            status = current(&setup, runtime.handle());
        }
        _ => {}
    }
    if let Status::NeedsWsl { reason, bytes } = status {
        #[cfg(windows)]
        let install_wsl = || {
            runtime
                .block_on(setup.install_wsl())
                .map_err(|error| error.to_string())
        };
        #[cfg(not(windows))]
        let install_wsl = || Err("WSL is only for Windows.".to_owned());
        ask_then(reason, answers, install_wsl)?;
        status = current(&setup, runtime.handle());
        if status
            == (Status::Unavailable {
                reason: Unavailable::RestartPending,
            })
        {
            return Ok(format!(
                "WSL is installed. Restart Windows, then run `draggy sandbox install` again to download the sandbox ({} MB).",
                megabytes(bytes)
            ));
        }
    }
    match status {
        Status::Ready => {
            return Ok(format!(
                "The sandbox is already set up, with the {} tier.",
                setup.tier().as_str()
            ));
        }
        Status::Missing { .. } => {}
        other => return Err(format!("{}.", reason(&other))),
    }
    runtime.block_on(setup.install(get))?;
    Ok(format!(
        "The sandbox is set up, with the {} tier.",
        setup.tier().as_str()
    ))
}

/// Runs `install_wsl`, the step behind Windows' administrator prompt, only once the user answered yes.
fn ask_then(
    reason: Unavailable,
    answers: &mut dyn BufRead,
    install_wsl: impl FnOnce() -> Result<(), String>,
) -> Result<(), String> {
    let doing = if reason == Unavailable::WslOld {
        "Updating"
    } else {
        "Installing"
    };
    eprint!(
        "{doing} WSL needs administrator rights: Windows asks for them, and Windows needs a restart afterwards. Go ahead? [y/N] "
    );
    let mut answer = String::new();
    answers
        .read_line(&mut answer)
        .map_err(|error| error.to_string())?;
    if !matches!(answer.trim().to_lowercase().as_str(), "y" | "yes") {
        return Err("Nothing was installed.".to_owned());
    }
    install_wsl()
}

/// A download that sends nothing for this long is given up.
const STALL: Duration = Duration::from_secs(30);

fn fetch(download: &Download, dest: &Path, from: Option<&Path>) -> Result<(), String> {
    if let Some(folder) = from {
        let source = folder.join(&download.file);
        return std::fs::copy(&source, dest)
            .map(|_| ())
            .map_err(|error| format!("{}: {error}", source.display()));
    }
    fetch_url(&download.url, download.size, dest, STALL)
}

/// Fails when the server sends nothing for `stall` or more than `size` bytes, the pinned size.
fn fetch_url(url: &str, size: u64, dest: &Path, stall: Duration) -> Result<(), String> {
    let failed = |error: &dyn std::fmt::Display| format!("{url}: {error}");
    // The blocking client applies its timeout to each read, so a slow but steady download still finishes.
    let response = reqwest::blocking::Client::builder()
        .timeout(stall)
        .build()
        .and_then(|client| client.get(url).send())
        .and_then(reqwest::blocking::Response::error_for_status)
        .map_err(|error| failed(&error))?;
    let mut file = std::fs::File::create(dest).map_err(|error| error.to_string())?;
    let copied =
        std::io::copy(&mut response.take(size + 1), &mut file).map_err(|error| failed(&error))?;
    if copied > size {
        return Err(failed(&format!("sent more than the pinned {size} bytes")));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use std::net::TcpListener;
    use std::time::Instant;

    /// Answers one request with `length` as Content-Length, then `pieces` of `body` with `pause` after each, then
    /// holds the connection open for a while.
    fn serve(length: usize, body: Vec<u8>, pieces: usize, pause: Duration) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").expect("binds");
        let url = format!("http://{}/disk", listener.local_addr().expect("address"));
        std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().expect("accepts");
            let mut request = [0u8; 4096];
            let _ = stream.read(&mut request);
            let head = format!("HTTP/1.1 200 OK\r\nContent-Length: {length}\r\n\r\n");
            let _ = stream.write_all(head.as_bytes());
            for piece in body.chunks(body.len().div_ceil(pieces)) {
                let _ = stream.write_all(piece);
                let _ = stream.flush();
                std::thread::sleep(pause);
            }
            std::thread::sleep(Duration::from_secs(5));
        });
        url
    }

    /// The CLI inside Draggy.app, started through a link as from /usr/local/bin, finds the launcher in the bundle.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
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
        let found = launcher_for(&link).expect("found");
        assert_eq!(
            found.canonicalize().expect("exists"),
            bundled.canonicalize().expect("exists")
        );
        // A launcher next to the program, as in a build folder, comes first.
        let beside = contents.join("MacOS/draggy-sandbox");
        std::fs::write(&beside, "").expect("writes");
        assert_eq!(
            launcher_for(&link).expect("found"),
            beside.canonicalize().expect("exists")
        );
    }

    /// /usr/bin/draggy from the .deb and .rpm, and usr/bin/draggy in the AppImage, keep the launcher and libkrun in
    /// lib/Draggy/sandbox, where the app's resources go. A link to the program finds the same folder.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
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
            let found = sandbox_dir(started).expect("found");
            assert_eq!(
                found.canonicalize().expect("exists"),
                sandbox.canonicalize().expect("exists")
            );
        }
        // Without a launcher anywhere, the error names the program's own folder.
        std::fs::remove_file(sandbox.join("draggy-sandbox")).expect("rm");
        assert_eq!(
            sandbox_dir(&link).expect("found"),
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
        assert_eq!(docs_for(&program), Some(real.clone()));
        assert_eq!(docs_for(&link), Some(real));
        std::fs::remove_dir_all(&docs).expect("rm");
        assert_eq!(docs_for(&link), None);
    }

    #[test]
    fn a_stalled_download_fails_and_a_slow_one_finishes() {
        let dir = tempfile::tempdir().expect("temp dir");
        let dest = dir.path().join("disk");
        let url = serve(100, vec![1; 10], 1, Duration::from_secs(5));
        let started = Instant::now();
        let error = fetch_url(&url, 100, &dest, Duration::from_millis(300)).expect_err("stalls");
        assert!(started.elapsed() < Duration::from_secs(3), "{error}");

        let url = serve(100, vec![1; 100], 10, Duration::from_millis(100));
        fetch_url(&url, 100, &dest, Duration::from_millis(300)).expect("trickles in");
        assert_eq!(std::fs::read(&dest).expect("read").len(), 100);
    }

    #[test]
    fn wsl_is_installed_only_after_a_yes() {
        for answer in ["", "n\n", "no\n", "later\n"] {
            let mut ran = false;
            let result = ask_then(Unavailable::NoWsl, &mut answer.as_bytes(), || {
                ran = true;
                Ok(())
            });
            assert!(!ran, "{answer:?}");
            assert_eq!(result, Err("Nothing was installed.".to_owned()));
        }
        for answer in ["y\n", "YES\n"] {
            let mut ran = false;
            ask_then(Unavailable::WslOld, &mut answer.as_bytes(), || {
                ran = true;
                Ok(())
            })
            .expect("installs");
            assert!(ran, "{answer:?}");
        }
    }

    /// `--from` with a locally built file, as testers use between a pin change and the next release.
    #[test]
    fn a_file_from_a_folder_is_checked_against_its_pin_and_left_in_place() {
        let folder = tempfile::tempdir().expect("temp dir");
        let local = folder.path().join("root.ext4.zst");
        std::fs::write(&local, "disk").expect("writes");
        let pinned = |sha256: &str| Download {
            url: "https://example.invalid/b-1/root.ext4.zst".into(),
            fallbacks: vec!["https://example.invalid/latest/root.ext4.zst".into()],
            file: "root.ext4.zst".into(),
            size: 4,
            sha256: sha256.into(),
        };
        let fetch_from_folder = |download: Download, dest: PathBuf| {
            let from = folder.path().to_path_buf();
            async move { fetch(&download, &dest, Some(&from)) }
        };
        let check = |download| {
            let dir = tempfile::tempdir().expect("temp dir");
            let result =
                runtime()
                    .expect("runtime")
                    .block_on(draggy_tools::vm::setup::fetch_checked(
                        dir.path(),
                        &fetch_from_folder,
                        &download,
                    ));
            (result.map(|part| std::fs::read(part).expect("read")), dir)
        };

        let (good, _dir) = check(pinned(
            "1044dec7206e8d7c9fbb4ae8f766668406d2567fc7fc1a160a9d4700fcf8f8e9",
        ));
        assert_eq!(good, Ok(b"disk".to_vec()));

        let (bad, dir) = check(pinned(
            "d9298a10d1b0735837dc4bd85dac641b0f3cef27a47e5d53a54f2f3f5b2fcffa",
        ));
        let error = bad.expect_err("refused");
        assert!(
            error.contains("does not match its pinned SHA-256"),
            "{error}"
        );
        assert_eq!(
            std::fs::read_dir(dir.path()).expect("list").count(),
            0,
            "no copy is kept"
        );
        assert_eq!(std::fs::read(&local).expect("still there"), b"disk");
    }

    #[test]
    fn the_tier_list_marks_the_chosen_one_and_an_unpublished_one() {
        let info = |id, download_bytes: Option<u64>, packages: &[&str]| TierInfo {
            id,
            packages: packages.iter().map(|name| (*name).to_owned()).collect(),
            download_bytes,
            pinned: download_bytes.is_some(),
        };
        let lines = tier_lines(
            &[
                info(SandboxTier::Minimal, Some(153_468_470), &["git", "npm"]),
                info(SandboxTier::Standard, None, &["git", "ffmpeg"]),
            ],
            SandboxTier::Minimal,
        );
        assert_eq!(
            lines,
            "* minimal  154 MB            git, npm\n  standard not published yet git, ffmpeg"
        );
    }

    #[test]
    fn a_download_larger_than_its_pin_is_refused() {
        let dir = tempfile::tempdir().expect("temp dir");
        let url = serve(1000, vec![1; 1000], 1, Duration::ZERO);
        let error = fetch_url(&url, 100, &dir.path().join("disk"), Duration::from_secs(5))
            .expect_err("too much");
        assert!(error.contains("more than the pinned 100 bytes"), "{error}");
    }
}
