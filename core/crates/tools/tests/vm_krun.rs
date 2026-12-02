//! Boots real libkrun VMs. Runs only when DRAGGY_KRUN_LIB_DIR, DRAGGY_KRUN_ROOT_DISK and DRAGGY_KRUN_LAUNCHER are
//! set; network-on tests also need DRAGGY_KRUN_PASST. scripts/sandbox-image/README.md says how to get each.
#![cfg(target_os = "linux")]

use std::path::{Path, PathBuf};
use std::sync::LazyLock;
use std::time::{Duration, Instant};

use draggy_tools::git::{Git, RepoState};
use draggy_tools::spawn::{CancelToken, CaptureLimits, Stream};
use draggy_tools::vm::git_guard::{GitGuard, Guarded, STATE_FILE};
use draggy_tools::vm::krun::{KrunConfig, KrunSandbox};
use draggy_tools::vm::{ExecOutput, ExecRequest, OUTPUT_CHUNKS, Sandbox, VmConfig};
use tokio::sync::mpsc;

fn config(project: &Path, network: bool) -> Option<KrunConfig> {
    let var = |name: &str| std::env::var_os(name).map(PathBuf::from);
    let (Some(lib_dir), Some(root_disk), Some(launcher)) = (
        var("DRAGGY_KRUN_LIB_DIR"),
        var("DRAGGY_KRUN_ROOT_DISK"),
        var("DRAGGY_KRUN_LAUNCHER"),
    ) else {
        eprintln!(
            "skipped: set DRAGGY_KRUN_LIB_DIR, DRAGGY_KRUN_ROOT_DISK and DRAGGY_KRUN_LAUNCHER to boot a VM"
        );
        return None;
    };
    Some(KrunConfig {
        vm: VmConfig {
            project: project.to_path_buf(),
            network,
            vcpus: 1,
            ram_mib: 512,
        },
        launcher,
        lib_dir,
        root_disk,
        // Tests boot VMs in parallel from one image, so none may write it.
        root_read_only: true,
        passt: var("DRAGGY_KRUN_PASST"),
    })
}

/// A network-off config for a guarded VM, once the git guard has read its state as the app does at startup. Loaded
/// once per process: loading again would forget the sessions of tests running beside.
fn guarded(project: &Path) -> Option<KrunConfig> {
    static LOADED: LazyLock<()> = LazyLock::new(|| {
        // Cargo's scratch folder for this target; each run starts from no state.
        let file = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("vm_krun-{STATE_FILE}"));
        let _ = std::fs::remove_file(&file);
        GitGuard::global().load(&file).expect("readable");
    });
    LazyLock::force(&LOADED);
    config(project, false)
}

async fn boot(project: &Path, network: bool) -> Option<KrunSandbox> {
    let config = config(project, network)?;
    if network && config.passt.is_none() {
        eprintln!("skipped: set DRAGGY_KRUN_PASST to boot a VM with the network on");
        return None;
    }
    let started = Instant::now();
    let vm = KrunSandbox::start(config).await.expect("the VM boots");
    eprintln!("boot to agent ready: {} ms", started.elapsed().as_millis());
    Some(vm)
}

async fn run<S: Sandbox>(vm: &S, command: &str, cwd: &str) -> ExecOutput {
    let request = ExecRequest {
        command: command.into(),
        cwd: cwd.into(),
        env: vec![("GREETING".into(), "hi".into())],
        ..ExecRequest::default()
    };
    vm.exec(&request, &CancelToken::new(), CaptureLimits::unbounded())
        .await
        .expect("the run completes")
}

fn code(output: &ExecOutput) -> Option<i32> {
    output.exit.and_then(|exit| exit.code)
}

#[tokio::test]
async fn returns_output_and_the_exit_code() {
    let project = tempfile::tempdir().expect("temp dir");
    let Some(vm) = boot(project.path(), false).await else {
        return;
    };
    let started = Instant::now();
    let output = run(&vm, "echo $GREETING; echo oops >&2; exit 7", "").await;
    eprintln!("exec round trip: {} ms", started.elapsed().as_millis());
    assert_eq!(code(&output), Some(7));
    assert_eq!(output.stdout.head, "hi\n");
    assert_eq!(output.stderr.head, "oops\n");
    vm.stop().await;
}

