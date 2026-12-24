//! The model's commands in a sandbox: one per project from core's pool, a libkrun VM on Linux, a Virtualization
//! framework VM on an Apple silicon Mac and a WSL container on Windows, set up only after the user agrees.

use std::path::Path;

use draggy_tools::vm::git_guard::{GitGuard, GitOff, Notice};
use serde_json::{Value, json};

mod host {
    use std::collections::HashMap;
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::sync::{Arc, LazyLock, Mutex, OnceLock};
    use std::time::{Duration, Instant};

    use draggy_models::download::{Env, SystemEnv};
    use draggy_tools::shell::{CommandRequest, NO_LIMIT_MS, run_in_vm};
    use draggy_tools::spawn::CancelToken;
    use draggy_tools::vm::Sandbox;
    use draggy_tools::vm::docker::{self, DockerConfig, DockerPool};
    #[cfg(target_os = "linux")]
    use draggy_tools::vm::linux::{LinuxPool as HostPool, Setup};
    #[cfg(target_os = "macos")]
    use draggy_tools::vm::macos::{MacPool as HostPool, Setup};
    use draggy_tools::vm::pool::{IDLE_STOP, Pool};
    use draggy_tools::vm::setup::{
        Download, SandboxTier, SetupError, Status, TierInfo, space_needed,
    };
    use draggy_tools::vm::ssh::{self, SshConfig, SshPool, SyncHook};
    #[cfg(windows)]
    use draggy_tools::vm::windows::{Setup, WindowsPool as HostPool};
    use serde::{Deserialize, Serialize};
    use serde_json::{Value, json};

    use crate::terminals::tasks::{Exit, Manager};

    /// Records a file an SSH run changed and Draggy copied back: the file, its bytes before and after.
    pub type Recorder = Arc<dyn Fn(&Path, Option<&[u8]>, Option<&[u8]>) + Send + Sync>;

    /// One command for the project's sandbox, as `commands:run` hands it over.
    pub struct VmRun {
        pub run_id: String,
        pub root: PathBuf,
        pub command: String,
        pub shell: Option<String>,
        pub timeout: Option<f64>,
        pub network: bool,
        pub on_output: Arc<dyn Fn(&str) + Send + Sync>,
        /// Checkpoints what an SSH run changed, so Undo and Rewind take it back.
        pub record: Option<Recorder>,
    }

    /// Where commands run: the built-in VM or WSL container, a Docker container, or a host from `~/.ssh/config`.
    #[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
    #[serde(rename_all = "lowercase")]
    pub enum Backend {
        #[default]
        Vm,
        Docker,
        Ssh,
    }

    /// The backend the user picked in Settings, kept in `sandbox/backend.json`.
    #[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
    #[serde(rename_all = "camelCase", default)]
    pub struct Choice {
        pub backend: Backend,
        pub docker_image: Option<String>,
        pub ssh_host: Option<String>,
    }

    impl Choice {
        /// The pinned image unless the user named another.
        fn image(&self) -> String {
            self.docker_image
                .clone()
                .filter(|image| !image.trim().is_empty())
                .unwrap_or_else(|| docker::IMAGE.to_owned())
        }

        fn host(&self) -> Option<String> {
            self.ssh_host.clone().filter(|host| ssh::valid_host(host))
        }
    }

    struct Others {
        file: PathBuf,
        choice: Arc<Mutex<Choice>>,
        program: Option<PathBuf>,
        docker: Arc<DockerPool>,
        ssh: Arc<SshPool>,
    }

    static OTHERS: OnceLock<Others> = OnceLock::new();
    /// The recorder of the SSH run in each project, by its canonical path.
    static SYNCS: LazyLock<Mutex<HashMap<PathBuf, Recorder>>> =
        LazyLock::new(|| Mutex::new(HashMap::new()));

    #[cfg(not(windows))]
    const LAUNCHER: &str = "draggy-sandbox";
    /// A download that sends nothing for this long is given up.
    const STALL: Duration = Duration::from_secs(30);
    /// How often a running download reports how far it is.
    const PROGRESS_EVERY: Duration = Duration::from_millis(250);
    /// How long a removal waits for running commands before it gives up and leaves the files.
    const REMOVE_WAIT: Duration = Duration::from_secs(10);
    /// WSL's own install downloads its package, so it gets as long as the image import.
    #[cfg(windows)]
    const WSL_STEP: Duration = Duration::from_secs(30 * 60);
    /// Told to the model when no VM can run its command, so it asks the user instead.
    const NOT_READY: &str = "The sandbox VM is not set up on this computer, so the command was not run. Ask with request_outside_sandbox to run it with the user's approval.";
    /// For a sandbox that is set up but failed or did not answer, which Draggy checks again.
    const NOT_ANSWERING: &str = "The sandbox is not working, so the command was not run. Draggy checks it again in the background. Ask with request_outside_sandbox to run it with the user's approval.";

    struct Vms {
        setup: Arc<Setup>,
        pool: Arc<HostPool>,
    }

    static VMS: OnceLock<Vms> = OnceLock::new();
    /// Names a background run the window did not name.
    static NEXT_TASK: AtomicU64 = AtomicU64::new(1);
    /// Stops the download of the setup that runs now.
    static SETUP: Mutex<Option<CancelToken>> = Mutex::new(None);
    static RUNS: LazyLock<Mutex<HashMap<String, CancelToken>>> =
        LazyLock::new(|| Mutex::new(HashMap::new()));

