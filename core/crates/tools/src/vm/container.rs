//! What the container backends share, WSL's `wslc` and Docker, whose CLIs take the same flags: the run script that
//! reads its command from stdin, the kill by run mark, the read-only git and docs volumes and the output sink.

use std::ffi::OsStr;
use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;

use tokio::io::{AsyncRead, AsyncReadExt};
use tokio::sync::mpsc;

use super::git_guard::GitShare;
use super::{
    ExecOutput, GUEST_DOCS, GUEST_PROJECT, LiveStream, SandboxError, decode_split, docs_share, wire,
};
use crate::spawn::{self, Capture, CaptureLimits, Stream};

/// Where a worktree's repository appears in the container.
pub(super) const GUEST_GIT: &str = "/mnt/git";

/// Starts `program` and lets it finish on its own, for cleanup from `Drop`, which cannot wait.
pub(super) fn detach(program: &Path, args: Vec<String>) {
    if let Ok(runtime) = tokio::runtime::Handle::try_current() {
        let _guard = runtime.enter();
        if let Ok(mut child) = spawn::spawn_hidden(program, &args, |_| {}) {
            runtime.spawn(async move {
                let _ = child.wait().await;
            });
        }
    }
}

/// Marks every process of one run, so a cancel finds the run's children too.
pub(super) const RUN_MARK: &str = "DRAGGY_RUN";

/// The command comes on stdin, which has no length limit unlike the Windows command line, and runs with no input.
/// It prints STARTED first, so anything before it on either stream is wslc's own text, not the run's.
pub(super) const RUN: &str = r#"printf '\001' && c=$(cat) && exec /bin/sh -c "$c" </dev/null"#;
pub(super) const STARTED: char = '\u{1}';
/// Kills every process that carries the run's mark, again until none is left, because a dying shell may fork.
/// A command that clears its environment loses the mark, so it outlives cancel and dies at stop.
pub(super) const KILL: &str = r#"while :; do n=0; for p in /proc/[0-9]*; do grep -qxz "DRAGGY_RUN=$1" "$p/environ" 2>/dev/null && kill -9 "${p#/proc/}" 2>/dev/null && n=1; done; [ $n = 0 ] && break; done"#;

/// A folder of ours in the user's temp folder, removed when dropped.
pub(super) struct HostDir(PathBuf);

impl HostDir {
    pub(super) fn with_pointer(name: &str, pointer: &str) -> io::Result<Self> {
        let dir = Self(std::env::temp_dir().join(name));
        std::fs::create_dir_all(&dir.0)?;
        std::fs::write(dir.pointer(), pointer)?;
        Ok(dir)
    }

    pub(super) fn pointer(&self) -> PathBuf {
        self.0.join("git")
    }
}

impl Drop for HostDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Runs `program` to the end, or gives up after `limit`.
pub async fn run_within<S: AsRef<OsStr>>(
    program: &Path,
    args: &[S],
    limit: Duration,
) -> Result<spawn::Finished, String> {
    match tokio::time::timeout(limit, spawn::exec_hidden(program, args, |_| {})).await {
        Ok(Ok(output)) => Ok(output),
        Ok(Err(error)) => Err(format!("{}: {error}", program.display())),
        Err(_) => {
            let error = format!(
                "{} did not answer in {} s",
                program.display(),
                limit.as_secs()
            );
            tracing::warn!(target: "tools.vm", %error, "no answer");
            Err(error)
        }
    }
}

/// Captures both streams and forwards each chunk to the caller as it arrives.
pub(super) struct Sink<'a> {
    stdout: Capture,
    stderr: Capture,
    live: [LiveStream; 2],
    output: Option<&'a mpsc::Sender<(Stream, String)>>,
    /// Whether RUN printed STARTED. What came before is held, so a run that never started can be dropped.
    pub(super) started: bool,
    held: Vec<(Stream, String)>,
}

impl<'a> Sink<'a> {
    pub(super) fn new(
        limits: CaptureLimits,
        output: Option<&'a mpsc::Sender<(Stream, String)>>,
    ) -> Self {
        Self {
            stdout: Capture::new(limits),
            stderr: Capture::new(limits),
            live: [
                LiveStream::new(Stream::Stdout),
                LiveStream::new(Stream::Stderr),
            ],
            output,
            started: false,
            held: Vec::new(),
        }
    }