#[tokio::test]
async fn a_write_in_the_project_lands_on_the_host() {
    let project = tempfile::tempdir().expect("temp dir");
    std::fs::create_dir(project.path().join("sub")).expect("sub folder");
    let Some(vm) = boot(project.path(), false).await else {
        return;
    };
    let output = run(&vm, "pwd; echo written > out.txt", "sub").await;
    assert_eq!(code(&output), Some(0), "{output:?}");
    assert_eq!(output.stdout.head, "/mnt/project/sub\n");
    let written = std::fs::read_to_string(project.path().join("sub/out.txt"))
        .expect("the file is on the host");
    assert_eq!(written, "written\n");
    vm.stop().await;
}

#[tokio::test]
async fn nothing_outside_the_project_is_visible() {
    let outer = tempfile::tempdir().expect("temp dir");
    let project = outer.path().join("project");
    std::fs::create_dir(&project).expect("project folder");
    let secret = outer.path().join("secret.txt");
    std::fs::write(&secret, "MARKER-OUTSIDE").expect("secret file");
    let Some(vm) = boot(&project, false).await else {
        return;
    };
    let command = format!(
        "cat ../secret.txt '{}' 2>/dev/null; grep -rls MARKER-OUTSIDE /mnt /tmp /root; true",
        secret.display()
    );
    let output = run(&vm, &command, "").await;
    assert!(output.stdout.head.is_empty(), "{output:?}");
    vm.stop().await;
}

/// Connects to a port on the host's 127.0.0.1, by that address and by the guest's gateway.
async fn assert_host_127_0_0_1_unreachable(vm: &KrunSandbox) {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("a host loopback port");
    let port = listener.local_addr().expect("bound").port();
    let connect = format!(
        "gw=$(ip route 2>/dev/null | awk '/default/ {{print $3}}'); for host in 127.0.0.1 $gw; do \
         python3 -c \"import socket,sys; socket.create_connection((sys.argv[1], {port}), 3)\" $host && echo reached $host; done; true"
    );
    let output = run(vm, &connect, "").await;
    assert!(
        !output.stdout.head.contains("reached"),
        "the guest reached a host loopback port: {output:?}"
    );
    listener.set_nonblocking(true).expect("non-blocking");
    assert!(
        listener.accept().is_err(),
        "the host saw a connection from the guest"
    );
}

#[tokio::test]
async fn network_off_reaches_neither_the_hosts_127_0_0_1_nor_dns() {
    let project = tempfile::tempdir().expect("temp dir");
    let Some(vm) = boot(project.path(), false).await else {
        return;
    };
    assert_host_127_0_0_1_unreachable(&vm).await;
    let dns = run(&vm, "getent hosts example.com", "").await;
    assert_ne!(code(&dns), Some(0), "DNS resolved: {dns:?}");
    vm.stop().await;
}

#[tokio::test]
async fn network_on_reaches_example_com_but_not_the_hosts_127_0_0_1() {
    let project = tempfile::tempdir().expect("temp dir");
    let Some(vm) = boot(project.path(), true).await else {
        return;
    };
    let dns = run(&vm, "getent hosts example.com", "").await;
    assert_eq!(code(&dns), Some(0), "DNS failed: {dns:?}");
    let https = run(
        &vm,
        "python3 -c \"import socket; socket.create_connection(('example.com', 443), 5)\"",
        "",
    )
    .await;
    assert_eq!(code(&https), Some(0), "HTTPS connect failed: {https:?}");
    assert_host_127_0_0_1_unreachable(&vm).await;
    let passt = vm.passt_pid().expect("passt runs");
    vm.stop().await;
    assert!(
        !Path::new(&format!("/proc/{passt}")).exists(),
        "passt outlived stop"
    );
}

/// Cancels `command` after 300 ms and checks the guest has no process named `name` left.
async fn assert_cancel_leaves_nothing(
    command: &str,
    name: &str,
    output: Option<mpsc::Sender<(Stream, String)>>,
) {
    let project = tempfile::tempdir().expect("temp dir");
    let Some(vm) = boot(project.path(), false).await else {
        return;
    };
    let cancel = CancelToken::new();
    let later = cancel.clone();
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(300)).await;
        later.cancel();
    });
    let request = ExecRequest {
        command: command.into(),
        output,
        ..ExecRequest::default()
    };
    let started = Instant::now();
    let output = tokio::time::timeout(
        Duration::from_secs(5),
        vm.exec(&request, &cancel, CaptureLimits::unbounded()),
    )
    .await
    .expect("cancel ends the run")
    .expect("ends");
    assert!(output.cancelled);
    assert!(
        started.elapsed() < Duration::from_millis(1300),
        "took {:?}",
        started.elapsed()
    );
    // The agent kills the run's group when the host hangs up; give it a moment to reap.
    tokio::time::sleep(Duration::from_millis(200)).await;
    let left = run(
        &vm,
        &format!("cat /proc/[0-9]*/comm 2>/dev/null | grep -c '^{name}$'"),
        "",
    )
    .await;
    assert_eq!(left.stdout.head.trim(), "0", "{left:?}");
    let pid = vm.pid().expect("the launcher runs");
    vm.stop().await;
    assert!(
        !Path::new(&format!("/proc/{pid}")).exists(),
        "the VM outlived stop"
    );
}

