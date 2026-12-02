//! The host end of `relay.py`, which carries every connection to the guest's proxy port over one pipe pair.
//! Each connection becomes one in-memory stream for the proxy.
//!
//! Frames go both ways as kind (u8), stream id (u32), payload length (u32), payload; integers are big-endian.
//! - READY, relay to host, once: the relay listens.
//! - OPEN, relay to host: a new connection, with the next id.
//! - DATA: bytes of one stream.
//! - END: the sender sends nothing more on this stream.
//! - CLOSE: the stream is gone; drop it.
//! - ACK, payload u32: the receiver delivered that many bytes, so the sender may send that many more.
//!
//! Each side keeps at most `WINDOW` bytes unacknowledged per stream. A stalled stream therefore holds at most
//! `WINDOW` on each side, and neither side stops reading the shared pipe because of it.

use std::collections::HashMap;
use std::future::Future;
use std::io;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, DuplexStream};
use tokio::sync::{Semaphore, mpsc};
use tokio::task::JoinHandle;

/// The relay script; it gets `relay_args` after `-c`.
pub const RELAY: &str = include_str!("relay.py");
const WINDOW: usize = 256 << 10;
const CHUNK: usize = 32 << 10;
const MAX_STREAMS: usize = 256;

const READY: u8 = 0;
const OPEN: u8 = 1;
const DATA: u8 = 2;
const END: u8 = 3;
const CLOSE: u8 = 4;
const ACK: u8 = 5;

/// The relay's arguments, so the limits live only here.
pub fn relay_args(port: u16) -> Vec<String> {
    [port as usize, WINDOW, CHUNK, MAX_STREAMS]
        .map(|value| value.to_string())
        .to_vec()
}

/// Waits for the relay to say it listens.
pub async fn ready<R: AsyncRead + Unpin>(from_relay: &mut R) -> io::Result<()> {
    match read_frame(from_relay).await? {
        Some((READY, _, _)) => Ok(()),
        Some(_) => Err(protocol("the relay spoke before it was ready")),
        None => Err(io::Error::new(
            io::ErrorKind::UnexpectedEof,
            "the relay exited before it listened",
        )),
    }
}

/// Hands each connection the relay opens to `open` until the relay's output ends; then every stream is dropped.
pub async fn carry<R, W, F, Fut>(mut from_relay: R, to_relay: W, open: F) -> io::Result<()>
where
    R: AsyncRead + Unpin,
    W: AsyncWrite + Unpin + Send + 'static,
    F: Fn(DuplexStream) -> Fut,
    Fut: Future<Output = ()> + Send + 'static,
{
    let (outbound, frames) = mpsc::channel(64);
    let writer = tokio::spawn(write_frames(frames, to_relay));
    let mut streams: HashMap<u32, Entry> = HashMap::new();
    let ended = loop {
        let (kind, id, payload) = match read_frame(&mut from_relay).await {
            Ok(Some(frame)) => frame,
            Ok(None) => break Ok(()),
            Err(error) => break Err(error),
        };
        let accepted = match kind {
            OPEN => {
                streams.retain(|_, entry| !entry.task.is_finished());
                let room = streams.len() < MAX_STREAMS && !streams.contains_key(&id);
                if room {
                    let (ours, theirs) = tokio::io::duplex(2 * CHUNK);
                    tokio::spawn(open(theirs));
                    streams.insert(id, Entry::new(id, ours, outbound.clone()));
                }
                room
            }
            DATA => streams.get(&id).is_none_or(|entry| entry.deliver(payload)),
            END => {
                if let Some(entry) = streams.get_mut(&id) {
                    entry.inbound = None;
                }
                true
            }
            CLOSE => {
                streams.remove(&id);
                true
            }
            ACK => streams.get(&id).is_none_or(|entry| entry.credit(&payload)),
            _ => break Err(protocol("the relay sent an unknown frame")),
        };
        if !accepted {
            streams.remove(&id);
            let _ = outbound.send(frame(CLOSE, id, &[])).await;
        }
    };
    drop(streams);
    writer.abort();
    ended
}

