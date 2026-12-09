//! Boots a Virtualization framework VM from a JSON spec and bridges Unix sockets and its vsock both ways. Only this
//! launcher has the framework's entitlement, never the app. A guest kernel panic ends it, as the VM restarts and strands runs.

use std::io::{self, PipeReader, PipeWriter, Read, Write};
use std::net::Shutdown;
use std::os::fd::{BorrowedFd, IntoRawFd};
use std::os::raw::c_int;
use std::os::unix::net::{UnixListener, UnixStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Condvar, Mutex, OnceLock, PoisonError};
use std::time::Duration;

use block2::RcBlock;
use dispatch2::{run_on_main, MainThreadBound};
use objc2::rc::Retained;
use objc2::runtime::{NSObject, NSObjectProtocol, ProtocolObject};
use objc2::{define_class, msg_send, AllocAnyThread, ClassType, MainThreadMarker};
use objc2_foundation::{NSArray, NSError, NSFileHandle, NSString, NSURL};
use objc2_virtualization::*;
use serde::Deserialize;

/// What core's vz backend sends. Paths are host paths.
#[derive(Debug, Deserialize)]
pub struct VzSpec {
    pub kernel: String,
    pub initramfs: String,
    pub root_disk: String,
    pub root_read_only: bool,
    pub vcpus: u8,
    pub ram_mib: u32,
    pub project: String,
    /// The project's git folder, shared read-only under the tag `git`, since the host runs hooks and config from it.
    #[serde(default)]
    pub git: Option<String>,
    /// Draggy's documentation, shared read-only under the tag `docs` when core found the folder.
    #[serde(default)]
    pub docs: Option<String>,
    pub agent_dir: String,
    /// Unix socket the helper listens on; each connection becomes one vsock connection to `port`.
    pub socket: String,
    pub port: u32,
    /// With the network on, the port the guest connects to for the host's proxy.
    pub proxy: Option<GuestPort>,
}

/// A vsock port the guest connects to, which the launcher carries to a unix socket the host listens on.
#[derive(Debug, Deserialize)]
pub struct GuestPort {
    pub port: u32,
    pub socket: String,
}

/// sun_path holds 104 bytes on macOS, the last one the terminating NUL.
const MAX_SOCKET_PATH: usize = 103;
const PARENT_POLL: Duration = Duration::from_millis(100);
const ACCEPT_RETRY: Duration = Duration::from_millis(50);
/// Opens every kernel panic report and names its reason; with panic=-1 the guest restarts right after the report.
const PANIC: &[u8] = b"Kernel panic - not syncing";
/// The reason after PANIC arrives a few bytes at a time; this long is allowed for the rest of its line.
const PANIC_REASON_WAIT: Duration = Duration::from_millis(200);
const RLIMIT_NOFILE: c_int = 8;
/// OPEN_MAX in sys/syslimits.h; the launcher asks for no more descriptors than this, enough for thousands of runs.
const OPEN_MAX: u64 = 10240;
/// Descriptors the launcher and the framework hold besides runs; about 10 when idle.
const RESERVED_FDS: u64 = 64;
/// A bridge holds its host and vsock connections, and briefly a third while one is handed over.
const FDS_PER_RUN: u64 = 3;
/// Each run holds two threads and macOS gives a process a few thousand, so runs stop here before threads run out.
const MAX_RUNS: u64 = 1024;
/// Core serves 32 proxied connections per VM (proxy.rs), so forwarding more would only spend the app's descriptors.
const PROXY_FORWARDED: u64 = 32;
/// Proxied connections held at once, forwarded or waiting their turn with one descriptor each; more are refused.
const PROXY_HELD: u64 = 64;
/// Descriptors the proxy can hold: two per forwarded connection, one per waiting one, one more during a hand-over.
const PROXY_FDS: u64 = 2 * PROXY_FORWARDED + (PROXY_HELD - PROXY_FORWARDED) + 1;
/// Once core has closed a proxied connection, a guest that sends nothing for this long loses it, so its slot comes back.
const GUEST_LINGER: Duration = Duration::from_secs(10);
/// Bridges for runs, which the guest's proxied connections cannot take.
static RUN_SLOTS: OnceLock<Slots> = OnceLock::new();
static PROXY: OnceLock<Proxy> = OnceLock::new();

