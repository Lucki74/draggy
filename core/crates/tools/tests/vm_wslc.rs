//! Starts real WSL containers. Runs only when DRAGGY_WSLC_IMAGE names the sandbox image imported into the user's
//! WSL session, for example `wslc import draggy-sandbox-trixie-20261130-amd64.tar.zst draggy-sandbox:trixie`.
#![cfg(windows)]

use std::path::Path;
use std::time::{Duration, Instant};

use draggy_tools::spawn::{self, CancelToken, CaptureLimits, Stream};
use draggy_tools::vm::wslc::{WslcConfig, WslcSandbox};
use draggy_tools::vm::{ExecOutput, ExecRequest, OUTPUT_CHUNKS, Sandbox, VmConfig};

async fn boot(project: &Path, network: bool) -> Option<WslcSandbox> {
    let Some(image) = std::env::var_os("DRAGGY_WSLC_IMAGE") else {
        eprintln!(
            "skipped: set DRAGGY_WSLC_IMAGE to the imported sandbox image to start a container"
        );
        return None;
    };
    let config = WslcConfig {
        vm: VmConfig {
            project: project.to_path_buf(),
            network,
            vcpus: 1,
            ram_mib: 512,
        },
        image: image.to_string_lossy().into_owned(),
    };
    let started = Instant::now();
    let vm = WslcSandbox::start(config)
        .await
        .expect("the container starts");
    eprintln!("start: {} ms", started.elapsed().as_millis());
    Some(vm)
}

async fn run(vm: &WslcSandbox, command: &str, cwd: &str) -> ExecOutput {
    let request = ExecRequest {
        command: command.into(),
        cwd: cwd.into(),
        env: vec![("GREETING".into(), "hi there".into())],
        ..ExecRequest::default()
    };
    vm.exec(&request, &CancelToken::new(), CaptureLimits::unbounded())
        .await
        .expect("the run completes")
}

fn code(output: &ExecOutput) -> Option<i32> {
    output.exit.and_then(|exit| exit.code)
}

/// Whether the container still exists, asked of wslc itself.
async fn exists(name: &str) -> bool {
    let output = spawn::exec_hidden("wslc", &["inspect", name], |_| {})
        .await
        .expect("wslc runs");
    output.status.success()
}

/// How many processes of the given name run in the container, zombies included.
async fn count(vm: &WslcSandbox, comm: &str) -> String {
    let output = run(
        vm,
        &format!("cat /proc/[0-9]*/comm 2>/dev/null | grep -c '^{comm}$'"),
        "",
    )
    .await;
    output.stdout.head.trim().to_string()
}

#[tokio::test]
async fn returns_output_and_the_exit_code() {
    let project = tempfile::tempdir().expect("temp dir");
    let Some(vm) = boot(project.path(), false).await else {
        return;
    };
    for _ in 0..3 {
        let started = Instant::now();
        let output = run(&vm, "echo $GREETING; echo oops >&2; exit 7", "").await;
        eprintln!("exec round trip: {} ms", started.elapsed().as_millis());
        assert_eq!(code(&output), Some(7));
        assert_eq!(output.stdout.head, "hi there\n");
        assert_eq!(output.stderr.head, "oops\n");
    }
    let killed = run(&vm, "kill -9 $$", "").await;
    assert_eq!(
        killed.exit.and_then(|exit| exit.signal),
        Some(9),
        "{killed:?}"
    );
    let started = Instant::now();
    vm.stop().await;
    eprintln!("stop: {} ms", started.elapsed().as_millis());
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
    std::fs::write(outer.path().join("secret.txt"), "MARKER-OUTSIDE").expect("secret file");
    let Some(vm) = boot(&project, false).await else {
        return;
    };
    let output = run(
        &vm,
        "cat ../secret.txt 2>/dev/null; grep -rls MARKER-OUTSIDE /mnt /tmp /root; ls /mnt; true",
        "",
    )
    .await;
    assert_eq!(output.stdout.head, "project\n", "{output:?}");
    // The project is the one host share; the rest are the runtime's own files and kernel filesystems.
    let shares = run(&vm, "grep -E 'virtiofs|9p|drvfs' /proc/mounts", "").await;
    let lines: Vec<&str> = shares.stdout.head.lines().collect();
    assert_eq!(lines.len(), 1, "{shares:?}");
    assert!(lines[0].contains(" /mnt/project "), "{shares:?}");
    vm.stop().await;
}

