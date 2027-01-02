//! The auxiliary engine: a second llama-server for summaries and small subagent turns, so the main model stays
//! loaded. It starts on the first request for an `aux:` model and stops after a few minutes idle.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use draggy_agent::agent_loop::AUX_CONTEXT;
use draggy_engine::aux_budget::{Footprint, Hardware, Placement, place};
use draggy_engine::cpu_topology::CpuTopology;
use draggy_engine::engine_host::EngineControl;
use draggy_engine::supervisor::{SpawnPlan, StartResult, Supervisor};
use tokio::sync::Mutex as AsyncMutex;

use super::embed_server::{failure_reason, free_port, gguf_names, resolve_model_file};
use super::net::local_client;
use super::{EngineSetup, locked};

const READY_TIMEOUT: Duration = Duration::from_secs(120);
const IDLE: Duration = Duration::from_secs(300);
const PING_TIMEOUT: Duration = Duration::from_secs(2);
const READY_PATH: &str = "/health";
const NO_ENGINE: &str = "The AI engine is not installed yet.";
const NOT_STARTED: &str = "The auxiliary engine did not start.";

/// What the auxiliary server is running: the file, where its layers sit, and its port.
#[derive(Clone, PartialEq, Eq)]
struct Served {
    file: String,
    placement: Placement,
    port: u16,
}

/// The auxiliary llama-server. Starts are serialised; the process stops after `IDLE` with no request running.
pub struct AuxServer {
    supervisor: Supervisor,
    served: Arc<Mutex<Option<Served>>>,
    generation: Arc<AtomicU64>,
    in_flight: Arc<AtomicUsize>,
    starting: AsyncMutex<()>,
    http: reqwest::Client,
}

/// A request's hold on the server: its port, and a count that keeps the idle timer off until it drops.
pub struct Lease {
    pub port: u16,
    _in_flight: InFlight,
}

struct InFlight(Arc<AtomicUsize>);

impl Drop for InFlight {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

impl Default for AuxServer {
    fn default() -> Self {
        Self::new()
    }
}

/// The model file an `aux:` model names, without the prefix and an optional `gguf:`.
pub fn aux_file(model: &str) -> &str {
    let name = model.strip_prefix("aux:").unwrap_or(model);
    name.strip_prefix("gguf:").unwrap_or(name)
}

/// Arguments for the server: a fixed window with a q8 cache, one slot, and every layer on the card or none.
pub fn server_args(file: &str, port: u16, cores: CpuTopology, placement: Placement) -> Vec<String> {
    let layers = if placement == Placement::Cpu {
        "0"
    } else {
        "99"
    };
    [
        "-m",
        file,
        "--port",
        &port.to_string(),
        "--host",
        "127.0.0.1",
        "-c",
        &AUX_CONTEXT.to_string(),
        "-ctk",
        "q8_0",
        "-ctv",
        "q8_0",
        "-ngl",
        layers,
        "--parallel",
        "1",
        "-t",
        &cores.performance.to_string(),
        "-tb",
        &cores.performance.max(cores.physical).to_string(),
        "--jinja",
    ]
    .iter()
    .map(|arg| (*arg).to_owned())
    .collect()
}

/// Where the auxiliary model goes beside the main model, from both files' sizes and the machine's memory.
pub fn placement_for(
    main: Option<(u64, u64)>,
    aux_bytes: u64,
    ram_gb: f64,
    vram_gb: f64,
) -> (Placement, Option<Footprint>, Footprint) {
    let main = main.map(|(bytes, context)| Footprint::of(bytes, None, context));
    let aux = Footprint::of(aux_bytes, None, AUX_CONTEXT as u64);
    let hardware = Hardware {
        ram_gb,
        vram_gb,
        unified: cfg!(all(target_os = "macos", target_arch = "aarch64")),
    };
    (place(main, aux, hardware), main, aux)
}

impl AuxServer {
    pub fn new() -> Self {
        Self {
            supervisor: Supervisor::new(),
            served: Arc::new(Mutex::new(None)),
            generation: Arc::new(AtomicU64::new(0)),
            in_flight: Arc::new(AtomicUsize::new(0)),
            starting: AsyncMutex::new(()),
            http: local_client(reqwest::Client::builder()),
        }
    }

    /// A hold on a server running `model`, started with its layers where `placement` says when it is not running.
    pub async fn lease(
        &self,
        binary: Option<PathBuf>,
        models_dir: &Path,
        cores: CpuTopology,
        model: &str,
        placement: Placement,
        setup: &EngineSetup,
    ) -> Result<Lease, String> {
        let wanted = aux_file(model);
        let file = resolve_model_file(&gguf_names(models_dir), wanted)
            .ok_or_else(|| format!("The auxiliary model {wanted} is not downloaded."))?;
        self.in_flight.fetch_add(1, Ordering::SeqCst);
        let hold = InFlight(Arc::clone(&self.in_flight));
        self.touch();

        let _turn = self.starting.lock().await;
        let port = match self.live_port(&file, placement).await {
            Some(port) => port,
            None => {
                let binary = binary.ok_or_else(|| NO_ENGINE.to_owned())?;
                self.launch(&binary, models_dir, &file, cores, placement, setup)
                    .await?
            }
        };
        Ok(Lease {
            port,
            _in_flight: hold,
        })
    }