/// Where the guest's proxied connections go, core's proxy socket, and how many may be held and forwarded at once.
struct Proxy {
    socket: String,
    held: Slots,
    forwarded: Slots,
}

#[repr(C)]
struct RLimit {
    current: u64,
    max: u64,
}

extern "C" {
    fn umask(mask: u16) -> u16;
    fn getrlimit(resource: c_int, limit: *mut RLimit) -> c_int;
    fn setrlimit(resource: c_int, limit: *const RLimit) -> c_int;
}

struct Machine {
    vm: Retained<VZVirtualMachine>,
    /// The VM and the listener hold their delegates weakly, so they live here.
    _watcher: Retained<Watcher>,
    _proxy: Option<(Retained<VZVirtioSocketListener>, Retained<ProxyListener>)>,
}

/// Set once on the main thread; the framework only accepts calls on the VM's queue, which is the main queue.
static MACHINE: OnceLock<MainThreadBound<Machine>> = OnceLock::new();

define_class!(
    // SAFETY: NSObject has no subclassing requirements and Watcher has no Drop.
    #[unsafe(super(NSObject))]
    #[name = "DraggySandboxVmWatcher"]
    struct Watcher;

    unsafe impl NSObjectProtocol for Watcher {}

    unsafe impl VZVirtualMachineDelegate for Watcher {
        #[unsafe(method(guestDidStopVirtualMachine:))]
        fn guest_did_stop(&self, _vm: &VZVirtualMachine) {
            fail("the guest stopped");
        }

        #[unsafe(method(virtualMachine:didStopWithError:))]
        fn did_stop_with_error(&self, _vm: &VZVirtualMachine, error: &NSError) {
            fail(&format!("the VM stopped: {}", error.localizedDescription()));
        }
    }
);

impl Watcher {
    fn new() -> Retained<Self> {
        // SAFETY: plain NSObject construction; Watcher has no instance variables to set.
        unsafe { msg_send![Self::class(), new] }
    }
}

define_class!(
    // SAFETY: NSObject has no subclassing requirements and ProxyListener has no Drop.
    #[unsafe(super(NSObject))]
    #[name = "DraggySandboxProxyListener"]
    struct ProxyListener;

    unsafe impl NSObjectProtocol for ProxyListener {}

    unsafe impl VZVirtioSocketListenerDelegate for ProxyListener {
        #[unsafe(method(listener:shouldAcceptNewConnection:fromSocketDevice:))]
        fn should_accept(
            &self,
            _listener: &VZVirtioSocketListener,
            connection: &VZVirtioSocketConnection,
            _device: &VZVirtioSocketDevice,
        ) -> bool {
            accept_proxy(connection)
        }
    }
);

impl ProxyListener {
    fn new() -> Retained<Self> {
        // SAFETY: plain NSObject construction; ProxyListener has no instance variables to set.
        unsafe { msg_send![Self::class(), new] }
    }
}

/// Counts the bridges that may still start. A bridge holds a `Slot` and gives it back when it ends.
struct Slots {
    free: Mutex<u64>,
    freed: Condvar,
}

