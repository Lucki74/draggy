//! The whole pipeline on its real threads, with fake engines: a sample's level is its voice probability.

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use draggy_voice::engine::{
    EngineError, Engines, Synthesizer, Transcriber, TurnDetector, VoiceDetector,
};
use draggy_voice::event::{HearingState, Stage, VoiceEvent};
use draggy_voice::hearing::{FRAME, Situation};
use draggy_voice::mouth::Previews;
use draggy_voice::session::VoiceSession;

const WAIT: Duration = Duration::from_secs(5);
/// The end of this turn kills the speaking thread.
const FATAL: &str = "fatal";
/// Long enough for a wrong event to turn up.
const QUIET: Duration = Duration::from_millis(80);
const ALONE: Situation = Situation {
    assistant_speaking: false,
    barge_in_enabled: true,
    push_to_talk: false,
};
const OVER_ASSISTANT: Situation = Situation {
    assistant_speaking: true,
    ..ALONE
};

struct LevelDetector;

impl VoiceDetector for LevelDetector {
    fn probability(&mut self, frame: &[f32]) -> Result<f32, EngineError> {
        Ok(frame[0])
    }

    fn reset(&mut self) {}
}

/// Shared by both heavy models: only one may ever be at work.
#[derive(Clone, Default)]
struct Busy(Arc<AtomicUsize>);

impl Busy {
    fn alone<T>(&self, work: impl FnOnce() -> T) -> T {
        assert_eq!(
            self.0.fetch_add(1, Ordering::SeqCst),
            0,
            "both models ran at once"
        );
        std::thread::sleep(Duration::from_millis(5));
        let result = work();
        self.0.fetch_sub(1, Ordering::SeqCst);
        result
    }
}

struct FakeTurn {
    busy: Busy,
    ended: Arc<AtomicBool>,
}

impl TurnDetector for FakeTurn {
    fn ended(&mut self, _audio: &[f32]) -> Result<bool, EngineError> {
        self.busy.alone(|| Ok(self.ended.load(Ordering::SeqCst)))
    }
}

type Transcript = Result<&'static str, EngineError>;

struct FakeTranscriber {
    busy: Busy,
    transcript: Arc<Mutex<Transcript>>,
    clips: Arc<Mutex<Vec<usize>>>,
    stopped: Arc<AtomicBool>,
}

impl Transcriber for FakeTranscriber {
    fn transcribe(&mut self, audio: &[f32]) -> Result<String, EngineError> {
        self.busy.alone(|| {
            // Read before the clip shows: a test that sees the clip may set the next transcript at once.
            let transcript = self.transcript.lock().unwrap().clone();
            self.clips.lock().unwrap().push(audio.len());
            transcript.map(str::to_owned)
        })
    }

    fn stopper(&self) -> Arc<dyn Fn() + Send + Sync> {
        let stopped = Arc::clone(&self.stopped);
        Arc::new(move || stopped.store(true, Ordering::SeqCst))
    }
}

/// Makes half a second of sound a word. With a gate, each word waits to be let through.
struct FakeSynthesizer {
    gate: Option<Receiver<()>>,
    said: Arc<Mutex<Vec<(String, String)>>>,
}

impl Synthesizer for FakeSynthesizer {
    fn synthesize(
        &mut self,
        text: &str,
        voice: &str,
        on_audio: &mut dyn FnMut(&[f32]) -> bool,
    ) -> Result<(), EngineError> {
        self.said
            .lock()
            .unwrap()
            .push((text.to_owned(), voice.to_owned()));
        for word in text.split_whitespace() {
            if let Some(gate) = &self.gate {
                let _ = gate.recv_timeout(WAIT);
            }
            assert_ne!(word, "crash", "the engine crashes");
            if word == "broken" {
                return Err(EngineError::new("synthesis", "no sound"));
            }
            if !on_audio(&[0.5; 12_000]) {
                return Ok(());
            }
        }
        Ok(())
    }
}

struct Rig {
    session: VoiceSession,
    events: Receiver<VoiceEvent>,
    ended: Arc<AtomicBool>,
    transcript: Arc<Mutex<Transcript>>,
    clips: Arc<Mutex<Vec<usize>>>,
    said: Arc<Mutex<Vec<(String, String)>>>,
    stopped: Arc<AtomicBool>,
}