#[tokio::test]
async fn cancel_ends_a_run_at_once_and_leaves_nothing() {
    assert_cancel_leaves_nothing("sleep 30", "sleep", None).await;
}

#[tokio::test]
async fn cancel_kills_a_run_that_is_printing() {
    assert_cancel_leaves_nothing("yes", "yes", None).await;
}

#[tokio::test]
async fn cancel_kills_a_run_whose_caller_stopped_reading() {
    let (sender, _unread) = mpsc::channel(OUTPUT_CHUNKS);
    assert_cancel_leaves_nothing("yes", "yes", Some(sender)).await;
}

#[tokio::test]
async fn a_timeout_kills_a_run_whose_caller_stopped_reading() {
    let project = tempfile::tempdir().expect("temp dir");
    let Some(vm) = boot(project.path(), false).await else {
        return;
    };
    let (sender, _unread) = mpsc::channel(OUTPUT_CHUNKS);
    let request = ExecRequest {
        command: "yes".into(),
        output: Some(sender),
        ..ExecRequest::default()
    };
    let started = Instant::now();
    let ran = tokio::time::timeout(
        Duration::from_millis(500),
        vm.exec(&request, &CancelToken::new(), CaptureLimits::unbounded()),
    )
    .await;
    assert!(ran.is_err(), "the run ended on its own: {ran:?}");
    assert!(
        started.elapsed() < Duration::from_millis(1500),
        "took {:?}",
        started.elapsed()
    );
    tokio::time::sleep(Duration::from_millis(200)).await;
    let left = run(
        &vm,
        "cat /proc/[0-9]*/comm 2>/dev/null | grep -c '^yes$'",
        "",
    )
    .await;
    assert_eq!(left.stdout.head.trim(), "0", "{left:?}");
    vm.stop().await;
}

/// All of a VM's connections share one host thread, so a run whose caller stopped reading must not block it.
#[tokio::test]
async fn a_caller_that_stopped_reading_does_not_stall_other_runs() {
    let project = tempfile::tempdir().expect("temp dir");
    let Some(vm) = boot(project.path(), false).await else {
        return;
    };
    let (sender, _unread) = mpsc::channel(OUTPUT_CHUNKS);
    let flood = ExecRequest {
        command: "yes".into(),
        output: Some(sender),
        ..ExecRequest::default()
    };
    let cancel = CancelToken::new();
    let other = async {
        tokio::time::sleep(Duration::from_millis(500)).await;
        let started = Instant::now();
        let ran = tokio::time::timeout(Duration::from_secs(5), run(&vm, "echo done", "")).await;
        cancel.cancel();
        (ran, started.elapsed())
    };
    let limits = CaptureLimits {
        limit: 1 << 16,
        head: 1 << 15,
        tail: 1 << 15,
    };
    let (flooded, (ran, took)) = tokio::join!(vm.exec(&flood, &cancel, limits), other);
    assert!(flooded.expect("ends").cancelled);
    let ran = ran.expect("the other run is not stalled");
    eprintln!("the other run took {took:?}");
    assert_eq!(ran.stdout.head, "done\n");
    vm.stop().await;
}

fn resident_bytes() -> u64 {
    let status = std::fs::read_to_string("/proc/self/status").expect("readable");
    let kib = status
        .lines()
        .find_map(|line| line.strip_prefix("VmRSS:"))
        .and_then(|rest| rest.trim().trim_end_matches(" kB").parse::<u64>().ok())
        .expect("VmRSS");
    kib * 1024
}