struct Slot(&'static Slots);

impl Slots {
    fn new(free: u64) -> Self {
        Self {
            free: Mutex::new(free),
            freed: Condvar::new(),
        }
    }

    /// Waits for a slot, so a run past the limit waits in the listen backlog.
    fn take(&'static self) -> Slot {
        let mut free = self.free.lock().unwrap_or_else(PoisonError::into_inner);
        while *free == 0 {
            free = self
                .freed
                .wait(free)
                .unwrap_or_else(PoisonError::into_inner);
        }
        *free -= 1;
        Slot(self)
    }

    /// A slot if one is free now. The framework asks on the VM's queue, which must not block.
    fn try_take(&'static self) -> Option<Slot> {
        let mut free = self.free.lock().unwrap_or_else(PoisonError::into_inner);
        if *free == 0 {
            return None;
        }
        *free -= 1;
        Some(Slot(self))
    }
}

impl Drop for Slot {
    fn drop(&mut self) {
        *self.0.free.lock().unwrap_or_else(PoisonError::into_inner) += 1;
        self.0.freed.notify_one();
    }
}

pub fn fail(message: &str) -> ! {
    // eprintln! panics when the parent took stderr's read end with it, and the exit must still happen.
    let _ = writeln!(io::stderr(), "sandbox: {message}");
    std::process::exit(65)
}

fn url(path: &str) -> Retained<NSURL> {
    NSURL::fileURLWithPath(&NSString::from_str(path))
}

/// Checks the spec before anything starts, so a bad path fails with its name instead of a vague framework error.
pub fn validate(spec: &VzSpec) -> Result<(), String> {
    let files = [
        ("kernel", &spec.kernel),
        ("initramfs", &spec.initramfs),
        ("root disk", &spec.root_disk),
    ];
    for (what, path) in files {
        let meta = std::fs::metadata(path).map_err(|error| format!("{what} {path}: {error}"))?;
        if !meta.is_file() {
            return Err(format!("{what} {path}: not a file"));
        }
    }
    let git = spec.git.iter().map(|path| ("git folder", path));
    let docs = spec.docs.iter().map(|path| ("docs folder", path));
    for (what, path) in [
        ("project", &spec.project),
        ("agent folder", &spec.agent_dir),
    ]
    .into_iter()
    .chain(git)
    .chain(docs)
    {
        let meta = std::fs::metadata(path).map_err(|error| format!("{what} {path}: {error}"))?;
        if !meta.is_dir() {
            return Err(format!("{what} {path}: not a folder"));
        }
    }
    if spec.vcpus == 0 {
        return Err("the VM needs at least one vCPU".into());
    }
    let proxy = spec.proxy.iter().map(|proxy| &proxy.socket);
    if std::iter::once(&spec.socket)
        .chain(proxy)
        .any(|socket| socket.len() > MAX_SOCKET_PATH)
    {
        return Err(format!("socket path longer than {MAX_SOCKET_PATH} bytes"));
    }
    Ok(())
}

/// Only fixed words reach the guest kernel; the agent's arguments travel in its share.
fn command_line(spec: &VzSpec) -> &'static str {
    if spec.root_read_only {
        "console=hvc0 loglevel=4 panic=-1 ro"
    } else {
        "console=hvc0 loglevel=4 panic=-1 rw"
    }
}

fn configure(
    spec: &VzSpec,
    console_pipe: PipeWriter,
) -> Result<Retained<VZVirtualMachineConfiguration>, String> {
    // SAFETY: each call matches the framework's Objective-C signature, and every object passed is live and retained.
    unsafe {
        let boot =
            VZLinuxBootLoader::initWithKernelURL(VZLinuxBootLoader::alloc(), &url(&spec.kernel));
        boot.setInitialRamdiskURL(Some(&url(&spec.initramfs)));
        boot.setCommandLine(&NSString::from_str(command_line(spec)));

        let config = VZVirtualMachineConfiguration::new();
        config.setBootLoader(Some(&boot));
        config.setCPUCount(spec.vcpus.into());
        config.setMemorySize(u64::from(spec.ram_mib) * 1024 * 1024);

        let console = VZVirtioConsoleDeviceSerialPortConfiguration::new();
        let output = NSFileHandle::initWithFileDescriptor_closeOnDealloc(
            NSFileHandle::alloc(),
            console_pipe.into_raw_fd(),
            true,
        );
        let attachment =
            VZFileHandleSerialPortAttachment::initWithFileHandleForReading_fileHandleForWriting(
                VZFileHandleSerialPortAttachment::alloc(),
                None,
                Some(&output),
            );
        console.setAttachment(Some(&attachment));
        config.setSerialPorts(&NSArray::from_retained_slice(&[Retained::into_super(
            console,
        )]));

        let disk = VZDiskImageStorageDeviceAttachment::initWithURL_readOnly_error(
            VZDiskImageStorageDeviceAttachment::alloc(),
            &url(&spec.root_disk),
            spec.root_read_only,
        )
        .map_err(|error| {
            format!(
                "root disk {}: {}",
                spec.root_disk,
                error.localizedDescription()
            )
        })?;
        let block = VZVirtioBlockDeviceConfiguration::initWithAttachment(
            VZVirtioBlockDeviceConfiguration::alloc(),
            &disk,
        );
        config.setStorageDevices(&NSArray::from_retained_slice(&[Retained::into_super(
            block,
        )]));

        let share = |tag: &str, path: &str, read_only: bool| {
            let device = VZVirtioFileSystemDeviceConfiguration::initWithTag(
                VZVirtioFileSystemDeviceConfiguration::alloc(),
                &NSString::from_str(tag),
            );
            let folder = VZSharedDirectory::initWithURL_readOnly(
                VZSharedDirectory::alloc(),
                &url(path),
                read_only,
            );
            let single =
                VZSingleDirectoryShare::initWithDirectory(VZSingleDirectoryShare::alloc(), &folder);
            device.setShare(Some(&single));
            Retained::into_super(device)
        };
        let mut shares = vec![
            share("agent", &spec.agent_dir, true),
            share("project", &spec.project, false),
        ];
        if let Some(git) = &spec.git {
            shares.push(share("git", git, true));
        }
        if let Some(docs) = &spec.docs {
            shares.push(share("docs", docs, true));
        }
        config.setDirectorySharingDevices(&NSArray::from_retained_slice(&shares));
        config.setSocketDevices(&NSArray::from_retained_slice(&[Retained::into_super(
            VZVirtioSocketDeviceConfiguration::new(),
        )]));
        // Without entropy python blocks for seconds at startup waiting for the kernel's random pool.
        config.setEntropyDevices(&NSArray::from_retained_slice(&[Retained::into_super(
            VZVirtioEntropyDeviceConfiguration::new(),
        )]));
        config.validateWithError().map_err(|error| {
            format!(
                "the VM configuration is invalid: {}",
                error.localizedDescription()
            )
        })?;
        Ok(config)
    }
}