fn rig(gate: Option<Receiver<()>>) -> Rig {
    let busy = Busy::default();
    let ended = Arc::new(AtomicBool::new(true));
    let transcript = Arc::new(Mutex::new(Ok("Hello there.")));
    let clips = Arc::<Mutex<Vec<usize>>>::default();
    let said = Arc::<Mutex<Vec<(String, String)>>>::default();
    let stopped = Arc::<AtomicBool>::default();
    let engines = Engines {
        voice: Box::new(LevelDetector),
        turn: Box::new(FakeTurn {
            busy: busy.clone(),
            ended: Arc::clone(&ended),
        }),
        transcriber: Box::new(FakeTranscriber {
            busy,
            transcript: Arc::clone(&transcript),
            clips: Arc::clone(&clips),
            stopped: Arc::clone(&stopped),
        }),
        synthesizer: Box::new(FakeSynthesizer {
            gate,
            said: Arc::clone(&said),
        }),
    };
    let (sender, events) = channel();
    let voices = vec!["Easton".to_owned(), "Miles".to_owned()];
    let sink = Arc::new(move |event| {
        let is_fatal = matches!(&event, VoiceEvent::TtsDone { turn_id, .. } if turn_id == FATAL);
        let _ = sender.send(event);
        assert!(!is_fatal, "the speaking thread dies");
    });
    let session = VoiceSession::start(engines, voices, "Miles", sink).expect("session");
    Rig {
        session,
        events,
        ended,
        transcript,
        clips,
        said,
        stopped,
    }
}

impl Rig {
    fn hear(&self, frames: usize, level: f32, situation: Situation) {
        for _ in 0..frames {
            self.session.feed(&[level; FRAME], situation);
        }
    }

    /// The next event that `pick` wants; others are passed over.
    fn next<T>(&self, pick: impl Fn(VoiceEvent) -> Option<T>) -> T {
        loop {
            let event = self
                .events
                .recv_timeout(WAIT)
                .expect("the event never came");
            if let Some(found) = pick(event) {
                return found;
            }
        }
    }

    fn state(&self) -> HearingState {
        self.next(|event| match event {
            VoiceEvent::HearingState { state } => Some(state),
            _ => None,
        })
    }

    fn utterance(&self) -> (String, bool) {
        self.next(|event| match event {
            VoiceEvent::Utterance { text, ended, .. } => Some((text, ended)),
            _ => None,
        })
    }

    /// How long ago the voice began and stopped, when its words came.
    fn spoken_ms_ago(&self) -> (u64, u64) {
        self.next(|event| match event {
            VoiceEvent::Utterance {
                began_ms_ago,
                ended_ms_ago,
                ..
            } => Some((began_ms_ago, ended_ms_ago)),
            _ => None,
        })
    }

    fn done(&self) -> (Option<String>, f64) {
        self.next(|event| match event {
            VoiceEvent::TtsDone {
                error,
                total_duration_s,
                ..
            } => Some((error, total_duration_s)),
            _ => None,
        })
    }

    fn frames_of(&self, wanted: usize) -> usize {
        self.next(|event| match event {
            VoiceEvent::TtsFrames { sentence_index, .. } => (sentence_index == wanted).then_some(1),
            _ => None,
        })
    }
}

#[test]
fn a_finished_sentence_becomes_an_utterance_and_the_states_follow_it() {
    let rig = rig(None);
    rig.hear(10, 0.9, ALONE);
    assert_eq!(rig.state(), HearingState::Speech);
    rig.hear(9, 0.0, ALONE);
    assert_eq!(rig.state(), HearingState::CheckingTurn);
    assert_eq!(rig.state(), HearingState::Transcribing);
    assert_eq!(rig.utterance(), ("Hello there.".to_owned(), true));
    assert_eq!(rig.state(), HearingState::Listening);
    assert_eq!(*rig.clips.lock().unwrap(), [10 * FRAME + 3_200]);
}

