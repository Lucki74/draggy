//! One VM per project: started ahead of the first command, shared by every run in that project, stopped once idle.
//! Generic over the backend, so each OS only supplies how its VM is configured.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::time::{Duration, Instant};

use tokio::sync::OnceCell;

use super::{ExecOutput, ExecRequest, Sandbox, SandboxError, VmConfig};
use crate::spawn::{CancelToken, CaptureLimits};

/// How long a VM with nothing running stays up.
pub const IDLE_STOP: Duration = Duration::from_secs(5 * 60);
/// How long app exit waits for the VMs to stop.
const STOP_ALL: Duration = Duration::from_secs(if cfg!(test) { 1 } else { 10 });

struct Slot<B> {
    network: bool,
    vm: OnceCell<B>,
    busy: AtomicUsize,
    last_used: Mutex<Instant>,
}

/// Keeps the slot counted as busy while a start or a run holds it, so an idle stop leaves it alone.
struct Busy<B> {
    slot: Arc<Slot<B>>,
}

impl<B> Drop for Busy<B> {
    fn drop(&mut self) {
        if let Ok(mut last) = self.slot.last_used.lock() {
            *last = Instant::now();
        }
        self.slot.busy.fetch_sub(1, Ordering::SeqCst);
    }
}

pub struct Pool<B: Sandbox> {
    config: Box<dyn Fn(VmConfig) -> B::Config + Send + Sync>,
    idle: Duration,
    slots: Mutex<HashMap<PathBuf, Arc<Slot<B>>>>,
    leaving: Arc<AtomicUsize>,
}

/// Counts a VM that was let go until it has stopped.
struct Leaving(Arc<AtomicUsize>);

impl Leaving {
    fn new(count: &Arc<AtomicUsize>) -> Self {
        count.fetch_add(1, Ordering::SeqCst);
        Self(Arc::clone(count))
    }
}

