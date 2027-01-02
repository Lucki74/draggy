//! Speaking: one thread that turns a turn's sentences into sound, one at a time, and keeps count of what was heard.

use std::collections::VecDeque;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use crate::SPEECH_RATE;
use crate::cutpoint::{TurnTracker, sentences};
use crate::engine::{EngineError, Synthesizer};
use crate::event::{EventSink, StoppedTurn, VoiceEvent};

/// Sound made this far ahead of what was heard waits, so a long reply does not overrun the renderer's 60 s buffer.
const MOST_AHEAD_S: f64 = 30.0;
/// How often a waiting reply looks at the clock again.
const PACE: Duration = Duration::from_millis(100);
/// A turn the app says was not interrupted may miss this much of its end and still count as heard whole.
const END_SLACK_S: f64 = 0.25;

struct Speaking {
    tracker: TurnTracker,
    /// The voice asked for this turn; without one it follows the active voice.
    voice: Option<String>,
    /// The next sentence to make.
    next: usize,
    /// No more text is coming.
    flushed: bool,
    /// `voice:tts-done` was sent.
    done: bool,
    cancelled: Arc<AtomicBool>,
}

/// The last turn that was stopped, kept so the renderer can still ask with its exact playback position.
struct Stopped {
    tracker: TurnTracker,
    heard_s: f64,
    interrupted: bool,
}

/// Counts the samples asked for. Only the newest is wanted, so asking for one ends the one before.
#[derive(Default)]
pub struct Previews(Arc<AtomicU64>);

impl Previews {
    /// Says whether the sample asked for now is still the newest.
    pub fn begin(&self) -> impl Fn() -> bool + Send + 'static {
        let mine = self.0.fetch_add(1, Ordering::SeqCst) + 1;
        let newest = Arc::clone(&self.0);
        move || newest.load(Ordering::SeqCst) == mine
    }
}

struct Preview {
    text: String,
    voice: String,
    is_wanted: Box<dyn Fn() -> bool + Send>,
    reply: Sender<Result<Vec<i16>, EngineError>>,
}

struct State {
    turn: Option<Speaking>,
    stopped: Option<Stopped>,
    previews: VecDeque<Preview>,
    active_voice: String,
}

struct Shared {
    state: Mutex<State>,
    news: Condvar,
    events: EventSink,
    stopping: AtomicBool,
}

struct Sentence {
    index: usize,
    text: String,
    voice: String,
    turn_id: String,
    cancelled: Arc<AtomicBool>,
}

enum Work {
    Preview(Preview),
    Sentence(Sentence),
}

pub struct Mouth {
    shared: Arc<Shared>,
    worker: Option<JoinHandle<()>>,
}

impl Mouth {
    pub fn start(
        synthesizer: Box<dyn Synthesizer>,
        active_voice: String,
        events: EventSink,
    ) -> std::io::Result<Self> {
        let shared = Arc::new(Shared {
            state: Mutex::new(State {
                turn: None,
                stopped: None,
                previews: VecDeque::new(),
                active_voice,
            }),
            news: Condvar::new(),
            events,
            stopping: AtomicBool::new(false),
        });
        let worker = std::thread::Builder::new()
            .name("voice-speaking".to_owned())
            .spawn({
                let shared = Arc::clone(&shared);
                move || {
                    let _closes = ClosesOnExit(&shared);
                    shared.work(synthesizer);
                }
            })?;
        Ok(Self {
            shared,
            worker: Some(worker),
        })
    }

    pub fn active_voice(&self) -> String {
        self.shared.lock().active_voice.clone()
    }

    /// Takes effect from the next sentence on.
    pub fn set_active_voice(&self, voice: String) {
        self.shared.lock().active_voice = voice;
    }

    /// Begins a turn. One still speaking is stopped without a word to the app, which asked for this one.
    pub fn begin(&self, turn_id: &str, voice: Option<String>, rate: f64) {
        let mut state = self.shared.lock();
        if let Some(before) = &state.turn {
            before.cancelled.store(true, Ordering::SeqCst);
        }
        state.stopped = None;
        state.turn = Some(Speaking {
            tracker: TurnTracker::new(turn_id, rate),
            voice,
            next: 0,
            flushed: false,
            done: false,
            cancelled: Arc::default(),
        });
    }

    /// Adds text to the turn. False when that turn is not speaking, for instance since the user interrupted it.
    pub fn push(&self, turn_id: &str, text: &str) -> bool {
        let mut state = self.shared.lock();
        let Some(turn) = state.turn_mut(turn_id).filter(|turn| !turn.flushed) else {
            return false;
        };
        turn.tracker.push(text);
        self.shared.news.notify_all();
        true
    }

    pub fn flush(&self, turn_id: &str) -> bool {
        let mut state = self.shared.lock();
        let Some(turn) = state.turn_mut(turn_id) else {
            return false;
        };
        turn.flushed = true;
        self.shared.news.notify_all();
        true
    }

