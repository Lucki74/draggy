//! One connection to the relay. The relay pings every 25 seconds, so a line that says nothing for longer than a missed
//! ping or two is dead, whatever the system still believes about it.

use std::time::Duration;

use draggy_remote::wire::Frame;
use futures_util::{Sink, SinkExt, Stream, StreamExt};
use tokio::sync::mpsc::UnboundedReceiver;
use tokio::time::{Instant, sleep, sleep_until, timeout_at};
use tokio_tungstenite::tungstenite::{Error, Message};
use tokio_util::sync::CancellationToken;

/// How long the relay may say nothing: two pings missed, and some time for a slow one.
const QUIET: Duration = Duration::from_secs(70);
/// How long a stopped line may take for its last frames and the goodbye. A dead one would hold them for ever.
const GOODBYE: Duration = Duration::from_secs(5);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ended {
    /// `cancel` was called.
    Stopped,
    /// The relay or the network closed it.
    Closed,
    /// Nothing was heard for too long.
    Silent,
}

/// Moves frames both ways until the line ends. Frames queued for the line before are dropped, as their sessions are.
pub async fn carry<S>(
    socket: S,
    frames: &mut UnboundedReceiver<Frame>,
    cancel: &CancellationToken,
    received: impl FnMut(Frame),
) -> Ended
where
    S: Stream<Item = Result<Message, Error>> + Sink<Message, Error = Error>,
{
    let held_up = async {
        cancel.cancelled().await;
        sleep(GOODBYE).await;
    };
    tokio::select! {
        ended = carry_until_stopped(socket, frames, cancel, received) => ended,
        () = held_up => Ended::Stopped,
    }
}

/// `carry` without the limit for a stop: a dead line can hold up the goodbye, or a frame that was on its way.
async fn carry_until_stopped<S>(
    socket: S,
    frames: &mut UnboundedReceiver<Frame>,
    cancel: &CancellationToken,
    mut received: impl FnMut(Frame),
) -> Ended
where
    S: Stream<Item = Result<Message, Error>> + Sink<Message, Error = Error>,
{
    while frames.try_recv().is_ok() {}
    let (mut sink, mut stream) = socket.split();
    let mut silent_at = Instant::now() + QUIET;
    loop {
        tokio::select! {
            () = cancel.cancelled() => {
                // What is already queued, such as a revoke, still goes out.
                while let Ok(frame) = frames.try_recv() {
                    if sink.send(Message::Binary(frame.encode().into())).await.is_err() {
                        break;
                    }
                }
                let _ = sink.close().await;
                return Ended::Stopped;
            }
            () = sleep_until(silent_at) => return Ended::Silent,
            frame = frames.recv() => {
                let Some(frame) = frame else { return Ended::Stopped };
                let sending = sink.send(Message::Binary(frame.encode().into()));
                match timeout_at(silent_at, sending).await {
                    Ok(Ok(())) => {}
                    Ok(Err(_)) => return Ended::Closed,
                    Err(_) => return Ended::Silent,
                }
            }
            message = stream.next() => {
                let Some(Ok(message)) = message else { return Ended::Closed };
                silent_at = Instant::now() + QUIET;
                match message {
                    Message::Binary(bytes) => {
                        if let Some(frame) = Frame::decode(&bytes) {
                            received(frame);
                        }
                    }
                    Message::Close(_) => return Ended::Closed,
                    _ => {}
                }
            }
        }
    }
}

/// The pause before the next try, longer each time. Only a line that held for a while starts it over, so a relay that
/// takes a connection and closes it at once is not dialled every second.
pub struct Pause(Duration);

impl Pause {
    const FIRST: Duration = Duration::from_secs(1);
    const LONGEST: Duration = Duration::from_secs(60);
    const HELD: Duration = Duration::from_secs(30);

    pub fn new() -> Self {
        Self(Self::FIRST)
    }

    /// How long to wait after a line that held for `held`, which is zero when there was none.
    pub fn after(&mut self, held: Duration) -> Duration {
        if held >= Self::HELD {
            self.0 = Self::FIRST;
        }
        let pause = self.0;
        self.0 = (pause * 2).min(Self::LONGEST);
        pause
    }
}

#[cfg(test)]
mod tests {
    use draggy_remote::wire::Kind;
    use tokio::io::DuplexStream;
    use tokio::sync::mpsc::{UnboundedSender, unbounded_channel};
    use tokio_tungstenite::WebSocketStream;
    use tokio_tungstenite::tungstenite::protocol::Role;

    use super::*;

    const PING: Duration = Duration::from_secs(25);

    type Socket = WebSocketStream<DuplexStream>;

    /// The app's end of a line and the relay's. `room` is how many bytes the line holds before a write waits.
    async fn line(room: usize) -> (Socket, Socket) {
        let (app, relay) = tokio::io::duplex(room);
        let app = WebSocketStream::from_raw_socket(app, Role::Client, None).await;
        let relay = WebSocketStream::from_raw_socket(relay, Role::Server, None).await;
        (app, relay)
    }

    struct Carried {
        out: UnboundedSender<Frame>,
        cancel: CancellationToken,
        received: UnboundedReceiver<Frame>,
        ended: tokio::task::JoinHandle<(Ended, Duration)>,
    }

