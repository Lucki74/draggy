//! The host side of the guest agent's protocol. One connection runs one command; closing it early cancels the
//! command. Each frame is a kind byte, a big-endian u32 payload length, then the payload. agent.py is the other side.

use std::io;

use serde::{Deserialize, Serialize};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

use super::{ExecOutput, LiveStream, SandboxError, decode_split};
use tokio::sync::mpsc;

use crate::spawn::{CancelToken, Capture, CaptureLimits, Captured, Stream};

/// Host to guest: liveness check, answered with `PING` and nothing else.
pub const PING: u8 = b'P';
/// Host to guest: a JSON `Request`, the first and only frame the host sends for a run.
pub const REQUEST: u8 = b'R';
/// Guest to host: bytes the command wrote to stdout.
pub const STDOUT: u8 = b'O';
/// Guest to host: bytes the command wrote to stderr.
pub const STDERR: u8 = b'E';
/// Guest to host: a JSON `Exit`, the last frame of a run.
pub const EXIT: u8 = b'X';

/// The largest frame the host sends, a request with a long command.
const MAX_FRAME: u32 = 16 << 20;
/// Larger frames from the guest mean a broken peer, not output: the agent sends reads of at most 64 KiB.
const MAX_GUEST_FRAME: u32 = 64 << 10;

/// What the agent runs: `argv` in `cwd` with exactly `env` on top of its defaults.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Request {
    pub argv: Vec<String>,
    pub cwd: String,
    pub env: Vec<(String, String)>,
}

/// How the command ended: an exit code, or the signal that killed it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Exit {
    pub code: Option<i32>,
    pub signal: Option<i32>,
}

pub async fn write_frame<W: AsyncWrite + Unpin>(
    writer: &mut W,
    kind: u8,
    payload: &[u8],
) -> io::Result<()> {
    let len = u32::try_from(payload.len())
        .ok()
        .filter(|len| *len <= MAX_FRAME)
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "frame too large"))?;
    let mut frame = Vec::with_capacity(5 + payload.len());
    frame.push(kind);
    frame.extend_from_slice(&len.to_be_bytes());
    frame.extend_from_slice(payload);
    writer.write_all(&frame).await?;
    writer.flush().await
}

/// Reads one frame from the guest, or None at a clean end of stream between frames.
pub async fn read_frame<R: AsyncRead + Unpin>(reader: &mut R) -> io::Result<Option<(u8, Vec<u8>)>> {
    let mut header = [0u8; 5];
    match reader.read_exact(&mut header).await {
        Ok(_) => {}
        Err(error) if error.kind() == io::ErrorKind::UnexpectedEof => return Ok(None),
        Err(error) => return Err(error),
    }
    let len = u32::from_be_bytes([header[1], header[2], header[3], header[4]]);
    if len > MAX_GUEST_FRAME {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "frame too large",
        ));
    }
    let mut payload = vec![0u8; len as usize];
    reader.read_exact(&mut payload).await?;
    Ok(Some((header[0], payload)))
}

/// Sends a ping and waits for the echo, so a caller knows the agent listens.
pub async fn ping<S: AsyncRead + AsyncWrite + Unpin>(stream: &mut S) -> io::Result<()> {
    write_frame(stream, PING, &[]).await?;
    match read_frame(stream).await? {
        Some((PING, _)) => Ok(()),
        _ => Err(io::Error::new(io::ErrorKind::InvalidData, "no ping reply")),
    }
}

/// One output stream: its capture, its live view, plus a character the last frame split.
struct Sink {
    capture: Capture,
    cut: Vec<u8>,
    live: LiveStream,
}

impl Sink {
    fn new(limits: CaptureLimits, stream: Stream) -> Self {
        Self {
            capture: Capture::new(limits),
            cut: Vec::new(),
            live: LiveStream::new(stream),
        }
    }

    fn push(&mut self, text: String, output: Option<&mpsc::Sender<(Stream, String)>>) {
        if text.is_empty() {
            return;
        }
        self.capture.push(&text);
        if let Some(output) = output {
            self.live.send(output, text);
        }
    }

    /// A character still split at the end is invalid, so it becomes U+FFFD.
    fn finish(mut self, output: Option<&mpsc::Sender<(Stream, String)>>) -> Captured {
        let rest = String::from_utf8_lossy(&self.cut).into_owned();
        self.push(rest, output);
        if let Some(output) = output {
            self.live.finish(output);
        }
        self.capture.finish()
    }
}

