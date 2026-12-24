//! Hearing: voice detection where the frames come in, and one thread for the two heavy models. End of turn and speech
//! to text use most cores each, so that thread runs them one after the other, never together.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread::JoinHandle;
use std::time::Instant;

use crate::engine::{RUNAWAY, Transcriber, TurnDetector, VoiceDetector};
use crate::event::{EventSink, HearingState, Stage, VoiceEvent};
use crate::guard::{accepted, clip_seconds, is_runaway};
use crate::hearing::{Action, FRAME, Hearing, Phase, Rules, Situation, Spoken};

/// `epoch` counts resets: work from before one is thrown away.
enum Job {
    AskTurn {
        epoch: u64,
        key: u64,
        audio: Vec<f32>,
    },
    Transcribe {
        epoch: u64,
        clip: Clip,
    },
    Stop,
}

struct Clip {
    /// Empty when only earlier parts are left to pass on.
    audio: Vec<f32>,
    ended: bool,
    /// The talk key is still down, so this text waits for the rest.
    is_part: bool,
    turn_ms: u64,
    spoken: Spoken,
    closed_at: Instant,
}

/// What the parts of a long hold came to so far. Only the worker has it.
#[derive(Default)]
struct Carried {
    epoch: u64,
    text: String,
    duration_s: f64,
    has_parts: bool,
    /// Words were said in one of them and not understood, so the rest would be half of what was meant.
    is_broken: bool,
}

struct State {
    hearing: Hearing,
    detector: Box<dyn VoiceDetector>,
    /// Samples that do not fill a frame yet.
    pending: Vec<f32>,
    probability: f32,
    /// A failing detector fails on every frame, so only its first failure is told.
    detector_failed: bool,
    epoch: u64,
    /// How long the end-of-turn model took on the open turn, for its utterance.
    turn_ms: u64,
    transcribing: usize,
    /// Parts of a held turn went out, so its release must send the end even when nothing more was said.
    has_parts: bool,
    shown: HearingState,
}

struct Shared {
    state: Mutex<State>,
    jobs: Sender<Job>,
    events: EventSink,
    stopping: AtomicBool,
}

/// What one batch of microphone sound came to.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Heard {
    pub probability: f32,
    pub speaking: bool,
    /// The user has spoken over the assistant for long enough.
    pub barge_in: bool,
}

pub struct Ears {
    shared: Arc<Shared>,
    stop_transcriber: Arc<dyn Fn() + Send + Sync>,
    worker: Option<JoinHandle<()>>,
}

impl Ears {
    pub fn start(
        detector: Box<dyn VoiceDetector>,
        turn: Box<dyn TurnDetector>,
        transcriber: Box<dyn Transcriber>,
        events: EventSink,
    ) -> std::io::Result<Self> {
        let (jobs, inbox) = channel();
        let shared = Arc::new(Shared {
            state: Mutex::new(State {
                hearing: Hearing::new(Rules::default()),
                detector,
                pending: Vec::with_capacity(FRAME),
                probability: 0.0,
                detector_failed: false,
                epoch: 0,
                turn_ms: 0,
                transcribing: 0,
                has_parts: false,
                shown: HearingState::Listening,
            }),
            jobs,
            events,
            stopping: AtomicBool::new(false),
        });
        let stop_transcriber = transcriber.stopper();
        let worker = std::thread::Builder::new()
            .name("voice-hearing".to_owned())
            .spawn({
                let shared = Arc::clone(&shared);
                move || shared.work(&inbox, turn, transcriber)
            })?;
        Ok(Self {
            shared,
            stop_transcriber,
            worker: Some(worker),
        })
    }

