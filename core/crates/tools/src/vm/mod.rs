//! Commands in a virtual machine that sees only the project folder. One trait, one backend per OS: libkrun on Linux,
//! Virtualization.framework on macOS, WSL containers on Windows. `pool` keeps one VM per project; issue #278 explains.

mod container;
pub mod docker;
pub mod git_guard;
#[cfg(target_os = "linux")]
pub mod krun;
#[cfg(any(target_os = "linux", target_os = "macos"))]
mod launch;
#[cfg(target_os = "linux")]
pub mod linux;
#[cfg(target_os = "macos")]
pub mod macos;
#[cfg(any(windows, test))]
mod mux;
pub mod pool;
pub mod proxy;
pub mod setup;
pub mod ssh;
#[cfg(target_os = "macos")]
pub mod vz;
#[cfg(any(windows, test))]
pub mod windows;
pub mod wire;
// Plain process calls, so its unit tests also run on Linux.
#[cfg(any(windows, test))]
pub mod wslc;

use std::future::Future;
use std::io;
use std::path::{Component, Path, PathBuf};

use tokio::sync::mpsc;

use crate::spawn::{CancelToken, CaptureLimits, Captured, Stream};

/// Where the project folder appears inside the guest.
pub const GUEST_PROJECT: &str = "/mnt/project";
/// Where Draggy's own documentation appears inside the guest, always read-only.
pub const GUEST_DOCS: &str = "/mnt/draggy-docs";

/// What a VM boots with. Network is fixed for the VM's life, because libkrun sets its devices before boot.
#[derive(Clone, Debug)]
pub struct VmConfig {
    pub project: PathBuf,
    /// Either way the guest has no network device. On, its commands reach public addresses through the host's proxy
    /// (`proxy.rs`) and `PROXY_ENV`, so only tools that honor proxy variables get out. Off, nothing gets out.
    pub network: bool,
    pub vcpus: u8,
    pub ram_mib: u32,
}

impl AsRef<VmConfig> for VmConfig {
    fn as_ref(&self) -> &VmConfig {
        self
    }
}

/// What every command gets with the network on. The guest's relay listens on 127.0.0.1:3128.
pub const PROXY_ENV: [(&str, &str); 7] = [
    ("HTTP_PROXY", "http://127.0.0.1:3128"),
    ("HTTPS_PROXY", "http://127.0.0.1:3128"),
    ("http_proxy", "http://127.0.0.1:3128"),
    ("https_proxy", "http://127.0.0.1:3128"),
    ("NO_PROXY", "localhost,127.0.0.1"),
    ("no_proxy", "localhost,127.0.0.1"),
    ("NODE_USE_ENV_PROXY", "1"),
];

/// One command: run with `/bin/sh -c` in `cwd`, a folder relative to the project.
#[derive(Clone, Debug, Default)]
pub struct ExecRequest {
    pub command: String,
    pub cwd: PathBuf,
    pub env: Vec<(String, String)>,
    /// Gets the output live, in order, in chunks of at most 64 KiB; past `OUTPUT_CHUNKS` behind, chunks are skipped
    /// and a one-line marker says how many bytes. The returned output is still captured whole, within the limits.
    pub output: Option<mpsc::Sender<(Stream, String)>>,
}

/// Capacity for `ExecRequest::output`, so a caller that stops reading holds at most 2 MiB of a run's output. A backend
/// never waits on it: it sends each chunk through `LiveStream`, which drops what does not fit and reports it.
pub const OUTPUT_CHUNKS: usize = 32;

/// One stream's live output. A send never waits: with libkrun, a blocked connection would stall every run in its VM.
#[derive(Debug)]
pub struct LiveStream {
    stream: Stream,
    skipped: usize,
}

impl LiveStream {
    pub fn new(stream: Stream) -> Self {
        Self { stream, skipped: 0 }
    }

