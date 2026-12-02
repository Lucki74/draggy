//! The command sandbox for the CLI: on Linux the same VM the app uses, in the same data folder, set up with
//! `draggy sandbox install`. Elsewhere commands run on this computer, as before.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use draggy_tools::shell::{CommandOutput, CommandRequest, ShellError, run_in_vm};
use draggy_tools::vm::linux::{Download, LinuxVm, Setup, Status, Unavailable};
use draggy_tools::vm::pool::Pool;
use tokio::runtime::Handle;

/// The VM a run's commands go to.
#[derive(Clone)]
pub struct Vm {
    pool: Arc<Pool<LinuxVm>>,
    network: bool,
}

impl Vm {
    pub async fn run(
        &self,
        project: &Path,
        request: CommandRequest,
    ) -> Result<CommandOutput, ShellError> {
        run_in_vm(&self.pool, project, self.network, request, None).await
    }
}

/// `$APPDATA/Draggy` when set, as the app reads it, else `$XDG_DATA_HOME/Draggy` or `~/.local/share/Draggy`.
fn sandbox_dir() -> Option<PathBuf> {
    let var = |name: &str| std::env::var_os(name).filter(|value| !value.is_empty());
    let base = var("APPDATA")
        .or_else(|| var("XDG_DATA_HOME"))
        .map(PathBuf::from)
        .or_else(|| var("HOME").map(|home| PathBuf::from(home).join(".local/share")))?;
    Some(base.join("Draggy").join("sandbox").join("vm"))
}

/// `DRAGGY_SANDBOX_LAUNCHER`, else `draggy-sandbox` next to this program.
fn launcher() -> Option<PathBuf> {
    if let Some(path) =
        std::env::var_os("DRAGGY_SANDBOX_LAUNCHER").filter(|value| !value.is_empty())
    {
        return Some(PathBuf::from(path));
    }
    Some(
        std::env::current_exe()
            .ok()?
            .parent()?
            .join("draggy-sandbox"),
    )
}

fn setup() -> Result<Setup, String> {
    let dir =
        sandbox_dir().ok_or("HOME is not set, so there is no data folder for the sandbox.")?;
    Ok(Setup::new(dir, launcher()))
}

fn megabytes(bytes: u64) -> u64 {
    bytes.div_ceil(1_000_000)
}

/// Why commands cannot go to the VM, in words for the terminal.
fn reason(status: &Status) -> String {
    match status {
        Status::Ready => String::new(),
        Status::Missing { bytes, .. } => format!(
            "the sandbox is not set up yet; `draggy sandbox install` downloads it ({} MB)",
            megabytes(*bytes)
        ),
        Status::Unavailable { reason } => match reason {
            Unavailable::Arch => "the sandbox does not run on this processor".to_owned(),
            Unavailable::NoKvm => {
                "/dev/kvm is missing; turn on virtualization in the firmware settings".to_owned()
            }
            Unavailable::KvmDenied => {
                "this user cannot open /dev/kvm; add yourself to the kvm group".to_owned()
            }
            Unavailable::NoLauncher => {
                "draggy-sandbox is not next to draggy; set DRAGGY_SANDBOX_LAUNCHER to it".to_owned()
            }
        },
    }
}

/// The project's VM, already booting, or the reason commands run on this computer instead.
pub fn open(runtime: &Handle, project: &Path, network: bool) -> Result<Vm, String> {
    let setup = setup()?;
    let status = setup.status();
    if status != Status::Ready {
        return Err(reason(&status));
    }
    if network && !Setup::network_available() {
        return Err("--network needs passt; install it with your package manager".to_owned());
    }
    setup.sweep_runs();
    let _inside = runtime.enter();
    let pool = Arc::new(setup).pool();
    pool.watch_idle();
    // Booting while the model thinks keeps the first command from waiting for it.
    let booting = Arc::clone(&pool);
    let folder = project.to_path_buf();
    // A boot that fails here fails again at the first command, which reports it.
    runtime.spawn(async move {
        let _ = booting.prepare(&folder, network).await;
    });
    Ok(Vm { pool, network })
}

/// `draggy sandbox`: what is set up and what is not.
pub fn status() -> u8 {
    match setup() {
        Ok(setup) => {
            let status = setup.status();
            if status == Status::Ready {
                println!(
                    "The sandbox is set up. Commands run in a VM that sees only the project folder."
                );
            } else {
                println!("Commands run on this computer: {}.", reason(&status));
            }
            if !Setup::network_available() {
                println!(
                    "--network is unavailable: it needs passt; install it with your package manager."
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

/// `draggy sandbox install`: fetches what is missing, from the releases or from `from`, a folder of the same files.
pub fn install(from: Option<&Path>) -> u8 {
    let setup = match setup() {
        Ok(setup) => setup,
        Err(error) => {
            eprintln!("draggy: {error}");
            return 1;
        }
    };
    match setup.status() {
        Status::Ready => {
            println!("The sandbox is already set up.");
            return 0;
        }
        Status::Unavailable { .. } => {
            eprintln!("draggy: {}.", reason(&setup.status()));
            return 1;
        }
        Status::Missing { .. } => {}
    }
    let runtime = match tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
    {
        Ok(runtime) => runtime,
        Err(error) => {
            eprintln!("draggy: Could not start the runtime: {error}");
            return 1;
        }
    };
    let from = from.map(Path::to_path_buf);
    let result = runtime.block_on(setup.install(|download: Download, dest: PathBuf| {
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
    }));
    match result {
        Ok(()) => {
            println!("The sandbox is set up.");
            0
        }
        Err(error) => {
            eprintln!("draggy: {error}");
            1
        }
    }
}

fn fetch(download: &Download, dest: &Path, from: Option<&Path>) -> Result<(), String> {
    if let Some(folder) = from {
        let source = folder.join(&download.file);
        return std::fs::copy(&source, dest)
            .map(|_| ())
            .map_err(|error| format!("{}: {error}", source.display()));
    }
    let mut response = reqwest::blocking::Client::builder()
        .timeout(None)
        .build()
        .and_then(|client| client.get(&download.url).send())
        .and_then(reqwest::blocking::Response::error_for_status)
        .map_err(|error| format!("{}: {error}", download.url))?;
    let mut file = std::fs::File::create(dest).map_err(|error| error.to_string())?;
    response
        .copy_to(&mut file)
        .map(|_| ())
        .map_err(|error| format!("{}: {error}", download.url))
}