    pub fn note_played(&self, turn_id: &str, played_s: f64) {
        if let Some(turn) = self.shared.lock().turn_mut(turn_id) {
            turn.tracker.note_played(played_s);
            self.shared.news.notify_all();
        }
    }

    /// Stops the turn and says what was heard of it. A turn that was already stopped is measured again.
    pub fn stop(
        &self,
        turn_id: &str,
        played_s: Option<f64>,
        interrupted: Option<bool>,
    ) -> StoppedTurn {
        let mut state = self.shared.lock();
        if state.turn_mut(turn_id).is_some() {
            state.stop_turn(false);
        }
        let Some(stopped) = state
            .stopped
            .as_mut()
            .filter(|stopped| stopped.tracker.turn_id() == turn_id)
        else {
            return StoppedTurn {
                turn_id: turn_id.to_owned(),
                ..StoppedTurn::default()
            };
        };
        if let Some(played_s) = played_s {
            stopped.tracker.note_stopped(played_s);
            stopped.heard_s = stopped.tracker.heard_s(Instant::now());
        }
        if let Some(interrupted) = interrupted {
            stopped.interrupted = interrupted;
        }
        stopped.report(interrupted == Some(false))
    }

    /// The user spoke over the assistant. None when nothing is speaking.
    pub fn interrupt(&self) -> Option<StoppedTurn> {
        let mut state = self.shared.lock();
        state.turn.as_ref()?;
        state.stop_turn(true);
        state.stopped.as_ref().map(|stopped| stopped.report(false))
    }

    /// Speaks `text` on its own, between sentences of any turn, for as long as `is_wanted`. No answer can come once
    /// the mouth is closed, and then the receiver says so.
    pub fn preview(
        &self,
        text: String,
        voice: String,
        is_wanted: Box<dyn Fn() -> bool + Send>,
    ) -> Receiver<Result<Vec<i16>, EngineError>> {
        let (reply, answer) = channel();
        let mut state = self.shared.lock();
        if !self.shared.stopping.load(Ordering::SeqCst) {
            state.previews.push_back(Preview {
                text,
                voice,
                is_wanted,
                reply,
            });
            self.shared.news.notify_all();
        }
        answer
    }
}

impl Drop for Mouth {
    fn drop(&mut self) {
        self.shared.close();
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

/// Closes the mouth when its thread ends, however it ends, or a preview would wait for a thread that is gone.
struct ClosesOnExit<'a>(&'a Shared);

impl Drop for ClosesOnExit<'_> {
    fn drop(&mut self) {
        self.0.close();
    }
}

impl Stopped {
    fn report(&self, to_the_end: bool) -> StoppedTurn {
        if to_the_end && self.heard_s >= self.tracker.made_s() - END_SLACK_S {
            return self.tracker.finished();
        }
        self.tracker.stopped(self.heard_s, self.interrupted)
    }
}

impl State {
    fn turn_mut(&mut self, turn_id: &str) -> Option<&mut Speaking> {
        self.turn
            .as_mut()
            .filter(|turn| turn.tracker.turn_id() == turn_id)
    }

    fn stop_turn(&mut self, interrupted: bool) {
        let Some(turn) = self.turn.take() else {
            return;
        };
        turn.cancelled.store(true, Ordering::SeqCst);
        self.stopped = Some(Stopped {
            heard_s: turn.tracker.heard_s(Instant::now()),
            tracker: turn.tracker,
            interrupted,
        });
    }
}

impl Speaking {
    /// The next sentence with something to say, or None when all of the text so far is spoken.
    fn next_sentence(&mut self, active_voice: &str) -> Option<Sentence> {
        while self.tracker.part(self.next).is_some_and(|part| part.whole) {
            self.next += 1;
        }
        let part = self.tracker.part(self.next)?;
        Some(Sentence {
            index: self.next,
            text: part.text.clone(),
            voice: self
                .voice
                .clone()
                .unwrap_or_else(|| active_voice.to_owned()),
            turn_id: self.tracker.turn_id().to_owned(),
            cancelled: Arc::clone(&self.cancelled),
        })
    }

    fn is_far_ahead(&self) -> bool {
        self.tracker.made_s() - self.tracker.heard_s(Instant::now()) > MOST_AHEAD_S
    }
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Ends all speech. Whoever waits for a preview is told, since its reply goes with it.
    fn close(&self) {
        let mut state = self.lock();
        self.stopping.store(true, Ordering::SeqCst);
        if let Some(turn) = state.turn.take() {
            turn.cancelled.store(true, Ordering::SeqCst);
        }
        state.previews.clear();
        self.news.notify_all();
    }