impl Drop for Leaving {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

impl<B> Pool<B>
where
    B: Sandbox + Send + Sync + 'static,
    B::Config: Send,
{
    /// `config` turns the project and the network choice into what the backend boots with.
    pub fn new(
        idle: Duration,
        config: impl Fn(VmConfig) -> B::Config + Send + Sync + 'static,
    ) -> Arc<Self> {
        Arc::new(Self {
            config: Box::new(config),
            idle,
            slots: Mutex::new(HashMap::new()),
            leaving: Arc::default(),
        })
    }

    /// Stops a VM no new run can reach, once the runs that hold it end.
    fn let_go(&self, slot: Arc<Slot<B>>) -> tokio::task::JoinHandle<()> {
        let leaving = Leaving::new(&self.leaving);
        tokio::spawn(async move {
            stop_when_free(slot).await;
            drop(leaving);
        })
    }

    /// Stops idle VMs until the pool is dropped. Needs a Tokio runtime.
    pub fn watch_idle(self: &Arc<Self>) {
        let pool: Weak<Self> = Arc::downgrade(self);
        let tick = (self.idle / 5).clamp(Duration::from_millis(20), Duration::from_secs(30));
        tokio::spawn(async move {
            loop {
                tokio::time::sleep(tick).await;
                let Some(pool) = pool.upgrade() else { return };
                pool.stop_idle().await;
            }
        });
    }

    /// Takes the project's slot for a start or a run. A slot booted with the other network setting is retired.
    fn take(&self, project: &Path, network: bool) -> Busy<B> {
        let mut slots = self
            .slots
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        if slots
            .get(project)
            .is_some_and(|slot| slot.network != network)
            && let Some(old) = slots.remove(project)
        {
            self.let_go(old);
        }
        let slot = slots
            .entry(project.to_path_buf())
            .or_insert_with(|| {
                Arc::new(Slot {
                    network,
                    vm: OnceCell::new(),
                    busy: AtomicUsize::new(0),
                    last_used: Mutex::new(Instant::now()),
                })
            })
            .clone();
        slot.busy.fetch_add(1, Ordering::SeqCst);
        Busy { slot }
    }

    async fn vm<'a>(&self, busy: &'a Busy<B>, project: &Path) -> Result<&'a B, SandboxError> {
        busy.slot
            .vm
            .get_or_try_init(|| {
                let config = (self.config)(VmConfig {
                    project: project.to_path_buf(),
                    network: busy.slot.network,
                    vcpus: vcpus(),
                    ram_mib: RAM_MIB,
                });
                tracing::info!(target: "tools.vm", network = busy.slot.network, "vm starting");
                B::start(config)
            })
            .await
    }

    /// Starts the project's VM if it is not running, so the first command does not wait for the boot.
    pub async fn prepare(&self, project: &Path, network: bool) -> Result<(), SandboxError> {
        let busy = self.take(project, network);
        self.vm(&busy, project).await.map(|_| ())
    }

    /// Runs one command in the project's VM, starting it first when needed.
    pub async fn exec(
        &self,
        project: &Path,
        network: bool,
        request: &ExecRequest,
        cancel: &CancelToken,
        limits: CaptureLimits,
    ) -> Result<ExecOutput, SandboxError> {
        // A VM that is gone ran nothing, so the run goes once to a new one.
        match self
            .exec_once(project, network, request, cancel, limits)
            .await
        {
            Err(SandboxError::Gone(_)) => {
                self.exec_once(project, network, request, cancel, limits)
                    .await
            }
            result => result,
        }
    }

    async fn exec_once(
        &self,
        project: &Path,
        network: bool,
        request: &ExecRequest,
        cancel: &CancelToken,
        limits: CaptureLimits,
    ) -> Result<ExecOutput, SandboxError> {
        let busy = self.take(project, network);
        let vm = self.vm(&busy, project).await?;
        // A Stop or timeout during the boot must keep the command from ever reaching the guest.
        if cancel.is_cancelled() {
            return Ok(ExecOutput {
                exit: None,
                cancelled: true,
                stdout: Default::default(),
                stderr: Default::default(),
            });
        }
        let result = vm.exec(request, cancel, limits).await;
        // An agent that ended a run without an exit is gone too, as after `kill -9 -1` in the guest.
        if let Err(SandboxError::Agent(_) | SandboxError::Gone(_) | SandboxError::Protocol(_)) =
            &result
        {
            self.retire(project, &busy.slot);
        }
        result
    }

    /// Drops a slot whose VM died, so the next run boots a new one instead of failing the same way.
    fn retire(&self, project: &Path, dead: &Arc<Slot<B>>) {
        let mut slots = self
            .slots
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        if slots
            .get(project)
            .is_some_and(|slot| Arc::ptr_eq(slot, dead))
            && let Some(old) = slots.remove(project)
        {
            tracing::warn!(target: "tools.vm", "vm unreachable, retired");
            self.let_go(old);
        }
    }

    /// The projects with a VM running, for tests and diagnostics.
    pub fn running(&self) -> Vec<PathBuf> {
        let slots = self
            .slots
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        slots
            .iter()
            .filter(|(_, slot)| slot.vm.initialized())
            .map(|(project, _)| project.clone())
            .collect()
    }

    /// Stops every VM with nothing running that has been idle for the pool's limit.
    pub async fn stop_idle(&self) {
        let idle: Vec<Arc<Slot<B>>> = {
            let mut slots = self
                .slots
                .lock()
                .unwrap_or_else(|poison| poison.into_inner());
            let expired: Vec<PathBuf> = slots
                .iter()
                .filter(|(_, slot)| {
                    slot.busy.load(Ordering::SeqCst) == 0
                        && slot
                            .last_used
                            .lock()
                            .is_ok_and(|last| last.elapsed() >= self.idle)
                })
                .map(|(project, _)| project.clone())
                .collect();
            expired
                .iter()
                .filter_map(|project| slots.remove(project))
                .collect()
        };
        for slot in idle {
            tracing::info!(target: "tools.vm", "vm stopped after idling");
            let _ = self.let_go(slot).await;
        }
    }

    /// Lets every VM go once its running commands end, as after the sandbox switched tiers, so the next command
    /// boots from what the setup names now.
    pub fn retire_all(&self) {
        let all: Vec<Arc<Slot<B>>> = {
            let mut slots = self
                .slots
                .lock()
                .unwrap_or_else(|poison| poison.into_inner());
            slots.drain().map(|(_, slot)| slot).collect()
        };
        for slot in all {
            self.let_go(slot);
        }
    }

    /// Lets every VM go and waits until none is left, also those let go before this call. False when one still runs
    /// after `wait`.
    pub async fn stopped_within(&self, wait: Duration) -> bool {
        let stopping = async {
            loop {
                self.retire_all();
                if self.leaving.load(Ordering::SeqCst) == 0 {
                    return;
                }
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
        };
        tokio::time::timeout(wait, stopping).await.is_ok()
    }

    /// Stops every VM, for app exit. Gives up after STOP_ALL, since a hung backend or a boot in flight would hold
    /// quit; leftover VMs are swept at the next start.
    pub async fn stop_all(&self) {
        let all: Vec<Arc<Slot<B>>> = {
            let mut slots = self
                .slots
                .lock()
                .unwrap_or_else(|poison| poison.into_inner());
            slots.drain().map(|(_, slot)| slot).collect()
        };
        let stopping = async {
            for slot in all {
                stop_when_free(slot).await;
            }
        };
        if tokio::time::timeout(STOP_ALL, stopping).await.is_err() {
            tracing::warn!(target: "tools.vm", "vm stop gave up at exit");
        }
    }
}

