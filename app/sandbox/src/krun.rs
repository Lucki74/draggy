//! Boots a libkrun VM from a JSON spec and becomes it: krun_start_enter never returns, so this runs as its own
//! process. libkrun is loaded at run time, so nothing links against it and builds without it still work.

use std::ffi::{c_char, c_int, c_void, CString};
use std::path::Path;

use serde::Deserialize;

/// What core's krun backend sends. Paths are host paths; `exec` and `args` start the guest agent.
#[derive(Debug, Deserialize)]
pub struct VmSpec {
    pub lib_dir: String,
    pub root_disk: String,
    pub root_read_only: bool,
    pub vcpus: u8,
    pub ram_mib: u32,
    pub project: String,
    /// The project's git folder, shared read-only under the tag `git`, since the host runs hooks and config from it.
    #[serde(default)]
    pub git: Option<String>,
    pub agent_dir: String,
    pub socket: String,
    pub port: u32,
    /// Core's pid; the VM exits once its parent is no longer this process.
    pub parent: u32,
    /// With the network on, stdin is this VM's end of a socket pair whose other end passt holds.
    pub net: bool,
    pub exec: String,
    pub args: Vec<String>,
    pub env: Vec<String>,
}

const RTLD_NOW: c_int = 2;
const RTLD_GLOBAL: c_int = 0x100;
/// COMPAT_NET_FEATURES in libkrun.h: checksum and segmentation offloads, which passt handles.
const COMPAT_NET_FEATURES: u32 = 1 | 1 << 1 | 1 << 7 | 1 << 10 | 1 << 11 | 1 << 14;
const NET_FLAG_DHCP_CLIENT: u32 = 1 << 1;
/// libkrun puts argv and env on the guest kernel command line: a newline panics it, and ~1600 bytes hang the VM.
const MAX_CMDLINE: usize = 1024;

#[link(name = "dl")]
extern "C" {
    fn dlopen(path: *const c_char, flags: c_int) -> *mut c_void;
    fn dlsym(handle: *mut c_void, name: *const c_char) -> *mut c_void;
    fn dlerror() -> *const c_char;
    fn dup(fd: c_int) -> c_int;
    fn dup2(from: c_int, to: c_int) -> c_int;
    fn getppid() -> c_int;
    fn _exit(code: c_int) -> !;
}

fn last_dl_error() -> String {
    // SAFETY: dlerror returns null or a valid C string owned by libdl.
    let text = unsafe { dlerror() };
    if text.is_null() {
        return "unknown dlopen error".into();
    }
    // SAFETY: checked non-null above.
    unsafe { std::ffi::CStr::from_ptr(text) }
        .to_string_lossy()
        .into_owned()
}

fn open(path: &Path) -> Result<*mut c_void, String> {
    let path = cstr(&path.to_string_lossy())?;
    // SAFETY: a valid C string; the handle is never closed, as the process becomes the VM.
    let handle = unsafe { dlopen(path.as_ptr(), RTLD_NOW | RTLD_GLOBAL) };
    if handle.is_null() {
        return Err(last_dl_error());
    }
    Ok(handle)
}

fn cstr(text: &str) -> Result<CString, String> {
    CString::new(text).map_err(|_| format!("NUL byte in {text:?}"))
}

/// Looks up `name` and casts it to the function type `F`, which the caller matches to libkrun.h.
fn symbol<F: Copy>(lib: *mut c_void, name: &str) -> Result<F, String> {
    let cname = cstr(name)?;
    // SAFETY: lib is a live handle and cname a valid C string.
    let address = unsafe { dlsym(lib, cname.as_ptr()) };
    if address.is_null() {
        return Err(format!("libkrun has no {name}"));
    }
    // SAFETY: F is a function pointer type with the signature libkrun.h declares for `name`.
    Ok(unsafe { std::mem::transmute_copy::<*mut c_void, F>(&address) })
}

fn check(name: &str, code: i32) -> Result<(), String> {
    if code < 0 {
        return Err(format!("{name} failed: {code}"));
    }
    Ok(())
}