#[test]
fn a_thinking_pause_keeps_one_utterance_and_the_cap_ends_it() {
    let rig = rig(None);
    rig.ended.store(false, Ordering::SeqCst);
    rig.hear(10, 0.9, ALONE);
    rig.hear(9, 0.0, ALONE);
    assert_eq!(rig.state(), HearingState::Speech);
    assert_eq!(rig.state(), HearingState::CheckingTurn);
    assert_eq!(rig.state(), HearingState::Speech);
    rig.hear(10, 0.9, ALONE);
    rig.hear(50, 0.0, ALONE);
    assert_eq!(rig.utterance(), ("Hello there.".to_owned(), false));
    assert_eq!(rig.clips.lock().unwrap().len(), 1);
}

#[test]
fn sound_may_come_in_any_size_and_broken_samples_are_silence() {
    let rig = rig(None);
    let sound = [vec![0.9; 10 * FRAME], vec![f32::NAN; 9 * FRAME]].concat();
    for piece in sound.chunks(333) {
        rig.session.feed(piece, ALONE);
    }
    assert_eq!(rig.utterance().0, "Hello there.");
}

#[test]
fn silence_never_reaches_speech_to_text() {
    let rig = rig(None);
    rig.hear(200, 0.1, ALONE);
    rig.hear(3, 0.9, ALONE);
    rig.hear(60, 0.0, ALONE);
    rig.session.commit();
    assert!(rig.events.recv_timeout(QUIET).is_err());
    assert!(rig.clips.lock().unwrap().is_empty());
}

#[test]
fn a_failed_or_impossible_transcript_is_dropped_and_not_tried_again() {
    let rig = rig(None);
    let long: &'static str = Box::leak("word ".repeat(60).into_boxed_str());
    for transcript in [Err(EngineError::new("Backend", "secret words")), Ok(long)] {
        let fails = transcript.is_err();
        *rig.transcript.lock().unwrap() = transcript;
        rig.hear(10, 0.9, ALONE);
        rig.session.commit();
        if fails {
            let failure = rig.next(|event| match event {
                VoiceEvent::EngineFailed { stage, kind } => Some((stage, kind)),
                _ => None,
            });
            assert_eq!(failure, (Stage::SpeechToText, "Backend".to_owned()));
        }
        rig.next(|event| match event {
            VoiceEvent::Utterance { .. } => panic!("it was passed on"),
            VoiceEvent::HearingState {
                state: HearingState::Listening,
            } => Some(()),
            _ => None,
        });
    }
    assert_eq!(rig.clips.lock().unwrap().len(), 2);
}

#[test]
fn an_utterance_says_when_its_voice_began_and_stopped() {
    let rig = rig(None);
    rig.hear(10, 0.0, ALONE);
    rig.hear(20, 0.9, ALONE);
    rig.hear(9, 0.0, ALONE);
    let (began, ended) = rig.spoken_ms_ago();
    // Nine frames of silence end the turn, and what the worker took comes on top.
    assert!((288..1_288).contains(&ended), "{ended}");
    assert_eq!(began - ended, 20 * 32 + 150);
}

#[test]
fn a_talk_key_held_for_longer_than_a_clip_gives_one_utterance_on_release() {
    let held = Situation {
        push_to_talk: true,
        ..ALONE
    };
    let rig = rig(None);
    rig.hear(938, 0.9, held);
    rig.hear(20, 0.0, held);
    assert!(
        rig.events
            .recv_timeout(QUIET)
            .is_ok_and(|event| !matches!(event, VoiceEvent::Utterance { .. }))
    );
    // Nothing was said since the part, and its text must still arrive.
    rig.session.commit();
    assert_eq!(rig.utterance(), ("Hello there.".to_owned(), true));

    rig.hear(1_000, 0.9, held);
    rig.session.commit();
    assert_eq!(
        rig.utterance(),
        ("Hello there. Hello there.".to_owned(), true)
    );
    assert_eq!(rig.clips.lock().unwrap().len(), 3);

    // A reset in the middle of a hold forgets its parts.
    rig.hear(938, 0.9, held);
    rig.session.reset_hearing();
    rig.session.commit();
    rig.hear(10, 0.9, held);
    rig.session.commit();
    assert_eq!(rig.utterance().0, "Hello there.");
}