/// The VM's one virtio socket device. Call on the VM's queue.
fn socket_device(vm: &VZVirtualMachine) -> Option<Retained<VZVirtioSocketDevice>> {
    // SAFETY: called on the VM's queue; the configuration added exactly one virtio socket device.
    unsafe { vm.socketDevices() }
        .firstObject()?
        .downcast::<VZVirtioSocketDevice>()
        .ok()
}

/// A stream of the connection's own, which stays open after the framework's object is closed.
fn own(connection: &VZVirtioSocketConnection) -> Option<UnixStream> {
    // SAFETY: the connection's descriptor is open until close(), which comes after the copy.
    unsafe {
        let raw = connection.fileDescriptor();
        let fd = (raw >= 0).then(|| BorrowedFd::borrow_raw(raw).try_clone_to_owned());
        connection.close();
        fd.and_then(Result::ok).map(UnixStream::from)
    }
}

/// Asks the guest for a connection to `port`. None when nothing listens there yet.
fn connect(port: u32) -> Option<UnixStream> {
    let (sender, receiver) = mpsc::channel();
    run_on_main(move |mtm| {
        let device = socket_device(&MACHINE.get()?.get(mtm).vm)?;
        let done = RcBlock::new(
            move |connection: *mut VZVirtioSocketConnection, _: *mut NSError| {
                // SAFETY: the framework passes a live connection or null.
                let _ = sender.send(unsafe { connection.as_ref() }.and_then(own));
            },
        );
        // SAFETY: called on the VM's queue, which also runs the completion block.
        unsafe { device.connectToPort_completionHandler(port, &done) };
        Some(())
    })?;
    receiver.recv().ok().flatten()
}

/// Takes a connection the guest made to the proxy port when a slot is free, and carries it to core's proxy socket.
fn accept_proxy(connection: &VZVirtioSocketConnection) -> bool {
    let Some((proxy, slot)) = PROXY
        .get()
        .and_then(|proxy| Some((proxy, proxy.held.try_take()?)))
    else {
        return false;
    };
    let Some(guest) = own(connection) else {
        return false;
    };
    // A thread that cannot start drops the stream and the slot with the closure, which closes the connection.
    std::thread::Builder::new()
        .spawn(move || {
            let _slot = slot;
            let _turn = proxy.forwarded.take();
            if let Ok(host) = UnixStream::connect(&proxy.socket) {
                splice(&host, &guest, Hangup::PassOn);
            }
        })
        .is_ok()
}