type Ctx = unsafe extern "C" fn() -> i32;
type VmConfig = unsafe extern "C" fn(u32, u8, u32) -> i32;
type AddDisk = unsafe extern "C" fn(u32, *const c_char, *const c_char, bool) -> i32;
type Remount = unsafe extern "C" fn(u32, *const c_char, *const c_char, *const c_char) -> i32;
type AddFs = unsafe extern "C" fn(u32, *const c_char, *const c_char) -> i32;
type AddFs3 = unsafe extern "C" fn(u32, *const c_char, *const c_char, u64, bool) -> i32;
type CtxOnly = unsafe extern "C" fn(u32) -> i32;
type AddVsock = unsafe extern "C" fn(u32, u32) -> i32;
type VsockPort = unsafe extern "C" fn(u32, u32, *const c_char, bool) -> i32;
type AddNet = unsafe extern "C" fn(u32, *const c_char, c_int, *const u8, u32, u32) -> i32;
type Workdir = unsafe extern "C" fn(u32, *const c_char) -> i32;
type Exec =
    unsafe extern "C" fn(u32, *const c_char, *const *const c_char, *const *const c_char) -> i32;

/// Checks what would break libkrun's kernel command line, before anything starts.
pub fn validate(spec: &VmSpec) -> Result<(), String> {
    let words = spec.args.iter().chain(&spec.env).chain([&spec.exec]);
    let total: usize = words.clone().map(|word| word.len() + 1).sum();
    if words.clone().any(|word| word.contains('\n')) || total > MAX_CMDLINE {
        return Err("the guest command line must be one short line".into());
    }
    Ok(())
}

/// Exits once core does; passt then sees its socket close and quits. The parent death signal would fire when
/// core's spawning thread ends instead, which tokio retires while the VM runs.
fn die_with(parent: u32) -> Result<(), String> {
    // SAFETY: getppid cannot fail.
    let alive = move || u32::try_from(unsafe { getppid() }).ok() == Some(parent);
    if !alive() {
        return Err("core exited before the VM started".into());
    }
    std::thread::spawn(move || {
        while alive() {
            std::thread::sleep(std::time::Duration::from_millis(250));
        }
        // SAFETY: ends the process at once, as the guest's own exit does.
        unsafe { _exit(1) }
    });
    Ok(())
}

/// Moves the network socket off fd 0 and puts /dev/null there, so libkrun's console cannot read it.
fn take_stdin() -> Result<c_int, String> {
    let null = std::fs::File::open("/dev/null").map_err(|error| format!("/dev/null: {error}"))?;
    // SAFETY: plain descriptor calls; fd 0 is the socket core handed over and nothing else uses it.
    let fd = unsafe { dup(0) };
    if fd < 0 || unsafe { dup2(std::os::fd::AsRawFd::as_raw_fd(&null), 0) } < 0 {
        return Err(format!(
            "network socket: {}",
            std::io::Error::last_os_error()
        ));
    }
    Ok(fd)
}