#[test]
fn half_of_a_long_hold_is_not_passed_on_as_the_whole() {
    let held = Situation {
        push_to_talk: true,
        ..ALONE
    };
    let long: &'static str = Box::leak("word ".repeat(400).into_boxed_str());
    for lost in [Err(EngineError::new("timeout", "too long")), Ok(long)] {
        let rig = rig(None);
        *rig.transcript.lock().unwrap() = lost;
        rig.hear(938, 0.9, held);
        while rig.clips.lock().unwrap().is_empty() {
            std::thread::sleep(Duration::from_millis(5));
        }
        *rig.transcript.lock().unwrap() = Ok("and that is all.");
        rig.hear(20, 0.9, held);
        assert!(rig.session.commit());
        rig.next(|event| match event {
            VoiceEvent::Utterance { text, .. } => panic!("half was passed on: {text}"),
            VoiceEvent::EngineFailed { kind, .. } => (kind == "incomplete").then_some(()),
            _ => None,
        });
        // The next turn starts clean.
        rig.hear(20, 0.9, held);
        rig.session.commit();
        assert_eq!(rig.utterance().0, "and that is all.");
    }
}

#[test]
fn letting_go_after_silence_says_nothing_is_on_its_way() {
    let rig = rig(None);
    rig.hear(20, 0.0, ALONE);
    assert!(!rig.session.commit());
}

#[test]
fn a_reset_throws_away_work_that_is_under_way() {
    let rig = rig(None);
    rig.hear(10, 0.9, ALONE);
    rig.session.commit();
    rig.session.reset_hearing();
    assert_eq!(rig.state(), HearingState::Speech);
    assert_eq!(rig.state(), HearingState::Transcribing);
    assert_eq!(rig.state(), HearingState::Listening);
    assert!(
        rig.events.recv_timeout(QUIET).is_err(),
        "an old utterance came through"
    );
    rig.hear(10, 0.9, ALONE);
    rig.session.commit();
    assert_eq!(rig.utterance().0, "Hello there.");
}

#[test]
fn a_reply_is_spoken_sentence_by_sentence_and_ends_once_flushed() {
    let rig = rig(None);
    rig.session.speak_start("t1", None, 1.0).unwrap();
    assert!(rig.session.speak_push("t1", "One two. Three."));
    rig.frames_of(1);
    assert!(rig.session.speak_push("t1", "Four."));
    rig.frames_of(2);
    assert!(rig.events.recv_timeout(QUIET).is_err(), "it ended early");
    assert!(rig.session.speak_flush("t1"));
    assert_eq!(rig.done(), (None, 2.0));
    assert!(!rig.session.speak_push("t1", "Too late."));
    assert!(!rig.session.speak_push("t2", "Another turn."));
    let texts: Vec<String> = rig
        .said
        .lock()
        .unwrap()
        .iter()
        .map(|(text, _)| text.clone())
        .collect();
    assert_eq!(texts, ["One two.", "Three.", "Four."]);
}

#[test]
fn speaking_over_the_assistant_stops_it_and_says_what_was_heard() {
    let rig = rig(None);
    rig.session.speak_start("t1", None, 1.0).unwrap();
    rig.session
        .speak_push("t1", "One two. Three four five six.");
    rig.session.speak_flush("t1");
    assert_eq!(rig.done().1, 3.0);
    // The sound is all made, and playing: the turn can still be interrupted.
    rig.session.note_played("t1", 2.1);
    rig.hear(9, 0.9, OVER_ASSISTANT);
    let heard = rig.session.feed(&[0.9; FRAME], OVER_ASSISTANT);
    assert!(heard.barge_in);
    let stopped = rig.next(|event| match event {
        VoiceEvent::BargeIn(stopped) => Some(stopped),
        _ => None,
    });
    assert_eq!(stopped.turn_id, "t1");
    assert!(stopped.interrupted);
    assert_eq!(stopped.interrupted_at_s, 2.1);
    assert_eq!(stopped.spoken, "One two. Three four");
    assert_eq!(stopped.unspoken, "five six.");
    assert_eq!(stopped.words_heard, 4);
    assert!(
        !rig.session.speak_push("t1", "More of the old reply."),
        "it kept talking"
    );
    // The renderer may ask again with the exact place its buffer stopped.
    let exact = rig.session.speak_stop("t1", Some(1.6), None);
    assert!(exact.interrupted);
    assert_eq!(exact.spoken, "One two. Three");
}

