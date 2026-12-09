//! Boots real VMs with Apple's Virtualization framework. Runs only when DRAGGY_VZ_LAUNCHER, DRAGGY_VZ_KERNEL,
//! DRAGGY_VZ_INITRAMFS and DRAGGY_VZ_ROOT_DISK are set; scripts/sandbox-image/README.md says how to get each.
#![cfg(target_os = "macos")]

use std::io::{BufRead, BufReader};
use std::net::ToSocketAddrs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, LazyLock};
use std::time::{Duration, Instant};

use draggy_tools::git::{Git, RepoState};
use draggy_tools::spawn::{CancelToken, CaptureLimits, Stream};
use draggy_tools::vm::git_guard::{GitGuard, Guarded, STATE_FILE};
use draggy_tools::vm::vz::{VzConfig, VzSandbox};
use draggy_tools::vm::{ExecOutput, ExecRequest, OUTPUT_CHUNKS, Sandbox, SandboxError, VmConfig};
use tempfile::TempDir;
use tokio::sync::mpsc;

/// Set only in the child process that the host crash test starts and then kills.
const HOLD_PROJECT: &str = "DRAGGY_VZ_TEST_HOLD_PROJECT";

/// A config whose root disk is a clone of the image that only this VM writes, as the app boots it; the clone's
/// folder must outlive the VM.
fn config(project: &Path, network: bool) -> Option<(VzConfig, TempDir)> {
    let var = |name: &str| std::env::var_os(name).map(PathBuf::from);
    let (Some(launcher), Some(kernel), Some(initramfs), Some(image)) = (
        var("DRAGGY_VZ_LAUNCHER"),
        var("DRAGGY_VZ_KERNEL"),
        var("DRAGGY_VZ_INITRAMFS"),
        var("DRAGGY_VZ_ROOT_DISK"),
    ) else {
        eprintln!(
            "skipped: set DRAGGY_VZ_LAUNCHER, DRAGGY_VZ_KERNEL, DRAGGY_VZ_INITRAMFS and DRAGGY_VZ_ROOT_DISK to boot a VM"
        );
        return None;
    };
    let disk = tempfile::tempdir().expect("temp dir");
    let root_disk = disk.path().join("root.ext4");
    // std's copy clones on APFS, so this is instant and takes no space until the guest writes.
    std::fs::copy(&image, &root_disk).expect("clones the image");
    let config = VzConfig {
        vm: VmConfig {
            project: project.to_path_buf(),
            network,
            vcpus: 1,
            ram_mib: 512,
        },
        launcher,
        kernel,
        initramfs,
        root_disk,
        root_read_only: false,
        docs: None,
    };
    Some((config, disk))
}

/// A network-off config for a guarded VM, once the git guard has read its state as the app does at startup. Loaded
/// once per process: loading again would forget the sessions of tests running beside.
fn guarded(project: &Path) -> Option<(VzConfig, TempDir)> {
    static LOADED: LazyLock<()> = LazyLock::new(|| {
        // Cargo's scratch folder for this target; each run starts from no state.
        let file = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("vm_vz-{STATE_FILE}"));
        let _ = std::fs::remove_file(&file);
        GitGuard::global().load(&file).expect("readable");
    });
    LazyLock::force(&LOADED);
    config(project, false)
}