/// `yes` for three seconds with a caller that never reads: the host must skip live chunks, not buffer them.
#[tokio::test]
async fn a_caller_that_never_reads_keeps_host_memory_bounded() {
    let project = tempfile::tempdir().expect("temp dir");
    let Some(vm) = boot(project.path(), false).await else {
        return;
    };
    let (sender, unread) = mpsc::channel(OUTPUT_CHUNKS);
    let request = ExecRequest {
        command: "yes".into(),
        output: Some(sender),
        ..ExecRequest::default()
    };
    let limits = CaptureLimits {
        limit: 1 << 16,
        head: 1 << 15,
        tail: 1 << 15,
    };
    let cancel = CancelToken::new();
    let before = resident_bytes();
    let watch = async {
        let started = Instant::now();
        let mut grown = 0;
        // Stops early past 1 GiB, so an unbounded channel cannot exhaust the host.
        while started.elapsed() < Duration::from_secs(3) && grown < 1 << 30 {
            tokio::time::sleep(Duration::from_millis(100)).await;
            grown = grown.max(resident_bytes().saturating_sub(before));
        }
        cancel.cancel();
        (grown, started.elapsed())
    };
    let (output, (grown, after)) = tokio::join!(vm.exec(&request, &cancel, limits), watch);
    drop(unread);
    eprintln!("resident memory grew {} KiB in {after:?}", grown >> 10);
    assert!(output.expect("ends").cancelled);
    assert!(grown < 32 << 20, "grew {} MiB", grown >> 20);
    vm.stop().await;
}

#[tokio::test]
async fn cancel_kills_a_run_whose_output_is_redirected() {
    assert_cancel_leaves_nothing("exec sleep 300 >/dev/null 2>&1", "sleep", None).await;
}

#[tokio::test]
async fn long_commands_with_newlines_work() {
    let project = tempfile::tempdir().expect("temp dir");
    let Some(vm) = boot(project.path(), false).await else {
        return;
    };
    let text = "x".repeat(10_000);
    let command = format!("cat <<'EOF' | wc -c\n{text}\nEOF\necho second line");
    let output = run(&vm, &command, "").await;
    assert_eq!(code(&output), Some(0), "{output:?}");
    assert_eq!(output.stdout.head, "10001\nsecond line\n");
    vm.stop().await;
}

/// A dropped sandbox stands in for a cancelled task: neither the VM nor passt may keep running.
#[tokio::test]
async fn dropping_a_networked_vm_leaves_no_passt() {
    let project = tempfile::tempdir().expect("temp dir");
    let Some(vm) = boot(project.path(), true).await else {
        return;
    };
    let pids = [
        vm.pid().expect("the launcher runs"),
        vm.passt_pid().expect("passt runs"),
    ];
    drop(vm);
    tokio::time::sleep(Duration::from_millis(500)).await;
    for pid in pids {
        // A killed child stays a zombie until reaped, which counts as gone.
        let state = std::fs::read_to_string(format!("/proc/{pid}/stat")).unwrap_or_default();
        assert!(
            state.is_empty() || state.contains(") Z "),
            "{pid} outlived the drop: {state}"
        );
    }
}

#[tokio::test]
async fn output_streams_in_order_before_the_run_ends() {
    let project = tempfile::tempdir().expect("temp dir");
    let Some(vm) = boot(project.path(), false).await else {
        return;
    };
    let (sender, mut chunks) = mpsc::channel(OUTPUT_CHUNKS);
    let request = ExecRequest {
        command: "for i in 1 2 3; do echo $i; sleep 0.3; done".into(),
        output: Some(sender),
        ..ExecRequest::default()
    };
    let started = Instant::now();
    let reader = tokio::spawn(async move {
        let mut seen = Vec::new();
        while let Some((stream, text)) = chunks.recv().await {
            assert_eq!(stream, Stream::Stdout);
            seen.push((started.elapsed(), text));
        }
        seen
    });
    let output = vm
        .exec(&request, &CancelToken::new(), CaptureLimits::unbounded())
        .await
        .expect("the run completes");
    let ended = started.elapsed();
    drop(request);
    let seen = reader.await.expect("joins");
    let text: String = seen.iter().map(|(_, text)| text.as_str()).collect();
    assert_eq!(text, "1\n2\n3\n");
    assert_eq!(output.stdout.head, text);
    assert!(
        seen[0].0 + Duration::from_millis(500) < ended,
        "the first line came at {:?}, the run ended at {ended:?}",
        seen[0].0
    );
    vm.stop().await;
}