/// What a bridge does when one side ends its stream.
#[derive(Clone, Copy)]
enum Hangup {
    /// A run's: the agent takes a hang-up as cancel, so both ends close.
    Close,
    /// A proxied connection's: the other side stops getting bytes but can still send, as on Linux.
    PassOn,
}

/// Reads a stream. With `ended`, the stream has a read timeout, which ends the read once `ended` is set.
struct Reader<'a> {
    from: &'a UnixStream,
    ended: Option<&'a AtomicBool>,
}

impl Read for Reader<'_> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        loop {
            match (&*self.from).read(buffer) {
                Err(error)
                    if matches!(
                        error.kind(),
                        io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
                    ) && self
                        .ended
                        .is_some_and(|ended| !ended.load(Ordering::Acquire)) => {}
                read => return read,
            }
        }
    }
}

/// Copies one way until `from` ends, or with `ended` until it times out after that is set. A failure closes both
/// ends, so the other way stops too.
fn pipe(from: &UnixStream, mut to: &UnixStream, hangup: Hangup, ended: Option<&AtomicBool>) {
    let copied = io::copy(&mut Reader { from, ended }, &mut to);
    if copied.is_ok() && matches!(hangup, Hangup::PassOn) && to.shutdown(Shutdown::Write).is_ok() {
        return;
    }
    let _ = from.shutdown(Shutdown::Both);
    let _ = to.shutdown(Shutdown::Both);
}

/// Copies both ways until both are done. A proxied guest that sends nothing for GUEST_LINGER once core's side has ended
/// loses the bridge.
fn splice(host: &UnixStream, guest: &UnixStream, hangup: Hangup) {
    let host_ended = AtomicBool::new(false);
    let linger = match hangup {
        Hangup::Close => None,
        Hangup::PassOn => guest
            .set_read_timeout(Some(GUEST_LINGER))
            .ok()
            .map(|()| &host_ended),
    };
    std::thread::scope(|scope| {
        // Without a second thread the connection cannot be served; returning closes both ends.
        let other = std::thread::Builder::new().spawn_scoped(scope, || {
            pipe(host, guest, hangup, None);
            host_ended.store(true, Ordering::Release);
        });
        if other.is_ok() {
            pipe(guest, host, hangup, linger);
        }
    });
}

/// Bridges each connection to the agent's socket while a slot is free: the framework aborts the process when it runs
/// out of descriptors, so a connection past that waits in the listen backlog.
fn serve(listener: UnixListener, port: u32, slots: &'static Slots) {
    loop {
        let slot = slots.take();
        match listener.accept() {
            Ok((host, _)) => {
                // A thread that cannot start drops the connection and the slot with the closure.
                let bridged = std::thread::Builder::new().spawn(move || {
                    let _slot = slot;
                    // A connection made before the guest listens closes at once; core's ping loop retries.
                    if let Some(guest) = connect(port) {
                        splice(&host, &guest, Hangup::Close);
                    }
                });
                if bridged.is_err() {
                    std::thread::sleep(ACCEPT_RETRY);
                }
            }
            Err(_) => {
                drop(slot);
                std::thread::sleep(ACCEPT_RETRY);
            }
        }
    }
}

/// A GUI app's children start with a soft limit of 256 descriptors; returns the limit in force, at most OPEN_MAX.
fn raise_descriptor_limit() -> u64 {
    let mut limit = RLimit { current: 0, max: 0 };
    // SAFETY: getrlimit writes one RLimit, which outlives the call.
    if unsafe { getrlimit(RLIMIT_NOFILE, &mut limit) } != 0 {
        return 0;
    }
    let wanted = limit.max.min(OPEN_MAX);
    let raised = RLimit {
        current: wanted,
        max: limit.max,
    };
    // SAFETY: setrlimit only reads the RLimit, which outlives the call.
    if wanted > limit.current && unsafe { setrlimit(RLIMIT_NOFILE, &raised) } == 0 {
        return wanted;
    }
    limit.current.min(OPEN_MAX)
}

/// Bridges runs may hold under a descriptor limit, after what the launcher and, with the network on, the proxy need.
fn run_slots(limit: u64, network: bool) -> u64 {
    let proxy = if network { PROXY_FDS } else { 0 };
    (limit.saturating_sub(RESERVED_FDS + proxy) / FDS_PER_RUN).clamp(1, MAX_RUNS)
}

