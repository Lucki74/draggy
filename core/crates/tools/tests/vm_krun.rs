//! Boots real libkrun VMs. Runs only when DRAGGY_KRUN_LIB_DIR, DRAGGY_KRUN_ROOT_DISK and DRAGGY_KRUN_LAUNCHER are
//! set; scripts/sandbox-image/README.md says how to get each.
#![cfg(target_os = "linux")]

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use draggy_tools::spawn::{CancelToken, CaptureLimits};
use draggy_tools::vm::krun::{KrunConfig, KrunSandbox};
use draggy_tools::vm::{ExecOutput, ExecRequest, Sandbox, VmConfig};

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
    })
}

async fn boot(project: &Path, network: bool) -> Option<KrunSandbox> {
    let config = config(project, network)?;
    let started = Instant::now();
    let vm = KrunSandbox::start(config).await.expect("the VM boots");
    eprintln!("boot to agent ready: {} ms", started.elapsed().as_millis());
    Some(vm)
}

async fn run(vm: &KrunSandbox, command: &str, cwd: &str) -> ExecOutput {
    let request = ExecRequest {
        command: command.into(),
        cwd: cwd.into(),
        env: vec![("GREETING".into(), "hi".into())],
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

#[tokio::test]
async fn network_off_reaches_neither_host_loopback_nor_dns() {
    let project = tempfile::tempdir().expect("temp dir");
    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("a host loopback port");
    let port = listener.local_addr().expect("bound").port();
    let Some(vm) = boot(project.path(), false).await else {
        return;
    };
    let connect =
        format!("python3 -c \"import socket; socket.create_connection(('127.0.0.1', {port}), 3)\"");
    let output = run(&vm, &connect, "").await;
    assert_ne!(
        code(&output),
        Some(0),
        "the guest reached a host loopback port: {output:?}"
    );
    listener.set_nonblocking(true).expect("non-blocking");
    assert!(
        listener.accept().is_err(),
        "the host saw a connection from the guest"
    );
    let dns = run(&vm, "getent hosts example.com", "").await;
    assert_ne!(code(&dns), Some(0), "DNS resolved: {dns:?}");
    vm.stop().await;
}

#[tokio::test]
async fn cancel_ends_a_run_at_once_and_leaves_nothing() {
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
        command: "sleep 30".into(),
        ..ExecRequest::default()
    };
    let started = Instant::now();
    let output = vm
        .exec(&request, &cancel, CaptureLimits::unbounded())
        .await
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
        "cat /proc/[0-9]*/comm 2>/dev/null | grep -c '^sleep$'",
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
