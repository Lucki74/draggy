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
    use std::time::Duration;

    use draggy_tools::shell::{CommandRequest, NO_LIMIT_MS, run_in_vm};
    use draggy_tools::spawn::CancelToken;
    #[cfg(target_os = "linux")]
    use draggy_tools::vm::linux::{LinuxPool as HostPool, Setup};
    #[cfg(target_os = "macos")]
    use draggy_tools::vm::macos::{MacPool as HostPool, Setup};
    use draggy_tools::vm::setup::{Download, SandboxTier, Status, TierInfo};
    #[cfg(windows)]
    use draggy_tools::vm::windows::{Setup, WindowsPool as HostPool};
    use serde_json::{Value, json};

    use crate::terminals::tasks::{Exit, Manager};

    /// One command for the project's VM, as `commands:run` hands it over.
    pub struct VmRun {
        pub run_id: String,
        pub root: PathBuf,
        pub command: String,
        pub shell: Option<String>,
        pub timeout: Option<f64>,
        pub network: bool,
        pub on_output: Arc<dyn Fn(&str) + Send + Sync>,
    }

    #[cfg(not(windows))]
    const LAUNCHER: &str = "draggy-sandbox";
    /// A download that sends nothing for this long is given up.
    const STALL: Duration = Duration::from_secs(30);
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
            return json!({ "state": "macos" });
        }
        let ready = status == Status::Ready;
        let mut status = serde_json::to_value(status)
            .unwrap_or_else(|error| json!({ "state": "failed", "error": error.to_string() }));
        with_tiers(&mut status, setup.tier(), setup.tiers(), ready);
        #[cfg(windows)]
        if setup.resume_pending() {
            status["resume"] = json!(true);
        }
        status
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
        let picked = parse_tier(tier).and_then(|tier| vms.setup.set_tier(tier));
        match picked {
            Ok(()) => {
                if vms.setup.tier() != before && current(&vms.setup).await == Status::Ready {
                    vms.pool.retire_all();
                }
                json!({ "success": true })
            }
            Err(error) => json!({ "success": false, "error": error }),
        }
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
    /// one is in place, and stays when the download fails.
    pub async fn install(
        data_dir: &Path,
        resource_dir: Option<&Path>,
        tier: Option<&str>,
    ) -> Value {
        let vms = vms(data_dir, resource_dir);
        let before = (current(&vms.setup).await == Status::Ready).then(|| vms.setup.tier());
        let installed = match tier.map(parse_tier).transpose() {
            Ok(Some(tier)) => vms.setup.install_tier(tier, fetch).await,
            Ok(None) => vms.setup.install(fetch).await,
            Err(error) => Err(error),
        };
        match installed {
            Ok(()) => {
                // A VM of the tier before keeps its running commands, and the next one boots the new tier.
                if before != Some(vms.setup.tier()) {
                    vms.pool.retire_all();
                }
                json!({ "success": true })
            }
            Err(error) => json!({ "success": false, "error": error }),
        }
    }

    async fn fetch(download: Download, dest: PathBuf) -> Result<(), String> {
        fetch_within(download, dest, STALL).await
    }

    /// Fails when the server sends nothing for `stall` or more than the pinned size.
    async fn fetch_within(
        download: Download,
        dest: PathBuf,
        stall: Duration,
    ) -> Result<(), String> {
        use std::io::Write;

        let failed = |error: &dyn std::fmt::Display| format!("{}: {error}", download.url);
        let mut response = reqwest::Client::builder()
            .connect_timeout(stall)
            .read_timeout(stall)
            .build()
            .map_err(|error| failed(&error))?
            .get(&download.url)
            .send()
            .await
            .and_then(reqwest::Response::error_for_status)
            .map_err(|error| failed(&error))?;
        let mut file = std::fs::File::create(&dest).map_err(|error| failed(&error))?;
        let mut received = 0u64;
        while let Some(chunk) = response.chunk().await.map_err(|error| failed(&error))? {
            received += chunk.len() as u64;
            if received > download.size {
                return Err(failed(&format!(
                    "sent more than the pinned {} bytes",
                    download.size
                )));
            }
            file.write_all(&chunk).map_err(|error| failed(&error))?;
        }
        Ok(())
    }

    pub async fn prepare(
        data_dir: &Path,
        resource_dir: Option<&Path>,
        root: &Path,
        network: bool,
    ) -> Value {
        let vms = vms(data_dir, resource_dir);
        if current(&vms.setup).await != Status::Ready {
            return json!({ "success": false });
        }
        match vms.pool.prepare(root, network).await {
            Ok(()) => json!({ "success": true }),
            Err(error) => json!({ "success": false, "error": error.to_string() }),
        }
    }

    pub async fn run(data_dir: &Path, resource_dir: Option<&Path>, run: VmRun) -> Value {
        run_with(vms(data_dir, resource_dir), run, CancelToken::new()).await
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
        let cancel = CancelToken::new();
        // Registered before the task exists, so a Stop pressed while the VM boots is kept.
        if let Ok(mut runs) = RUNS.lock() {
            runs.insert(run_id.clone(), cancel.clone());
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
            let vms = vms(&data_dir, resource_dir.as_deref());
            let result = run_with(vms, run, cancel).await;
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

    async fn run_with(vms: &'static Vms, run: VmRun, cancel: CancelToken) -> Value {
        if let Err(refused) = ready_to_run(&run.run_id, &cancel, last(&vms.setup)).await {
            return refused;
        }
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
            &vms.pool,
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
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use std::io::{Read, Write};
        use std::net::TcpListener;
        use std::time::Instant;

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
            let listener = TcpListener::bind("127.0.0.1:0").expect("binds");
            let url = format!("http://{}/disk", listener.local_addr().expect("address"));
            std::thread::spawn(move || {
                let (mut stream, _) = listener.accept().expect("accepts");
                let mut request = [0u8; 4096];
                let _ = stream.read(&mut request);
                let head = format!("HTTP/1.1 200 OK\r\nContent-Length: {length}\r\n\r\n");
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
            )
            .await
            .expect_err("stalls");
            assert!(started.elapsed() < Duration::from_secs(3), "{error}");
        }

        #[tokio::test]
        async fn a_download_larger_than_its_pin_is_refused() {
            let dir = tempfile::tempdir().expect("temp dir");
            let error = fetch_within(
                serve(1000, vec![1; 1000]),
                dir.path().join("disk"),
                Duration::from_secs(5),
            )
            .await
            .expect_err("too much");
            assert!(error.contains("more than the pinned 100 bytes"), "{error}");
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
pub async fn install(data_dir: &Path, resource_dir: Option<&Path>, tier: Option<&str>) -> Value {
    host::install(data_dir, resource_dir, tier).await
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

pub use host::{VmRun, cancel, cancel_all, run, start_background, stop_all};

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