/// Copies the guest console to stderr, and ends the launcher when the guest kernel panics, once its reason is copied.
fn watch_console(mut console: PipeReader) {
    let mut buffer = [0u8; 8192];
    let mut recent = Vec::new();
    let mut panicked = false;
    loop {
        let count = match console.read(&mut buffer) {
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Ok(0) | Err(_) => return,
            Ok(count) => count,
        };
        let _ = io::stderr().write_all(&buffer[..count]);
        recent.extend_from_slice(&buffer[..count]);
        if !panicked {
            let Some(at) = recent.windows(PANIC.len()).position(|seen| seen == PANIC) else {
                recent.drain(..recent.len().saturating_sub(PANIC.len()));
                continue;
            };
            panicked = true;
            recent.drain(..at);
            let timer = std::thread::Builder::new().spawn(|| {
                std::thread::sleep(PANIC_REASON_WAIT);
                fail("the guest kernel panicked");
            });
            if timer.is_err() {
                fail("the guest kernel panicked");
            }
        }
        if recent.contains(&b'\n') {
            fail("the guest kernel panicked");
        }
    }
}

/// macOS has no parent-death signal, so this polls: a parent that dies hands the helper to launchd.
fn watch_parent() {
    let parent = std::os::unix::process::parent_id();
    if parent == 1 {
        fail("the parent process is gone");
    }
    std::thread::spawn(move || loop {
        std::thread::sleep(PARENT_POLL);
        if std::os::unix::process::parent_id() != parent {
            fail("the parent process is gone");
        }
    });
}

/// Takes the guest's connections to the proxy port before the guest can make any. Call on the VM's queue.
fn listen(
    vm: &VZVirtualMachine,
    proxy: &GuestPort,
) -> Result<(Retained<VZVirtioSocketListener>, Retained<ProxyListener>), String> {
    PROXY.get_or_init(|| Proxy {
        socket: proxy.socket.clone(),
        held: Slots::new(PROXY_HELD),
        forwarded: Slots::new(PROXY_FORWARDED),
    });
    let device = socket_device(vm).ok_or("the VM has no socket device")?;
    let delegate = ProxyListener::new();
    // SAFETY: on the VM's queue; the delegate lives in MACHINE as long as the listener does.
    unsafe {
        let listener = VZVirtioSocketListener::new();
        listener.setDelegate(Some(ProtocolObject::from_ref(&*delegate)));
        device.setSocketListener_forPort(&listener, proxy.port);
        Ok((listener, delegate))
    }
}