/// Tries every address that could lead to the host's loopback: 127.0.0.1, the gateway and WSL's host relay, and raw sockets.
/// A repository with one commit in `outer/main` and its worktree in `outer/wt`, made by git in a container, since
/// the host may have no git. The worktree's pointer is then aimed at the host path, as host git writes it.
async fn make_repository(outer: &Path) -> bool {
    let Some(vm) = boot(outer, false).await else {
        return false;
    };
    let output = run(
        &vm,
        "git init -q main && cd main && echo hi > a.txt && git add a.txt \
         && git -c user.email=t@t -c user.name=t commit -qm first && git worktree add -q ../wt",
        "",
    )
    .await;
    assert_eq!(code(&output), Some(0), "{output:?}");
    vm.stop().await;
    let gitdir = outer.join("main").join(".git").join("worktrees").join("wt");
    std::fs::write(
        outer.join("wt").join(".git"),
        format!("gitdir: {}\n", gitdir.display()),
    )
    .expect("pointer");
    true
}

/// Unmounts the `.git` cover if root could, then writes a hook.
const UNMOUNT_AND_WRITE: &str = "python3 -c 'import ctypes; ctypes.CDLL(None).umount2(b\"/mnt/project/.git\", 2)'; touch .git/hooks/x";

#[tokio::test]
async fn the_git_folder_is_read_only_and_git_still_reads_it() {
    let outer = tempfile::tempdir().expect("temp dir");
    if !make_repository(outer.path()).await {
        return;
    }
    let vm = boot(&outer.path().join("main"), false)
        .await
        .expect("booted");
    for command in [
        "touch .git/hooks/x",
        "git config core.fsmonitor x",
        UNMOUNT_AND_WRITE,
    ] {
        let output = run(&vm, command, "").await;
        assert_ne!(code(&output), Some(0), "{command}: {output:?}");
    }
    let output = run(&vm, "git status --short && git log --format=%s", "").await;
    assert_eq!(code(&output), Some(0), "{output:?}");
    assert_eq!(output.stdout.head, "first\n", "{output:?}");
    // Docker's default capabilities without MKNOD and NET_RAW; none of them can mount or reach under a mount.
    let output = run(&vm, "grep CapBnd /proc/self/status", "").await;
    assert_eq!(output.stdout.head, "CapBnd:\t00000000a00405fb\n");
    vm.stop().await;
    assert!(!outer.path().join("main/.git/hooks/x").exists());
}

#[tokio::test]
async fn a_worktree_reads_its_history_and_cannot_rewrite_its_pointer() {
    let outer = tempfile::tempdir().expect("temp dir");
    if !make_repository(outer.path()).await {
        return;
    }
    let pointer = std::fs::read_to_string(outer.path().join("wt/.git")).expect("pointer");
    let vm = boot(&outer.path().join("wt"), false).await.expect("booted");
    let copy = std::env::temp_dir().join(vm.name());
    assert!(copy.exists());
    let output = run(&vm, "git status --short && git log --format=%s", "").await;
    assert_eq!(output.stdout.head, "first\n", "{output:?}");
    for command in [
        "echo 'gitdir: /tmp' > .git",
        "git config core.fsmonitor x",
        "touch /mnt/git/hooks/x",
    ] {
        let output = run(&vm, command, "").await;
        assert_ne!(code(&output), Some(0), "{command}: {output:?}");
    }
    vm.stop().await;
    assert_eq!(
        std::fs::read_to_string(outer.path().join("wt/.git")).expect("pointer"),
        pointer
    );
    assert!(!copy.exists());
}