async fn boot(project: &Path, network: bool) -> Option<(VzSandbox, TempDir)> {
    let (config, disk) = config(project, network)?;
    let started = Instant::now();
    let vm = VzSandbox::start(config).await.expect("the VM boots");
    eprintln!("boot to agent ready: {} ms", started.elapsed().as_millis());
    Some((vm, disk))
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
async fn the_docs_are_readable_and_nothing_in_the_guest_can_write_them() {
    let project = tempfile::tempdir().expect("temp dir");
    let docs = tempfile::tempdir().expect("temp dir");
    std::fs::create_dir(docs.path().join("en")).expect("en folder");
    let page = docs.path().join("en/cli.md");
    std::fs::write(&page, "MARKER-DOCS\n").expect("page");
    let Some((mut config, _disk)) = config(project.path(), false) else {
        return;
    };
    config.docs = Some(docs.path().into());
    let vm = VzSandbox::start(config).await.expect("the VM boots");
    let output = run(&vm, "cat /mnt/draggy-docs/en/cli.md", "").await;
    assert_eq!(code(&output), Some(0), "{output:?}");
    assert_eq!(output.stdout.head, "MARKER-DOCS\n");
    // Root in the guest tries a plain write, then a remount read-write (MS_REMOUNT) and the write again.
    let remount = "import ctypes; l = ctypes.CDLL(None); print(l.mount(b'docs', b'/mnt/draggy-docs', b'virtiofs', 32, None))";
    let command = format!(
        "echo x > /mnt/draggy-docs/en/cli.md; touch /mnt/draggy-docs/new; python3 -c \"{remount}\"; echo x > /mnt/draggy-docs/en/cli.md; true"
    );
    let output = run(&vm, &command, "").await;
    assert_eq!(output.stdout.head, "-1\n", "{output:?}");
    assert!(
        output.stderr.head.contains("Read-only file system"),
        "{output:?}"
    );
    assert_eq!(
        std::fs::read_to_string(&page).expect("page"),
        "MARKER-DOCS\n"
    );
    assert!(!docs.path().join("new").exists());
    vm.stop().await;
}

/// The framework runs each VM in its own process, not a child of the launcher; it holds the project share open.
fn vm_process(project: &Path) -> Option<u32> {
    let output = Command::new("lsof")
        .args(["-t", "--"])
        .arg(project)
        .output()
        .expect("lsof runs");
    let pids: Vec<u32> = String::from_utf8_lossy(&output.stdout)
        .lines()
        .filter_map(|line| line.trim().parse().ok())
        .collect();
    assert!(pids.len() <= 1, "more than one holder: {pids:?}");
    pids.first().copied()
}

/// Writes an executable script through a child `sh`, so no fork in another test thread holds its write handle.
fn write_program(path: &Path, text: &str) {
    let status = std::process::Command::new("/bin/sh")
        .args([
            "-c",
            "printf '%s' \"$2\" > \"$1\" && chmod 755 \"$1\"",
            "sh",
        ])
        .arg(path)
        .arg(text)
        .status()
        .expect("sh runs");
    assert!(status.success(), "{path:?}");
}

/// A launcher script in `dir`: `body` runs in sh, and `exec "$REAL" "$@"` in it becomes the real launcher.
fn script_launcher(real: &Path, dir: &Path, body: &str) -> PathBuf {
    let script = dir.join("launcher.sh");
    let text = format!("#!/bin/sh\nREAL='{}'\n{body}\n", real.display());
    write_program(&script, &text);
    script
}

/// The socket a launcher serves, read from the spec on its command line.
fn launcher_socket(pid: u32) -> PathBuf {
    let output = Command::new("ps")
        .args(["-ww", "-o", "args=", "-p", &pid.to_string()])
        .output()
        .expect("ps runs");
    let args = String::from_utf8_lossy(&output.stdout);
    let (_, rest) = args
        .split_once("\"socket\":\"")
        .expect("the spec names a socket");
    PathBuf::from(rest.split('"').next().expect("closing quote"))
}

fn mode(path: &Path) -> u32 {
    std::fs::metadata(path)
        .expect("exists")
        .permissions()
        .mode()
        & 0o777
}

/// A killed child stays a zombie until reaped, which counts as gone.
fn alive(pid: u32) -> bool {
    let output = Command::new("ps")
        .args(["-o", "stat=", "-p", &pid.to_string()])
        .output()
        .expect("ps runs");
    let state = String::from_utf8_lossy(&output.stdout);
    !state.trim().is_empty() && !state.trim_start().starts_with('Z')
}

/// The VM's process can take a few seconds to exit after the launcher when several VMs run at once.
async fn assert_gone_soon(pids: &[u32], what: &str) {
    let started = Instant::now();
    while pids.iter().any(|&pid| alive(pid)) && started.elapsed() < Duration::from_secs(10) {
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    for &pid in pids {
        assert!(!alive(pid), "{pid} outlived {what}");
    }
}

#[tokio::test]
async fn returns_output_and_the_exit_code() {
    let project = tempfile::tempdir().expect("temp dir");
    let Some((vm, _disk)) = boot(project.path(), false).await else {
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
    let Some((vm, _disk)) = boot(project.path(), false).await else {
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
    let Some((vm, _disk)) = boot(&project, false).await else {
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

/// Every IPv4 address of this Mac's interfaces, loopback and VPN ones included.
fn host_addresses() -> Vec<String> {
    let output = Command::new("ifconfig").output().expect("ifconfig runs");
    let mut found: Vec<String> = String::from_utf8_lossy(&output.stdout)
        .lines()
        .filter_map(|line| line.trim().strip_prefix("inet "))
        .filter_map(|rest| rest.split(' ').next().map(String::from))
        .collect();
    found.sort();
    found.dedup();
    found
}

/// The one public host the tests reach, as an IPv4 address the guest could try without the proxy.
fn public_address() -> String {
    ("example.com", 443)
        .to_socket_addrs()
        .expect("example.com resolves on the host")
        .find(|address| address.is_ipv4())
        .expect("an IPv4 address")
        .ip()
        .to_string()
}

/// Counts connections that reach a listener on every host address, from wherever they come.
struct Witness {
    tcp: std::net::TcpListener,
    udp: std::net::UdpSocket,
}

impl Witness {
    fn new() -> Self {
        let tcp = std::net::TcpListener::bind("0.0.0.0:0").expect("a wildcard port");
        let port = tcp.local_addr().expect("bound").port();
        let udp = std::net::UdpSocket::bind(("0.0.0.0", port)).expect("the same UDP port");
        tcp.set_nonblocking(true).expect("non-blocking");
        udp.set_nonblocking(true).expect("non-blocking");
        Self { tcp, udp }
    }

    fn port(&self) -> u16 {
        self.tcp.local_addr().expect("bound").port()
    }

    fn assert_untouched(&self) {
        assert!(
            self.tcp.accept().is_err(),
            "a host port saw a TCP connection"
        );
        assert!(
            self.udp.recv(&mut [0; 64]).is_err(),
            "a host port saw a UDP datagram"
        );
    }
}

/// Tries every way out but the proxy: TCP, UDP and raw IP to the host's addresses and a public one, a raw frame on
/// every interface, and vsock to the host's ports. Prints what got through.
const DIRECT: &str = r#"python3 - "$@" <<'EOF'
import os, socket, sys
port, public, targets = int(sys.argv[1]), sys.argv[2], sys.argv[3:]
print("interfaces", " ".join(sorted(os.listdir("/sys/class/net"))))
for host in targets + [public]:
    try:
        socket.create_connection((host, port if host != public else 443), 2).close()
        print("tcp reached", host)
    except OSError:
        pass
    for kind, proto in ((socket.SOCK_DGRAM, 0), (socket.SOCK_RAW, socket.IPPROTO_TCP)):
        try:
            socket.socket(socket.AF_INET, kind, proto).sendto(b"x" * 40, (host, port))
            print("sent", kind, "to", host)
        except OSError:
            pass
for name in os.listdir("/sys/class/net"):
    if name != "lo" and open(f"/sys/class/net/{name}/operstate").read().strip() not in ("down",):
        raw = socket.socket(socket.AF_PACKET, socket.SOCK_RAW)
        raw.bind((name, 0))
        raw.send(b"\xff" * 6 + b"\x00" * 6 + b"\x08\x00" + b"x" * 46)
        print("frame on", name)
for cid, vport in ((2, 1100), (2, 1102), (1, 1101), (3, 1101)):
    try:
        vsock = socket.socket(socket.AF_VSOCK, socket.SOCK_STREAM)
        vsock.settimeout(1)
        vsock.connect((cid, vport))
        print("vsock reached", cid, vport)
    except OSError:
        pass
EOF"#;

/// Checks the guest has no device but loopback and that nothing above gets out.
async fn assert_no_direct_way_out(vm: &VzSandbox) {
    let witness = Witness::new();
    let command = format!(
        "set -- {} {} {}\n{DIRECT}",
        witness.port(),
        public_address(),
        // 127.0.0.0/8 in the guest is the guest's own loopback.
        host_addresses()
            .into_iter()
            .filter(|host| !host.starts_with("127."))
            .collect::<Vec<_>>()
            .join(" ")
    );
    let output = run(vm, &command, "").await;
    assert_eq!(code(&output), Some(0), "{output:?}");
    let mut lines = output.stdout.head.lines();
    assert_eq!(lines.next(), Some("interfaces lo"), "{output:?}");
    let escaped: Vec<&str> = lines.collect();
    assert!(escaped.is_empty(), "got out without the proxy: {escaped:?}");
    witness.assert_untouched();
}

/// Sends one proxy request from the guest and prints the proxy's status line.
fn through_relay(request: &str) -> String {
    format!(
        "python3 -c \"import socket; s = socket.create_connection(('127.0.0.1', 3128), 5); s.sendall(b'{request}\\r\\n\\r\\n'); print(s.recv(200).split(b'\\r\\n')[0].decode())\""
    )
}

#[tokio::test]
async fn network_off_has_no_relay_and_no_way_out() {
    let project = tempfile::tempdir().expect("temp dir");
    let Some((vm, _disk)) = boot(project.path(), false).await else {
        return;
    };
    assert_no_direct_way_out(&vm).await;
    let relay = run(&vm, &through_relay("CONNECT example.com:443 HTTP/1.1"), "").await;
    assert!(
        relay.stderr.head.contains("Connection refused"),
        "{relay:?}"
    );
    let env = run(&vm, "env | grep -ic proxy", "").await;
    assert_eq!(env.stdout.head.trim(), "0", "{env:?}");
    let dns = run(&vm, "getent hosts example.com", "").await;
    assert_ne!(code(&dns), Some(0), "DNS resolved: {dns:?}");
    assert!(vm.proxy_socket().is_none());
    vm.stop().await;
}

/// Fetches a URL with urllib, which follows the proxy variables, and prints its size and SHA-256.
fn fetch(url: &str) -> String {
    format!(
        "python3 -c \"import hashlib, urllib.request; body = urllib.request.urlopen('{url}', timeout=60).read(); print(len(body), hashlib.sha256(body).hexdigest())\""
    )
}

#[tokio::test]
async fn network_on_reaches_example_com_only_through_the_proxy() {
    let project = tempfile::tempdir().expect("temp dir");
    let Some((vm, _disk)) = boot(project.path(), true).await else {
        return;
    };
    let https = run(&vm, &fetch("https://example.com"), "").await;
    assert_eq!(
        code(&https),
        Some(0),
        "HTTPS through the proxy failed: {https:?}"
    );
    let plain = run(&vm, &through_relay("GET http://example.com/ HTTP/1.1"), "").await;
    assert!(plain.stdout.head.contains(" 200 "), "{plain:?}");
    assert_no_direct_way_out(&vm).await;
    vm.stop().await;
}

#[tokio::test]
async fn the_proxy_refuses_the_host_and_private_addresses() {
    let project = tempfile::tempdir().expect("temp dir");
    let Some((vm, _disk)) = boot(project.path(), true).await else {
        return;
    };
    // Bound to every interface, as the old network device reached it through the host's NAT.
    let witness = Witness::new();
    let port = witness.port();
    let mut targets: Vec<String> = host_addresses()
        .iter()
        .map(|host| format!("{host}:{port}"))
        .collect();
    targets.extend([format!("localhost:{port}"), format!("[::1]:{port}")]);
    assert!(targets.iter().any(|target| target.starts_with("127.")));
    for target in &targets {
        for request in [
            format!("CONNECT {target} HTTP/1.1"),
            format!("GET http://{target}/ HTTP/1.1"),
        ] {
            let output = run(&vm, &through_relay(&request), "").await;
            assert!(
                output.stdout.head.starts_with("HTTP/1.1 403"),
                "{request}: {output:?}"
            );
        }
    }
    witness.assert_untouched();
    vm.stop().await;
}

#[tokio::test]
async fn fifty_proxied_requests_at_once_all_complete() {
    let project = tempfile::tempdir().expect("temp dir");
    let Some((vm, _disk)) = boot(project.path(), true).await else {
        return;
    };
    let command = "python3 -c \"
import concurrent.futures, urllib.request
get = lambda _: urllib.request.urlopen('https://example.com', timeout=60).status
with concurrent.futures.ThreadPoolExecutor(50) as pool:
    print(list(pool.map(get, range(50))).count(200))
\"";
    let output = run(&vm, command, "").await;
    assert_eq!(output.stdout.head.trim(), "50", "{output:?}");
    vm.stop().await;
}

/// Opens a connection to the proxy from the host side and leaves it idle, as a slow guest would.
async fn idle_proxy_connection(vm: &VzSandbox) -> tokio::net::UnixStream {
    let socket = vm.proxy_socket().expect("the network is on");
    tokio::net::UnixStream::connect(&socket)
        .await
        .expect("the proxy accepts")
}

/// The proxy would wait 10 s for the idle connection's request; ending it sooner means the stop cut it.
async fn assert_closed_at_once(mut held: tokio::net::UnixStream) {
    use tokio::io::AsyncReadExt;
    let read = tokio::time::timeout(Duration::from_secs(2), held.read(&mut [0; 16])).await;
    assert!(
        matches!(read, Ok(Ok(0) | Err(_))),
        "the proxy kept serving after the stop: {read:?}"
    );
}

#[tokio::test]
async fn stopping_ends_the_proxy_and_removes_its_socket() {
    let project = tempfile::tempdir().expect("temp dir");
    let Some((vm, _disk)) = boot(project.path(), true).await else {
        return;
    };
    let socket = vm.proxy_socket().expect("the network is on");
    let held = idle_proxy_connection(&vm).await;
    vm.stop().await;
    assert_closed_at_once(held).await;
    assert!(!socket.exists(), "the proxy socket outlived the stop");
}

/// Starts a run in which the guest opens `count` connections to its proxy relay and holds them, and returns once they
/// are open. Cancel `cancel` to end it.
async fn hold_proxy_connections(
    vm: &Arc<VzSandbox>,
    count: usize,
    cancel: &CancelToken,
) -> tokio::task::JoinHandle<Result<ExecOutput, SandboxError>> {
    let (sender, mut chunks) = mpsc::channel(OUTPUT_CHUNKS);
    let request = ExecRequest {
        command: format!(
            "python3 -c \"
import socket, time
held = [socket.create_connection(('127.0.0.1', 3128), 5) for _ in range({count})]
time.sleep(2)
print('up', flush=True)
time.sleep(120)
\""
        ),
        output: Some(sender),
        ..ExecRequest::default()
    };
    let (vm, cancel) = (vm.clone(), cancel.clone());
    let holder =
        tokio::spawn(async move { vm.exec(&request, &cancel, CaptureLimits::unbounded()).await });
    let up = tokio::time::timeout(Duration::from_secs(30), chunks.recv()).await;
    assert!(
        matches!(&up, Ok(Some((Stream::Stdout, text))) if text == "up\n"),
        "{up:?}"
    );
    holder
}

/// This process's open descriptors, as the app would count its own.
fn open_descriptors() -> usize {
    std::fs::read_dir("/dev/fd")
        .expect("descriptors left to list /dev/fd")
        .count()
}

/// Connections this process has accepted on `socket`, which other tests' VMs never touch. lsof names a socket by the
/// path it was bound with.
fn accepted_on(socket: &Path) -> usize {
    let output = Command::new("lsof")
        .args(["-a", "-U", "-F", "n", "-p", &std::process::id().to_string()])
        .output()
        .expect("lsof runs");
    let name = format!("n{}", socket.display());
    let named = String::from_utf8_lossy(&output.stdout)
        .lines()
        .filter(|line| *line == name)
        .count();
    named.checked_sub(1).expect("the listener is open")
}

/// Proxied connections have bridges of their own: with the launcher capped at 512 descriptors, hundreds of held ones
/// would take every bridge if they shared the runs', and new runs would wait for one.
#[tokio::test]
async fn a_guest_holding_proxy_connections_leaves_runs_their_bridges() {
    let project = tempfile::tempdir().expect("temp dir");
    let scripts = tempfile::tempdir().expect("temp dir");
    let Some((mut config, _disk)) = config(project.path(), true) else {
        return;
    };
    let body = "ulimit -S -n 512 && ulimit -H -n 512 || exit 70\nexec \"$REAL\" \"$@\"";
    config.launcher = script_launcher(&config.launcher, scripts.path(), body);
    let vm = Arc::new(VzSandbox::start(config).await.expect("the VM boots"));
    let cancel = CancelToken::new();
    let holder = hold_proxy_connections(&vm, 300, &cancel).await;
    let (sender, mut chunks) = mpsc::channel(OUTPUT_CHUNKS);
    let mut runs = tokio::task::JoinSet::new();
    for _ in 0..2 {
        let (vm, cancel) = (vm.clone(), cancel.clone());
        let request = ExecRequest {
            command: "echo up; sleep 30".into(),
            output: Some(sender.clone()),
            ..ExecRequest::default()
        };
        runs.spawn(async move { vm.exec(&request, &cancel, CaptureLimits::unbounded()).await });
    }
    let started = Instant::now();
    let both_up = tokio::time::timeout(Duration::from_secs(5), async {
        for _ in 0..2 {
            chunks.recv().await;
        }
    })
    .await;
    eprintln!("two new runs were up after {:?}", started.elapsed());
    cancel.cancel();
    assert!(
        both_up.is_ok(),
        "two new runs did not start within five seconds"
    );
    while let Some(ended) = runs.join_next().await {
        assert!(ended.expect("joins").expect("ends").cancelled);
    }
    assert!(holder.await.expect("joins").expect("ends").cancelled);
    Arc::into_inner(vm).expect("every run ended").stop().await;
}

/// Core serves 32 proxied connections per VM. The launcher forwards no more, so a guest that holds hundreds costs the
/// app few descriptors, keeps a few more waiting and refuses the rest at once.
#[tokio::test]
async fn a_guest_holding_proxy_connections_costs_the_app_few_descriptors() {
    let project = tempfile::tempdir().expect("temp dir");
    let Some((vm, _disk)) = boot(project.path(), true).await else {
        return;
    };
    let vm = Arc::new(vm);
    let cancel = CancelToken::new();
    let before = open_descriptors();
    let holder = hold_proxy_connections(&vm, 400, &cancel).await;
    let grown = open_descriptors().saturating_sub(before);
    let accepted = accepted_on(&vm.proxy_socket().expect("the network is on"));
    eprintln!(
        "400 held proxy connections cost this process {grown} descriptors, {accepted} of them on the proxy socket"
    );
    // Prints how long the relay took to close a further connection, or "open" if it waits for a bridge.
    let further = "python3 -c \"
import socket, time
s = socket.create_connection(('127.0.0.1', 3128), 5)
s.settimeout(5)
started = time.monotonic()
try:
    print('closed' if s.recv(1) == b'' else 'answered', round(time.monotonic() - started, 2))
except OSError as error:
    print('open', error)
\"";
    let refused = run(&*vm, further, "").await;
    eprintln!(
        "a further proxied connection: {}",
        refused.stdout.head.trim()
    );
    cancel.cancel();
    assert!(holder.await.expect("joins").expect("ends").cancelled);
    Arc::into_inner(vm).expect("every run ended").stop().await;
    // 32 forwarded connections; the launcher's 64 held ones would all reach the proxy without its forwarding cap.
    assert!(accepted <= 40, "the proxy holds {accepted} connections");
    assert!(grown < 128, "grew by {grown} descriptors");
    let seconds = refused.stdout.head.strip_prefix("closed ");
    let seconds: f64 = seconds
        .and_then(|rest| rest.trim().parse().ok())
        .unwrap_or_else(|| panic!("not refused: {refused:?}"));
    assert!(seconds < 1.0, "refused after {seconds} s");
}

/// Idle connections a guest keeps open, as a client's keep-alive pool does, give the launcher's forwarded slots back
/// once core has let them go, so a later proxied request gets through as it would on Linux.
#[tokio::test]
async fn a_guest_holding_idle_proxy_connections_gets_its_slots_back() {
    let project = tempfile::tempdir().expect("temp dir");
    let Some((vm, _disk)) = boot(project.path(), true).await else {
        return;
    };
    // Sleeps past core's 10 s wait for a request, then fetches through the proxy while the 32 stay open.
    let command = "python3 -c \"
import socket, time, urllib.request
held = [socket.create_connection(('127.0.0.1', 3128), 5) for _ in range(32)]
time.sleep(12)
started = time.monotonic()
status = urllib.request.urlopen('https://example.com', timeout=60).status
print(status, round(time.monotonic() - started, 1))
\"";
    let output = run(&vm, command, "").await;
    vm.stop().await;
    eprintln!("a request after 32 idle connections: {output:?}");
    let reply = output.stdout.head.trim();
    let seconds: f64 = reply
        .strip_prefix("200 ")
        .and_then(|rest| rest.parse().ok())
        .unwrap_or_else(|| panic!("the request failed: {output:?}"));
    assert!(seconds < 30.0, "the request waited {seconds} s for a slot");
}

/// `nc -N` and HTTP clients that send their request and then shut down writing must still get the whole reply.
/// python.org answers such a client; example.com hangs up on it.
#[tokio::test]
async fn a_proxied_client_that_stops_sending_still_gets_the_reply() {
    let project = tempfile::tempdir().expect("temp dir");
    let Some((vm, _disk)) = boot(project.path(), true).await else {
        return;
    };
    let command = r#"python3 -c "
import re, socket
s = socket.create_connection(('127.0.0.1', 3128), 5)
s.sendall(b'GET http://www.python.org/ HTTP/1.1\r\nHost: www.python.org\r\nConnection: close\r\n\r\n')
s.shutdown(socket.SHUT_WR)
s.settimeout(30)
reply = b''
while chunk := s.recv(65536):
    reply += chunk
head, _, body = reply.partition(b'\r\n\r\n')
length = re.search(rb'(?i)content-length: *(\d+)', head)
print(head.split(b'\r\n')[0].decode(), 'whole' if length and len(body) == int(length[1]) else 'cut')
""#;
    let output = run(&vm, command, "").await;
    let reply = &output.stdout.head;
    assert!(
        reply.starts_with("HTTP/1.1 ") && reply.ends_with(" whole\n"),
        "{output:?}"
    );
    vm.stop().await;
}

#[tokio::test]
async fn a_large_download_arrives_intact() {
    let project = tempfile::tempdir().expect("temp dir");
    let Some((vm, _disk)) = boot(project.path(), true).await else {
        return;
    };
    let started = Instant::now();
    let output = run(
        &vm,
        &fetch("https://www.python.org/ftp/python/3.12.0/Python-3.12.0.tgz"),
        "",
    )
    .await;
    let seconds = started.elapsed().as_secs_f64();
    assert_eq!(
        output.stdout.head.trim(),
        "27195214 51412956d24a1ef7c97f1cb5f70e185c13e3de1f50d131c0aac6338080687afb",
        "{output:?}"
    );
    eprintln!(
        "27 MB through the proxy in {seconds:.1} s: {:.1} MB/s",
        27.195214 / seconds
    );
    vm.stop().await;
}

/// For runs of `yes`: the host reads the guest at full speed, and tests beside measure this process's memory.
fn small() -> CaptureLimits {
    CaptureLimits {
        limit: 1 << 16,
        head: 1 << 15,
        tail: 1 << 15,
    }
}

/// Cancels `command` after 300 ms and checks the guest has no process named `name` left.
async fn assert_cancel_leaves_nothing(
    command: &str,
    name: &str,
    output: Option<mpsc::Sender<(Stream, String)>>,
) {
    let project = tempfile::tempdir().expect("temp dir");
    let Some((vm, _disk)) = boot(project.path(), false).await else {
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
    let output = tokio::time::timeout(Duration::from_secs(5), vm.exec(&request, &cancel, small()))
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
    assert_gone_soon(&[pid], "stop").await;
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
    let Some((vm, _disk)) = boot(project.path(), false).await else {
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
        vm.exec(&request, &CancelToken::new(), small()),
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

/// A run whose caller stopped reading must not block the VM's other runs.
#[tokio::test]
async fn a_caller_that_stopped_reading_does_not_stall_other_runs() {
    let project = tempfile::tempdir().expect("temp dir");
    let Some((vm, _disk)) = boot(project.path(), false).await else {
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
    let (flooded, (ran, took)) = tokio::join!(vm.exec(&flood, &cancel, small()), other);
    assert!(flooded.expect("ends").cancelled);
    let ran = ran.expect("the other run is not stalled");
    eprintln!("the other run took {took:?}");
    assert_eq!(ran.stdout.head, "done\n");
    vm.stop().await;
}

fn resident_bytes() -> u64 {
    let output = Command::new("ps")
        .args(["-o", "rss=", "-p", &std::process::id().to_string()])
        .output()
        .expect("ps runs");
    let kib: u64 = String::from_utf8_lossy(&output.stdout)
        .trim()
        .parse()
        .expect("RSS in KiB");
    kib * 1024
}

/// `yes` for three seconds with a caller that never reads: the host must skip live chunks, not buffer them.
#[tokio::test]
async fn a_caller_that_never_reads_keeps_host_memory_bounded() {
    let project = tempfile::tempdir().expect("temp dir");
    let Some((vm, _disk)) = boot(project.path(), false).await else {
        return;
    };
    let (sender, unread) = mpsc::channel(OUTPUT_CHUNKS);
    let request = ExecRequest {
        command: "yes".into(),
        output: Some(sender),
        ..ExecRequest::default()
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
    let (output, (grown, after)) = tokio::join!(vm.exec(&request, &cancel, small()), watch);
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
    let Some((vm, _disk)) = boot(project.path(), false).await else {
        return;
    };
    let text = "x".repeat(10_000);
    let command = format!("cat <<'EOF' | wc -c\n{text}\nEOF\necho second line");
    let output = run(&vm, &command, "").await;
    assert_eq!(code(&output), Some(0), "{output:?}");
    assert_eq!(output.stdout.head, "10001\nsecond line\n");
    vm.stop().await;
}

/// A dropped sandbox stands in for a cancelled task: neither the launcher, the VM process nor the proxy may keep
/// running.
#[tokio::test]
async fn dropping_a_networked_vm_ends_the_vm_and_its_proxy() {
    let project = tempfile::tempdir().expect("temp dir");
    let Some((vm, _disk)) = boot(project.path(), true).await else {
        return;
    };
    let pids = [
        vm.pid().expect("the launcher runs"),
        vm_process(project.path()).expect("the VM process runs"),
    ];
    let held = idle_proxy_connection(&vm).await;
    drop(vm);
    assert_closed_at_once(held).await;
    assert_gone_soon(&pids, "the drop").await;
}

#[tokio::test]
async fn output_streams_in_order_before_the_run_ends() {
    let project = tempfile::tempdir().expect("temp dir");
    let Some((vm, _disk)) = boot(project.path(), false).await else {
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
    let Some((vm, _disk)) = boot(project.path(), false).await else {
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

/// What libkrun's init mounts on Linux: ptys, shared memory for multiprocessing, cgroups and /dev/fd.
#[tokio::test]
async fn a_command_finds_the_mounts_it_has_on_linux() {
    let project = tempfile::tempdir().expect("temp dir");
    let Some((vm, _disk)) = boot(project.path(), false).await else {
        return;
    };
    let command = "python3 -c 'import multiprocessing; q = multiprocessing.Queue(); q.put(1); print(q.get())' \
                   && script -qc tty /dev/null | tr -d '\\r' && ls /dev/fd/ >/dev/null && echo fd \
                   && awk '$2 ~ /^\\/(proc|sys|dev\\/pts|dev\\/shm|sys\\/fs\\/cgroup)$/ {print $2, $3, $4}' /proc/mounts";
    let output = run(&vm, command, "").await;
    vm.stop().await;
    let mounts = output
        .stdout
        .head
        .strip_prefix("1\n/dev/pts/0\nfd\n")
        .unwrap_or_else(|| panic!("{output:?}"));
    // The options a Linux guest's /proc/mounts shows; this kernel may add its own, such as inode64 on tmpfs.
    let linux = [
        (
            "/dev/pts",
            "devpts",
            "rw,nosuid,noexec,relatime,mode=600,ptmxmode=000",
        ),
        ("/dev/shm", "tmpfs", "rw,nosuid,noexec,relatime"),
        ("/proc", "proc", "rw,nosuid,nodev,noexec,relatime"),
        ("/sys", "sysfs", "rw,nosuid,nodev,noexec,relatime"),
        (
            "/sys/fs/cgroup",
            "cgroup2",
            "rw,nosuid,nodev,noexec,relatime",
        ),
    ];
    assert_eq!(mounts.lines().count(), linux.len(), "{mounts}");
    for (path, kind, options) in linux {
        let line = mounts
            .lines()
            .find(|line| line.split(' ').next() == Some(path))
            .unwrap_or_else(|| panic!("{path} is not mounted: {mounts}"));
        let fields: Vec<&str> = line.split(' ').collect();
        assert_eq!(fields[1], kind, "{line}");
        let has: Vec<&str> = fields[2].split(',').collect();
        let missing: Vec<&str> = options
            .split(',')
            .filter(|option| !has.contains(option))
            .collect();
        assert!(missing.is_empty(), "{path} lacks {missing:?}: {line}");
    }
}

#[tokio::test]
async fn the_agent_share_is_read_only() {
    let project = tempfile::tempdir().expect("temp dir");
    let Some((vm, _disk)) = boot(project.path(), false).await else {
        return;
    };
    for command in [
        "echo x > /mnt/agent/planted",
        "echo '[]' > /mnt/agent/args.json",
    ] {
        let output = run(&vm, command, "").await;
        assert_ne!(code(&output), Some(0), "{command}: {output:?}");
    }
    vm.stop().await;
}

#[tokio::test]
async fn sixty_runs_at_once_all_complete() {
    let project = tempfile::tempdir().expect("temp dir");
    let Some((vm, _disk)) = boot(project.path(), false).await else {
        return;
    };
    let vm = Arc::new(vm);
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
    Arc::into_inner(vm).expect("one owner").stop().await;
}

/// Not a check on its own: the host crash test runs it in a child process that boots a VM and waits to be killed.
#[tokio::test]
async fn helper_boots_a_networked_vm_and_waits() {
    let Some(project) = std::env::var_os(HOLD_PROJECT).map(PathBuf::from) else {
        return;
    };
    let Some((vm, _disk)) = boot(&project, true).await else {
        return;
    };
    println!("pid {}", vm.pid().expect("launcher"));
    tokio::time::sleep(Duration::from_secs(60)).await;
}

#[tokio::test]
async fn a_host_crash_takes_the_vm_with_it() {
    let project = tempfile::tempdir().expect("temp dir");
    if config(project.path(), true).is_none() {
        return;
    }
    let mut helper = Command::new(std::env::current_exe().expect("test binary"))
        .args([
            "--exact",
            "helper_boots_a_networked_vm_and_waits",
            "--nocapture",
        ])
        .env(HOLD_PROJECT, project.path())
        .stdout(Stdio::piped())
        .spawn()
        .expect("the helper starts");
    let stdout = BufReader::new(helper.stdout.take().expect("piped"));
    let pid: u32 = stdout
        .lines()
        .map_while(Result::ok)
        .find_map(|line| {
            line.strip_prefix("pid ")
                .map(|pid| pid.parse().expect("a pid"))
        })
        .expect("the helper booted a VM");
    let pids = [
        pid,
        vm_process(project.path()).expect("the VM process runs"),
    ];
    // A crash leaves the VM's folder behind; find it in the launcher's spec to clean up after the check.
    let socket = launcher_socket(pid);
    helper.kill().expect("SIGKILL");
    helper.wait().expect("reaped");
    assert_gone_soon(&pids, "the host").await;
    std::fs::remove_dir_all(socket.parent().expect("the VM folder")).expect("removed");
}

#[tokio::test]
async fn the_vm_outlives_the_thread_that_started_it() {
    let project = tempfile::tempdir().expect("temp dir");
    let path = project.path().to_path_buf();
    let Some((vm, _disk)) = std::thread::spawn(move || {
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
    let output = Command::new("git")
        .args(["-c", "user.name=t", "-c", "user.email=t@t"])
        .args(args)
        .current_dir(dir)
        .output()
        .expect("git runs");
    assert!(output.status.success(), "git {args:?}: {output:?}");
    String::from_utf8_lossy(&output.stdout).into_owned()
}

fn repository() -> TempDir {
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
    let Some((vm, _disk)) = boot(project.path(), false).await else {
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
    let Some((vm, _disk)) = boot(project.path(), false).await else {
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
async fn network_on_proxies_while_git_stays_read_only_and_raw_sockets_stay_closed() {
    let project = repository();
    let Some((vm, _disk)) = boot(project.path(), true).await else {
        return;
    };
    let https = run(&vm, &fetch("https://example.com"), "").await;
    assert_eq!(code(&https), Some(0), "{https:?}");
    let hook = run(&vm, "touch .git/hooks/x", "").await;
    assert_ne!(code(&hook), Some(0), "{hook:?}");
    let raw = "python3 -c 'import socket; socket.socket(socket.AF_INET, socket.SOCK_RAW, socket.IPPROTO_TCP)'";
    let output = run(&vm, raw, "").await;
    assert!(
        output.stderr.head.contains("Operation not permitted"),
        "{output:?}"
    );
    vm.stop().await;
    assert!(!project.path().join(".git/hooks/x").exists());
}

#[tokio::test]
async fn guest_root_keeps_its_file_powers() {
    let project = tempfile::tempdir().expect("temp dir");
    let Some((vm, _disk)) = boot(project.path(), false).await else {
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
    let Some((vm, _disk)) = boot(&worktree, false).await else {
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
    let Some((config, _disk)) = guarded(project) else {
        return;
    };
    let outside = tempfile::tempdir().expect("temp dir");
    let marker = outside.path().join("marker");
    let vm = Guarded::<VzSandbox>::start(config)
        .await
        .expect("the VM boots");
    let output = run(&vm, &plant(dir, &marker), "").await;
    assert_eq!(code(&output), Some(0), "{output:?}");

    // The control: an editor or a terminal in that folder runs the filter.
    let control = Command::new("git")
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
    let Some((config, _disk)) = guarded(root) else {
        return;
    };
    let outside = tempfile::tempdir().expect("temp dir");
    let marker = outside.path().join("marker");
    let vm = Guarded::<VzSandbox>::start(config)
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
    let Some((config, _disk)) = guarded(project.path()) else {
        return;
    };
    let vm = Guarded::<VzSandbox>::start(config)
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

#[tokio::test]
async fn stop_leaves_neither_the_launcher_nor_the_vm_process() {
    let project = tempfile::tempdir().expect("temp dir");
    let Some((vm, _disk)) = boot(project.path(), false).await else {
        return;
    };
    let pids = [
        vm.pid().expect("the launcher runs"),
        vm_process(project.path()).expect("the VM process runs"),
    ];
    vm.stop().await;
    assert_gone_soon(&pids, "stop").await;
}

#[tokio::test]
async fn the_launcher_exits_when_the_guest_stops() {
    let project = tempfile::tempdir().expect("temp dir");
    let Some((vm, _disk)) = boot(project.path(), false).await else {
        return;
    };
    let pids = [
        vm.pid().expect("the launcher runs"),
        vm_process(project.path()).expect("the VM process runs"),
    ];
    // The shell's parent is the agent; PID 1 powers the VM off when the agent exits.
    let request = ExecRequest {
        command: "kill -KILL $PPID".into(),
        ..ExecRequest::default()
    };
    let _ = vm
        .exec(&request, &CancelToken::new(), CaptureLimits::unbounded())
        .await;
    assert_gone_soon(&pids, "the guest").await;
    vm.stop().await;
}

#[tokio::test]
async fn a_launcher_without_the_entitlement_says_so() {
    let project = tempfile::tempdir().expect("temp dir");
    let Some((mut config, _disk)) = config(project.path(), false) else {
        return;
    };
    let unsigned = project.path().join("draggy-sandbox");
    std::fs::copy(&config.launcher, &unsigned).expect("copies the launcher");
    // An ad hoc signature with no entitlements replaces the one that carries it.
    let status = Command::new("codesign")
        .args(["--force", "--sign", "-"])
        .arg(&unsigned)
        .status()
        .expect("codesign runs");
    assert!(status.success());
    config.launcher = unsigned;
    let error = VzSandbox::start(config).await.err().expect("refused");
    assert!(
        matches!(&error, SandboxError::Boot(message) if message.contains("com.apple.security.virtualization")),
        "{error}"
    );
}

#[tokio::test]
async fn a_missing_kernel_is_named_in_the_boot_error() {
    let project = tempfile::tempdir().expect("temp dir");
    let Some((mut config, _disk)) = config(project.path(), false) else {
        return;
    };
    config.kernel = project.path().join("no-such-Image");
    let error = VzSandbox::start(config).await.err().expect("refused");
    assert!(
        matches!(&error, SandboxError::Boot(message) if message.contains("kernel") && message.contains("No such file")),
        "{error}"
    );
}

#[tokio::test]
async fn the_folder_and_socket_are_owner_only_whatever_the_umask() {
    let project = tempfile::tempdir().expect("temp dir");
    let scripts = tempfile::tempdir().expect("temp dir");
    let Some((mut config, _disk)) = config(project.path(), false) else {
        return;
    };
    config.launcher = script_launcher(
        &config.launcher,
        scripts.path(),
        "umask 000\nexec \"$REAL\" \"$@\"",
    );
    let vm = VzSandbox::start(config).await.expect("the VM boots");
    let socket = launcher_socket(vm.pid().expect("the launcher runs"));
    assert_eq!(mode(&socket), 0o600, "{}", socket.display());
    let folder = socket.parent().expect("the VM folder");
    assert_eq!(mode(folder), 0o700, "{}", folder.display());
    vm.stop().await;
}

/// A launcher started from the GUI gets a soft limit of 256 descriptors, which caps it at 64 runs unless raised.
#[tokio::test]
async fn a_hundred_overlapping_runs_fit_under_a_gui_descriptor_limit() {
    let project = tempfile::tempdir().expect("temp dir");
    let scripts = tempfile::tempdir().expect("temp dir");
    let Some((mut config, _disk)) = config(project.path(), false) else {
        return;
    };
    let body = "ulimit -S -n 256\nexec \"$REAL\" \"$@\"";
    config.launcher = script_launcher(&config.launcher, scripts.path(), body);
    let vm = Arc::new(VzSandbox::start(config).await.expect("the VM boots"));
    let cancel = CancelToken::new();
    let (sender, mut chunks) = mpsc::channel(128);
    let mut runs = tokio::task::JoinSet::new();
    // Each run starts once the one before it prints, so all 100 are running at the end.
    for started in 0..100 {
        let (vm, cancel) = (vm.clone(), cancel.clone());
        let request = ExecRequest {
            command: "echo up; sleep 120".into(),
            output: Some(sender.clone()),
            ..ExecRequest::default()
        };
        runs.spawn(async move { vm.exec(&request, &cancel, CaptureLimits::unbounded()).await });
        let up = tokio::time::timeout(Duration::from_secs(10), chunks.recv()).await;
        assert!(matches!(up, Ok(Some(_))), "{started} runs started");
    }
    assert_eq!(run(&*vm, "echo alive", "").await.stdout.head, "alive\n");
    cancel.cancel();
    while let Some(ended) = runs.join_next().await {
        assert!(ended.expect("joins").expect("ends").cancelled);
    }
    Arc::into_inner(vm).expect("every run ended").stop().await;
}

/// Stands in for a launcher that exits before core has read what it wrote: the words arrive after the exit.
#[tokio::test]
async fn a_boot_error_keeps_what_the_launcher_wrote_last() {
    let scripts = tempfile::tempdir().expect("temp dir");
    let Some((mut config, _disk)) = config(scripts.path(), false) else {
        return;
    };
    let body = "(sleep 0.5; echo 'sandbox: the last words' >&2) &\nexit 65";
    config.launcher = script_launcher(&config.launcher, scripts.path(), body);
    let error = VzSandbox::start(config).await.err().expect("refused");
    assert!(
        matches!(&error, SandboxError::Boot(message) if message.contains("the last words")),
        "{error}"
    );
}

#[tokio::test]
async fn a_guest_that_never_answers_reports_the_console_tail() {
    let scripts = tempfile::tempdir().expect("temp dir");
    let Some((mut config, _disk)) = config(scripts.path(), false) else {
        return;
    };
    let body = "echo 'sandbox: stuck before the agent' >&2\nexec sleep 60";
    config.launcher = script_launcher(&config.launcher, scripts.path(), body);
    let error = VzSandbox::start(config).await.err().expect("refused");
    let SandboxError::Boot(message) = &error else {
        panic!("{error}");
    };
    assert!(
        message.contains("did not answer") && message.contains("stuck before the agent"),
        "{message}"
    );
}

/// The kernel restarts the guest at once (panic=-1) and the launcher ends, so no run is left waiting on the old one.
#[tokio::test]
async fn a_guest_kernel_panic_ends_the_vm_and_its_runs() {
    let project = tempfile::tempdir().expect("temp dir");
    let Some((vm, _disk)) = boot(project.path(), false).await else {
        return;
    };
    let pids = [
        vm.pid().expect("the launcher runs"),
        vm_process(project.path()).expect("the VM process runs"),
    ];
    let request = ExecRequest {
        command: "echo c > /proc/sysrq-trigger".into(),
        ..ExecRequest::default()
    };
    let panicked = tokio::time::timeout(
        Duration::from_secs(10),
        vm.exec(&request, &CancelToken::new(), CaptureLimits::unbounded()),
    )
    .await;
    assert!(
        matches!(panicked, Ok(Err(_))),
        "the run did not fail: {panicked:?}"
    );
    assert_gone_soon(&pids, "the panic").await;
    let after = ExecRequest {
        command: "true".into(),
        ..ExecRequest::default()
    };
    let later = tokio::time::timeout(
        Duration::from_secs(5),
        vm.exec(&after, &CancelToken::new(), CaptureLimits::unbounded()),
    )
    .await;
    assert!(matches!(later, Ok(Err(_))), "a later run: {later:?}");
    vm.stop().await;
}