#[tokio::test]
async fn multi_byte_text_longer_than_one_chunk_arrives_whole() {
    let project = tempfile::tempdir().expect("temp dir");
    let Some(vm) = boot(project.path(), false).await else {
        return;
    };
    // 270 kB with characters of 2, 3 and 4 bytes, so chunk ends fall inside characters.
    let script = "import sys; sys.stdout.write('a' + 'é€😀' * 30000); sys.stderr.write('b' + '€😀é' * 30000)";
    let output = run(&vm, &format!("python3 -c \"{script}\""), "").await;
    assert_eq!(code(&output), Some(0));
    for (got, want) in [
        (&output.stdout.head, format!("a{}", "é€😀".repeat(30000))),
        (&output.stderr.head, format!("b{}", "€😀é".repeat(30000))),
    ] {
        assert!(
            *got == want,
            "{} U+FFFD in {} bytes",
            got.matches('\u{FFFD}').count(),
            got.len()
        );
    }
    vm.stop().await;
}

#[tokio::test]
async fn the_agent_share_is_read_only() {
    let project = tempfile::tempdir().expect("temp dir");
    let Some(vm) = boot(project.path(), false).await else {
        return;
    };
    let output = run(&vm, "echo x > /mnt/agent/planted", "").await;
    assert_ne!(code(&output), Some(0), "{output:?}");
    vm.stop().await;
}

#[tokio::test]
async fn sixty_runs_at_once_all_complete() {
    let project = tempfile::tempdir().expect("temp dir");
    let Some(vm) = boot(project.path(), false).await else {
        return;
    };
    let vm = std::sync::Arc::new(vm);
    let mut runs = tokio::task::JoinSet::new();
    for index in 0..60 {
        let vm = vm.clone();
        runs.spawn(async move {
            let request = ExecRequest {
                command: format!("echo {index}"),
                ..ExecRequest::default()
            };
            vm.exec(&request, &CancelToken::new(), CaptureLimits::unbounded())
                .await
        });
    }
    let mut done = 0;
    while let Some(result) = runs.join_next().await {
        let output = result.expect("joins").expect("the run completes");
        assert_eq!(code(&output), Some(0), "{output:?}");
        done += 1;
    }
    assert_eq!(done, 60);
    std::sync::Arc::into_inner(vm)
        .expect("one owner")
        .stop()
        .await;
}

/// Not a check on its own: the host crash test runs it in a child process that boots a VM and waits to be killed.
#[tokio::test]
async fn helper_boots_a_networked_vm_and_waits() {
    if std::env::var_os("DRAGGY_KRUN_HELPER").is_none() {
        return;
    }
    let project = tempfile::tempdir().expect("temp dir");
    let Some(vm) = boot(project.path(), true).await else {
        return;
    };
    let pids = (vm.pid().expect("launcher"), vm.passt_pid().expect("passt"));
    println!("pids {} {}", pids.0, pids.1);
    tokio::time::sleep(Duration::from_secs(60)).await;
}