    /// Sends `text`, first a marker for any bytes skipped since the last send that fit, or counts it skipped.
    pub fn send(&mut self, output: &mpsc::Sender<(Stream, String)>, text: String) {
        let len = text.len();
        let mut chunks = Vec::with_capacity(2);
        if self.skipped > 0 {
            chunks.push(skipped_marker(self.skipped));
        }
        chunks.push(text);
        if output.capacity() < chunks.len() + END_MARKERS {
            self.skipped += len;
            return;
        }
        match output.try_reserve_many(chunks.len()) {
            Ok(permits) => {
                for (permit, chunk) in permits.zip(chunks) {
                    permit.send((self.stream, chunk));
                }
                self.skipped = 0;
            }
            Err(mpsc::error::TrySendError::Full(())) => self.skipped += len,
            // A caller that stopped listening still gets the captured output.
            Err(mpsc::error::TrySendError::Closed(())) => {}
        }
    }

    /// At the end of the run: a marker for bytes skipped after the last send that fit, in a slot `send` kept free.
    pub fn finish(&mut self, output: &mpsc::Sender<(Stream, String)>) {
        if self.skipped > 0 {
            let _ = output.try_send((self.stream, skipped_marker(self.skipped)));
            self.skipped = 0;
        }
    }
}

/// Slots `send` leaves free, one end marker per stream, so output cut at the very end is never cut silently.
const END_MARKERS: usize = 2;

/// A diagnostic inside command output, like the shell's own messages, so it stays English.
fn skipped_marker(bytes: usize) -> String {
    format!("[{bytes} bytes of live output skipped]\n")
}

/// How a run ended. `exit` is None when it was cancelled.
#[derive(Debug)]
pub struct ExecOutput {
    pub exit: Option<wire::Exit>,
    pub cancelled: bool,
    pub stdout: Captured,
    pub stderr: Captured,
}

#[derive(Debug, thiserror::Error)]
pub enum SandboxError {
    #[error("the working folder must be inside the project: {0}")]
    Cwd(PathBuf),
    /// Only the reason: the app's notice and the CLI's command error already say the VM failed.
    #[error("{0}")]
    Boot(String),
    /// The project's `.git` or `commondir` that names a repository no sandbox can share read-only.
    #[error(
        "{} leads to a git repository on another computer or a device, which the sandbox cannot protect",
        .0.display()
    )]
    GitAway(PathBuf),
    #[error("the guest agent is unreachable: {0}")]
    Agent(#[source] io::Error),
    #[error("the guest agent broke the protocol: {0}")]
    Protocol(String),
    /// The VM no longer exists, so the run never started there.
    #[error("the VM is gone: {0}")]
    Gone(String),
}

/// A running VM. Runs may overlap; cancelling one leaves the VM and the other runs alone.
pub trait Sandbox: Sized {
    type Config;

    fn start(config: Self::Config) -> impl Future<Output = Result<Self, SandboxError>> + Send;

    /// Cancel kills the run's process group in the guest. A process that left the group with setsid lives on
    /// until the VM stops.
    fn exec(
        &self,
        request: &ExecRequest,
        cancel: &CancelToken,
        limits: CaptureLimits,
    ) -> impl Future<Output = Result<ExecOutput, SandboxError>> + Send;

    /// Ends the VM and everything in it.
    fn stop(self) -> impl Future<Output = ()> + Send;
}

/// Turns a request into what the agent runs, refusing a cwd that could leave the project.
pub fn guest_request(request: &ExecRequest) -> Result<wire::Request, SandboxError> {
    let mut cwd = String::from(GUEST_PROJECT);
    for part in request.cwd.components() {
        match part {
            Component::Normal(name) => {
                let name = name
                    .to_str()
                    .ok_or_else(|| SandboxError::Cwd(request.cwd.clone()))?;
                cwd.push('/');
                cwd.push_str(name);
            }
            Component::CurDir => {}
            _ => return Err(SandboxError::Cwd(request.cwd.clone())),
        }
    }
    Ok(wire::Request {
        argv: vec!["/bin/sh".into(), "-c".into(), request.command.clone()],
        cwd,
        env: request.env.clone(),
    })
}