    /// Made on first use, inside the async runtime the idle watch needs.
    fn vms(data_dir: &Path, resource_dir: Option<&Path>) -> &'static Vms {
        VMS.get_or_init(|| {
            let docs = super::super::launch::docs_root(resource_dir);
            #[cfg(target_os = "linux")]
            let setup = {
                let launcher = super::super::launch::find_launcher(resource_dir, LAUNCHER);
                let lib_dir = resource_dir.map(|dir| dir.join("sandbox").join("krun"));
                let setup = Setup::new(data_dir.join("sandbox").join("vm"), launcher, lib_dir)
                    .with_docs(docs);
                setup.sweep_runs();
                Arc::new(setup)
            };
            #[cfg(target_os = "macos")]
            let setup = {
                let launcher = super::super::launch::find_launcher(resource_dir, LAUNCHER);
                let setup =
                    Setup::new(data_dir.join("sandbox").join("vm"), launcher).with_docs(docs);
                setup.sweep_runs();
                Arc::new(setup)
            };
            #[cfg(windows)]
            let setup = {
                let setup =
                    Arc::new(Setup::new(data_dir.join("sandbox").join("wsl")).with_docs(docs));
                // Containers a crashed run left behind; the first boot does not wait for it.
                let sweeping = Arc::clone(&setup);
                tokio::spawn(async move { sweeping.sweep_runs().await });
                setup
            };
            let pool = Arc::clone(&setup).pool();
            pool.watch_idle();
            Vms { setup, pool }
        })
    }

    fn lock<T>(value: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
        value
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// The Docker and SSH pools, made on first use. Each boots with the choice as it is when a project's sandbox
    /// starts, and a change of choice retires the sandboxes booted before it.
    fn others(data_dir: &Path, resource_dir: Option<&Path>) -> &'static Others {
        OTHERS.get_or_init(|| {
            let file = data_dir.join("sandbox").join("backend.json");
            let choice = std::fs::read(&file)
                .ok()
                .and_then(|bytes| serde_json::from_slice::<Choice>(&bytes).ok())
                .unwrap_or_default();
            let choice = Arc::new(Mutex::new(choice));
            let program = docker::find_program();
            let docs = super::super::launch::docs_root(resource_dir);
            let docker = {
                let choice = Arc::clone(&choice);
                let program = program.clone().unwrap_or_else(|| PathBuf::from("docker"));
                Pool::new(IDLE_STOP, move |vm| DockerConfig {
                    vm,
                    program: program.clone(),
                    image: lock(&choice).image(),
                    docs: docs.clone(),
                })
            };
            docker.watch_idle();
            let ssh = {
                let choice = Arc::clone(&choice);
                let conflicts = data_dir.join("sandbox").join("ssh-conflicts");
                let hook = SyncHook(Arc::new(|project: &Path, file: &Path, before, after| {
                    let key = std::fs::canonicalize(project).unwrap_or_else(|_| project.into());
                    let recorder = lock(&SYNCS).get(&key).cloned();
                    if let Some(recorder) = recorder {
                        recorder(file, before, after);
                    }
                }));
                Pool::new(IDLE_STOP, move |vm| SshConfig {
                    vm,
                    host: lock(&choice).host().unwrap_or_default(),
                    ssh: ssh::find_ssh(),
                    tar: ssh::find_tar(),
                    conflicts: conflicts.clone(),
                    on_sync: Some(hook.clone()),
                })
            };
            ssh.watch_idle();
            Others {
                file,
                choice,
                program,
                docker,
                ssh,
            }
        })
    }

    /// Why Docker cannot run the next command, or None when its daemon answers and the image is here.
    async fn docker_problem(others: &Others, image: &str) -> Option<String> {
        let Some(program) = &others.program else {
            return Some("Docker is not installed.".to_owned());
        };
        if let Err(error) = docker::daemon(program).await {
            return Some(error);
        }
        (!docker::has_image(program, image).await).then(|| {
            "The Docker image is not downloaded yet. Download it in Settings, Sandbox.".to_owned()
        })
    }

    /// The backend choice with what Settings shows for it: Docker's state and the hosts in `~/.ssh/config`.
    pub async fn backend(data_dir: &Path, resource_dir: Option<&Path>) -> Value {
        let others = others(data_dir, resource_dir);
        let choice = lock(&others.choice).clone();
        let image = choice.image();
        let problem = docker_problem(others, &image).await;
        let hosts = std::env::home_dir()
            .map(|home| ssh::config_hosts(&home))
            .unwrap_or_default();
        json!({
            "choice": choice,
            "docker": {
                "installed": others.program.is_some(),
                "ready": problem.is_none(),
                "problem": problem,
                "image": image,
                "pinned": docker::IMAGE,
            },
            "sshHosts": hosts,
        })
    }

    /// Keeps the user's choice. A new image or host retires the sandboxes booted with the old one.
    pub fn set_backend(data_dir: &Path, resource_dir: Option<&Path>, choice: Choice) -> Value {
        if let Some(image) = choice
            .docker_image
            .as_deref()
            .filter(|image| !image.trim().is_empty())
            && !docker::valid_image(image)
        {
            return json!({ "success": false, "error": format!("{image} is not an image name Draggy accepts.") });
        }
        if let Some(host) = choice.ssh_host.as_deref()
            && !ssh::valid_host(host)
        {
            return json!({ "success": false, "error": format!("{host} is not a host name Draggy accepts.") });
        }
        let others = others(data_dir, resource_dir);
        let saved = serde_json::to_vec_pretty(&choice)
            .map_err(|error| error.to_string())
            .and_then(|bytes| {
                if let Some(parent) = others.file.parent() {
                    std::fs::create_dir_all(parent).map_err(|error| error.to_string())?;
                }
                std::fs::write(&others.file, bytes).map_err(|error| error.to_string())
            });
        if let Err(error) = saved {
            return json!({ "success": false, "error": error });
        }
        let before = std::mem::replace(&mut *lock(&others.choice), choice.clone());
        if before.image() != choice.image() {
            others.docker.retire_all();
        }
        if before.host() != choice.host() {
            others.ssh.retire_all();
        }
        json!({ "success": true })
    }

    /// Downloads the Docker image. The renderer calls it only after the user clicked to download it.
    pub async fn pull_docker(data_dir: &Path, resource_dir: Option<&Path>) -> Value {
        let others = others(data_dir, resource_dir);
        let Some(program) = &others.program else {
            return json!({ "success": false, "error": "Docker is not installed." });
        };
        let image = lock(&others.choice).image();
        match docker::pull(program, &image).await {
            Ok(()) => json!({ "success": true }),
            Err(error) => json!({ "success": false, "error": error }),
        }
    }

    /// Linux and macOS look at files; Windows asks WSL once per run of the app.
    async fn current(setup: &Setup) -> Status {
        #[cfg(not(windows))]
        return setup.status();
        #[cfg(windows)]
        return setup.status().await;
    }

    /// For a command: on Windows the last answer, so WSL that hangs refuses at once; the renderer and the button check again.
    async fn last(setup: &Setup) -> Status {
        #[cfg(not(windows))]
        return setup.status();
        #[cfg(windows)]
        return setup.last().await;
    }

    /// The status, and on Windows `resume` when the Draggy installer set up WSL and only the import is left, as after
    /// the restart WSL needs, so the renderer goes on with it. An Intel Mac answers `macos`. `fresh` asks WSL, or on a
    /// Mac the launcher, again at once, for the notice's button.
    pub async fn status(data_dir: &Path, resource_dir: Option<&Path>, fresh: bool) -> Value {
        let setup = &vms(data_dir, resource_dir).setup;
        #[cfg(not(target_os = "linux"))]
        if fresh {
            setup.forget();
        }
        #[cfg(target_os = "linux")]
        let _ = fresh;
        let status = current(setup).await;
        // No guest kernel is pinned for Intel Macs, so their commands keep asking first and running on the Mac.
        #[cfg(target_os = "macos")]
        if let Status::Unavailable {
            reason: draggy_tools::vm::setup::Unavailable::Arch,
        } = status
        {
            let mut status = json!({ "state": "macos" });
            with_backend(&mut status, data_dir, resource_dir).await;
            return status;
        }
        let ready = status == Status::Ready;
        let mut status = serde_json::to_value(status)
            .unwrap_or_else(|error| json!({ "state": "failed", "error": error.to_string() }));
        with_tiers(&mut status, setup.tier(), setup.tiers(), ready);
        #[cfg(windows)]
        if setup.resume_pending() {
            status["resume"] = json!(true);
        }
        with_backend(&mut status, data_dir, resource_dir).await;
        status
    }

    /// Where the next command runs. Docker that cannot run it, or SSH with no host, falls back to the built-in VM.
    enum Route {
        Vm { fallback: Option<String> },
        Docker,
        Ssh,
    }

    async fn route(others: &Others) -> Route {
        let choice = lock(&others.choice).clone();
        match choice.backend {
            Backend::Vm => Route::Vm { fallback: None },
            Backend::Docker => match docker_problem(others, &choice.image()).await {
                None => Route::Docker,
                Some(problem) => Route::Vm {
                    fallback: Some(problem),
                },
            },
            Backend::Ssh if choice.host().is_some() => Route::Ssh,
            Backend::Ssh => Route::Vm {
                fallback: Some("No SSH host is picked in Settings, Sandbox.".to_owned()),
            },
        }
    }

    /// Docker or SSH that can run commands makes the status `ready` whatever the VM's, kept as `vmState`.
    async fn with_backend(status: &mut Value, data_dir: &Path, resource_dir: Option<&Path>) {
        let others = others(data_dir, resource_dir);
        let (backend, fallback) = match route(others).await {
            Route::Vm { fallback } => ("vm", fallback),
            Route::Docker => ("docker", None),
            Route::Ssh => ("ssh", None),
        };
        status["backend"] = json!(backend);
        if let Some(fallback) = fallback {
            status["fallback"] = json!(fallback);
        }
        if backend != "vm" {
            status["vmState"] = status["state"].take();
            status["state"] = json!("ready");
        }
    }

    /// The chosen tier, the one booted once ready, and every tier with its tools, for Setup, Settings and the prompt.
    fn with_tiers(status: &mut Value, chosen: SandboxTier, tiers: Vec<TierInfo>, ready: bool) {
        status["selectedTier"] = json!(chosen);
        status["tier"] = if ready { json!(chosen) } else { Value::Null };
        status["tiers"] = json!(tiers);
    }

    /// Picks the tier the next setup downloads, without downloading. An unpublished tier is refused. A tier that is
    /// ready at once, as an image WSL imported before, retires the VMs of the tier before.
    pub async fn set_tier(data_dir: &Path, resource_dir: Option<&Path>, tier: &str) -> Value {
        let vms = vms(data_dir, resource_dir);
        let before = vms.setup.tier();
        let picked = parse_tier(tier)
            .map_err(SetupError::from)
            .and_then(|tier| vms.setup.set_tier(tier));
        match picked {
            Ok(()) => {
                if vms.setup.tier() != before && current(&vms.setup).await == Status::Ready {
                    vms.pool.retire_all();
                }
                json!({ "success": true })
            }
            Err(error) => failed(&error),
        }
    }

    /// `failure` holds the reason, which the renderer words for people; `error` is for the log.
    fn failed(error: &SetupError) -> Value {
        json!({ "success": false, "error": error.to_string(), "failure": error })
    }

    fn parse_tier(tier: &str) -> Result<SandboxTier, String> {
        SandboxTier::parse(tier).ok_or_else(|| format!("Unknown sandbox tier {tier}."))
    }

    /// Windows: the installer's WSL step, behind the UAC prompt. The renderer calls it only after the user agreed.
    pub async fn install_wsl(data_dir: &Path, resource_dir: Option<&Path>) -> Value {
        #[cfg(windows)]
        let result = {
            use draggy_tools::vm::windows::WslSetupError;
            let setup = &vms(data_dir, resource_dir).setup;
            let elevate = |wsl: PathBuf, args: &'static str| async move {
                super::super::elevate::run_program(&wsl, args, WSL_STEP).await
            };
            match setup.install_wsl_with(elevate).await {
                Err(WslSetupError::Declined) => {
                    return json!({ "success": false, "declined": true });
                }
                Err(WslSetupError::Offline(error)) => {
                    return json!({ "success": false, "offline": true, "error": error });
                }
                other => other.map_err(|error| error.to_string()),
            }
        };
        #[cfg(not(windows))]
        let result: Result<(), String> = {
            let _ = (data_dir, resource_dir);
            Err("WSL is only for Windows.".into())
        };
        match result {
            Ok(()) => json!({ "success": true }),
            Err(error) => json!({ "success": false, "error": error }),
        }
    }

    /// Sets up the chosen tier, or switches a sandbox to `tier`: the old tier keeps running commands until the new
    /// one is in place, and stays when the download fails. `on_progress` hears the bytes received and in all.
    pub async fn install(
        data_dir: &Path,
        resource_dir: Option<&Path>,
        tier: Option<&str>,
        on_progress: impl Fn(u64, u64) + Send + Sync,
    ) -> Value {
        let vms = vms(data_dir, resource_dir);
        let status = current(&vms.setup).await;
        let before = (status == Status::Ready).then(|| vms.setup.tier());
        let tier = match tier.map(parse_tier).transpose() {
            Ok(tier) => tier,
            Err(error) => return failed(&error.into()),
        };
        let image = image_bytes(&vms.setup.tiers(), tier.unwrap_or(vms.setup.tier()));
        let (needed, image) = match (&status, tier) {
            (Status::Ready, None) => (0, 0),
            (Status::Ready, Some(tier)) if Some(tier) == before => (0, 0),
            // Only the kernel files are left, which take what they download.
            (Status::Missing { bytes }, _) if *bytes < image => (*bytes, 0),
            _ => (space_needed(image), image),
        };
        let free = SystemEnv.free_bytes(data_dir);
        if let Some(free) = free.filter(|&free| free < needed) {
            return failed(&SetupError::DiskFull { needed, free });
        }
        let meter = Meter::new(image, on_progress);
        let stop = CancelToken::new();
        *lock(&SETUP) = Some(stop.clone());
        let fetch =
            |download: Download, dest: PathBuf| until_cancelled(&stop, meter.fetch(download, dest));
        let installed = match tier {
            Some(tier) => vms.setup.install_tier(tier, fetch).await,
            None => vms.setup.install(fetch).await,
        };
        *lock(&SETUP) = None;
        match installed {
            Ok(()) => {
                // A VM of the tier before keeps its running commands, and the next one boots the new tier.
                if before != Some(vms.setup.tier()) {
                    vms.pool.retire_all();
                }
                json!({ "success": true })
            }
            Err(error @ SetupError::DiskFull { .. }) => {
                let now = SystemEnv.free_bytes(data_dir);
                failed(&now.map_or(error, |free| SetupError::DiskFull { needed, free }))
            }
            Err(SetupError::Cancelled) => json!({ "success": false, "cancelled": true }),
            Err(error) => failed(&error),
        }
    }

    /// Stops the download of the running setup, which deletes what came of it. The check and the unpack after a download
    /// are not stopped. False when nothing was being set up.
    pub fn cancel_install() -> bool {
        let stop = lock(&SETUP).clone();
        stop.inspect(CancelToken::cancel).is_some()
    }

    async fn until_cancelled(
        stop: &CancelToken,
        download: impl Future<Output = Result<(), SetupError>>,
    ) -> Result<(), SetupError> {
        tokio::select! {
            () = stop.cancelled() => Err(SetupError::Cancelled),
            done = download => done,
        }
    }

    fn image_bytes(tiers: &[TierInfo], tier: SandboxTier) -> u64 {
        tiers
            .iter()
            .find(|info| info.id == tier)
            .and_then(|info| info.download_bytes)
            .unwrap_or(0)
    }

    /// Deletes the downloaded sandbox. Its VMs stop first, each once its running commands end.
    pub async fn remove(data_dir: &Path, resource_dir: Option<&Path>) -> Value {
        let vms = vms(data_dir, resource_dir);
        remove_once_stopped(&vms.pool, REMOVE_WAIT, vms.setup.remove()).await
    }

    /// Runs `delete` only when every VM has stopped within `wait`.
    async fn remove_once_stopped<B>(
        pool: &Pool<B>,
        wait: Duration,
        delete: impl Future<Output = Result<(), SetupError>>,
    ) -> Value
    where
        B: Sandbox + Send + Sync + 'static,
        B::Config: Send,
    {
        if !pool.stopped_within(wait).await {
            return json!({
                "success": false,
                "busy": true,
                "error": "A command is still running in the sandbox, so nothing was removed.",
            });
        }
        match delete.await {
            Ok(()) => json!({ "success": true }),
            Err(error) => failed(&error),
        }
    }

    /// The space the sandbox takes, null where the system does not say, and what is free beside it.
    pub fn storage(data_dir: &Path, resource_dir: Option<&Path>) -> Value {
        json!({
            "bytes": vms(data_dir, resource_dir).setup.stored(),
            "freeBytes": SystemEnv.free_bytes(data_dir),
        })
    }

    /// Adds up the files of one setup, so its progress runs once from nothing to all.
    struct Meter<P> {
        /// The image still to come after the kernel files, 0 when it is here already.
        image: u64,
        on_progress: P,
        /// Finished files by name: a source that fails its check is followed by the same file from the next.
        done: Mutex<HashMap<String, u64>>,
        reported: Mutex<Option<Instant>>,
    }

    impl<P: Fn(u64, u64) + Send + Sync> Meter<P> {
        fn new(image: u64, on_progress: P) -> Self {
            Self {
                image,
                on_progress,
                done: Mutex::new(HashMap::new()),
                reported: Mutex::new(None),
            }
        }

        async fn fetch(&self, download: Download, dest: PathBuf) -> Result<(), SetupError> {
            let (file, size) = (download.file.clone(), download.size);
            fetch_within(download, dest, STALL, |received| {
                self.report(&file, size, received);
            })
            .await?;
            lock(&self.done).insert(file, size);
            Ok(())
        }

        fn report(&self, file: &str, size: u64, received: u64) {
            let mut reported = lock(&self.reported);
            if received < size && reported.is_some_and(|at| at.elapsed() < PROGRESS_EVERY) {
                return;
            }
            *reported = Some(Instant::now());
            let done: u64 = lock(&self.done)
                .iter()
                .filter(|(name, _)| *name != file)
                .map(|(_, size)| size)
                .sum();
            // The image comes last, after the kernel files a Mac needs.
            let rest = if file.starts_with("draggy-sandbox-") {
                0
            } else {
                self.image
            };
            (self.on_progress)(done + received, done + size + rest);
        }
    }

    /// Fails when the server sends nothing for `stall` or more than the pinned size.
    async fn fetch_within(
        download: Download,
        dest: PathBuf,
        stall: Duration,
        on_received: impl Fn(u64),
    ) -> Result<(), SetupError> {
        use std::io::Write;

        let mut response = reqwest::Client::builder()
            .connect_timeout(stall)
            .read_timeout(stall)
            .build()
            .map_err(|error| error.to_string())?
            .get(&download.url)
            .send()
            .await
            .map_err(|error| SetupError::Offline {
                detail: error.to_string(),
            })?;
        let status = response.status().as_u16();
        if matches!(status, 404 | 410) {
            return Err(SetupError::NotPublished { tier: None });
        }
        if let Err(error) = response.error_for_status_ref() {
            return Err(SetupError::Server {
                status,
                detail: error.to_string(),
            });
        }
        let mut file = std::fs::File::create(&dest)?;
        let mut received = 0u64;
        while let Some(chunk) = response
            .chunk()
            .await
            .map_err(|error| SetupError::Interrupted {
                detail: error.to_string(),
            })?
        {
            received += chunk.len() as u64;
            if received > download.size {
                return Err(SetupError::Mismatch {
                    file: download.file,
                });
            }
            file.write_all(&chunk)?;
            on_received(received);
        }
        Ok(())
    }

    pub async fn prepare(
        data_dir: &Path,
        resource_dir: Option<&Path>,
        root: &Path,
        network: bool,
    ) -> Value {
        let others = others(data_dir, resource_dir);
        let prepared = match route(others).await {
            Route::Docker => others.docker.prepare(root, network).await,
            Route::Ssh => others.ssh.prepare(root, network).await,
            Route::Vm { .. } => {
                let vms = vms(data_dir, resource_dir);
                if current(&vms.setup).await != Status::Ready {
                    return json!({ "success": false });
                }
                vms.pool.prepare(root, network).await
            }
        };
        match prepared {
            Ok(()) => json!({ "success": true }),
            Err(error) => json!({ "success": false, "error": error.to_string() }),
        }
    }

    pub async fn run(data_dir: &Path, resource_dir: Option<&Path>, run: VmRun) -> Value {
        run_with(data_dir, resource_dir, run, CancelToken::new()).await
    }

    /// Starts `run` in the project's VM as a background task of `chat_id`. The process stays in the guest, its output
    /// goes to the task, and stopping the task kills it there.
    pub fn start_background(
        data_dir: &Path,
        resource_dir: Option<&Path>,
        run: VmRun,
        tasks: &Manager,
        chat_id: &str,
    ) -> Value {
        let run_id = if run.run_id.is_empty() {
            format!("vm-task-{}", NEXT_TASK.fetch_add(1, Ordering::Relaxed))
        } else {
            run.run_id.clone()
        };
        let shell = run.shell.clone().unwrap_or_else(|| "bash".to_owned());
        let token = CancelToken::new();
        // Registered before the task exists, so a Stop pressed while the VM boots is kept.
        if let Ok(mut runs) = RUNS.lock() {
            runs.insert(run_id.clone(), token.clone());
        }
        let kill_id = run_id.clone();
        let adopted = match tasks.adopt(chat_id, &run.command, &shell, "", move || {
            cancel(&kill_id);
        }) {
            Ok(adopted) => Arc::new(adopted),
            Err(error) => {
                cancel(&run_id);
                return json!({ "success": false, "error": error });
            }
        };
        let task = adopted.task.clone();
        let sink = Arc::clone(&adopted);
        let run = VmRun {
            run_id,
            timeout: Some(NO_LIMIT_MS),
            on_output: Arc::new(move |chunk: &str| sink.push(chunk)),
            ..run
        };
        let data_dir = data_dir.to_path_buf();
        let resource_dir = resource_dir.map(Path::to_path_buf);
        tauri::async_runtime::spawn(async move {
            let result = run_with(&data_dir, resource_dir.as_deref(), run, token).await;
            adopted.exit(exit_of(&result));
        });
        json!({
            "success": true,
            "background": true,
            "taskId": task.get("id").cloned().unwrap_or(Value::Null),
            "shell": shell,
            "task": task,
        })
    }

    /// How a background run ended, as the task manager records it.
    fn exit_of(result: &Value) -> Exit {
        Exit {
            code: result["exitCode"].as_i64(),
            signal: result["signal"].as_str().map(str::to_owned),
            error: result["error"].as_str().map(str::to_owned),
        }
    }

    async fn run_with(
        data_dir: &Path,
        resource_dir: Option<&Path>,
        run: VmRun,
        cancel: CancelToken,
    ) -> Value {
        let others = others(data_dir, resource_dir);
        // Registered before Docker's checks, so a Stop pressed during them is kept.
        if let Ok(mut runs) = RUNS.lock() {
            runs.insert(run.run_id.clone(), cancel.clone());
        }
        match route(others).await {
            Route::Docker => {
                if let Err(refused) =
                    ready_to_run(&run.run_id, &cancel, async { Status::Ready }).await
                {
                    return refused;
                }
                run_on(&others.docker, run, cancel).await
            }
            Route::Ssh => {
                if let Err(refused) =
                    ready_to_run(&run.run_id, &cancel, async { Status::Ready }).await
                {
                    return refused;
                }
                let key = std::fs::canonicalize(&run.root).unwrap_or_else(|_| run.root.clone());
                let recorder = run.record.clone();
                if let Some(recorder) = &recorder {
                    lock(&SYNCS).insert(key.clone(), Arc::clone(recorder));
                }
                let result = run_on(&others.ssh, run, cancel).await;
                let mut syncs = lock(&SYNCS);
                // Another chat's run in the same project may have taken the slot since.
                if let (Some(mine), Some(now)) = (&recorder, syncs.get(&key))
                    && Arc::ptr_eq(mine, now)
                {
                    syncs.remove(&key);
                }
                result
            }
            Route::Vm { fallback } => {
                let vms = vms(data_dir, resource_dir);
                if let Err(mut refused) = ready_to_run(&run.run_id, &cancel, last(&vms.setup)).await
                {
                    if let Some(fallback) = fallback {
                        refused["fallback"] = json!(fallback);
                    }
                    return refused;
                }
                let note = fallback
                    .map(|why| format!("[{why} The command ran in Draggy's own sandbox.]\n"));
                if let Some(note) = &note {
                    (run.on_output)(note);
                }
                let mut result = run_on(&vms.pool, run, cancel).await;
                if let Some(note) = note {
                    let output = result["output"].as_str().unwrap_or_default();
                    result["output"] = json!(format!("{note}{output}"));
                }
                result
            }
        }
    }

    /// Runs `run` in the project's sandbox from `pool` and answers as `commands:run` does.
    async fn run_on<B>(pool: &Pool<B>, run: VmRun, cancel: CancelToken) -> Value
    where
        B: Sandbox + Send + Sync + 'static,
        B::Config: Send,
    {
        let request = CommandRequest {
            cwd: run.root.clone(),
            command: run.command,
            shell: run.shell,
            timeout_ms: run.timeout,
            base_env: None,
            cancel,
            sandbox: None,
        };
        let on_output = run.on_output;
        let result = run_in_vm(
            pool,
            &run.root,
            run.network,
            request,
            Some(&|chunk: &str| on_output(chunk)),
        )
        .await;
        if let Ok(mut runs) = RUNS.lock() {
            runs.remove(&run.run_id);
        }
        let git_notice = super::git_notice(&run.root).await;
        match result {
            Ok(output) => json!({
                "success": output.success,
                "exitCode": output.exit_code,
                "signal": output.signal,
                "timedOut": output.timed_out,
                "cancelled": output.cancelled,
                "output": output.output,
                "truncated": output.truncated,
                "shell": output.shell,
                "durationMs": u64::try_from(output.duration.as_millis()).unwrap_or(u64::MAX),
                "gitNotice": git_notice,
            }),
            Err(error) => {
                json!({ "success": false, "error": error.to_string(), "gitNotice": git_notice })
            }
        }
    }

    /// Registers the run's Stop before the status wait, up to 90 s on Windows, so a Stop pressed during it is kept.
    async fn ready_to_run(
        run_id: &str,
        cancel: &CancelToken,
        status: impl std::future::Future<Output = Status>,
    ) -> Result<(), Value> {
        if let Ok(mut runs) = RUNS.lock() {
            runs.insert(run_id.to_owned(), cancel.clone());
        }
        let status = status.await;
        let refused = if status != Status::Ready {
            refusal(&status)
        } else if cancel.is_cancelled() {
            json!({ "success": false, "cancelled": true, "exitCode": null, "timedOut": false, "output": "" })
        } else {
            return Ok(());
        };
        if let Ok(mut runs) = RUNS.lock() {
            runs.remove(run_id);
        }
        Err(refused)
    }

    /// Why a command was not run, for the model, with the status the renderer words it from for the user.
    fn refusal(status: &Status) -> Value {
        let error = match status {
            Status::Failed { .. } => NOT_ANSWERING,
            _ => NOT_READY,
        };
        json!({ "success": false, "error": error, "sandbox": status })
    }

    pub fn cancel(run_id: &str) -> bool {
        let token = RUNS.lock().ok().and_then(|mut runs| runs.remove(run_id));
        token.map(|token| token.cancel()).is_some()
    }

    /// Cancels every command and leaves the VMs running.
    pub fn cancel_all() {
        let runs: Vec<CancelToken> = RUNS
            .lock()
            .map(|mut runs| runs.drain().map(|(_, token)| token).collect())
            .unwrap_or_default();
        for token in runs {
            token.cancel();
        }
    }

    /// Cancels every command, since the pool waits for running ones, then stops every VM, so none outlives the app.
    pub async fn stop_all() {
        cancel_all();
        if let Some(vms) = VMS.get() {
            vms.pool.stop_all().await;
        }
        if let Some(others) = OTHERS.get() {
            others.docker.stop_all().await;
            others.ssh.stop_all().await;
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use draggy_tools::spawn::CaptureLimits;
        use draggy_tools::vm::{ExecOutput, ExecRequest, SandboxError};
        use std::io::{Read, Write};
        use std::net::TcpListener;
        use std::time::Instant;

        #[test]
        fn a_choice_falls_back_to_the_pinned_image_and_drops_a_bad_host() {
            let choice: Choice = serde_json::from_value(
                json!({ "backend": "ssh", "dockerImage": " ", "sshHost": "-oProxyCommand=x" }),
            )
            .expect("choice");
            assert_eq!(choice.backend, Backend::Ssh);
            assert_eq!(choice.image(), docker::IMAGE);
            assert_eq!(choice.host(), None);
            let empty: Choice = serde_json::from_value(json!({})).expect("empty");
            assert_eq!(empty.backend, Backend::Vm);
        }

        #[test]
        fn a_sandbox_that_did_not_answer_is_not_called_missing() {
            let failed = Status::Failed {
                error: r"C:\Program Files\WSL\wslc.exe did not answer in 90 s".into(),
            };
            let refused = refusal(&failed);
            assert_eq!(refused["error"], NOT_ANSWERING);
            assert_eq!(refused["sandbox"]["state"], "failed");
            let missing = refusal(&Status::Missing { bytes: 1 });
            assert_eq!(missing["error"], NOT_READY);
            assert_eq!(missing["sandbox"]["state"], "missing");
        }

        #[test]
        fn the_status_names_the_chosen_tier_and_the_booted_one_only_once_ready() {
            let tiers = vec![TierInfo {
                id: SandboxTier::Standard,
                packages: vec!["git".into(), "ffmpeg".into()],
                download_bytes: None,
                pinned: false,
            }];
            let mut missing = serde_json::to_value(Status::Missing { bytes: 5 }).expect("json");
            with_tiers(&mut missing, SandboxTier::Minimal, tiers.clone(), false);
            assert_eq!(missing["state"], "missing");
            assert_eq!(missing["selectedTier"], "minimal");
            assert_eq!(missing["tier"], Value::Null);
            assert_eq!(
                missing["tiers"],
                json!([{ "id": "standard", "packages": ["git", "ffmpeg"], "downloadBytes": null, "pinned": false }])
            );
            let mut ready = serde_json::to_value(Status::Ready).expect("json");
            with_tiers(&mut ready, SandboxTier::Standard, tiers, true);
            assert_eq!(ready["tier"], "standard");
        }

        /// A sandbox whose command runs until it is cancelled.
        struct Endless;

        impl Sandbox for Endless {
            type Config = ();

            async fn start((): ()) -> Result<Self, SandboxError> {
                Ok(Self)
            }

            async fn exec(
                &self,
                _: &ExecRequest,
                cancel: &CancelToken,
                _: CaptureLimits,
            ) -> Result<ExecOutput, SandboxError> {
                cancel.cancelled().await;
                Err(SandboxError::Protocol("cancelled".into()))
            }

            async fn stop(self) {}
        }

        #[tokio::test]
        async fn a_removal_deletes_nothing_while_a_command_runs() {
            let pool = Pool::<Endless>::new(IDLE_STOP, |_| ());
            let cancel = CancelToken::new();
            let running = tokio::spawn({
                let (pool, cancel) = (Arc::clone(&pool), cancel.clone());
                async move {
                    let request = ExecRequest::default();
                    let limits = CaptureLimits::unbounded();
                    pool.exec(Path::new("/p"), false, &request, &cancel, limits)
                        .await
                }
            });
            tokio::time::sleep(Duration::from_millis(100)).await;
            let deleted = AtomicU64::new(0);
            let remove = |wait| {
                remove_once_stopped(&pool, Duration::from_millis(wait), async {
                    deleted.fetch_add(1, Ordering::SeqCst);
                    Ok(())
                })
            };
            for _ in 0..2 {
                assert_eq!(remove(200).await["busy"], true);
                assert_eq!(deleted.load(Ordering::SeqCst), 0);
            }
            cancel.cancel();
            assert_eq!(remove(5_000).await["success"], true);
            assert_eq!(deleted.load(Ordering::SeqCst), 1);
            assert!(running.await.expect("joins").is_err());
        }

        #[tokio::test]
        async fn stopping_cancels_every_vm_command() {
            let token = CancelToken::new();
            RUNS.lock()
                .expect("runs")
                .insert("run-1".into(), token.clone());
            stop_all().await;
            assert!(token.is_cancelled());
            assert!(!RUNS.lock().expect("runs").contains_key("run-1"));
        }

        #[tokio::test]
        async fn a_stop_during_the_status_check_is_kept() {
            let cancel = CancelToken::new();
            let checking = async {
                super::cancel("run-stopped-early");
                Status::Ready
            };
            let refused = ready_to_run("run-stopped-early", &cancel, checking)
                .await
                .expect_err("the command does not run");
            assert_eq!(refused["cancelled"], true);
            assert!(cancel.is_cancelled());
            assert!(!RUNS.lock().expect("runs").contains_key("run-stopped-early"));
        }

        #[tokio::test]
        async fn a_refused_run_leaves_no_stop_behind() {
            let refused = ready_to_run("run-refused", &CancelToken::new(), async {
                Status::Missing { bytes: 1 }
            })
            .await
            .expect_err("refused");
            assert_eq!(refused["error"], NOT_READY);
            assert!(!RUNS.lock().expect("runs").contains_key("run-refused"));
        }

        /// Answers one request with `length` as Content-Length, then `body`, then holds the connection open.
        fn serve(length: usize, body: Vec<u8>) -> Download {
            answer("200 OK", length, body)
        }

        fn answer(status: &'static str, length: usize, body: Vec<u8>) -> Download {
            let listener = TcpListener::bind("127.0.0.1:0").expect("binds");
            let url = format!("http://{}/disk", listener.local_addr().expect("address"));
            std::thread::spawn(move || {
                let (mut stream, _) = listener.accept().expect("accepts");
                let mut request = [0u8; 4096];
                let _ = stream.read(&mut request);
                let head = format!("HTTP/1.1 {status}\r\nContent-Length: {length}\r\n\r\n");
                let _ = stream.write_all(head.as_bytes());
                let _ = stream.write_all(&body);
                std::thread::sleep(Duration::from_secs(5));
            });
            Download {
                url,
                fallbacks: Vec::new(),
                file: "disk".into(),
                size: 100,
                sha256: String::new(),
            }
        }

        #[tokio::test]
        async fn a_stalled_download_fails() {
            let dir = tempfile::tempdir().expect("temp dir");
            let started = Instant::now();
            let error = fetch_within(
                serve(100, vec![1; 10]),
                dir.path().join("disk"),
                Duration::from_millis(300),
                |_| {},
            )
            .await
            .expect_err("stalls");
            assert!(started.elapsed() < Duration::from_secs(3), "{error}");
            assert!(matches!(error, SetupError::Interrupted { .. }), "{error:?}");
        }

        #[tokio::test]
        async fn a_download_the_user_stops_ends_at_once() {
            let dir = tempfile::tempdir().expect("temp dir");
            let stop = CancelToken::new();
            let download = fetch_within(
                serve(100, vec![1; 10]),
                dir.path().join("disk"),
                Duration::from_secs(30),
                |_| stop.cancel(),
            );
            let started = Instant::now();
            let error = until_cancelled(&stop, download).await.expect_err("stops");
            assert_eq!(error, SetupError::Cancelled);
            assert!(started.elapsed() < Duration::from_secs(5));
        }

        #[tokio::test]
        async fn a_download_larger_than_its_pin_is_refused() {
            let dir = tempfile::tempdir().expect("temp dir");
            let error = fetch_within(
                serve(1000, vec![1; 1000]),
                dir.path().join("disk"),
                Duration::from_secs(5),
                |_| {},
            )
            .await
            .expect_err("too much");
            assert!(matches!(error, SetupError::Mismatch { .. }), "{error:?}");
        }

        #[tokio::test]
        async fn each_way_a_download_fails_has_its_own_reason() {
            let dir = tempfile::tempdir().expect("temp dir");
            let fetch = async |download| {
                fetch_within(
                    download,
                    dir.path().join("disk"),
                    Duration::from_secs(2),
                    |_| {},
                )
                .await
                .expect_err("fails")
            };
            assert_eq!(
                fetch(answer("404 Not Found", 0, Vec::new())).await,
                SetupError::NotPublished { tier: None }
            );
            let busy = fetch(answer("503 Service Unavailable", 0, Vec::new())).await;
            assert!(
                matches!(busy, SetupError::Server { status: 503, .. }),
                "{busy:?}"
            );
            let closed = TcpListener::bind("127.0.0.1:0").expect("binds");
            let url = format!("http://{}/disk", closed.local_addr().expect("address"));
            drop(closed);
            let gone = fetch(Download {
                url,
                ..serve(1, Vec::new())
            })
            .await;
            assert!(matches!(gone, SetupError::Offline { .. }), "{gone:?}");
        }

        #[tokio::test]
        async fn progress_runs_once_over_all_the_files() {
            let dir = tempfile::tempdir().expect("temp dir");
            let heard = Mutex::new(Vec::new());
            let meter = Meter::new(100, |received, total| {
                lock(&heard).push((received, total));
            });
            let kernel = Download {
                file: "Image".into(),
                size: 40,
                ..serve(40, vec![1; 40])
            };
            let image = || Download {
                file: "draggy-sandbox-x.ext4.zst".into(),
                ..serve(100, vec![1; 100])
            };
            // The image comes twice, as when the first source's file fails its check.
            for download in [kernel, image(), image()] {
                let dest = dir.path().join(&download.file);
                meter.fetch(download, dest).await.expect("arrives");
            }
            let heard = lock(&heard);
            assert!(heard.contains(&(40, 140)), "{heard:?}");
            assert_eq!(heard.last(), Some(&(140, 140)), "{heard:?}");
            assert!(heard.iter().all(|&(_, total)| total == 140), "{heard:?}");
        }

        #[test]
        fn a_failure_carries_its_reason_for_the_renderer() {
            let answer = failed(&SetupError::NotPublished {
                tier: Some(SandboxTier::Standard),
            });
            assert_eq!(answer["success"], false);
            assert_eq!(
                answer["failure"],
                json!({ "reason": "notPublished", "tier": "standard" })
            );
        }
    }
}