    pub fn feed(&self, pcm: &[f32], situation: Situation) -> Heard {
        let shared = &self.shared;
        let mut state = shared.lock();
        let mut barge_in = false;
        let mut loudest: Option<f32> = None;
        for sample in pcm {
            state
                .pending
                .push(if sample.is_finite() { *sample } else { 0.0 });
            if state.pending.len() < FRAME {
                continue;
            }
            let mut frame = [0.0; FRAME];
            frame.copy_from_slice(&state.pending);
            state.pending.clear();
            let probability = match state.detector.probability(&frame) {
                Ok(probability) => probability,
                Err(error) => {
                    if !std::mem::replace(&mut state.detector_failed, true) {
                        (shared.events)(VoiceEvent::EngineFailed {
                            stage: Stage::VoiceDetection,
                            kind: error.kind,
                        });
                    }
                    0.0
                }
            };
            let (action, barged) = state.hearing.feed(&frame, probability, situation);
            barge_in |= barged;
            loudest = Some(loudest.map_or(probability, |before| before.max(probability)));
            shared.take_on(&mut state, action);
        }
        if let Some(probability) = loudest {
            state.probability = probability;
        }
        shared.show(&mut state);
        Heard {
            probability: state.probability,
            speaking: state.hearing.speaking(),
            barge_in,
        }
    }

    /// Whether something said is still on its way to being an utterance.
    pub fn commit(&self) -> bool {
        let mut state = self.shared.lock();
        let mut action = state.hearing.commit();
        if action.is_none() && state.has_parts {
            action = Some(Action::Transcribe {
                audio: Vec::new(),
                ended: true,
            });
        }
        self.shared.take_on(&mut state, action);
        self.shared.show(&mut state);
        state.transcribing > 0
    }

    pub fn reset(&self) {
        let mut state = self.shared.lock();
        state.epoch += 1;
        state.hearing.reset();
        state.detector.reset();
        state.pending.clear();
        state.probability = 0.0;
        state.detector_failed = false;
        state.turn_ms = 0;
        state.transcribing = 0;
        state.has_parts = false;
        self.shared.show(&mut state);
    }
}

