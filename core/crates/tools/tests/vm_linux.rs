//! Installs the sandbox from a local copy of the pinned root disk, then runs commands through the pool as the
//! command tool does. Runs only when DRAGGY_SANDBOX_FILES (a folder holding that file), DRAGGY_KRUN_LAUNCHER and
//! DRAGGY_KRUN_LIB_DIR are set; the network-on test also needs the system passt.
#![cfg(target_os = "linux")]

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use draggy_tools::shell::{CommandOutput, CommandRequest, run_in_vm};
use draggy_tools::spawn::CancelToken;
use draggy_tools::vm::linux::{LinuxVm, Setup, Status};
use draggy_tools::vm::pool::Pool;

static INSTALL: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// A setup installed once into the test target's temp folder, or None when the variables are not set.
async fn installed() -> Option<Arc<Setup>> {
    let (Some(files), Some(launcher), Some(lib_dir)) = (
        std::env::var_os("DRAGGY_SANDBOX_FILES").map(PathBuf::from),
        std::env::var_os("DRAGGY_KRUN_LAUNCHER").map(PathBuf::from),
        std::env::var_os("DRAGGY_KRUN_LIB_DIR").map(PathBuf::from),
    ) else {
        eprintln!(
            "skipped: set DRAGGY_SANDBOX_FILES, DRAGGY_KRUN_LAUNCHER and DRAGGY_KRUN_LIB_DIR to boot a VM"
        );
        return None;
    };
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("vm-setup");
    let setup = Setup::new(dir.clone(), Some(launcher), Some(lib_dir));
    let _one = INSTALL.lock().await;
    if setup.status() != Status::Ready {
        let started = Instant::now();
        setup
            .install(|download, dest| {
                let source = files.join(&download.file);
                async move {
                    std::fs::copy(&source, &dest)
                        .map(|_| ())
                        .map_err(|error| format!("{}: {error}", source.display()))
                }
            })
            .await
            .expect("installs from the pinned files");
        eprintln!("install: {} ms", started.elapsed().as_millis());
        let disk = std::fs::read_dir(&dir)
            .expect("installed")
            .flatten()
            .find(|entry| entry.file_name().to_string_lossy().ends_with(".ext4"))
            .expect("a root disk")
            .metadata()
            .expect("stat");
        assert!(
            std::os::unix::fs::MetadataExt::blocks(&disk) * 512 < disk.len() / 2,
            "the root disk stays sparse"
        );
    }
    assert_eq!(setup.status(), Status::Ready);
    Some(Arc::new(setup))
}

fn command(project: &Path, text: &str) -> CommandRequest {
    CommandRequest {
        cwd: project.to_path_buf(),
        command: text.into(),
        shell: None,
        timeout_ms: Some(60_000.0),
        base_env: None,
        cancel: CancelToken::new(),
        sandbox: None,
    }
}

async fn run(pool: &Pool<LinuxVm>, project: &Path, network: bool, text: &str) -> CommandOutput {
    run_in_vm(pool, project, network, command(project, text), None)
        .await
        .expect("runs")
}

#[tokio::test]
async fn commands_run_in_the_guest_and_see_only_the_project() {
    let Some(setup) = installed().await else {
        return;
    };
    let pool = setup.pool();
    let project = tempfile::tempdir().expect("temp dir");
    let outside = tempfile::tempdir().expect("temp dir");
    std::fs::write(project.path().join("inside.txt"), "inside").expect("writes");
    std::fs::write(outside.path().join("secret.txt"), "host-only-text").expect("writes");

    let started = Instant::now();
    pool.prepare(project.path(), false).await.expect("boots");
    eprintln!("copy and boot: {} ms", started.elapsed().as_millis());
    let output = run(
        &pool,
        project.path(),
        false,
        "cat /etc/os-release; uname -a",
    )
    .await;
    assert!(
        output.output.contains("Debian GNU/Linux"),
        "{}",
        output.output
    );
    let host = std::fs::read_to_string("/proc/sys/kernel/hostname").unwrap_or_default();
    assert!(!host.trim().is_empty() && !output.output.contains(host.trim()));

    let inside = run(
        &pool,
        project.path(),
        false,
        "cat inside.txt && echo made > made.txt",
    )
    .await;
    assert_eq!(inside.output, "inside");
    assert_eq!(
        std::fs::read_to_string(project.path().join("made.txt")).expect("written through"),
        "made\n"
    );
    let secret = outside.path().join("secret.txt");
    let escape = run(
        &pool,
        project.path(),
        false,
        &format!("cat {}", secret.display()),
    )
    .await;
    assert!(
        !escape.success,
        "a host file outside the project is not there"
    );
    assert!(
        !escape.output.contains("host-only-text"),
        "{}",
        escape.output
    );
    let mounts = run(
        &pool,
        project.path(),
        false,
        "grep virtiofs /proc/mounts | cut -d' ' -f2",
    )
    .await;
    assert_eq!(
        mounts.output.trim(),
        "/mnt/project",
        "the project is the only host share"
    );
    pool.stop_all().await;
}