/// Runs one request over a fresh connection. Cancel drops the connection, which tells the agent to kill the run's
/// process group.
pub async fn run<S: AsyncRead + AsyncWrite + Unpin>(
    mut stream: S,
    request: &Request,
    output: Option<&mpsc::Sender<(Stream, String)>>,
    cancel: &CancelToken,
    limits: CaptureLimits,
) -> Result<ExecOutput, SandboxError> {
    let mut stdout = Sink::new(limits, Stream::Stdout);
    let mut stderr = Sink::new(limits, Stream::Stderr);
    let body =
        serde_json::to_vec(request).map_err(|error| SandboxError::Protocol(error.to_string()))?;
    // A run stopped before it reached the guest must never start there.
    if cancel.is_cancelled() {
        return Ok(ExecOutput {
            exit: None,
            cancelled: true,
            stdout: stdout.finish(output),
            stderr: stderr.finish(output),
        });
    }
    write_frame(&mut stream, REQUEST, &body)
        .await
        .map_err(SandboxError::Agent)?;
    loop {
        let frame = tokio::select! {
            frame = read_frame(&mut stream) => frame.map_err(SandboxError::Agent)?,
            () = cancel.cancelled() => {
                return Ok(ExecOutput { exit: None, cancelled: true, stdout: stdout.finish(output), stderr: stderr.finish(output) });
            }
        };
        match frame {
            Some((kind @ (STDOUT | STDERR), bytes)) => {
                let sink = if kind == STDOUT {
                    &mut stdout
                } else {
                    &mut stderr
                };
                let text = decode_split(&mut sink.cut, &bytes);
                sink.push(text, output);
            }
            Some((EXIT, body)) => {
                let exit: Exit = serde_json::from_slice(&body)
                    .map_err(|error| SandboxError::Protocol(error.to_string()))?;
                return Ok(ExecOutput {
                    exit: Some(exit),
                    cancelled: false,
                    stdout: stdout.finish(output),
                    stderr: stderr.finish(output),
                });
            }
            Some((kind, _)) => {
                return Err(SandboxError::Protocol(format!("unexpected frame {kind}")));
            }
            None => {
                return Err(SandboxError::Protocol(
                    "the agent closed the run without an exit".into(),
                ));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_frame_survives_the_round_trip() {
        let (mut a, mut b) = tokio::io::duplex(64);
        let payload = vec![7u8; 1000];
        let writer = tokio::spawn(async move { write_frame(&mut a, STDOUT, &payload).await });
        let frame = read_frame(&mut b).await.expect("reads").expect("one frame");
        writer.await.expect("joins").expect("writes");
        assert_eq!(frame, (STDOUT, vec![7u8; 1000]));
        assert!(read_frame(&mut b).await.expect("clean end").is_none());
    }

    #[tokio::test]
    async fn a_huge_length_is_refused_before_allocating() {
        let mut bytes: &[u8] = &[STDOUT, 0xff, 0xff, 0xff, 0xff];
        let error = read_frame(&mut bytes).await.expect_err("refused");
        assert_eq!(error.kind(), io::ErrorKind::InvalidData);
    }

    #[tokio::test]
    async fn a_run_cancelled_before_it_starts_never_sends_its_request() {
        let (host, mut guest) = tokio::io::duplex(1 << 16);
        let request = Request {
            argv: vec!["/bin/sh".into(), "-c".into(), "rm -rf build".into()],
            cwd: "/mnt/project".into(),
            env: Vec::new(),
        };
        let cancel = CancelToken::new();
        cancel.cancel();
        let output = run(host, &request, None, &cancel, CaptureLimits::unbounded())
            .await
            .expect("ends");
        assert!(output.cancelled);
        assert_eq!(output.exit, None);
        assert!(read_frame(&mut guest).await.expect("reads").is_none());
    }

    #[test]
    fn the_request_json_matches_what_the_agent_reads() {
        let request = Request {
            argv: vec!["/bin/sh".into(), "-c".into(), "true".into()],
            cwd: "/mnt/project".into(),
            env: vec![("A".into(), "1".into())],
        };
        assert_eq!(
            serde_json::to_string(&request).expect("serializes"),
            r#"{"argv":["/bin/sh","-c","true"],"cwd":"/mnt/project","env":[["A","1"]]}"#
        );
    }
}