/// A `.git` file whose repository sits inside the project, as `git init --separate-git-dir` makes it.
#[tokio::test]
async fn a_repository_inside_the_project_cannot_be_written_through_the_project() {
    let outer = tempfile::tempdir().expect("temp dir");
    let Some(vm) = boot(outer.path(), false).await else {
        return;
    };
    let output = run(
        &vm,
        "mkdir p && cd p && git init -q --separate-git-dir=store . && echo hi > a.txt && git add a.txt \
         && git -c user.email=t@t -c user.name=t commit -qm first",
        "",
    )
    .await;
    assert_eq!(code(&output), Some(0), "{output:?}");
    vm.stop().await;
    let project = outer.path().join("p");
    std::fs::write(project.join(".git"), "gitdir: store\n").expect("pointer");
    let vm = boot(&project, false).await.expect("booted");
    let output = run(&vm, "git log --format=%s", "").await;
    assert_eq!(output.stdout.head, "first\n", "{output:?}");
    for command in [
        "touch store/hooks/x",
        "git --git-dir=store config core.fsmonitor x",
    ] {
        let output = run(&vm, command, "").await;
        assert_ne!(code(&output), Some(0), "{command}: {output:?}");
    }
    vm.stop().await;
    assert!(!project.join("store/hooks/x").exists());
}

async fn assert_host_loopback_unreachable(vm: &WslcSandbox) {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("a host loopback port");
    let port = listener.local_addr().expect("bound").port();
    let script = [
        "import socket".to_string(),
        "route = open('/proc/net/route').read().split('\\n')[1:]".into(),
        "gateways = [socket.inet_ntoa(bytes.fromhex(l.split()[2])[::-1]) for l in route if l.split()[1:2] == ['00000000']]".into(),
        "for host in ['127.0.0.1', 'host.wslc.internal', '169.254.73.254'] + gateways:".into(),
        "  try:".into(),
        format!("    socket.create_connection((host, {port}), 3)"),
        "    print('reached', host)".into(),
        "  except OSError:".into(),
        "    print('refused', host)".into(),
    ]
    .join("\n");
    let connect = format!("python3 - <<'EOF'\n{script}\nEOF");
    let output = run(vm, &connect, "").await;
    assert_eq!(code(&output), Some(0), "{output:?}");
    assert!(
        !output.stdout.head.contains("reached"),
        "the guest reached a host loopback port: {output:?}"
    );
    listener.set_nonblocking(true).expect("non-blocking");
    assert!(
        listener.accept().is_err(),
        "the host saw a connection from the guest"
    );
    // A raw frame to the gateway's MAC reaches the host relay past the subnet, so raw sockets must stay closed.
    let raw = run(
        vm,
        "python3 -c \"import socket; socket.socket(socket.AF_PACKET, socket.SOCK_RAW)\"",
        "",
    )
    .await;
    assert!(
        raw.stderr.head.contains("PermissionError"),
        "the guest opened a raw socket: {raw:?}"
    );
}

#[tokio::test]
async fn network_off_reaches_neither_host_loopback_nor_dns() {
    let project = tempfile::tempdir().expect("temp dir");
    let Some(vm) = boot(project.path(), false).await else {
        return;
    };
    assert_host_loopback_unreachable(&vm).await;
    let dns = run(&vm, "getent hosts example.com", "").await;
    assert_ne!(code(&dns), Some(0), "DNS resolved: {dns:?}");
    vm.stop().await;
}

#[tokio::test]
async fn network_on_reaches_the_internet_but_not_host_loopback() {
    let project = tempfile::tempdir().expect("temp dir");
    let Some(vm) = boot(project.path(), true).await else {
        return;
    };
    let https = run(
        &vm,
        "python3 -c \"import socket; socket.create_connection(('example.com', 443), 5)\"",
        "",
    )
    .await;
    assert_eq!(code(&https), Some(0), "HTTPS connect failed: {https:?}");
    assert_host_loopback_unreachable(&vm).await;
    vm.stop().await;
}

#[tokio::test]
async fn cancel_ends_a_run_and_its_children_and_leaves_nothing() {
    let project = tempfile::tempdir().expect("temp dir");
    let Some(vm) = boot(project.path(), false).await else {
        return;
    };
    let cancel = CancelToken::new();
    let later = cancel.clone();
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(1000)).await;
        later.cancel();
    });
    let request = ExecRequest {
        command: "sleep 30 & sleep 31 & wait".into(),
        ..ExecRequest::default()
    };
    let started = Instant::now();
    let output = vm
        .exec(&request, &cancel, CaptureLimits::unbounded())
        .await
        .expect("ends");
    eprintln!(
        "cancel to return: {} ms",
        started.elapsed().as_millis() - 1000
    );
    assert!(output.cancelled);
    assert!(
        started.elapsed() < Duration::from_millis(3000),
        "took {:?}",
        started.elapsed()
    );
    assert_eq!(count(&vm, "sleep").await, "0");
    vm.stop().await;
}