/// One stream's host end. Dropping it ends the stream, which ends the proxy's side too.
struct Entry {
    /// None once the relay sent END.
    inbound: Option<mpsc::UnboundedSender<Vec<u8>>>,
    /// Bytes from the relay not yet acknowledged; the window bounds it, so `inbound` needs no other bound.
    unacknowledged: Arc<AtomicUsize>,
    /// Bytes the relay still accepts.
    credit: Arc<Semaphore>,
    task: JoinHandle<()>,
}

impl Entry {
    fn new(id: u32, proxy: DuplexStream, outbound: mpsc::Sender<Vec<u8>>) -> Self {
        let (inbound, chunks) = mpsc::unbounded_channel();
        let unacknowledged = Arc::new(AtomicUsize::new(0));
        let credit = Arc::new(Semaphore::new(WINDOW));
        let task = tokio::spawn(stream(
            id,
            proxy,
            chunks,
            unacknowledged.clone(),
            credit.clone(),
            outbound,
        ));
        Self {
            inbound: Some(inbound),
            unacknowledged,
            credit,
            task,
        }
    }

    /// Queues bytes for the proxy, refusing them after END or beyond the window.
    fn deliver(&self, payload: Vec<u8>) -> bool {
        let Some(inbound) = &self.inbound else {
            return false;
        };
        let before = self
            .unacknowledged
            .fetch_add(payload.len(), Ordering::SeqCst);
        before + payload.len() <= WINDOW && inbound.send(payload).is_ok()
    }

    /// Takes an ACK, refusing one that acknowledges more than was sent.
    fn credit(&self, payload: &[u8]) -> bool {
        let Ok(count) = <[u8; 4]>::try_from(payload).map(u32::from_be_bytes) else {
            return false;
        };
        let count = count as usize;
        if self.credit.available_permits() + count > WINDOW {
            return false;
        }
        self.credit.add_permits(count);
        true
    }
}

impl Drop for Entry {
    fn drop(&mut self) {
        self.task.abort();
    }
}

/// Copies one stream both ways between the relay's frames and the proxy, until both directions end.
async fn stream(
    id: u32,
    proxy: DuplexStream,
    mut chunks: mpsc::UnboundedReceiver<Vec<u8>>,
    unacknowledged: Arc<AtomicUsize>,
    credit: Arc<Semaphore>,
    outbound: mpsc::Sender<Vec<u8>>,
) {
    let (mut from_proxy, mut to_proxy) = tokio::io::split(proxy);
    let inward = async {
        let mut open = true;
        while let Some(chunk) = chunks.recv().await {
            // Once the proxy hangs up, later bytes are dropped but still acknowledged, so the relay never waits on them.
            open = open && to_proxy.write_all(&chunk).await.is_ok();
            unacknowledged.fetch_sub(chunk.len(), Ordering::SeqCst);
            let count = chunk.len() as u32;
            let _ = outbound.send(frame(ACK, id, &count.to_be_bytes())).await;
        }
        if open {
            let _ = to_proxy.shutdown().await;
        }
    };
    let outward = async {
        let mut buffer = vec![0; CHUNK];
        while let Ok(count @ 1..) = from_proxy.read(&mut buffer).await {
            let Ok(permits) = credit.acquire_many(count as u32).await else {
                return;
            };
            permits.forget();
            if outbound
                .send(frame(DATA, id, &buffer[..count]))
                .await
                .is_err()
            {
                return;
            }
        }
        let _ = outbound.send(frame(END, id, &[])).await;
    };
    tokio::join!(inward, outward);
}

async fn write_frames<W: AsyncWrite + Unpin>(mut frames: mpsc::Receiver<Vec<u8>>, mut to_relay: W) {
    while let Some(bytes) = frames.recv().await {
        if to_relay.write_all(&bytes).await.is_err() {
            return;
        }
    }
}

fn frame(kind: u8, id: u32, payload: &[u8]) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(9 + payload.len());
    bytes.push(kind);
    bytes.extend_from_slice(&id.to_be_bytes());
    bytes.extend_from_slice(&(payload.len() as u32).to_be_bytes());
    bytes.extend_from_slice(payload);
    bytes
}