/// Boots the VM and serves the socket. Returns only on an error; otherwise the process exits when the VM ends.
pub fn run(spec: &VzSpec) -> Result<(), String> {
    validate(spec)?;
    let mtm = MainThreadMarker::new().ok_or("the VM must start on the main thread")?;
    watch_parent();
    let runs = run_slots(raise_descriptor_limit(), spec.proxy.is_some());
    let slots = RUN_SLOTS.get_or_init(|| Slots::new(runs));
    let (console, console_writer) = io::pipe().map_err(|error| format!("console pipe: {error}"))?;
    let config = configure(spec, console_writer)?;
    std::thread::spawn(move || watch_console(console));
    // SAFETY: umask only swaps the process's mask, so the socket is born owner-only; the old mask comes back next.
    let mask = unsafe { umask(0o177) };
    let listener = UnixListener::bind(&spec.socket);
    // SAFETY: as above.
    unsafe { umask(mask) };
    let listener = listener.map_err(|error| format!("socket {}: {error}", spec.socket))?;
    let watcher = Watcher::new();
    // SAFETY: on the main thread, whose queue the VM uses when none is given.
    let vm = unsafe { VZVirtualMachine::initWithConfiguration(VZVirtualMachine::alloc(), &config) };
    // SAFETY: the watcher lives in MACHINE as long as the VM does.
    unsafe { vm.setDelegate(Some(ProtocolObject::from_ref(&*watcher))) };
    let proxy = match &spec.proxy {
        Some(proxy) => Some(listen(&vm, proxy)?),
        None => None,
    };
    let machine = MACHINE.get_or_init(|| {
        MainThreadBound::new(
            Machine {
                vm,
                _watcher: watcher,
                _proxy: proxy,
            },
            mtm,
        )
    });
    let port = spec.port;
    let started = RcBlock::new(move |error: *mut NSError| {
        // SAFETY: the framework passes a live error or null.
        if let Some(error) = unsafe { error.as_ref() } {
            fail(&format!(
                "the VM did not start: {}",
                error.localizedDescription()
            ));
        }
        let listener = listener
            .try_clone()
            .unwrap_or_else(|error| fail(&error.to_string()));
        std::thread::spawn(move || serve(listener, port, slots));
    });
    // SAFETY: on the main thread, the VM's queue.
    unsafe { machine.get(mtm).vm.startWithCompletionHandler(&started) };
    dispatch2::dispatch_main()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spec(dir: &std::path::Path) -> VzSpec {
        let file = dir.join("file");
        std::fs::write(&file, b"").expect("writes");
        let file = file.to_string_lossy().into_owned();
        let folder = dir.to_string_lossy().into_owned();
        VzSpec {
            kernel: file.clone(),
            initramfs: file.clone(),
            root_disk: file,
            root_read_only: true,
            vcpus: 1,
            ram_mib: 512,
            project: folder.clone(),
            git: None,
            docs: None,
            agent_dir: folder.clone(),
            socket: format!("{folder}/agent.sock"),
            port: 1100,
            proxy: None,
        }
    }

    #[test]
    fn refuses_a_bad_spec_before_anything_starts() {
        let dir = std::env::temp_dir().join(format!("draggy-vz-spec-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("temp dir");
        assert!(validate(&spec(&dir)).is_ok());
        let missing = VzSpec {
            kernel: dir.join("missing").to_string_lossy().into_owned(),
            ..spec(&dir)
        };
        let error = validate(&missing).expect_err("refused");
        assert!(error.starts_with("kernel "), "{error}");
        let folder_as_disk = VzSpec {
            root_disk: dir.to_string_lossy().into_owned(),
            ..spec(&dir)
        };
        assert!(validate(&folder_as_disk).is_err());
        let file_as_project = VzSpec {
            project: spec(&dir).kernel,
            ..spec(&dir)
        };
        assert!(validate(&file_as_project).is_err());
        assert!(validate(&VzSpec {
            vcpus: 0,
            ..spec(&dir)
        })
        .is_err());
        let long = VzSpec {
            socket: format!("/{}", "s".repeat(MAX_SOCKET_PATH)),
            ..spec(&dir)
        };
        assert!(validate(&long).is_err());
        let long_proxy = VzSpec {
            proxy: Some(GuestPort {
                port: 1101,
                socket: format!("/{}", "s".repeat(MAX_SOCKET_PATH)),
            }),
            ..spec(&dir)
        };
        assert!(validate(&long_proxy).is_err());
        let file_as_git = VzSpec {
            git: Some(spec(&dir).kernel),
            ..spec(&dir)
        };
        assert!(validate(&file_as_git).is_err());
        let docs = VzSpec {
            docs: Some(dir.to_string_lossy().into_owned()),
            ..spec(&dir)
        };
        assert!(validate(&docs).is_ok());
        let file_as_docs = VzSpec {
            docs: Some(spec(&dir).kernel),
            ..spec(&dir)
        };
        assert!(validate(&file_as_docs).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn runs_keep_a_budget_beside_the_proxy() {
        assert_eq!(PROXY_FDS, 97);
        assert_eq!(run_slots(256, true), 31);
        assert_eq!(run_slots(256, false), 64);
        assert_eq!(run_slots(OPEN_MAX, true), MAX_RUNS);
        assert_eq!(run_slots(0, true), 1);
    }

    #[test]
    fn the_kernel_command_line_holds_only_fixed_words() {
        let dir = std::env::temp_dir().join(format!("draggy-vz-line-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("temp dir");
        let mut spec = spec(&dir);
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(command_line(&spec), "console=hvc0 loglevel=4 panic=-1 ro");
        spec.root_read_only = false;
        assert_eq!(command_line(&spec), "console=hvc0 loglevel=4 panic=-1 rw");
    }
}