#[tokio::test]
async fn a_timeout_kills_the_run_in_the_container() {
    let project = tempfile::tempdir().expect("temp dir");
    let Some(vm) = boot(project.path(), false).await else {
        return;
    };
    let request = ExecRequest {
        command: "sleep 30".into(),
        ..ExecRequest::default()
    };
    let cancel = CancelToken::new();
    let run_once = vm.exec(&request, &cancel, CaptureLimits::unbounded());
    let ended = tokio::time::timeout(Duration::from_millis(1000), run_once).await;
    assert!(ended.is_err(), "the run should still be going");
    // The kill goes out from Drop without waiting; give it a moment.
    let started = Instant::now();
    let mut left = count(&vm, "sleep").await;
    while left != "0" && started.elapsed() < Duration::from_secs(5) {
        tokio::time::sleep(Duration::from_millis(100)).await;
        left = count(&vm, "sleep").await;
    }
    assert_eq!(left, "0");
    vm.stop().await;
}

/// For runs of `yes`: the host reads the container at full speed, and tests beside measure this process's memory.
fn small() -> CaptureLimits {
    CaptureLimits {
        limit: 1 << 16,
        head: 1 << 15,
        tail: 1 << 15,
    }
}

/// A run whose caller stopped reading keeps reading wslc and answers cancel; other runs go on meanwhile.
#[tokio::test]
async fn a_caller_that_stopped_reading_does_not_stall_other_runs() {
    let project = tempfile::tempdir().expect("temp dir");
    let Some(vm) = boot(project.path(), false).await else {
        return;
    };
    let (sender, _unread) = tokio::sync::mpsc::channel(OUTPUT_CHUNKS);
    let flood = ExecRequest {
        command: "yes".into(),
        output: Some(sender),
        ..ExecRequest::default()
    };
    let cancel = CancelToken::new();
    let other = async {
        tokio::time::sleep(Duration::from_millis(1000)).await;
        let started = Instant::now();
        let ran = tokio::time::timeout(Duration::from_secs(5), run(&vm, "echo done", "")).await;
        cancel.cancel();
        (ran, started.elapsed())
    };
    let flooded = tokio::time::timeout(Duration::from_secs(10), vm.exec(&flood, &cancel, small()));
    let (flooded, (ran, took)) = tokio::join!(flooded, other);
    let flooded = flooded.expect("cancel ends the run").expect("ends");
    assert!(flooded.cancelled);
    let ran = ran.expect("the other run is not stalled");
    eprintln!("the other run took {took:?}");
    assert_eq!(ran.stdout.head, "done\n");
    assert_eq!(count(&vm, "yes").await, "0");
    vm.stop().await;
}

/// This process's committed private memory, asked of PowerShell so the tests need no Windows API crate.
async fn private_bytes() -> u64 {
    let pid = std::process::id().to_string();
    let output = spawn::exec_hidden(
        "powershell",
        &[
            "-NoProfile",
            "-Command",
            &format!("(Get-Process -Id {pid}).PrivateMemorySize64"),
        ],
        |_| {},
    )
    .await
    .expect("powershell runs");
    String::from_utf8_lossy(&output.stdout)
        .trim()
        .parse()
        .expect("a byte count")
}

/// `yes` for three seconds with a caller that never reads: the host must skip live chunks, not buffer them.
#[tokio::test]
async fn a_caller_that_never_reads_keeps_host_memory_bounded() {
    let project = tempfile::tempdir().expect("temp dir");
    let Some(vm) = boot(project.path(), false).await else {
        return;
    };
    let (sender, unread) = tokio::sync::mpsc::channel(OUTPUT_CHUNKS);
    let request = ExecRequest {
        command: "yes".into(),
        output: Some(sender),
        ..ExecRequest::default()
    };
    let cancel = CancelToken::new();
    let before = private_bytes().await;
    let watch = async {
        let started = Instant::now();
        let mut grown = 0;
        // Stops early past 1 GiB, so an unbounded buffer cannot exhaust the host.
        while started.elapsed() < Duration::from_secs(3) && grown < 1 << 30 {
            tokio::time::sleep(Duration::from_millis(100)).await;
            grown = grown.max(private_bytes().await.saturating_sub(before));
        }
        cancel.cancel();
        (grown, started.elapsed())
    };
    let (output, (grown, after)) = tokio::join!(vm.exec(&request, &cancel, small()), watch);
    drop(unread);
    eprintln!("private memory grew {} KiB in {after:?}", grown >> 10);
    let output = output.expect("ends");
    assert!(output.cancelled);
    let read = output.stdout.head.len() + output.stdout.tail.len() + output.stdout.cut;
    eprintln!("read {} MiB from the container", read >> 20);
    assert!(read > (OUTPUT_CHUNKS + 1) * 8192, "read {read} bytes");
    assert!(grown < 32 << 20, "grew {} MiB", grown >> 20);
    vm.stop().await;
}