/// What a sandbox did to git in `root`, once the scans in flight end, whether or not its VM runs now.
pub async fn git_notice(root: &Path) -> Value {
    notice_json(GitGuard::global().notice_settled(root).await)
}

/// Paths a notice names; `more` counts the rest, since a guest can make thousands and every command result carries it.
const NAMED: usize = 5;

/// One `reason` per way git can be off, so the renderer words each its own way.
fn notice_json(notice: Notice) -> Value {
    let git_off = notice.git_off.and_then(|off| match off {
        GitOff::Unpinned(path) => Some(json!({ "reason": "unpinned", "path": path })),
        GitOff::Unreadable { file, error } => {
            Some(json!({ "reason": "unreadable", "file": file, "error": error }))
        }
        // Only git's own plan gives it; a notice never does.
        GitOff::NoRepo => None,
    });
    let total = notice.planted.len() + notice.changed.len();
    let planted: Vec<_> = notice.planted.into_iter().take(NAMED).collect();
    let changed: Vec<_> = notice
        .changed
        .into_iter()
        .take(NAMED - planted.len())
        .collect();
    let more = total - planted.len() - changed.len();
    json!({ "planted": planted, "changed": changed, "more": more, "gitOff": git_off })
}

/// Whether a sandbox can run commands here: `ready`, `missing`, `needsWsl`, `unavailable`, `failed`, or `macos` on an Intel
/// Mac. All but `macos` carry `selectedTier`, `tier` once ready, and `tiers`. `fresh` asks WSL again at once.
pub async fn status(data_dir: &Path, resource_dir: Option<&Path>, fresh: bool) -> Value {
    host::status(data_dir, resource_dir, fresh).await
}