    pub(super) fn push(&mut self, stream: Stream, text: &str) {
        if self.started {
            return self.forward(stream, text);
        }
        match (stream, text.strip_prefix(STARTED)) {
            (Stream::Stdout, Some(rest)) => {
                self.started = true;
                for (stream, text) in std::mem::take(&mut self.held) {
                    self.forward(stream, &text);
                }
                self.forward(stream, rest);
            }
            _ => self.held.push((stream, text.to_owned())),
        }
    }

    /// What wslc printed before the run started.
    pub(super) fn before_start(&self) -> String {
        self.held.iter().map(|(_, text)| text.as_str()).collect()
    }

    pub(super) fn forward(&mut self, stream: Stream, text: &str) {
        if text.is_empty() {
            return;
        }
        let (capture, live) = match stream {
            Stream::Stdout => (&mut self.stdout, &mut self.live[0]),
            Stream::Stderr => (&mut self.stderr, &mut self.live[1]),
        };
        capture.push(text);
        if let Some(output) = self.output {
            live.send(output, text.to_string());
        }
    }

    pub(super) fn finish(mut self, exit: Option<wire::Exit>) -> ExecOutput {
        for (stream, text) in std::mem::take(&mut self.held) {
            self.forward(stream, &text);
        }
        if let Some(output) = self.output {
            for live in &mut self.live {
                live.finish(output);
            }
        }
        ExecOutput {
            cancelled: exit.is_none(),
            exit,
            stdout: self.stdout.finish(),
            stderr: self.stderr.finish(),
        }
    }
}

/// Reads one chunk as text. `cut` holds a character the last read split, so only truly invalid bytes become U+FFFD.
pub(super) async fn read_some<R: AsyncRead + Unpin>(
    pipe: &mut R,
    buffer: &mut [u8],
    cut: &mut Vec<u8>,
) -> Option<String> {
    match pipe.read(buffer).await {
        Ok(0) | Err(_) if cut.is_empty() => None,
        Ok(0) | Err(_) => Some(String::from_utf8_lossy(&std::mem::take(cut)).into_owned()),
        Ok(count) => Some(decode_split(cut, &buffer[..count])),
    }
}

/// Read-only volumes over the project's git folder, since git on the host runs hooks and commands named in it.
/// A worktree's `.git` file is covered by `pointer`, a copy aimed at the repository's place in the container, and a
/// repository inside the project also where it sits, or the project's volume would still write it.
pub(super) fn git_volumes(
    git: &GitShare,
    project: &Path,
    pointer: Option<&Path>,
) -> Result<Vec<String>, SandboxError> {
    let folder = host_path(&git.folder)?;
    let Some(pointer) = pointer else {
        return Ok(vec![format!("{folder}:{GUEST_PROJECT}/.git:ro")]);
    };
    let mut volumes = vec![
        format!("{folder}:{GUEST_GIT}:ro"),
        format!("{}:{GUEST_PROJECT}/.git:ro", host_path(pointer)?),
    ];
    if let Ok(inside) = Path::new(folder).strip_prefix(host_path(project)?) {
        volumes.push(format!("{folder}:{}:ro", guest_path(GUEST_PROJECT, inside)));
    }
    Ok(volumes)
}

/// A read-only volume for Draggy's documentation, or None when the folder is missing, so the container starts without.
pub(super) fn docs_volume(docs: Option<&Path>) -> Result<Option<String>, SandboxError> {
    let Some(docs) = docs_share(docs) else {
        return Ok(None);
    };
    Ok(Some(format!("{}:{GUEST_DOCS}:ro", host_path(&docs)?)))
}

/// A host path below `base` in the container, joined with `/` even when the host is Windows.
pub(super) fn guest_path(base: &str, relative: &Path) -> String {
    relative.iter().fold(base.to_string(), |path, part| {
        format!("{path}/{}", part.to_string_lossy())
    })
}

/// A path as wslc takes it, which refuses the `\\?\` prefix of a canonical Windows path.
pub(super) fn host_path(path: &Path) -> Result<&str, SandboxError> {
    let text = path
        .to_str()
        .ok_or_else(|| SandboxError::Boot(format!("{} is not valid Unicode", path.display())))?;
    Ok(text.strip_prefix(r"\\?\").unwrap_or(text))
}

/// Like a shell, wslc folds a fatal signal into exit code 128 + N.
pub(super) fn exit_from(code: Option<i32>) -> wire::Exit {
    match code {
        Some(code @ 129..=192) => wire::Exit {
            code: None,
            signal: Some(code - 128),
        },
        code => wire::Exit { code, signal: None },
    }
}