#[test]
fn stopping_cuts_the_sentence_being_made_and_no_sound_follows() {
    let (let_through, gate) = channel();
    let rig = rig(Some(gate));
    rig.session.speak_start("t1", None, 1.0).unwrap();
    rig.session.speak_push("t1", "One two three. Four.");
    let_through.send(()).unwrap();
    rig.frames_of(0);
    let stopped = rig.session.speak_stop("t1", Some(0.0), Some(true));
    assert_eq!(
        (stopped.spoken.as_str(), stopped.words_heard),
        ("", 0),
        "it claimed unheard words"
    );
    assert_eq!(stopped.unspoken, "One two three. Four.");
    release(&let_through);
    assert!(
        rig.events.recv_timeout(QUIET).is_err(),
        "sound came after the stop"
    );
    assert_eq!(rig.said.lock().unwrap().len(), 1);
}

fn release(gate: &Sender<()>) {
    for _ in 0..10 {
        let _ = gate.send(());
    }
}

#[test]
fn a_turn_heard_to_its_end_is_whole_and_an_unknown_one_is_empty() {
    let rig = rig(None);
    rig.session.speak_start("t1", None, 1.0).unwrap();
    rig.session.speak_push("t1", "One two three four.");
    rig.session.speak_flush("t1");
    rig.done();
    let ended = rig.session.speak_stop("t1", Some(1.9), Some(false));
    assert_eq!(
        (ended.spoken.as_str(), ended.unspoken.as_str()),
        ("One two three four.", "")
    );
    assert!(!ended.interrupted);
    let unknown = rig.session.speak_stop("nothing", None, None);
    assert_eq!(
        (unknown.turn_id.as_str(), unknown.words_heard),
        ("nothing", 0)
    );
}

#[test]
fn a_new_turn_replaces_the_one_speaking() {
    let (let_through, gate) = channel();
    let rig = rig(Some(gate));
    rig.session.speak_start("t1", None, 1.0).unwrap();
    rig.session.speak_push("t1", "Old old old.");
    let_through.send(()).unwrap();
    rig.frames_of(0);
    rig.session.speak_start("t2", None, 1.0).unwrap();
    rig.session.speak_push("t2", "New.");
    rig.session.speak_flush("t2");
    release(&let_through);
    let turns = rig.next(|event| match event {
        VoiceEvent::TtsFrames { turn_id, .. } | VoiceEvent::TtsDone { turn_id, .. } => {
            Some(turn_id)
        }
        _ => None,
    });
    assert_eq!(turns, "t2");
}

#[test]
fn sound_stays_at_most_half_a_minute_ahead_of_the_listener() {
    let rig = rig(None);
    rig.session.speak_start("t1", None, 1.0).unwrap();
    rig.session.note_played("t1", 0.0);
    // Six sentences of ten seconds each.
    let sentence = format!("{}.", vec!["word"; 20].join(" "));
    rig.session.speak_push("t1", &[&*sentence; 6].join(" "));
    rig.session.speak_flush("t1");
    rig.frames_of(3);
    std::thread::sleep(QUIET);
    assert_eq!(rig.said.lock().unwrap().len(), 4, "it ran ahead");
    rig.session.note_played("t1", 40.0);
    assert_eq!(rig.done(), (None, 60.0));
}

#[test]
fn a_failure_ends_the_turn_with_its_error() {
    let rig = rig(None);
    rig.session.speak_start("t1", None, 1.0).unwrap();
    rig.session.speak_push("t1", "One. A broken one. Two.");
    assert_eq!(rig.done(), (Some("no sound".to_owned()), 1.0));
    assert!(!rig.session.speak_push("t1", "More."));
}

#[test]
fn the_voice_changes_between_sentences_and_only_to_an_installed_one() {
    let rig = rig(None);
    rig.session.speak_start("t1", None, 1.0).unwrap();
    rig.session.speak_push("t1", "One.");
    rig.frames_of(0);
    rig.session.set_voice("Easton").unwrap();
    rig.session.speak_push("t1", "Two.");
    rig.frames_of(1);
    rig.session.speak_start("t2", Some("Miles"), 1.0).unwrap();
    rig.session.speak_push("t2", "Three.");
    rig.frames_of(0);
    let voices: Vec<String> = rig
        .said
        .lock()
        .unwrap()
        .iter()
        .map(|(_, voice)| voice.clone())
        .collect();
    assert_eq!(voices, ["Miles", "Easton", "Miles"]);
    assert_eq!(rig.session.active_voice(), "Easton");
    let error = rig.session.set_voice("Nobody").unwrap_err();
    assert_eq!(error.kind, "unknown-voice");
    assert!(error.message.contains("Easton, Miles"));
    assert!(
        rig.session
            .speak_start("t3", Some("../Miles"), 1.0)
            .is_err()
    );
}