/// Downloads and sets up what is missing. The renderer calls it only after the user agreed, or to resume the setup
/// the Draggy installer began before Windows restarted. It never runs an administrator step.
pub async fn install(
    data_dir: &Path,
    resource_dir: Option<&Path>,
    tier: Option<&str>,
    on_progress: impl Fn(u64, u64) + Send + Sync,
) -> Value {
    host::install(data_dir, resource_dir, tier, on_progress).await
}

/// Picks the tier the next install downloads, without downloading. An unpublished tier is refused rather than set
/// up as another.
pub async fn set_tier(data_dir: &Path, resource_dir: Option<&Path>, tier: &str) -> Value {
    host::set_tier(data_dir, resource_dir, tier).await
}

/// Windows: installs or updates WSL as the Draggy installer does, behind the UAC prompt, only after the user agreed.
/// Answers `declined` when the user said No at the prompt, `offline` when Windows reported no internet.
pub async fn install_wsl(data_dir: &Path, resource_dir: Option<&Path>) -> Value {
    host::install_wsl(data_dir, resource_dir).await
}

/// Boots the project's VM ahead of its first command.
pub async fn prepare(
    data_dir: &Path,
    resource_dir: Option<&Path>,
    root: &Path,
    network: bool,
) -> Value {
    host::prepare(data_dir, resource_dir, root, network).await
}

