//! The model's commands in a VM on Linux: one VM per project from core's pool, set up only after the user agrees.
//! Other systems answer `none` and keep the sandbox they have.

use std::path::Path;

use serde_json::Value;
#[cfg(not(target_os = "linux"))]
use serde_json::json;

#[cfg(target_os = "linux")]
mod linux {
    use std::collections::HashMap;
    use std::path::{Path, PathBuf};
    use std::sync::{Arc, LazyLock, Mutex, OnceLock};

    use draggy_tools::shell::{CommandRequest, run_in_vm};
    use draggy_tools::spawn::CancelToken;
    use draggy_tools::vm::linux::{Download, LinuxVm, Setup, Status};
    use draggy_tools::vm::pool::Pool;
    use serde_json::{Value, json};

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

    const LAUNCHER: &str = "draggy-sandbox";
    /// Told to the model when no VM can run its command, so it asks the user instead.
    const NOT_READY: &str = "The sandbox VM is not set up on this computer, so the command was not run. Ask with request_outside_sandbox to run it with the user's approval.";

    struct Vms {
        setup: Arc<Setup>,
        pool: Arc<Pool<LinuxVm>>,
    }

    static VMS: OnceLock<Vms> = OnceLock::new();
    static RUNS: LazyLock<Mutex<HashMap<String, CancelToken>>> =
        LazyLock::new(|| Mutex::new(HashMap::new()));

    /// Made on first use, inside the async runtime the idle watch needs.
    fn vms(data_dir: &Path, resource_dir: Option<&Path>) -> &'static Vms {
        VMS.get_or_init(|| {
            let launcher = super::super::sandbox::find_launcher(resource_dir, LAUNCHER);
            let setup = Arc::new(Setup::new(data_dir.join("sandbox").join("vm"), launcher));
            setup.sweep_runs();
            let pool = Arc::clone(&setup).pool();
            pool.watch_idle();
            Vms { setup, pool }
        })
    }

    pub fn status(data_dir: &Path, resource_dir: Option<&Path>) -> Value {
        let mut status = serde_json::to_value(vms(data_dir, resource_dir).setup.status())
            .unwrap_or_else(|_| json!({ "state": "none" }));
        status["network"] = json!(Setup::network_available());
        status
    }

    pub async fn install(data_dir: &Path, resource_dir: Option<&Path>) -> Value {
        let setup = &vms(data_dir, resource_dir).setup;
        match setup.install(fetch).await {
            Ok(()) => json!({ "success": true }),
            Err(error) => json!({ "success": false, "error": error }),
        }
    }

    async fn fetch(download: Download, dest: PathBuf) -> Result<(), String> {
        use std::io::Write;

        let failed = |error: &dyn std::fmt::Display| format!("{}: {error}", download.url);
        let mut response = reqwest::get(&download.url)
            .await
            .and_then(reqwest::Response::error_for_status)
            .map_err(|error| failed(&error))?;
        let mut file = std::fs::File::create(&dest).map_err(|error| failed(&error))?;
        while let Some(chunk) = response.chunk().await.map_err(|error| failed(&error))? {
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
        if vms.setup.status() != Status::Ready {
            return json!({ "success": false });
        }
        match vms.pool.prepare(root, network).await {
            Ok(()) => json!({ "success": true }),
            Err(error) => json!({ "success": false, "error": error.to_string() }),
        }
    }

    pub async fn run(data_dir: &Path, resource_dir: Option<&Path>, run: VmRun) -> Value {
        let vms = vms(data_dir, resource_dir);
        if vms.setup.status() != Status::Ready {
            return json!({ "success": false, "error": NOT_READY });
        }
        let cancel = CancelToken::new();
        if let Ok(mut runs) = RUNS.lock() {
            runs.insert(run.run_id.clone(), cancel.clone());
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
            }),
            Err(error) => json!({ "success": false, "error": error.to_string() }),
        }
    }

    pub fn cancel(run_id: &str) -> bool {
        let token = RUNS.lock().ok().and_then(|mut runs| runs.remove(run_id));
        token.map(|token| token.cancel()).is_some()
    }
}

/// Whether a VM can run commands here: `ready`, `missing` with the download size, `unavailable` with the reason, or
/// `none` off Linux. `network` says whether network on can work.
pub fn status(data_dir: &Path, resource_dir: Option<&Path>) -> Value {
    #[cfg(target_os = "linux")]
    return linux::status(data_dir, resource_dir);
    #[cfg(not(target_os = "linux"))]
    {
        let _ = (data_dir, resource_dir);
        json!({ "state": "none" })
    }
}

/// Downloads and sets up what is missing. The renderer calls it only after the user agreed.
pub async fn install(data_dir: &Path, resource_dir: Option<&Path>) -> Value {
    #[cfg(target_os = "linux")]
    return linux::install(data_dir, resource_dir).await;
    #[cfg(not(target_os = "linux"))]
    {
        let _ = (data_dir, resource_dir);
        json!({ "success": false })
    }
}

/// Boots the project's VM ahead of its first command.
pub async fn prepare(
    data_dir: &Path,
    resource_dir: Option<&Path>,
    root: &Path,
    network: bool,
) -> Value {
    #[cfg(target_os = "linux")]
    return linux::prepare(data_dir, resource_dir, root, network).await;
    #[cfg(not(target_os = "linux"))]
    {
        let _ = (data_dir, resource_dir, root, network);
        json!({ "success": false })
    }
}

#[cfg(target_os = "linux")]
pub use linux::{VmRun, cancel, run};

#[cfg(not(target_os = "linux"))]
pub fn cancel(_run_id: &str) -> bool {
    false
}