    async fn live_port(&self, file: &str, placement: Placement) -> Option<u16> {
        let served = locked(&self.served).clone()?;
        if served.file != file || served.placement != placement || !self.supervisor.status().running
        {
            return None;
        }
        let healthy = self
            .http
            .get(format!("http://127.0.0.1:{}{READY_PATH}", served.port))
            .timeout(PING_TIMEOUT)
            .send()
            .await
            .is_ok_and(|response| response.status().is_success());
        healthy.then_some(served.port)
    }

    async fn launch(
        &self,
        binary: &Path,
        models_dir: &Path,
        file: &str,
        cores: CpuTopology,
        placement: Placement,
        setup: &EngineSetup,
    ) -> Result<u16, String> {
        self.stop().await;
        let port = free_port().ok_or_else(|| NOT_STARTED.to_owned())?;
        let path = models_dir.join(file);
        let plan = SpawnPlan {
            program: binary.to_path_buf(),
            args: server_args(&path.to_string_lossy(), port, cores, placement),
            cwd: binary.parent().map(Path::to_path_buf),
            env: setup
                .env
                .iter()
                .map(|(k, v)| (k.into(), v.into()))
                .collect(),
            port,
            ready_path: READY_PATH,
            model: file.to_owned(),
            timeout: READY_TIMEOUT,
        };
        match self.supervisor.start(plan).await {
            StartResult::Ready => {
                *locked(&self.served) = Some(Served {
                    file: file.to_owned(),
                    placement,
                    port,
                });
                Ok(port)
            }
            StartResult::Failed { output } | StartResult::TimedOut { output } => {
                Err(match failure_reason(&output) {
                    Some(reason) => format!("{NOT_STARTED} {reason}"),
                    None => NOT_STARTED.to_owned(),
                })
            }
        }
    }

    /// Restarts the idle clock; the timer stops the server only if no later use reset it and no request is running.
    fn touch(&self) {
        let generation = self.generation.fetch_add(1, Ordering::SeqCst) + 1;
        let latest = Arc::clone(&self.generation);
        let in_flight = Arc::clone(&self.in_flight);
        let served = Arc::clone(&self.served);
        let supervisor = self.supervisor.clone();
        tokio::spawn(async move {
            loop {
                tokio::time::sleep(IDLE).await;
                if latest.load(Ordering::SeqCst) != generation {
                    return;
                }
                if in_flight.load(Ordering::SeqCst) == 0 {
                    *locked(&served) = None;
                    supervisor.stop().await;
                    return;
                }
            }
        });
    }

    /// Whether the server is up.
    pub fn running(&self) -> bool {
        self.supervisor.status().running
    }

    /// The port it serves on, while it runs.
    pub fn port(&self) -> Option<u16> {
        locked(&self.served).as_ref().map(|served| served.port)
    }

    pub async fn stop(&self) {
        *locked(&self.served) = None;
        self.supervisor.stop().await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_prefix_comes_off_the_file_name() {
        assert_eq!(aux_file("aux:qwen3-1.7b.gguf"), "qwen3-1.7b.gguf");
        assert_eq!(aux_file("aux:gguf:small.gguf"), "small.gguf");
        assert_eq!(aux_file("small.gguf"), "small.gguf");
    }

    #[test]
    fn args_pick_layers_by_placement() {
        let cores = CpuTopology {
            logical: 16,
            physical: 8,
            performance: 6,
        };
        let cpu = server_args("m.gguf", 5000, cores, Placement::Cpu);
        let at = |args: &[String], flag: &str| {
            let i = args.iter().position(|a| a == flag).expect(flag);
            args[i + 1].clone()
        };
        assert_eq!(at(&cpu, "-ngl"), "0");
        assert_eq!(at(&cpu, "-c"), AUX_CONTEXT.to_string());
        assert_eq!(at(&cpu, "--host"), "127.0.0.1");
        assert_eq!(at(&cpu, "-tb"), "8");
        let gpu = server_args("m.gguf", 5000, cores, Placement::Gpu);
        assert_eq!(at(&gpu, "-ngl"), "99");
        assert!(gpu.contains(&"--jinja".to_owned()));
    }

    #[test]
    fn a_small_model_beside_a_big_one_goes_to_the_cpu() {
        let gb = 1024_u64.pow(3);
        let (placement, main, aux) = placement_for(Some((7 * gb, 32_768)), 2 * gb, 32.0, 8.0);
        assert!(main.is_some());
        assert!(aux.total_gb() > 2.0);
        let expected = if cfg!(all(target_os = "macos", target_arch = "aarch64")) {
            Placement::Gpu
        } else {
            Placement::Cpu
        };
        assert_eq!(placement, expected);
    }
}