#[tokio::test]
async fn long_commands_with_newlines_and_quotes_work() {
    let project = tempfile::tempdir().expect("temp dir");
    let Some(vm) = boot(project.path(), false).await else {
        return;
    };
    // Longer than the 32767 characters a Windows command line holds.
    let text = "x\"'\\ ".repeat(20_000);
    let command = format!("cat <<'EOF' | wc -c\n{text}\nEOF\necho second line");
    let output = run(&vm, &command, "").await;
    assert_eq!(code(&output), Some(0), "{output:?}");
    assert_eq!(output.stdout.head, "100001\nsecond line\n");
    let reads = run(&vm, "cat; echo end", "").await;
    assert_eq!(reads.stdout.head, "end\n", "the command gets no input");
    vm.stop().await;
}

#[tokio::test]
async fn output_streams_in_order_before_the_run_ends() {
    let project = tempfile::tempdir().expect("temp dir");
    let Some(vm) = boot(project.path(), false).await else {
        return;
    };
    let (sender, mut chunks) = tokio::sync::mpsc::channel(OUTPUT_CHUNKS);
    let request = ExecRequest {
        command: "for i in 1 2 3; do echo $i; echo e$i >&2; sleep 0.5; done".into(),
        output: Some(sender),
        ..ExecRequest::default()
    };
    let started = Instant::now();
    let reader = tokio::spawn(async move {
        let mut seen = Vec::new();
        while let Some((stream, text)) = chunks.recv().await {
            seen.push((started.elapsed(), stream, text));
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
    let text = |wanted: Stream| -> String {
        seen.iter()
            .filter(|(_, stream, _)| *stream == wanted)
            .map(|(_, _, text)| text.as_str())
            .collect()
    };
    assert_eq!(text(Stream::Stdout), "1\n2\n3\n");
    assert_eq!(text(Stream::Stderr), "e1\ne2\ne3\n");
    assert_eq!(output.stdout.head, "1\n2\n3\n");
    assert!(
        seen[0].0 + Duration::from_millis(800) < ended,
        "the first chunk came at {:?}, the run ended at {ended:?}",
        seen[0].0
    );
    vm.stop().await;
}

#[tokio::test]
async fn nothing_but_the_project_survives_stop() {
    let project = tempfile::tempdir().expect("temp dir");
    let Some(vm) = boot(project.path(), false).await else {
        return;
    };
    let wrote = run(&vm, "echo kept > kept.txt; echo lost > /root/lost.txt", "").await;
    assert_eq!(code(&wrote), Some(0), "{wrote:?}");
    let name = vm.name().to_string();
    vm.stop().await;
    assert!(!exists(&name).await, "the container outlived stop");
    let Some(next) = boot(project.path(), false).await else {
        return;
    };
    let read = run(&next, "cat kept.txt; cat /root/lost.txt 2>&1", "").await;
    assert!(read.stdout.head.starts_with("kept\n"), "{read:?}");
    assert!(read.stdout.head.contains("No such file"), "{read:?}");
    next.stop().await;
}

/// A dropped sandbox stands in for a cancelled task: its container may not keep running.
#[tokio::test]
async fn dropping_a_sandbox_removes_its_container() {
    let project = tempfile::tempdir().expect("temp dir");
    let Some(vm) = boot(project.path(), false).await else {
        return;
    };
    let name = vm.name().to_string();
    drop(vm);
    let started = Instant::now();
    while exists(&name).await && started.elapsed() < Duration::from_secs(10) {
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    assert!(!exists(&name).await, "the container outlived the drop");
}