#[test]
fn a_preview_returns_all_of_its_sound() {
    let rig = rig(None);
    let sound = rig
        .session
        .preview("Easton", "Hello you. Again.", || true)
        .unwrap();
    assert_eq!(sound.len(), 3 * 12_000);
    assert_eq!(sound[0], 16_384);
    assert!(rig.session.preview("Nobody", "Hello.", || true).is_err());
    assert!(
        rig.events.recv_timeout(QUIET).is_err(),
        "a preview is not a turn"
    );
}

#[test]
fn a_crash_of_the_engine_ends_what_it_was_saying_and_nothing_after_it() {
    let rig = rig(None);
    let preview = |text| rig.session.preview("Miles", text, || true);
    assert_eq!(preview("Hello crash now.").unwrap_err().kind, "panic");
    assert_eq!(preview("Hello.").unwrap().len(), 12_000);

    rig.session.speak_start("t1", None, 1.0).unwrap();
    rig.session.speak_push("t1", "One crash now.");
    rig.session.speak_flush("t1");
    assert!(rig.done().0.is_some(), "the reply waits for a dead voice");
    rig.session.speak_start("t2", None, 1.0).unwrap();
    rig.session.speak_push("t2", "Two.");
    rig.session.speak_flush("t2");
    assert_eq!(rig.done(), (None, 0.5));
}

#[test]
fn a_preview_is_refused_once_the_speaking_thread_is_gone() {
    let rig = rig(None);
    rig.session.speak_start(FATAL, None, 1.0).unwrap();
    rig.session.speak_flush(FATAL);
    rig.done();
    let (sender, answer) = channel();
    std::thread::spawn(move || {
        let _ = sender.send(rig.session.preview("Miles", "Hello.", || true));
    });
    let answer = answer
        .recv_timeout(WAIT)
        .expect("the preview waits for ever");
    assert_eq!(answer.unwrap_err().kind, "closed");
}

#[test]
fn a_new_preview_ends_the_one_before_it() {
    let (let_through, gate) = channel();
    let rig = rig(Some(gate));
    let previews = Previews::default();
    std::thread::scope(|scope| {
        let session = &rig.session;
        let first = previews.begin();
        let first = scope.spawn(move || session.preview("Miles", "One two three. Four.", first));
        while rig.said.lock().unwrap().is_empty() {
            std::thread::sleep(Duration::from_millis(1));
        }
        let second = previews.begin();
        let second = scope.spawn(move || session.preview("Easton", "Five.", second));
        // One word of the first and the only word of the second: enough only if the first stops.
        let_through.send(()).unwrap();
        let_through.send(()).unwrap();
        assert_eq!(first.join().unwrap().unwrap_err().kind, "closed");
        assert_eq!(second.join().unwrap().unwrap().len(), 12_000);
    });
    let said: Vec<String> = rig
        .said
        .lock()
        .unwrap()
        .iter()
        .map(|(text, _)| text.clone())
        .collect();
    assert_eq!(said, ["One two three.", "Five."]);
}

#[test]
fn closing_stops_the_engines_and_frees_them_while_they_work() {
    let (let_through, gate) = channel();
    let rig = rig(Some(gate));
    rig.session.speak_start("t1", None, 1.0).unwrap();
    rig.session.speak_push("t1", "One two three.");
    let_through.send(()).unwrap();
    rig.frames_of(0);
    rig.hear(10, 0.9, ALONE);
    rig.session.commit();
    release(&let_through);
    drop(rig.session);
    assert!(rig.stopped.load(Ordering::SeqCst));
    // The engines held the other halves of these; only the test's own are left.
    assert_eq!(Arc::strong_count(&rig.clips), 1);
    assert_eq!(Arc::strong_count(&rig.said), 1);
}