/// Reads one frame; None at a clean end between frames.
async fn read_frame<R: AsyncRead + Unpin>(from: &mut R) -> io::Result<Option<(u8, u32, Vec<u8>)>> {
    let mut head = [0u8; 9];
    let first = from.read(&mut head).await?;
    if first == 0 {
        return Ok(None);
    }
    from.read_exact(&mut head[first..]).await?;
    let id = u32::from_be_bytes([head[1], head[2], head[3], head[4]]);
    let length = u32::from_be_bytes([head[5], head[6], head[7], head[8]]) as usize;
    if length > CHUNK {
        return Err(protocol("the relay sent a frame over the size limit"));
    }
    let mut payload = vec![0; length];
    from.read_exact(&mut payload).await?;
    Ok(Some((head[0], id, payload)))
}

fn protocol(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;
    use tokio::io::duplex;

    const LONG: Duration = Duration::from_secs(20);

    #[tokio::test]
    async fn a_frame_reads_back_as_written() {
        let (mut ours, mut theirs) = duplex(1 << 20);
        for (kind, id, payload) in [(DATA, 7, vec![1u8; CHUNK]), (END, u32::MAX, vec![])] {
            ours.write_all(&frame(kind, id, &payload))
                .await
                .expect("writes");
            let read = read_frame(&mut theirs).await.expect("reads");
            assert_eq!(read, Some((kind, id, payload)));
        }
        drop(ours);
        assert_eq!(read_frame(&mut theirs).await.expect("ends"), None);
        let (mut ours, mut theirs) = duplex(1 << 20);
        ours.write_all(&frame(DATA, 1, &[0; CHUNK + 1]))
            .await
            .expect("writes");
        assert!(read_frame(&mut theirs).await.is_err());
    }

    /// A relay that sends past the window loses the stream instead of growing the host's buffer.
    #[tokio::test]
    async fn a_relay_that_ignores_the_window_loses_the_stream() {
        let (mut relay, host) = duplex(1 << 20);
        let (from_relay, to_relay) = tokio::io::split(host);
        tokio::spawn(carry(from_relay, to_relay, stall));
        relay.write_all(&frame(OPEN, 3, &[])).await.expect("writes");
        for _ in 0..=WINDOW / CHUNK {
            relay
                .write_all(&frame(DATA, 3, &[0; CHUNK]))
                .await
                .expect("writes");
        }
        let answer = tokio::time::timeout(LONG, read_frame(&mut relay)).await;
        assert_eq!(
            answer.expect("answers").expect("reads"),
            Some((CLOSE, 3, vec![]))
        );
    }

    async fn stall(stream: DuplexStream) {
        let _open = stream;
        std::future::pending::<()>().await;
    }

    #[cfg(unix)]
    mod with_the_relay {
        use super::*;
        use crate::spawn::{self, Child};
        use tokio::net::TcpStream;

        async fn echo(stream: DuplexStream) {
            let (mut from, mut to) = tokio::io::split(stream);
            let _ = tokio::io::copy(&mut from, &mut to).await;
            let _ = to.shutdown().await;
        }

        /// Runs `relay.py` under the local python3 with the host end attached; returns its port.
        async fn relay<F, Fut>(open: F) -> (Child, u16, JoinHandle<io::Result<()>>)
        where
            F: Fn(DuplexStream) -> Fut + Send + 'static,
            Fut: Future<Output = ()> + Send + 'static,
        {
            let port = std::net::TcpListener::bind("127.0.0.1:0")
                .and_then(|listener| listener.local_addr())
                .expect("a free port")
                .port();
            let mut args = vec!["-c".to_string(), RELAY.to_string()];
            args.extend(relay_args(port));
            let mut child =
                spawn::spawn_hidden_with_input("python3", &args, |_| {}).expect("python3 runs");
            let mut from = child.stdout.take().expect("stdout");
            let to = child.stdin.take().expect("stdin");
            ready(&mut from).await.expect("the relay listens");
            (child, port, tokio::spawn(carry(from, to, open)))
        }

        /// Sends `bytes`, half-closes, and returns everything that comes back.
        async fn round_trip(port: u16, bytes: Vec<u8>) -> Vec<u8> {
            let stream = TcpStream::connect(("127.0.0.1", port))
                .await
                .expect("connects");
            let (mut from, mut to) = stream.into_split();
            let send = async {
                to.write_all(&bytes).await.expect("sends");
                to.shutdown().await.expect("half-closes");
            };
            let mut back = Vec::new();
            let receive = from.read_to_end(&mut back);
            let ((), received) = tokio::join!(send, receive);
            received.expect("receives");
            back
        }

        fn pattern(seed: usize, length: usize) -> Vec<u8> {
            (0..length).map(|at| (at * 31 + seed * 7) as u8).collect()
        }

        #[tokio::test]
        async fn many_streams_interleave_and_each_arrives_whole() {
            let (_child, port, _host) = relay(echo).await;
            let runs = (0..50).map(|seed| async move {
                let sent = pattern(seed, 100_000 + seed * 9_000);
                let back = round_trip(port, sent.clone()).await;
                assert!(back == sent, "stream {seed} came back changed");
            });
            tokio::time::timeout(LONG, join_all(runs))
                .await
                .expect("all finish");
        }

        /// One connection whose far end reads nothing and one that floods a reader that never reads: both hold at
        /// most a window or so, and a third connection still goes through.
        #[tokio::test]
        async fn a_stalled_stream_holds_little_and_blocks_no_other() {
            let flooded = Arc::new(AtomicUsize::new(0));
            let counter = flooded.clone();
            let (_child, port, _host) = relay(move |mut stream: DuplexStream| {
                let counter = counter.clone();
                async move {
                    let mut kind = [0u8];
                    if stream.read_exact(&mut kind).await.is_err() {
                        return;
                    }
                    match kind[0] {
                        b's' => stall(stream).await,
                        b'f' => {
                            while stream.write_all(&[0; CHUNK]).await.is_ok() {
                                counter.fetch_add(CHUNK, Ordering::SeqCst);
                            }
                        }
                        _ => {
                            let mut kind = kind.to_vec();
                            stream.read_to_end(&mut kind).await.expect("reads");
                            let _ = stream.write_all(&kind).await;
                        }
                    }
                }
            })
            .await;
            let mut stalled = TcpStream::connect(("127.0.0.1", port))
                .await
                .expect("connects");
            let pushed = Arc::new(AtomicUsize::new(0));
            let pushing = pushed.clone();
            let push = tokio::spawn(async move {
                stalled.write_all(b"s").await.expect("sends");
                while stalled.write_all(&[0; CHUNK]).await.is_ok() {
                    pushing.fetch_add(CHUNK, Ordering::SeqCst);
                }
            });
            let mut flood = TcpStream::connect(("127.0.0.1", port))
                .await
                .expect("connects");
            flood.write_all(b"f").await.expect("sends");
            tokio::time::sleep(Duration::from_secs(2)).await;
            let back = tokio::time::timeout(LONG, round_trip(port, b"e-through".to_vec())).await;
            assert_eq!(back.expect("the third stream finishes"), b"e-through");
            assert!(!push.is_finished(), "the stalled stream was closed");
            // Kernel socket buffers hold a few MB on top of the window.
            let limit = 16 << 20;
            assert!(
                pushed.load(Ordering::SeqCst) < limit,
                "the stalled sender kept going"
            );
            assert!(
                flooded.load(Ordering::SeqCst) < limit,
                "the flood kept going"
            );
            drop(flood);
        }

        #[tokio::test]
        async fn the_host_end_notices_when_the_relay_exits() {
            let (mut child, port, host) = relay(echo).await;
            let mut open = TcpStream::connect(("127.0.0.1", port))
                .await
                .expect("connects");
            open.write_all(b"hello").await.expect("sends");
            let mut five = [0u8; 5];
            open.read_exact(&mut five).await.expect("echoes");
            child.start_kill().expect("kills");
            let ended = tokio::time::timeout(LONG, host)
                .await
                .expect("the host end returns");
            ended.expect("joins").expect("a clean end");
            let mut rest = Vec::new();
            let closed = tokio::time::timeout(LONG, open.read_to_end(&mut rest)).await;
            assert!(
                closed
                    .expect("the connection ends")
                    .is_ok_and(|count| count == 0)
                    || rest.is_empty()
            );
        }

        async fn join_all<F: Future<Output = ()> + Send + 'static>(runs: impl Iterator<Item = F>) {
            let mut set = tokio::task::JoinSet::new();
            for run in runs {
                set.spawn(run);
            }
            while let Some(done) = set.join_next().await {
                done.expect("a run panicked");
            }
        }
    }
}