pub use host::{
    Choice, Recorder, VmRun, backend, cancel, cancel_all, cancel_install, pull_docker, remove, run,
    set_backend, start_background, stop_all, storage,
};

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;

    #[test]
    fn each_reason_git_is_off_has_its_own_case() {
        let notice = |git_off| Notice {
            planted: vec![PathBuf::from("/p/.git")],
            changed: Vec::new(),
            git_off: Some(git_off),
        };
        let unpinned = notice_json(notice(GitOff::Unpinned(PathBuf::from("/p/.git"))));
        assert_eq!(unpinned["planted"], json!(["/p/.git"]));
        assert_eq!(
            unpinned["gitOff"],
            json!({ "reason": "unpinned", "path": "/p/.git" })
        );
        let unreadable = GitOff::Unreadable {
            file: PathBuf::from("/d/sandbox-git.json"),
            error: "bad".into(),
        };
        assert_eq!(
            notice_json(notice(unreadable))["gitOff"],
            json!({ "reason": "unreadable", "file": "/d/sandbox-git.json", "error": "bad" })
        );
        assert_eq!(notice_json(Notice::default())["gitOff"], Value::Null);
    }

    #[test]
    fn a_notice_names_five_paths_and_counts_the_rest() {
        let paths = |name: &str, count: usize| {
            (0..count)
                .map(|n| PathBuf::from(format!("/p/{name}{n}/.git")))
                .collect()
        };
        let many = notice_json(Notice {
            planted: paths("planted", 3),
            changed: paths("changed", 2997),
            git_off: None,
        });
        assert_eq!(many["planted"].as_array().map(Vec::len), Some(3));
        assert_eq!(
            many["changed"],
            json!(["/p/changed0/.git", "/p/changed1/.git"])
        );
        assert_eq!(many["more"], 2995);
        assert_eq!(notice_json(Notice::default())["more"], 0);
    }
}