#[tokio::test]
async fn the_guest_root_is_thrown_away_with_the_vm() {
    let Some(setup) = installed().await else {
        return;
    };
    let pool = setup.pool();
    let project = tempfile::tempdir().expect("temp dir");
    run(
        &pool,
        project.path(),
        false,
        "echo kept > /root/note && sync",
    )
    .await;
    assert!(
        run(&pool, project.path(), false, "cat /root/note")
            .await
            .success
    );
    pool.stop_all().await;
    let again = run(&pool, project.path(), false, "cat /root/note").await;
    assert!(!again.success, "a new VM starts from a clean root");
    pool.stop_all().await;
}

#[tokio::test]
async fn timeout_and_cancel_stop_a_guest_command() {
    let Some(setup) = installed().await else {
        return;
    };
    let pool = setup.pool();
    let project = tempfile::tempdir().expect("temp dir");
    pool.prepare(project.path(), false).await.expect("boots");
    let mut slow = command(project.path(), "echo started; sleep 30");
    slow.timeout_ms = Some(1_000.0);
    let started = Instant::now();
    let output = run_in_vm(&pool, project.path(), false, slow, None)
        .await
        .expect("ends");
    assert!(output.timed_out);
    assert!(started.elapsed() < Duration::from_secs(5));
    assert_eq!(output.output, "started\n");

    let request = command(project.path(), "sleep 30");
    let cancel = request.cancel.clone();
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(300)).await;
        cancel.cancel();
    });
    let started = Instant::now();
    let output = run_in_vm(&pool, project.path(), false, request, None)
        .await
        .expect("ends");
    assert!(output.cancelled);
    assert!(started.elapsed() < Duration::from_secs(5));
    assert!(
        run(&pool, project.path(), false, "true").await.success,
        "the VM outlives a cancel"
    );
    pool.stop_all().await;
}

#[tokio::test]
async fn the_network_is_off_unless_asked_for() {
    let Some(setup) = installed().await else {
        return;
    };
    let pool = setup.pool();
    let project = tempfile::tempdir().expect("temp dir");
    let probe = "getent hosts github.com && echo reached";
    let off = run(&pool, project.path(), false, probe).await;
    assert!(!off.output.contains("reached"), "{}", off.output);
    if !Setup::network_available() {
        eprintln!("skipped network on: /usr/bin/passt is missing");
        return;
    }
    let on = run(&pool, project.path(), true, probe).await;
    assert!(on.output.contains("reached"), "{}", on.output);
    pool.stop_all().await;
}

/// Kills the launcher of the VM serving `project`, found by the project path in its arguments.
fn kill_launcher(project: &Path) {
    let needle = project.to_string_lossy().into_owned();
    let mut killed = 0;
    for entry in std::fs::read_dir("/proc").expect("proc").flatten() {
        let cmdline = std::fs::read(entry.path().join("cmdline")).unwrap_or_default();
        let cmdline = String::from_utf8_lossy(&cmdline);
        if cmdline.contains("--krun") && cmdline.contains(&needle) {
            let pid: i32 = entry.file_name().to_string_lossy().parse().expect("a pid");
            nix::sys::signal::kill(nix::unistd::Pid::from_raw(pid), nix::sys::signal::SIGKILL)
                .expect("kills");
            killed += 1;
        }
    }
    assert_eq!(killed, 1, "one launcher serves the project");
}

#[tokio::test]
async fn a_dead_vm_is_replaced_on_the_next_command() {
    let Some(setup) = installed().await else {
        return;
    };
    let pool = setup.pool();
    let project = tempfile::tempdir().expect("temp dir");
    assert!(run(&pool, project.path(), false, "true").await.success);
    kill_launcher(project.path());
    tokio::time::sleep(Duration::from_millis(200)).await;
    let failed = run_in_vm(
        &pool,
        project.path(),
        false,
        command(project.path(), "true"),
        None,
    )
    .await;
    assert!(
        failed.is_err(),
        "the command that met the dead VM reports it"
    );
    assert!(
        run(&pool, project.path(), false, "true").await.success,
        "the next command boots a new VM"
    );
    pool.stop_all().await;
}