    /// Carries the app's end, and says how it ended and after how long.
    fn carried(app: Socket, queued: &[Frame]) -> Carried {
        let (out, mut frames) = unbounded_channel();
        for frame in queued {
            out.send(frame.clone()).expect("queued");
        }
        let (got, received) = unbounded_channel();
        let cancel = CancellationToken::new();
        let stop = cancel.clone();
        let ended = tokio::spawn(async move {
            let began = Instant::now();
            let ended = carry(app, &mut frames, &stop, |frame| {
                got.send(frame).expect("received");
            })
            .await;
            (ended, began.elapsed())
        });
        Carried {
            out,
            cancel,
            received,
            ended,
        }
    }

    fn data(text: &str) -> Frame {
        Frame {
            conn: 1,
            kind: Kind::Data,
            payload: text.as_bytes().to_vec(),
        }
    }

    async fn next_frame(relay: &mut Socket) -> Option<Frame> {
        while let Some(Ok(message)) = relay.next().await {
            if let Message::Binary(bytes) = message {
                return Frame::decode(&bytes);
            }
        }
        None
    }

    #[tokio::test(start_paused = true)]
    async fn a_line_that_goes_silent_is_given_up() {
        let (app, relay) = line(1024).await;
        let line = carried(app, &[]);

        let (ended, after) = line.ended.await.expect("ended");

        assert_eq!(ended, Ended::Silent);
        assert!(after >= Duration::from_secs(60) && after <= Duration::from_secs(75));
        drop(relay);
    }

    #[tokio::test(start_paused = true)]
    async fn the_pings_of_the_relay_keep_a_line_nobody_uses() {
        let (app, mut relay) = line(1024).await;
        let mut line = carried(app, &[]);
        for _ in 0..40 {
            tokio::time::sleep(PING).await;
            let ping = Message::Ping(Vec::new().into());
            relay.send(ping).await.expect("pinged");
        }
        assert!(!line.ended.is_finished());

        let frame = Message::Binary(data("still here").encode().into());
        relay.send(frame).await.expect("sent");
        assert_eq!(line.received.recv().await, Some(data("still here")));

        // The computer slept, or the network changed: nothing more comes, and no goodbye either.
        let asleep = Instant::now();
        assert_eq!(line.ended.await.expect("ended").0, Ended::Silent);
        assert!(asleep.elapsed() <= Duration::from_secs(75));
        drop(relay);
    }

    #[tokio::test(start_paused = true)]
    async fn a_frame_that_a_dead_line_does_not_take_holds_nothing_up() {
        let (app, relay) = line(64).await;
        let line = carried(app, &[]);
        tokio::task::yield_now().await;
        line.out.send(data(&"x".repeat(4096))).expect("queued");

        let (ended, after) = line.ended.await.expect("ended");

        assert_eq!(ended, Ended::Silent);
        assert!(after <= Duration::from_secs(75));
        drop(relay);
    }

    #[tokio::test(start_paused = true)]
    async fn what_is_queued_still_goes_out_when_it_is_stopped() {
        let (app, mut relay) = line(1024).await;
        let line = carried(app, &[]);
        tokio::task::yield_now().await;
        line.out.send(Frame::close(7)).expect("queued");
        line.cancel.cancel();

        assert_eq!(next_frame(&mut relay).await, Some(Frame::close(7)));
        assert_eq!(line.ended.await.expect("ended").0, Ended::Stopped);
    }

    #[tokio::test(start_paused = true)]
    async fn stopping_a_dead_line_does_not_wait_for_it() {
        let (app, relay) = line(64).await;
        let line = carried(app, &[]);
        tokio::task::yield_now().await;
        line.cancel.cancel();
        line.out.send(data(&"x".repeat(4096))).expect("queued");

        let (ended, after) = line.ended.await.expect("ended");

        assert_eq!(ended, Ended::Stopped);
        assert!(after <= GOODBYE + Duration::from_secs(1));
        drop(relay);
    }

    #[tokio::test(start_paused = true)]
    async fn a_frame_stuck_on_a_dead_line_does_not_hold_up_the_stop() {
        let (app, relay) = line(64).await;
        let line = carried(app, &[]);
        tokio::task::yield_now().await;
        line.out.send(data(&"x".repeat(4096))).expect("queued");
        tokio::time::sleep(Duration::from_secs(1)).await;
        line.cancel.cancel();

        let (ended, after) = line.ended.await.expect("ended");

        assert_eq!(ended, Ended::Stopped);
        assert!(after <= GOODBYE + Duration::from_secs(2));
        drop(relay);
    }

    #[tokio::test(start_paused = true)]
    async fn frames_of_the_line_before_are_not_sent_to_other_sessions_on_the_new_one() {
        let (app, mut relay) = line(1024).await;
        let line = carried(app, &[data("for a session that is gone")]);
        tokio::task::yield_now().await;
        line.out.send(data("new")).expect("queued");

        assert_eq!(next_frame(&mut relay).await, Some(data("new")));
        drop(relay);
        assert_eq!(line.ended.await.expect("ended").0, Ended::Closed);
    }

    #[test]
    fn a_relay_that_closes_each_line_at_once_is_dialled_less_and_less() {
        let seconds = |pause: Duration| pause.as_secs();
        let mut pause = Pause::new();
        let at_once: Vec<u64> = (0..8)
            .map(|_| seconds(pause.after(Duration::from_millis(200))))
            .collect();
        assert_eq!(at_once, [1, 2, 4, 8, 16, 32, 60, 60]);

        assert_eq!(seconds(pause.after(Duration::from_secs(600))), 1);
        assert_eq!(seconds(pause.after(Duration::ZERO)), 2);
    }
}