/// The documentation folder a VM shares, resolved, or None when it is missing, a link or not a folder, so the VM
/// boots without it. Read at each boot, since an update can replace the folder while the app runs.
pub fn docs_share(docs: Option<&Path>) -> Option<PathBuf> {
    let docs = docs?;
    if !std::fs::symlink_metadata(docs).ok()?.is_dir() {
        return None;
    }
    let real = docs.canonicalize().ok()?;
    real.is_dir().then_some(real)
}

/// Decodes `cut` followed by `bytes`, keeping in `cut` a character the end of `bytes` splits, so only invalid bytes
/// become U+FFFD. One `cut` per stream.
pub fn decode_split(cut: &mut Vec<u8>, bytes: &[u8]) -> String {
    cut.extend_from_slice(bytes);
    let whole = (cut.len().saturating_sub(3)..cut.len())
        .find(|&start| {
            std::str::from_utf8(&cut[start..])
                .is_err_and(|error| error.valid_up_to() == 0 && error.error_len().is_none())
        })
        .unwrap_or(cut.len());
    let text = String::from_utf8_lossy(&cut[..whole]).into_owned();
    cut.drain(..whole);
    text
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;
    use tokio::io::DuplexStream;

    #[test]
    fn a_boot_failure_reads_as_its_reason_alone() {
        let error = SandboxError::Boot("the guest agent did not answer".into());
        assert_eq!(error.to_string(), "the guest agent did not answer");
    }

    /// Plays the agent's side of each run from a script, so the host side runs without a VM.
    struct FakeSandbox {
        script: fn(wire::Request, DuplexStream) -> tokio::task::JoinHandle<()>,
    }

    impl Sandbox for FakeSandbox {
        type Config = fn(wire::Request, DuplexStream) -> tokio::task::JoinHandle<()>;

        async fn start(script: Self::Config) -> Result<Self, SandboxError> {
            Ok(Self { script })
        }

        async fn exec(
            &self,
            request: &ExecRequest,
            cancel: &CancelToken,
            limits: CaptureLimits,
        ) -> Result<ExecOutput, SandboxError> {
            let request_output = request.output.as_ref();
            let request = guest_request(request)?;
            let (host, mut guest) = tokio::io::duplex(1 << 16);
            let script = self.script;
            tokio::spawn(async move {
                if let Ok(Some((wire::REQUEST, body))) = wire::read_frame(&mut guest).await {
                    let request = serde_json::from_slice(&body).expect("the host sends a request");
                    let _ = script(request, guest).await;
                }
            });
            wire::run(host, &request, request_output, cancel, limits).await
        }

        async fn stop(self) {}
    }

    fn echo_then_exit(
        request: wire::Request,
        mut guest: DuplexStream,
    ) -> tokio::task::JoinHandle<()> {
        tokio::spawn(async move {
            let line = format!("{} in {}", request.argv[2], request.cwd);
            wire::write_frame(&mut guest, wire::STDOUT, line.as_bytes())
                .await
                .expect("writes");
            wire::write_frame(&mut guest, wire::STDERR, b"warn")
                .await
                .expect("writes");
            let exit = serde_json::to_vec(&wire::Exit {
                code: Some(7),
                signal: None,
            })
            .expect("serializes");
            wire::write_frame(&mut guest, wire::EXIT, &exit)
                .await
                .expect("writes");
        })
    }

    /// Waits for the host to hang up, then reports that the run saw the cancel.
    fn hang_until_cancelled(
        _: wire::Request,
        mut guest: DuplexStream,
    ) -> tokio::task::JoinHandle<()> {
        tokio::spawn(async move {
            let closed = wire::read_frame(&mut guest).await;
            assert!(
                matches!(closed, Ok(None)),
                "the host closes the connection on cancel"
            );
        })
    }

    /// Prints one line, then runs until the host hangs up.
    fn first_line_then_hang(
        _: wire::Request,
        mut guest: DuplexStream,
    ) -> tokio::task::JoinHandle<()> {
        tokio::spawn(async move {
            wire::write_frame(&mut guest, wire::STDOUT, b"line 1\n")
                .await
                .expect("writes");
            let _ = wire::read_frame(&mut guest).await;
        })
    }

    /// Writes 200 numbered chunks, alternating stdout and stderr, then exits.
    fn numbered_chunks_then_exit(
        _: wire::Request,
        mut guest: DuplexStream,
    ) -> tokio::task::JoinHandle<()> {
        tokio::spawn(async move {
            for (stream, text) in numbered_chunks() {
                let kind = if stream == Stream::Stdout {
                    wire::STDOUT
                } else {
                    wire::STDERR
                };
                wire::write_frame(&mut guest, kind, text.as_bytes())
                    .await
                    .expect("writes");
            }
            let exit = serde_json::to_vec(&wire::Exit {
                code: Some(0),
                signal: None,
            })
            .expect("serializes");
            wire::write_frame(&mut guest, wire::EXIT, &exit)
                .await
                .expect("writes");
        })
    }

    fn numbered_chunks() -> Vec<(Stream, String)> {
        (0..200)
            .map(|i| {
                let stream = if i % 2 == 0 {
                    Stream::Stdout
                } else {
                    Stream::Stderr
                };
                (stream, format!("{i:0>1000}\n"))
            })
            .collect()
    }

    /// Prints until the host hangs up, as `yes` does.
    fn print_forever(_: wire::Request, mut guest: DuplexStream) -> tokio::task::JoinHandle<()> {
        tokio::spawn(async move {
            while wire::write_frame(&mut guest, wire::STDOUT, &[b'y'; 4096])
                .await
                .is_ok()
            {}
        })
    }

    fn request(command: &str, cwd: &str) -> ExecRequest {
        ExecRequest {
            command: command.into(),
            cwd: cwd.into(),
            ..ExecRequest::default()
        }
    }

    #[tokio::test]
    async fn exec_returns_both_streams_and_the_exit_code() {
        let vm = FakeSandbox::start(echo_then_exit).await.expect("starts");
        let output = vm
            .exec(
                &request("make", "src/app"),
                &CancelToken::new(),
                CaptureLimits::unbounded(),
            )
            .await
            .expect("runs");
        assert_eq!(output.stdout.head, "make in /mnt/project/src/app");
        assert_eq!(output.stderr.head, "warn");
        assert_eq!(
            output.exit,
            Some(wire::Exit {
                code: Some(7),
                signal: None
            })
        );
        vm.stop().await;
    }

    #[tokio::test]
    async fn cancel_ends_the_run_and_hangs_up() {
        let vm = FakeSandbox::start(hang_until_cancelled)
            .await
            .expect("starts");
        let cancel = CancelToken::new();
        let later = cancel.clone();
        tokio::spawn(async move {
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
            later.cancel();
        });
        let output = vm
            .exec(
                &request("sleep 30", ""),
                &cancel,
                CaptureLimits::unbounded(),
            )
            .await
            .expect("ends");
        assert!(output.cancelled);
        assert_eq!(output.exit, None);
    }

    #[tokio::test]
    async fn output_reaches_the_caller_before_the_run_ends() {
        let vm = FakeSandbox::start(first_line_then_hang)
            .await
            .expect("starts");
        let (sender, mut chunks) = mpsc::channel(OUTPUT_CHUNKS);
        let request = ExecRequest {
            output: Some(sender),
            ..request("tail -f log", "")
        };
        let cancel = CancelToken::new();
        let (output, first) = tokio::join!(
            vm.exec(&request, &cancel, CaptureLimits::unbounded()),
            async {
                let first = tokio::time::timeout(Duration::from_secs(5), chunks.recv()).await;
                cancel.cancel();
                first
            }
        );
        assert_eq!(
            first.expect("a chunk arrives while the run goes on"),
            Some((Stream::Stdout, "line 1\n".to_string()))
        );
        let output = output.expect("ends");
        assert!(output.cancelled);
        assert_eq!(output.stdout.head, "line 1\n");
    }

    #[test]
    fn a_caller_that_keeps_up_gets_every_chunk_in_order() {
        let (sender, mut chunks) = mpsc::channel(OUTPUT_CHUNKS);
        let mut stdout = LiveStream::new(Stream::Stdout);
        let mut stderr = LiveStream::new(Stream::Stderr);
        let mut seen = Vec::new();
        // The caller reads whenever the channel is full, never falling further behind.
        for burst in numbered_chunks().chunks(OUTPUT_CHUNKS - END_MARKERS) {
            for (stream, text) in burst {
                let live = if *stream == Stream::Stdout {
                    &mut stdout
                } else {
                    &mut stderr
                };
                live.send(&sender, text.clone());
            }
            while let Ok(chunk) = chunks.try_recv() {
                seen.push(chunk);
            }
        }
        assert_eq!(seen, numbered_chunks());
    }

    #[test]
    fn skipped_output_is_reported_once_per_stream_when_the_caller_reads_again() {
        let (sender, mut chunks) = mpsc::channel(OUTPUT_CHUNKS);
        let mut stdout = LiveStream::new(Stream::Stdout);
        let mut stderr = LiveStream::new(Stream::Stderr);
        for _ in 0..OUTPUT_CHUNKS - END_MARKERS {
            stdout.send(&sender, "a".into());
        }
        stdout.send(&sender, "bb".into());
        stderr.send(&sender, "c".into());
        stdout.send(&sender, "ddd".into());
        for _ in 0..OUTPUT_CHUNKS - END_MARKERS {
            assert_eq!(chunks.try_recv(), Ok((Stream::Stdout, "a".into())));
        }
        stdout.send(&sender, "next".into());
        stdout.send(&sender, "more".into());
        stderr.send(&sender, "err".into());
        let mut rest = Vec::new();
        while let Ok(chunk) = chunks.try_recv() {
            rest.push(chunk);
        }
        let chunk = |stream, text: &str| (stream, text.to_string());
        assert_eq!(
            rest,
            [
                chunk(Stream::Stdout, "[5 bytes of live output skipped]\n"),
                chunk(Stream::Stdout, "next"),
                chunk(Stream::Stdout, "more"),
                chunk(Stream::Stderr, "[1 bytes of live output skipped]\n"),
                chunk(Stream::Stderr, "err"),
            ]
        );
    }

    #[tokio::test]
    async fn output_skipped_at_the_very_end_is_still_reported() {
        let vm = FakeSandbox::start(numbered_chunks_then_exit)
            .await
            .expect("starts");
        let (sender, mut chunks) = mpsc::channel(OUTPUT_CHUNKS);
        let request = ExecRequest {
            output: Some(sender),
            ..request("cat big.log", "")
        };
        vm.exec(&request, &CancelToken::new(), CaptureLimits::unbounded())
            .await
            .expect("runs");
        drop(request);
        let mut live = Vec::new();
        while let Ok(chunk) = chunks.try_recv() {
            live.push(chunk);
        }
        // 30 chunks of 1001 bytes fit, half of each stream; the other 85 of each are skipped.
        let marker = |stream| (stream, "[85085 bytes of live output skipped]\n".to_string());
        assert_eq!(
            live[live.len() - 2..],
            [marker(Stream::Stdout), marker(Stream::Stderr)]
        );
    }

    #[tokio::test]
    async fn a_caller_that_stopped_reading_still_gets_the_whole_output() {
        let stdout: String = numbered_chunks()
            .into_iter()
            .filter(|(stream, _)| *stream == Stream::Stdout)
            .map(|(_, text)| text)
            .collect();
        for listening in [false, true] {
            let vm = FakeSandbox::start(numbered_chunks_then_exit)
                .await
                .expect("starts");
            let (sender, mut chunks) = mpsc::channel(OUTPUT_CHUNKS);
            if !listening {
                chunks.close();
            }
            let request = ExecRequest {
                output: Some(sender),
                ..request("make", "")
            };
            let output = tokio::time::timeout(
                Duration::from_secs(5),
                vm.exec(&request, &CancelToken::new(), CaptureLimits::unbounded()),
            )
            .await
            .expect("the run does not wait for the caller")
            .expect("runs");
            assert_eq!(output.stdout.head, stdout);
            assert_eq!(output.exit.and_then(|exit| exit.code), Some(0));
            drop(request);
            let mut live = 0;
            while chunks.try_recv().is_ok() {
                live += 1;
            }
            assert_eq!(live, if listening { OUTPUT_CHUNKS } else { 0 });
        }
    }

    #[tokio::test]
    async fn cancel_ends_a_run_whose_caller_stopped_reading() {
        let vm = FakeSandbox::start(print_forever).await.expect("starts");
        let (sender, _unread) = mpsc::channel(OUTPUT_CHUNKS);
        let request = ExecRequest {
            output: Some(sender),
            ..request("yes", "")
        };
        let cancel = CancelToken::new();
        let later = cancel.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(100)).await;
            later.cancel();
        });
        let limits = CaptureLimits {
            limit: 1 << 16,
            head: 1 << 15,
            tail: 1 << 15,
        };
        let output =
            tokio::time::timeout(Duration::from_secs(5), vm.exec(&request, &cancel, limits))
                .await
                .expect("cancel ends the run")
                .expect("ends");
        assert!(output.cancelled);
        // The run kept reading the guest after the channel filled.
        let read = output.stdout.head.len() + output.stdout.tail.len() + output.stdout.cut;
        assert!(read > (OUTPUT_CHUNKS + 1) * 4096, "read {read} bytes");
    }

    #[test]
    fn a_cwd_outside_the_project_is_refused() {
        for cwd in ["..", "src/../..", "/etc"] {
            assert!(
                matches!(
                    guest_request(&request("true", cwd)),
                    Err(SandboxError::Cwd(_))
                ),
                "{cwd}"
            );
        }
        assert_eq!(
            guest_request(&request("true", "./a/b"))
                .expect("inside")
                .cwd,
            "/mnt/project/a/b"
        );
        assert_eq!(
            guest_request(&request("true", "")).expect("root").cwd,
            GUEST_PROJECT
        );
    }

    #[test]
    fn a_character_split_across_chunks_stays_whole() {
        for whole in ["aéb", "a€b", "a😀b"] {
            let bytes = whole.as_bytes();
            for at in 0..=bytes.len() {
                let mut cut = Vec::new();
                let mut text = decode_split(&mut cut, &bytes[..at]);
                text += &decode_split(&mut cut, &bytes[at..]);
                assert_eq!(text, whole, "split at {at}");
                assert!(cut.is_empty());
            }
        }
        let mut cut = Vec::new();
        assert_eq!(decode_split(&mut cut, b"a\xffb\xe2"), "a\u{FFFD}b");
        assert_eq!(cut, b"\xe2");
    }

    #[test]
    fn only_a_real_docs_folder_is_shared() {
        let dir = tempfile::tempdir().expect("temp dir");
        let docs = dir.path().join("docs");
        std::fs::create_dir(&docs).expect("mkdir");
        assert_eq!(
            docs_share(Some(&docs)),
            Some(docs.canonicalize().expect("exists"))
        );
        assert_eq!(docs_share(None), None);
        assert_eq!(docs_share(Some(&dir.path().join("missing"))), None);
        let file = dir.path().join("file");
        std::fs::write(&file, "").expect("writes");
        assert_eq!(docs_share(Some(&file)), None);
        #[cfg(unix)]
        {
            let link = dir.path().join("link");
            std::os::unix::fs::symlink(&docs, &link).expect("symlink");
            assert_eq!(docs_share(Some(&link)), None);
        }
    }
}
