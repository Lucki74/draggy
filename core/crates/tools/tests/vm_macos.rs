//! Installs the sandbox from local copies of the pinned files, then runs commands through the pool as the command
//! tool does. Runs only when DRAGGY_SANDBOX_FILES (a folder holding the three files) and DRAGGY_VZ_LAUNCHER are set.
#![cfg(target_os = "macos")]

use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use draggy_tools::shell::{CommandOutput, CommandRequest, run_in_vm};
use draggy_tools::spawn::CancelToken;
use draggy_tools::vm::git_guard::{GitGuard, GitOff, STATE_FILE};
use draggy_tools::vm::macos::{MacPool, Setup, Status};
use draggy_tools::vm::pool::{IDLE_STOP, Pool};

static INSTALL: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

fn setup_dir() -> PathBuf {
    Path::new(env!("CARGO_TARGET_TMPDIR")).join("vm-macos-setup")
}

/// A setup installed once into the test target's temp folder, or None when the variables are not set.
async fn installed() -> Option<Arc<Setup>> {
    let (Some(files), Some(launcher)) = (
        std::env::var_os("DRAGGY_SANDBOX_FILES").map(PathBuf::from),
        std::env::var_os("DRAGGY_VZ_LAUNCHER").map(PathBuf::from),
    ) else {
        eprintln!("skipped: set DRAGGY_SANDBOX_FILES and DRAGGY_VZ_LAUNCHER to boot a VM");
        return None;
    };
    let dir = setup_dir();
    static LOADED: std::sync::Once = std::sync::Once::new();
    LOADED.call_once(|| {
        let file = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("vm_macos-{STATE_FILE}"));
        let _ = std::fs::remove_file(&file);
        GitGuard::global().load(&file).expect("readable");
    });
    let setup = Setup::new(dir.clone(), Some(launcher));
    let _one = INSTALL.lock().await;
    if setup.status() != Status::Ready {
        let started = Instant::now();
        setup
            .install(|download, dest| {
                let source = files.join(&download.file);
                async move {
                    std::fs::copy(&source, &dest)
                        .map(|_| ())
                        .map_err(|error| format!("{}: {error}", source.display()).into())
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
        eprintln!(
            "root disk: {} bytes long, {} bytes stored",
            disk.len(),
            disk.blocks() * 512
        );
        // APFS fills any hole under about 16 MiB, so the disk stores about half its length, not just its 0.8 GB of data.
        assert!(
            disk.blocks() * 512 < disk.len() * 3 / 4,
            "the root disk stays sparse"
        );
    }
    assert_eq!(setup.status(), Status::Ready);
    Some(Arc::new(setup))
}

/// The setup's pool with each VM at 512 MiB, so several tests can boot at once.
fn pool(setup: Arc<Setup>) -> Arc<MacPool> {
    Pool::new(IDLE_STOP, move |mut vm| {
        vm.ram_mib = 512;
        setup.config(vm)
    })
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

async fn run(pool: &MacPool, project: &Path, network: bool, text: &str) -> CommandOutput {
    run_in_vm(pool, project, network, command(project, text), None)
        .await
        .expect("runs")
}

fn files(dir: &Path) -> Vec<PathBuf> {
    std::fs::read_dir(dir)
        .map(|entries| entries.flatten().map(|entry| entry.path()).collect())
        .unwrap_or_default()
}

#[tokio::test]
async fn commands_run_in_the_guest_and_see_only_the_project() {
    let Some(setup) = installed().await else {
        return;
    };
    let pool = pool(setup);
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
        "cat /etc/os-release; uname -m",
    )
    .await;
    assert!(
        output.output.contains("Debian GNU/Linux"),
        "{}",
        output.output
    );
    assert!(output.output.ends_with("aarch64\n"), "{}", output.output);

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
    // The guest resolves a link in the project in its own file system, not the Mac's.
    std::os::unix::fs::symlink(outside.path(), project.path().join("outside")).expect("link");
    let linked = run(&pool, project.path(), false, "cat outside/secret.txt").await;
    assert!(!linked.success, "a link out of the project leads nowhere");
    assert!(
        !linked.output.contains("host-only-text"),
        "{}",
        linked.output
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
        "/mnt/agent\n/mnt/project",
        "the project and the read-only agent share are the only host shares"
    );
    pool.stop_all().await;
}

#[tokio::test]
async fn the_guest_root_is_a_clone_thrown_away_with_the_vm() {
    let Some(setup) = installed().await else {
        return;
    };
    // Its own copies folder, beside the image so the copy can still clone, and apart from the other tests'.
    let runs = tempfile::tempdir_in(setup_dir()).expect("temp dir");
    let folder = runs.path().to_path_buf();
    let pool: Arc<MacPool> = Pool::new(IDLE_STOP, move |mut vm| {
        vm.ram_mib = 512;
        let mut config = setup.config(vm);
        config.runs = folder.clone();
        config
    });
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
    assert_eq!(files(runs.path()).len(), 1, "the VM boots its own copy");
    pool.stop_all().await;
    assert_eq!(
        files(runs.path()),
        [] as [PathBuf; 0],
        "the copy goes with its VM"
    );
    let again = run(&pool, project.path(), false, "cat /root/note").await;
    assert!(!again.success, "a new VM starts from a clean root");
    pool.stop_all().await;
}

#[tokio::test]
async fn timeout_and_cancel_stop_a_guest_command() {
    let Some(setup) = installed().await else {
        return;
    };
    let pool = pool(setup);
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
    let pool = pool(setup);
    let project = tempfile::tempdir().expect("temp dir");
    let probe = "echo proxy=$HTTPS_PROXY; python3 -c \"import urllib.request; print('status', urllib.request.urlopen('https://example.com', timeout=30).status)\"";
    let off = run(&pool, project.path(), false, probe).await;
    assert!(off.output.contains("proxy=\n"), "{}", off.output);
    assert!(!off.output.contains("status 200"), "{}", off.output);
    let on = run(&pool, project.path(), true, probe).await;
    assert!(
        on.output.contains("proxy=http://127.0.0.1:3128"),
        "{}",
        on.output
    );
    assert!(on.output.contains("status 200"), "{}", on.output);
    pool.stop_all().await;
}

#[tokio::test]
async fn a_repository_the_guest_makes_reaches_the_notice_and_turns_git_off() {
    let Some(setup) = installed().await else {
        return;
    };
    let pool = pool(setup);
    let project = tempfile::tempdir().expect("temp dir");
    let root = project.path().canonicalize().expect("real");
    let made = run(&pool, &root, false, "git init -q && echo made").await;
    assert!(made.output.contains("made"), "{}", made.output);
    let notice = GitGuard::global().notice_settled(&root).await;
    assert_eq!(notice.planted, [root.join(".git")]);
    assert_eq!(notice.git_off, Some(GitOff::Unpinned(root.join(".git"))));
    pool.stop_all().await;
    assert!(root.join(".git").exists(), "nothing is deleted");
}

/// Kills the launcher of the VM serving `project`, found by the project path in its arguments.
fn kill_launcher(project: &Path) {
    let needle = project.to_string_lossy().into_owned();
    let listing = std::process::Command::new("ps")
        .args(["-axww", "-o", "pid=,command="])
        .output()
        .expect("ps");
    let mut killed = 0;
    for line in String::from_utf8_lossy(&listing.stdout).lines() {
        let line = line.trim_start();
        if line.contains("--vz") && line.contains(&needle) {
            let pid: i32 = line
                .split_whitespace()
                .next()
                .and_then(|pid| pid.parse().ok())
                .expect("a pid");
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
    let pool = pool(setup);
    let project = tempfile::tempdir().expect("temp dir");
    assert!(run(&pool, project.path(), false, "true").await.success);
    kill_launcher(project.path());
    tokio::time::sleep(Duration::from_millis(200)).await;
    let next = run(&pool, project.path(), false, "echo x >> ran; cat ran").await;
    assert_eq!(next.output, "x\n", "it ran once, in a new VM");
    pool.stop_all().await;
}

#[tokio::test]
async fn a_command_that_kills_everything_in_the_guest_costs_only_itself() {
    let Some(setup) = installed().await else {
        return;
    };
    let pool = pool(setup);
    let project = tempfile::tempdir().expect("temp dir");
    let request = command(project.path(), "kill -9 -1");
    let ended = run_in_vm(&pool, project.path(), false, request, None).await;
    assert!(ended.is_err(), "the agent died with it: {ended:?}");
    let next = run(&pool, project.path(), false, "echo back").await;
    assert_eq!(next.output, "back\n");
    pool.stop_all().await;
}