const RAM_MIB: u32 = 2048;

/// Up to four cores, leaving the rest to the app and the model.
fn vcpus() -> u8 {
    std::thread::available_parallelism()
        .map(|cores| cores.get().min(4) as u8)
        .unwrap_or(1)
}

/// Waits for runs still holding a retired slot, then stops its VM.
async fn stop_when_free<B: Sandbox>(mut slot: Arc<Slot<B>>) {
    loop {
        match Arc::try_unwrap(slot) {
            Ok(owned) => {
                if let Some(vm) = owned.vm.into_inner() {
                    vm.stop().await;
                }
                return;
            }
            Err(shared) => {
                slot = shared;
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::AtomicBool;

    use super::*;
    use crate::vm::wire;

    #[derive(Default)]
    struct Log {
        starts: AtomicUsize,
        stops: AtomicUsize,
        execs: AtomicUsize,
        networks: Mutex<Vec<bool>>,
        slow_boot: AtomicBool,
        stuck_stop: AtomicBool,
    }

    /// Answers every run at once, or after a cancel when the command is `hang`.
    struct Fake {
        log: Arc<Log>,
    }

    impl Sandbox for Fake {
        type Config = (Arc<Log>, bool);

        async fn start((log, network): Self::Config) -> Result<Self, SandboxError> {
            log.starts.fetch_add(1, Ordering::SeqCst);
            log.networks.lock().expect("log").push(network);
            if log.slow_boot.load(Ordering::SeqCst) {
                tokio::time::sleep(Duration::from_millis(300)).await;
            }
            Ok(Self { log })
        }

        async fn exec(
            &self,
            request: &ExecRequest,
            cancel: &CancelToken,
            _: CaptureLimits,
        ) -> Result<ExecOutput, SandboxError> {
            self.log.execs.fetch_add(1, Ordering::SeqCst);
            // Gone on the first VM only, as after WSL forgot it.
            if request.command == "gone" && self.log.starts.load(Ordering::SeqCst) == 1 {
                return Err(SandboxError::Gone("not found".into()));
            }
            if request.command == "no exit" {
                return Err(SandboxError::Protocol("closed without an exit".into()));
            }
            if request.command == "unreachable" {
                return Err(SandboxError::Agent(
                    std::io::ErrorKind::ConnectionRefused.into(),
                ));
            }
            let cancelled = request.command == "hang";
            if cancelled {
                cancel.cancelled().await;
            }
            Ok(ExecOutput {
                exit: (!cancelled).then_some(wire::Exit {
                    code: Some(0),
                    signal: None,
                }),
                cancelled,
                stdout: Default::default(),
                stderr: Default::default(),
            })
        }

        async fn stop(self) {
            if self.log.stuck_stop.load(Ordering::SeqCst) {
                std::future::pending::<()>().await;
            }
            self.log.stops.fetch_add(1, Ordering::SeqCst);
        }
    }

    fn pool(idle: Duration) -> (Arc<Pool<Fake>>, Arc<Log>) {
        let log = Arc::new(Log::default());
        let config_log = log.clone();
        let pool = Pool::new(idle, move |vm: VmConfig| (config_log.clone(), vm.network));
        (pool, log)
    }

    fn run(command: &str) -> ExecRequest {
        ExecRequest {
            command: command.into(),
            ..ExecRequest::default()
        }
    }

    #[tokio::test]
    async fn one_vm_serves_every_run_in_a_project() {
        let (pool, log) = pool(IDLE_STOP);
        let project = Path::new("/p");
        pool.prepare(project, false).await.expect("starts");
        for _ in 0..3 {
            pool.exec(
                project,
                false,
                &run("true"),
                &CancelToken::new(),
                CaptureLimits::unbounded(),
            )
            .await
            .expect("runs");
        }
        pool.exec(
            Path::new("/q"),
            false,
            &run("true"),
            &CancelToken::new(),
            CaptureLimits::unbounded(),
        )
        .await
        .expect("runs");
        assert_eq!(log.starts.load(Ordering::SeqCst), 2);
        let mut running = pool.running();
        running.sort();
        assert_eq!(running, [PathBuf::from("/p"), PathBuf::from("/q")]);
    }

    #[tokio::test]
    async fn a_retired_vm_finishes_its_command_and_the_next_run_starts_a_new_one() {
        let (pool, log) = pool(IDLE_STOP);
        let project = Path::new("/p");
        pool.prepare(project, false).await.expect("starts");
        let cancel = CancelToken::new();
        let running = {
            let (pool, cancel) = (Arc::clone(&pool), cancel.clone());
            tokio::spawn(async move {
                pool.exec(
                    Path::new("/p"),
                    false,
                    &run("hang"),
                    &cancel,
                    CaptureLimits::unbounded(),
                )
                .await
            })
        };
        tokio::time::sleep(Duration::from_millis(100)).await;
        pool.retire_all();
        assert!(pool.running().is_empty());
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert_eq!(
            log.stops.load(Ordering::SeqCst),
            0,
            "not while its command runs"
        );
        pool.exec(
            project,
            false,
            &run("true"),
            &CancelToken::new(),
            CaptureLimits::unbounded(),
        )
        .await
        .expect("runs");
        assert_eq!(log.starts.load(Ordering::SeqCst), 2, "a new VM");
        cancel.cancel();
        running.await.expect("joins").expect("ends");
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert_eq!(
            log.stops.load(Ordering::SeqCst),
            1,
            "the old VM stops once free"
        );
    }

    #[tokio::test]
    async fn a_vm_let_go_earlier_still_counts_until_its_command_ends() {
        let (pool, log) = pool(IDLE_STOP);
        let cancel = CancelToken::new();
        let running = {
            let (pool, cancel) = (Arc::clone(&pool), cancel.clone());
            tokio::spawn(async move {
                pool.exec(
                    Path::new("/p"),
                    false,
                    &run("hang"),
                    &cancel,
                    CaptureLimits::unbounded(),
                )
                .await
            })
        };
        tokio::time::sleep(Duration::from_millis(100)).await;
        let wait = Duration::from_millis(200);
        assert!(!pool.stopped_within(wait).await);
        assert!(!pool.stopped_within(wait).await, "nor on a second try");
        cancel.cancel();
        assert!(pool.stopped_within(Duration::from_secs(5)).await);
        assert_eq!(log.stops.load(Ordering::SeqCst), 1);
        running.await.expect("joins").expect("ends");
    }

    #[tokio::test]
    async fn an_idle_vm_stops_and_the_next_run_starts_a_new_one() {
        let (pool, log) = pool(Duration::from_millis(100));
        pool.watch_idle();
        let project = Path::new("/p");
        pool.exec(
            project,
            false,
            &run("true"),
            &CancelToken::new(),
            CaptureLimits::unbounded(),
        )
        .await
        .expect("runs");
        tokio::time::sleep(Duration::from_millis(400)).await;
        assert_eq!(log.stops.load(Ordering::SeqCst), 1, "stopped once idle");
        assert!(pool.running().is_empty());
        pool.exec(
            project,
            false,
            &run("true"),
            &CancelToken::new(),
            CaptureLimits::unbounded(),
        )
        .await
        .expect("runs");
        assert_eq!(log.starts.load(Ordering::SeqCst), 2);
    }

    #[tokio::test]
    async fn a_running_command_keeps_its_vm_past_the_idle_limit() {
        let (pool, log) = pool(Duration::from_millis(50));
        pool.watch_idle();
        let cancel = CancelToken::new();
        let later = cancel.clone();
        let run_pool = pool.clone();
        let running = tokio::spawn(async move {
            run_pool
                .exec(
                    Path::new("/p"),
                    false,
                    &run("hang"),
                    &cancel,
                    CaptureLimits::unbounded(),
                )
                .await
        });
        tokio::time::sleep(Duration::from_millis(300)).await;
        assert_eq!(log.stops.load(Ordering::SeqCst), 0, "busy VMs are not idle");
        assert_eq!(
            pool.running(),
            [PathBuf::from("/p")],
            "and stay the project's VM"
        );
        later.cancel();
        let output = running.await.expect("joins").expect("ends");
        assert!(output.cancelled);
    }

    #[tokio::test]
    async fn a_stop_during_the_boot_never_sends_the_command() {
        let (pool, log) = pool(IDLE_STOP);
        log.slow_boot.store(true, Ordering::SeqCst);
        let cancel = CancelToken::new();
        let later = cancel.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(50)).await;
            later.cancel();
        });
        let output = pool
            .exec(
                Path::new("/p"),
                false,
                &run("rm -rf build"),
                &cancel,
                CaptureLimits::unbounded(),
            )
            .await
            .expect("ends");
        assert!(output.cancelled);
        assert_eq!(output.exit, None);
        assert_eq!(log.starts.load(Ordering::SeqCst), 1, "the boot finished");
        assert_eq!(log.execs.load(Ordering::SeqCst), 0, "the command never ran");
    }

    #[tokio::test]
    async fn exit_does_not_wait_forever_for_a_vm_that_will_not_stop() {
        let (pool, log) = pool(IDLE_STOP);
        log.stuck_stop.store(true, Ordering::SeqCst);
        pool.prepare(Path::new("/p"), false).await.expect("starts");
        let stopped = tokio::time::timeout(STOP_ALL * 3, pool.stop_all()).await;
        assert!(stopped.is_ok(), "stop_all gave up after its limit");
        assert!(pool.running().is_empty());
    }

    #[tokio::test]
    async fn changing_the_network_setting_boots_a_new_vm() {
        let (pool, log) = pool(IDLE_STOP);
        let project = Path::new("/p");
        pool.prepare(project, false).await.expect("starts");
        pool.exec(
            project,
            true,
            &run("true"),
            &CancelToken::new(),
            CaptureLimits::unbounded(),
        )
        .await
        .expect("runs");
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert_eq!(*log.networks.lock().expect("log"), [false, true]);
        assert_eq!(log.stops.load(Ordering::SeqCst), 1, "the old VM is stopped");
    }

    #[tokio::test]
    async fn an_unreachable_vm_is_replaced_on_the_next_run() {
        let (pool, log) = pool(IDLE_STOP);
        let project = Path::new("/p");
        let error = pool
            .exec(
                project,
                false,
                &run("unreachable"),
                &CancelToken::new(),
                CaptureLimits::unbounded(),
            )
            .await
            .expect_err("the failed run reports it");
        assert!(matches!(error, SandboxError::Agent(_)), "{error}");
        pool.exec(
            project,
            false,
            &run("true"),
            &CancelToken::new(),
            CaptureLimits::unbounded(),
        )
        .await
        .expect("runs");
        assert_eq!(log.starts.load(Ordering::SeqCst), 2, "a new VM booted");
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert_eq!(
            log.stops.load(Ordering::SeqCst),
            1,
            "the dead one is stopped"
        );
    }

    #[tokio::test]
    async fn a_vm_whose_agent_ended_a_run_without_an_exit_is_replaced() {
        let (pool, log) = pool(IDLE_STOP);
        let project = Path::new("/p");
        for (command, runs) in [("no exit", false), ("true", true)] {
            let output = pool
                .exec(
                    project,
                    false,
                    &run(command),
                    &CancelToken::new(),
                    CaptureLimits::unbounded(),
                )
                .await;
            assert_eq!(output.is_ok(), runs, "{command}");
        }
        assert_eq!(log.starts.load(Ordering::SeqCst), 2, "a new VM booted");
        assert_eq!(
            log.execs.load(Ordering::SeqCst),
            2,
            "a run that may have started is not run again"
        );
    }

    #[tokio::test]
    async fn a_run_in_a_vm_that_is_gone_goes_once_to_a_new_one() {
        let (pool, log) = pool(IDLE_STOP);
        let project = Path::new("/p");
        let output = pool
            .exec(
                project,
                false,
                &run("gone"),
                &CancelToken::new(),
                CaptureLimits::unbounded(),
            )
            .await
            .expect("runs in the new VM");
        assert_eq!(output.exit.and_then(|exit| exit.code), Some(0));
        assert_eq!(log.starts.load(Ordering::SeqCst), 2, "a new VM booted");
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert_eq!(
            log.stops.load(Ordering::SeqCst),
            1,
            "the gone one is stopped"
        );
    }
}