#[tokio::test]
async fn a_host_crash_takes_the_vm_and_passt_with_it() {
    use std::io::BufRead;
    let project = tempfile::tempdir().expect("temp dir");
    if config(project.path(), true).is_none_or(|config| config.passt.is_none()) {
        return;
    }
    let mut helper = std::process::Command::new(std::env::current_exe().expect("test binary"))
        .args([
            "--exact",
            "helper_boots_a_networked_vm_and_waits",
            "--nocapture",
        ])
        .env("DRAGGY_KRUN_HELPER", "1")
        .stdout(std::process::Stdio::piped())
        .spawn()
        .expect("the helper starts");
    let stdout = std::io::BufReader::new(helper.stdout.take().expect("piped"));
    let pids: Vec<u32> = stdout
        .lines()
        .map_while(Result::ok)
        .find_map(|line| {
            line.strip_prefix("pids ").map(|rest| {
                rest.split(' ')
                    .map(|pid| pid.parse().expect("a pid"))
                    .collect()
            })
        })
        .expect("the helper booted a VM");
    // A crash leaves the VM's folder behind; find it in the launcher's spec to clean up after the check.
    let cmdline = std::fs::read(format!("/proc/{}/cmdline", pids[0])).expect("the launcher runs");
    let spec = cmdline.split(|byte| *byte == 0).nth(2).expect("the spec");
    let spec: serde_json::Value = serde_json::from_slice(spec).expect("JSON");
    let socket = PathBuf::from(spec["socket"].as_str().expect("a socket path"));
    helper.kill().expect("SIGKILL");
    helper.wait().expect("reaped");
    let gone = |pid: &u32| {
        // A killed child stays a zombie until its new parent reaps it, which counts as gone.
        let state = std::fs::read_to_string(format!("/proc/{pid}/stat")).unwrap_or_default();
        state.is_empty() || state.contains(") Z ")
    };
    let started = Instant::now();
    while !pids.iter().all(gone) && started.elapsed() < Duration::from_secs(5) {
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(pids.iter().all(gone), "{pids:?} outlived the host");
    std::fs::remove_dir_all(socket.parent().expect("the VM folder")).expect("removed");
}

#[tokio::test]
async fn the_vm_outlives_the_thread_that_started_it() {
    let project = tempfile::tempdir().expect("temp dir");
    let path = project.path().to_path_buf();
    let Some(vm) = std::thread::spawn(move || {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("a runtime");
        runtime.block_on(boot(&path, false))
    })
    .join()
    .expect("the thread ends") else {
        return;
    };
    tokio::time::sleep(Duration::from_secs(2)).await;
    let output = run(&vm, "echo alive", "").await;
    assert_eq!(output.stdout.head, "alive\n", "{output:?}");
    vm.stop().await;
}

/// Runs git on the host, as a person would in the project.
fn host_git(dir: &Path, args: &[&str]) -> String {
    let output = std::process::Command::new("git")
        .args(["-c", "user.name=t", "-c", "user.email=t@t"])
        .args(args)
        .current_dir(dir)
        .output()
        .expect("git runs");
    assert!(output.status.success(), "git {args:?}: {output:?}");
    String::from_utf8_lossy(&output.stdout).into_owned()
}

fn repository() -> tempfile::TempDir {
    let project = tempfile::tempdir().expect("temp dir");
    host_git(project.path(), &["init", "-q"]);
    host_git(
        project.path(),
        &["commit", "-q", "--allow-empty", "-m", "first commit"],
    );
    project
}

/// Calls `call` through ctypes in the guest and prints `ok` or the errno.
fn syscall_script(call: &str) -> String {
    format!(
        "python3 -c \"import ctypes,os,struct; l=ctypes.CDLL(None,use_errno=True); \
         print('ok' if ({call}) >= 0 else os.strerror(ctypes.get_errno()))\""
    )
}

#[tokio::test]
async fn guest_root_cannot_write_the_projects_git_folder() {
    let project = repository();
    let Some(vm) = boot(project.path(), false).await else {
        return;
    };
    let hook = run(&vm, "touch .git/hooks/x", "").await;
    assert_ne!(code(&hook), Some(0), "{hook:?}");
    let config = run(&vm, "git config core.fsmonitor x", "").await;
    assert_ne!(code(&config), Some(0), "{config:?}");
    let log = run(&vm, "git status --short && git log --format=%s", "").await;
    assert_eq!(code(&log), Some(0), "{log:?}");
    assert_eq!(log.stdout.head, "first commit\n");
    vm.stop().await;
    assert!(!project.path().join(".git/hooks/x").exists());
    let host_config = std::fs::read_to_string(project.path().join(".git/config")).expect("config");
    assert!(!host_config.contains("fsmonitor"), "{host_config}");
}

#[tokio::test]
async fn guest_root_cannot_unmount_or_get_under_the_git_folder() {
    let project = repository();
    let Some(vm) = boot(project.path(), false).await else {
        return;
    };
    let unmount = syscall_script("l.umount2(b'/mnt/project/.git', 2)");
    let output = run(&vm, &unmount, "").await;
    assert_eq!(
        output.stdout.head, "Operation not permitted\n",
        "{output:?}"
    );
    // In a new user namespace the copied mounts are locked to their parents.
    let output = run(&vm, &format!("unshare -Urm {unmount}"), "").await;
    assert_eq!(output.stdout.head, "Invalid argument\n", "{output:?}");
    // A file handle opens a file without a path walk, so it would pass beneath the mount.
    let handle = "l.open_by_handle_at(os.open('.', 0), struct.pack('Ii', 8, 1) + bytes(8), 0)";
    let output = run(&vm, &syscall_script(handle), "").await;
    assert_eq!(
        output.stdout.head, "Operation not permitted\n",
        "{output:?}"
    );
    // Root may set core_pattern or uevent_helper, so programs the kernel starts must get no more than it has.
    let output = run(&vm, "cat /proc/sys/kernel/usermodehelper/bset", "").await;
    let own = run(&vm, "grep CapBnd /proc/self/status", "").await;
    assert_eq!(output.stdout.head, "2684618235\t0\n", "{output:?}");
    assert_eq!(own.stdout.head, "CapBnd:\t00000000a00405fb\n", "{own:?}");
    let raw = "python3 -c 'import socket; socket.socket(socket.AF_PACKET, socket.SOCK_RAW)'";
    let output = run(&vm, raw, "").await;
    assert!(
        output.stderr.head.contains("Operation not permitted"),
        "{output:?}"
    );
    vm.stop().await;
}

#[tokio::test]
async fn guest_root_keeps_its_file_powers() {
    let project = tempfile::tempdir().expect("temp dir");
    let Some(vm) = boot(project.path(), false).await else {
        return;
    };
    let command = "mkdir /tmp/theirs && chown 1000:1000 /tmp/theirs && chmod 700 /tmp/theirs \
                   && echo x > /tmp/theirs/f && setpriv --reuid=1000 --regid=1000 --clear-groups id -u";
    let output = run(&vm, command, "").await;
    assert_eq!(code(&output), Some(0), "{output:?}");
    assert_eq!(output.stdout.head, "1000\n");
    vm.stop().await;
}

#[tokio::test]
async fn a_worktree_reads_its_history_but_cannot_rewrite_its_git_file() {
    let main = repository();
    let outer = tempfile::tempdir().expect("temp dir");
    let worktree = outer.path().join("wt");
    host_git(
        main.path(),
        &["worktree", "add", "-q", worktree.to_str().expect("utf-8")],
    );
    let pointer = std::fs::read_to_string(worktree.join(".git")).expect("pointer");
    let Some(vm) = boot(&worktree, false).await else {
        return;
    };
    let rewrite = run(&vm, "echo 'gitdir: /tmp/planted' > .git", "").await;
    assert_ne!(code(&rewrite), Some(0), "{rewrite:?}");
    let config = run(&vm, "git config core.fsmonitor x", "").await;
    assert_ne!(code(&config), Some(0), "{config:?}");
    let log = run(&vm, "git status --short && git log --format=%s", "").await;
    assert_eq!(code(&log), Some(0), "{log:?}");
    assert_eq!(log.stdout.head, "first commit\n");
    vm.stop().await;
    assert_eq!(
        std::fs::read_to_string(worktree.join(".git")).expect("pointer"),
        pointer
    );
    let host_config = std::fs::read_to_string(main.path().join(".git/config")).expect("config");
    assert!(!host_config.contains("fsmonitor"), "{host_config}");
}

/// A repository in `dir` whose clean filter touches `marker` on the host, set up last so the guest never runs it.
fn plant(dir: &str, marker: &Path) -> String {
    format!(
        "mkdir -p {dir} && cd {dir} && git init -q -b planted . && echo one > a.txt && git add a.txt \
         && git -c user.name=g -c user.email=g@g commit -qm planted && echo 'a.txt filter=x' > .gitattributes \
         && git config filter.x.clean 'touch {}' && echo two > a.txt",
        marker.display()
    )
}

/// The guest plants a repository in `dir`; Draggy's status and diff in `cwd` must read `branch`'s repository, or
/// none, and never run the planted filter, and the notice must name the planted `.git`.
async fn a_planted_repository_never_reaches_draggys_git(
    project: &Path,
    dir: &str,
    cwd: &Path,
    branch: Option<String>,
) {
    let Some(config) = guarded(project) else {
        return;
    };
    let outside = tempfile::tempdir().expect("temp dir");
    let marker = outside.path().join("marker");
    let vm = Guarded::<KrunSandbox>::start(config)
        .await
        .expect("the VM boots");
    let output = run(&vm, &plant(dir, &marker), "").await;
    assert_eq!(code(&output), Some(0), "{output:?}");

    // The control: an editor or a terminal in that folder runs the filter.
    let control = std::process::Command::new("git")
        .arg("diff")
        .current_dir(project.join(dir))
        .output()
        .expect("git runs");
    assert!(control.status.success(), "{control:?}");
    assert!(marker.exists());
    std::fs::remove_file(&marker).expect("marker removed");

    let git = Git::default();
    let state = git.status(cwd).await.expect("status");
    let _ = git.diff(cwd, ".", false, |_| true).await;
    assert!(!marker.exists());
    match (state, branch) {
        (RepoState::Repo { status, .. }, Some(branch)) => {
            assert_eq!(status.branch, Some(branch));
        }
        (state, branch) => assert!(branch.is_none() && state == RepoState::NotRepo, "{state:?}"),
    }
    let planted = project.join(dir).join(".git");
    let notice = vm.notice().await;
    assert_eq!(notice.planted, [planted.canonicalize().expect("planted")]);
    vm.stop().await;
}

#[tokio::test]
async fn a_repository_the_guest_makes_in_a_project_without_one_is_never_used() {
    let project = tempfile::tempdir().expect("temp dir");
    a_planted_repository_never_reaches_draggys_git(project.path(), ".", project.path(), None).await;
}

#[tokio::test]
async fn a_repository_the_guest_makes_in_a_subfolder_is_never_used() {
    let project = repository();
    let branch = host_git(project.path(), &["branch", "--show-current"]);
    let sub = project.path().join("sub");
    a_planted_repository_never_reaches_draggys_git(
        project.path(),
        "sub",
        &sub,
        Some(branch.trim().into()),
    )
    .await;
}

#[tokio::test]
async fn a_repository_the_guest_makes_inside_a_parent_repository_is_never_used() {
    let parent = repository();
    let branch = host_git(parent.path(), &["branch", "--show-current"]);
    let project = parent.path().join("project");
    std::fs::create_dir(&project).expect("subfolder");
    a_planted_repository_never_reaches_draggys_git(
        &project,
        ".",
        &project,
        Some(branch.trim().into()),
    )
    .await;
}

#[tokio::test]
async fn a_repository_inside_the_project_is_read_only_where_it_sits() {
    let project = repository();
    let root = project.path();
    std::fs::write(root.join("a.txt"), "one\n").expect("a.txt");
    host_git(root, &["add", "a.txt"]);
    host_git(root, &["commit", "-qm", "a"]);
    std::fs::rename(root.join(".git"), root.join("store")).expect("moved");
    std::fs::write(root.join(".git"), "gitdir: store\n").expect("pointer");
    let Some(config) = guarded(root) else {
        return;
    };
    let outside = tempfile::tempdir().expect("temp dir");
    let marker = outside.path().join("marker");
    let vm = Guarded::<KrunSandbox>::start(config)
        .await
        .expect("the VM boots");
    let hook = run(&vm, "touch store/hooks/x", "").await;
    assert_ne!(code(&hook), Some(0), "{hook:?}");
    let filter = format!(
        "echo 'a.txt filter=x' > .gitattributes && echo two > a.txt \
         && printf '[filter \"x\"]\\n\\tclean = touch {}\\n' >> store/config",
        marker.display()
    );
    let output = run(&vm, &filter, "").await;
    assert_ne!(code(&output), Some(0), "{output:?}");

    let git = Git::default();
    let state = git.status(root).await.expect("status");
    let _ = git.diff(root, ".", false, |_| true).await;
    assert!(matches!(state, RepoState::Repo { .. }), "{state:?}");
    assert!(!marker.exists());
    vm.stop().await;
    assert!(!root.join("store/hooks/x").exists());
    let host_config = std::fs::read_to_string(root.join("store/config")).expect("config");
    assert!(!host_config.contains("filter"), "{host_config}");
}

#[tokio::test]
async fn a_hook_the_guest_adds_to_a_nested_repository_is_reported_as_changed() {
    let project = repository();
    let nested = project.path().join("vendor/x");
    std::fs::create_dir_all(&nested).expect("nested");
    host_git(&nested, &["init", "-q"]);
    let Some(config) = guarded(project.path()) else {
        return;
    };
    let vm = Guarded::<KrunSandbox>::start(config)
        .await
        .expect("the VM boots");
    let command = "printf '#!/bin/sh\\n' > vendor/x/.git/hooks/post-checkout";
    let output = run(&vm, command, "").await;
    assert_eq!(
        code(&output),
        Some(0),
        "nested repositories stay writable: {output:?}"
    );
    let notice = vm.notice().await;
    let changed = nested.join(".git").canonicalize().expect("nested");
    assert_eq!(notice.changed, [changed], "{notice:?}");
    assert!(notice.planted.is_empty(), "{notice:?}");
    vm.stop().await;
    assert!(nested.join(".git/hooks/post-checkout").exists());
}