/// Configures the VM and enters it. Returns only on an error; the process exits with the guest otherwise.
pub fn run(spec: &VmSpec) -> Result<(), String> {
    validate(spec)?;
    die_with(spec.parent)?;
    let dir = Path::new(&spec.lib_dir);
    // libkrun dlopens libkrunfw by soname; loading it first by full path makes that find this copy.
    open(&dir.join("libkrunfw.so.5"))?;
    let lib = open(&dir.join("libkrun.so.1"))?;

    let root_disk = cstr(&spec.root_disk)?;
    let project = cstr(&spec.project)?;
    let agent_dir = cstr(&spec.agent_dir)?;
    let socket = cstr(&spec.socket)?;
    let exec = cstr(&spec.exec)?;
    let net_fd = if spec.net { Some(take_stdin()?) } else { None };
    let args: Vec<CString> = spec
        .args
        .iter()
        .map(|arg| cstr(arg))
        .collect::<Result<_, _>>()?;
    let env: Vec<CString> = spec
        .env
        .iter()
        .map(|var| cstr(var))
        .collect::<Result<_, _>>()?;
    let mut argv: Vec<*const c_char> = args.iter().map(|arg| arg.as_ptr()).collect();
    argv.push(std::ptr::null());
    // A null envp would copy this process's whole environment into the guest.
    let mut envp: Vec<*const c_char> = env.iter().map(|var| var.as_ptr()).collect();
    envp.push(std::ptr::null());
    let options = if spec.root_read_only {
        Some(cstr("ro")?)
    } else {
        None
    };

    // SAFETY: every pointer below is a live C string or null-terminated array, and each type matches libkrun.h.
    unsafe {
        let ctx = symbol::<Ctx>(lib, "krun_create_ctx")?();
        check("krun_create_ctx", ctx)?;
        let ctx = ctx as u32;
        check(
            "krun_set_vm_config",
            symbol::<VmConfig>(lib, "krun_set_vm_config")?(ctx, spec.vcpus, spec.ram_mib),
        )?;
        let root_id = cstr("root")?;
        check(
            "krun_add_disk",
            symbol::<AddDisk>(lib, "krun_add_disk")?(
                ctx,
                root_id.as_ptr(),
                root_disk.as_ptr(),
                spec.root_read_only,
            ),
        )?;
        let (device, fstype) = (cstr("/dev/vda")?, cstr("ext4")?);
        let options = options
            .as_ref()
            .map_or(std::ptr::null(), |text| text.as_ptr());
        check(
            "krun_set_root_disk_remount",
            symbol::<Remount>(lib, "krun_set_root_disk_remount")?(
                ctx,
                device.as_ptr(),
                fstype.as_ptr(),
                options,
            ),
        )?;
        let (agent_tag, project_tag) = (cstr("agent")?, cstr("project")?);
        // Read-only, so the guest cannot change the agent or fill the host's RAM-backed /tmp through it.
        check(
            "krun_add_virtiofs3 agent",
            symbol::<AddFs3>(lib, "krun_add_virtiofs3")?(
                ctx,
                agent_tag.as_ptr(),
                agent_dir.as_ptr(),
                0,
                true,
            ),
        )?;
        check(
            "krun_add_virtiofs project",
            symbol::<AddFs>(lib, "krun_add_virtiofs")?(ctx, project_tag.as_ptr(), project.as_ptr()),
        )?;
        if let Some(git) = &spec.git {
            let (git_tag, git) = (cstr("git")?, cstr(git)?);
            check(
                "krun_add_virtiofs3 git",
                symbol::<AddFs3>(lib, "krun_add_virtiofs3")?(
                    ctx,
                    git_tag.as_ptr(),
                    git.as_ptr(),
                    0,
                    true,
                ),
            )?;
        }
        // The implicit vsock carries TSI, which reaches the host's localhost, so it never runs; passt is the network.
        check(
            "krun_disable_implicit_vsock",
            symbol::<CtxOnly>(lib, "krun_disable_implicit_vsock")?(ctx),
        )?;
        check(
            "krun_add_vsock",
            symbol::<AddVsock>(lib, "krun_add_vsock")?(ctx, 0),
        )?;
        if let Some(net_fd) = net_fd {
            let mac: [u8; 6] = [0x5a, 0x94, 0xef, 0xe4, 0x0c, 0xee];
            check(
                "krun_add_net_unixstream",
                symbol::<AddNet>(lib, "krun_add_net_unixstream")?(
                    ctx,
                    std::ptr::null(),
                    net_fd,
                    mac.as_ptr(),
                    COMPAT_NET_FEATURES,
                    NET_FLAG_DHCP_CLIENT,
                ),
            )?;
        }
        check(
            "krun_add_vsock_port2",
            symbol::<VsockPort>(lib, "krun_add_vsock_port2")?(
                ctx,
                spec.port,
                socket.as_ptr(),
                true,
            ),
        )?;
        let slash = cstr("/")?;
        check(
            "krun_set_workdir",
            symbol::<Workdir>(lib, "krun_set_workdir")?(ctx, slash.as_ptr()),
        )?;
        check(
            "krun_set_exec",
            symbol::<Exec>(lib, "krun_set_exec")?(ctx, exec.as_ptr(), argv.as_ptr(), envp.as_ptr()),
        )?;
        check(
            "krun_start_enter",
            symbol::<CtxOnly>(lib, "krun_start_enter")?(ctx),
        )?;
    }
    Err("krun_start_enter returned".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spec(args: Vec<String>) -> VmSpec {
        VmSpec {
            lib_dir: String::new(),
            root_disk: String::new(),
            root_read_only: true,
            vcpus: 1,
            ram_mib: 512,
            project: String::new(),
            git: None,
            agent_dir: String::new(),
            socket: String::new(),
            port: 1,
            parent: 1,
            net: false,
            exec: "/usr/bin/python3".into(),
            args,
            env: vec!["PATH=/usr/bin".into()],
        }
    }

    #[test]
    fn refuses_what_would_break_the_kernel_command_line() {
        assert!(validate(&spec(vec!["-c".into(), "pass".into()])).is_ok());
        assert!(validate(&spec(vec!["a\nb".into()])).is_err());
        assert!(validate(&spec(vec!["x".repeat(2000)])).is_err());
    }
}