    fn work(&self, mut synthesizer: Box<dyn Synthesizer>) {
        while let Some(work) = self.next_work() {
            match work {
                Work::Preview(preview) => {
                    let keep_going =
                        || !self.stopping.load(Ordering::SeqCst) && (preview.is_wanted)();
                    let sound = without_panic(|| {
                        speak_whole(
                            synthesizer.as_mut(),
                            &preview.text,
                            &preview.voice,
                            &keep_going,
                        )
                    });
                    let _ = preview.reply.send(sound);
                }
                Work::Sentence(sentence) => self.speak(synthesizer.as_mut(), &sentence),
            }
        }
    }

    /// Waits, without using the processor, until there is something to do. None when the session closes.
    fn next_work(&self) -> Option<Work> {
        let mut state = self.lock();
        loop {
            if self.stopping.load(Ordering::SeqCst) {
                return None;
            }
            if let Some(preview) = state.previews.pop_front() {
                return Some(Work::Preview(preview));
            }
            let State {
                turn, active_voice, ..
            } = &mut *state;
            let mut paced = false;
            if let Some(turn) = turn.as_mut().filter(|turn| !turn.done) {
                match turn.next_sentence(active_voice) {
                    Some(_) if turn.is_far_ahead() => paced = true,
                    Some(sentence) => return Some(Work::Sentence(sentence)),
                    None if turn.flushed => self.finish(turn, None),
                    None => {}
                }
            }
            state = if paced {
                self.news
                    .wait_timeout(state, PACE)
                    .unwrap_or_else(PoisonError::into_inner)
                    .0
            } else {
                self.news
                    .wait(state)
                    .unwrap_or_else(PoisonError::into_inner)
            };
        }
    }

    /// Makes one sentence. Frames go out under the lock, so none can follow the answer to a stop.
    fn speak(&self, synthesizer: &mut dyn Synthesizer, sentence: &Sentence) {
        let mut on_audio = |sound: &[f32]| {
            let mut state = self.lock();
            if sentence.cancelled.load(Ordering::SeqCst) {
                return false;
            }
            let duration_s = seconds(sound.len());
            if let Some(turn) = &mut state.turn {
                turn.tracker
                    .note_sound(sentence.index, duration_s, Instant::now());
            }
            (self.events)(VoiceEvent::TtsFrames {
                turn_id: sentence.turn_id.clone(),
                pcm: to_pcm16(sound),
                sample_rate: SPEECH_RATE,
                sentence_index: sentence.index,
                duration_s,
            });
            true
        };
        let result = without_panic(|| {
            synthesizer.synthesize(&sentence.text, &sentence.voice, &mut on_audio)
        });
        let mut state = self.lock();
        if sentence.cancelled.load(Ordering::SeqCst) {
            return;
        }
        if let Some(turn) = &mut state.turn {
            match result {
                Ok(()) => turn.tracker.note_whole(sentence.index),
                Err(error) => self.finish(turn, Some(error)),
            }
        }
    }

    /// No more sound comes for this turn. After a failure its later text is not taken either.
    fn finish(&self, turn: &mut Speaking, error: Option<EngineError>) {
        turn.done = true;
        turn.flushed = true;
        let (error, error_kind) = error.map(|error| (error.message, error.kind)).unzip();
        (self.events)(VoiceEvent::TtsDone {
            turn_id: turn.tracker.turn_id().to_owned(),
            error,
            total_duration_s: turn.tracker.made_s(),
            error_kind,
        });
    }
}

/// A panic in the engine ends what it was saying, not the thread. Everything asked for later would wait for ever.
fn without_panic<T>(speak: impl FnOnce() -> Result<T, EngineError>) -> Result<T, EngineError> {
    catch_unwind(AssertUnwindSafe(speak))
        .unwrap_or_else(|_| Err(EngineError::new("panic", "The voice stopped working.")))
}

/// All of `text` as one piece of sound. Stops early once `keep_going` says no.
pub fn speak_whole(
    synthesizer: &mut dyn Synthesizer,
    text: &str,
    voice: &str,
    keep_going: &dyn Fn() -> bool,
) -> Result<Vec<i16>, EngineError> {
    let mut sound = Vec::new();
    for sentence in sentences(text) {
        if !keep_going() {
            break;
        }
        synthesizer.synthesize(&sentence, voice, &mut |made| {
            sound.extend(to_pcm16(made));
            keep_going()
        })?;
    }
    if !keep_going() {
        return Err(EngineError::new("closed", "voice was closed"));
    }
    Ok(sound)
}

fn seconds(samples: usize) -> f64 {
    samples as f64 / f64::from(SPEECH_RATE)
}

fn to_pcm16(sound: &[f32]) -> Vec<i16> {
    sound
        .iter()
        .map(|sample| (sample.clamp(-1.0, 1.0) * f32::from(i16::MAX)).round() as i16)
        .collect()
}