impl Drop for Ears {
    fn drop(&mut self) {
        self.shared.stopping.store(true, Ordering::SeqCst);
        (self.stop_transcriber)();
        let _ = self.shared.jobs.send(Job::Stop);
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Queues what the hearing asked for.
    fn take_on(&self, state: &mut State, action: Option<Action>) {
        let epoch = state.epoch;
        let (spoken, closed_at) = (state.hearing.last_spoken(), Instant::now());
        let job = match action {
            None => return,
            Some(Action::AskTurn { key, audio }) => Job::AskTurn { epoch, key, audio },
            Some(Action::Transcribe { audio, ended }) => {
                state.transcribing += 1;
                state.has_parts = false;
                let turn_ms = std::mem::take(&mut state.turn_ms);
                Job::Transcribe {
                    epoch,
                    clip: Clip {
                        audio,
                        ended,
                        is_part: false,
                        turn_ms,
                        spoken,
                        closed_at,
                    },
                }
            }
            Some(Action::TranscribePart { audio }) => {
                state.transcribing += 1;
                state.has_parts = true;
                Job::Transcribe {
                    epoch,
                    clip: Clip {
                        audio,
                        ended: false,
                        is_part: true,
                        turn_ms: 0,
                        spoken,
                        closed_at,
                    },
                }
            }
        };
        let _ = self.jobs.send(job);
    }

    /// Tells the app what the hearing is doing, when that changed. Speech wins over work on what came before it.
    fn show(&self, state: &mut State) {
        let now = match state.hearing.phase() {
            Phase::Speech => HearingState::Speech,
            Phase::CheckingTurn => HearingState::CheckingTurn,
            Phase::Quiet if state.transcribing > 0 => HearingState::Transcribing,
            Phase::Quiet => HearingState::Listening,
        };
        if now != state.shown {
            state.shown = now;
            (self.events)(VoiceEvent::HearingState { state: now });
        }
    }

    fn work(
        &self,
        inbox: &Receiver<Job>,
        mut turn: Box<dyn TurnDetector>,
        mut transcriber: Box<dyn Transcriber>,
    ) {
        let mut carried = Carried::default();
        while let Ok(job) = inbox.recv() {
            if self.stopping.load(Ordering::SeqCst) {
                return;
            }
            match job {
                Job::Stop => return,
                Job::AskTurn { epoch, key, audio } => {
                    self.ask_turn(turn.as_mut(), epoch, key, &audio);
                }
                Job::Transcribe { epoch, clip } => {
                    self.transcribe(transcriber.as_mut(), epoch, &clip, &mut carried);
                }
            }
        }
    }

    fn ask_turn(&self, turn: &mut dyn TurnDetector, epoch: u64, key: u64, audio: &[f32]) {
        let wanted = |state: &State| state.epoch == epoch && state.hearing.is_asking(key);
        if !wanted(&self.lock()) {
            return;
        }
        let begun = Instant::now();
        // Without an answer the turn still ends at the silence cap.
        let ended = turn.ended(audio).unwrap_or_else(|error| {
            (self.events)(VoiceEvent::EngineFailed {
                stage: Stage::EndOfTurn,
                kind: error.kind,
            });
            false
        });
        let mut state = self.lock();
        if !wanted(&state) {
            return;
        }
        state.turn_ms = elapsed_ms(begun);
        let action = state.hearing.answer(key, ended);
        self.take_on(&mut state, action);
        self.show(&mut state);
    }

    fn transcribe(
        &self,
        transcriber: &mut dyn Transcriber,
        epoch: u64,
        clip: &Clip,
        carried: &mut Carried,
    ) {
        if self.lock().epoch != epoch {
            return;
        }
        if carried.epoch != epoch {
            *carried = Carried {
                epoch,
                ..Carried::default()
            };
        }
        let begun = Instant::now();
        let clip_s = clip_seconds(clip.audio.len());
        let text = if clip.audio.is_empty() {
            String::new()
        } else {
            self.words(transcriber, &clip.audio, clip_s)
                .unwrap_or_else(|| {
                    carried.is_broken = true;
                    String::new()
                })
        };
        carried.has_parts |= clip.is_part;
        if !carried.text.is_empty() && !text.is_empty() {
            carried.text.push(' ');
        }
        carried.text.push_str(&text);
        carried.duration_s += clip_s;
        let mut state = self.lock();
        if state.epoch != epoch || self.stopping.load(Ordering::SeqCst) {
            return;
        }
        state.transcribing -= 1;
        if !clip.is_part {
            let whole = std::mem::take(carried);
            if whole.has_parts && whole.is_broken {
                self.fail("incomplete".to_owned());
            } else if !whole.text.is_empty() {
                let since_ms = elapsed_ms(clip.closed_at);
                (self.events)(VoiceEvent::Utterance {
                    text: whole.text,
                    duration_s: whole.duration_s,
                    transcribe_ms: elapsed_ms(begun),
                    turn_ms: clip.turn_ms,
                    began_ms_ago: clip.spoken.began_ms_ago + since_ms,
                    ended_ms_ago: clip.spoken.ended_ms_ago + since_ms,
                    ended: clip.ended,
                });
            }
        }
        self.show(&mut state);
    }
}

impl Shared {
    /// What was said in one clip, or None when it could not be made out.
    fn words(
        &self,
        transcriber: &mut dyn Transcriber,
        audio: &[f32],
        clip_s: f64,
    ) -> Option<String> {
        match transcriber.transcribe(audio) {
            Ok(text) if is_runaway(&text, clip_s) => None,
            Ok(text) => Some(accepted(&text, clip_s)),
            Err(error) => {
                // Noise does this too, and nobody wants to be told about noise.
                if error.kind != RUNAWAY {
                    self.fail(error.kind);
                }
                None
            }
        }
    }

    fn fail(&self, kind: String) {
        (self.events)(VoiceEvent::EngineFailed {
            stage: Stage::SpeechToText,
            kind,
        });
    }
}

fn elapsed_ms(since: Instant) -> u64 {
    u64::try_from(since.elapsed().as_millis()).unwrap_or(u64::MAX)
}
