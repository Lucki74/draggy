//! The real engines: transcribe.cpp for hearing and Phonon for the voice. All run on the processor, except speech
//! to text on an Apple silicon Mac. Every file is local.

use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{RecvTimeoutError, channel};
use std::sync::{Arc, Once};

use ptts::checkpoint::read_config;
use ptts::preprocess::Lang;
use ptts::synth::{DeviceKind, Quant, SpeechOptions, Synth, SynthBuilder};
use transcribe_cpp::{
    Backend, CancelToken, Error, Model, ModelOptions, RunOptions, Session, SessionOptions,
    TimestampKind, TurnOptions, TurnSession, TurnSessionOptions, VadSession, VadSessionOptions,
};

use crate::SPEECH_RATE;
use crate::engine::{
    EngineError, Engines, RUNAWAY, Synthesizer, Transcriber, TurnDetector, VoiceDetector,
};
use crate::guard::{clip_seconds, time_limit};
use crate::hearing::FRAME;
use crate::manifest::{
    COHERE_NANO, PHONON_CONFIG, PHONON_TOKENIZER, PHONON_WEIGHTS, SILERO, SMART_TURN,
    installed_voices, voice_path,
};

/// With more, the first sound comes later while speech to text runs.
pub const SPEAKING_THREADS: usize = 2;

/// Threads for end of turn and speech to text, which never run at the same time.
pub fn hearing_threads() -> usize {
    let processors = std::thread::available_parallelism().map_or(1, usize::from);
    if processors <= 4 { 2 } else { 4 }
}

/// The hearing library is built for processors with AVX2, and would crash on one without it.
fn check_processor() -> Result<(), EngineError> {
    #[cfg(target_arch = "x86_64")]
    if !(is_x86_feature_detected!("avx2")
        && is_x86_feature_detected!("fma")
        && is_x86_feature_detected!("f16c")
        && is_x86_feature_detected!("bmi2"))
    {
        return Err(EngineError::new(
            "processor",
            "Voice needs a processor with AVX2.",
        ));
    }
    Ok(())
}

/// Whether this processor can run voice, so nobody downloads files it could never use.
pub fn is_supported() -> bool {
    check_processor().is_ok()
}

/// Loads every model from `root`. It takes about a second and most of the memory voice uses.
pub fn load(root: &Path) -> Result<Engines, EngineError> {
    check_processor()?;
    Ok(Engines {
        voice: Box::new(Silero::load(root)?),
        turn: Box::new(SmartTurn::load(root)?),
        transcriber: Box::new(CohereNano::load(root)?),
        synthesizer: Box::new(Phonon::load(root)?),
    })
}

/// Loads only the voice, for a preview while no session is open.
pub fn load_synthesizer(root: &Path) -> Result<Box<dyn Synthesizer>, EngineError> {
    Ok(Box::new(Phonon::load(root)?))
}

fn hearing_error(error: Error) -> EngineError {
    EngineError::new(format!("{:?}", error.kind()), error.to_string())
}

fn load_model(root: &Path, file: &str, backend: Backend) -> Result<Model, EngineError> {
    static QUIET: Once = Once::new();
    // The library's log can hold what was said.
    QUIET.call_once(transcribe_cpp::disable_logging);
    let options = ModelOptions {
        backend,
        ..ModelOptions::default()
    };
    Model::load_with(root.join(file), &options).map_err(hearing_error)
}

/// Speech to text, on Metal where that is quicker. A Mac that refuses it, as a virtual one may, still has its processor.
fn load_transcriber(root: &Path) -> Result<Model, EngineError> {
    if cfg!(all(target_os = "macos", target_arch = "aarch64"))
        && let Ok(model) = load_model(root, COHERE_NANO, Backend::Metal)
    {
        return Ok(model);
    }
    load_model(root, COHERE_NANO, Backend::Cpu)
}

fn thread_count(threads: usize) -> i32 {
    i32::try_from(threads).unwrap_or(1)
}

struct Silero(VadSession);

impl Silero {
    fn load(root: &Path) -> Result<Self, EngineError> {
        let model = load_model(root, SILERO, Backend::Cpu)?;
        let taken = model.vad_info().map_err(hearing_error)?.frame_samples;
        if usize::try_from(taken).ok() != Some(FRAME) {
            return Err(EngineError::new(
                "frame-size",
                format!("The voice detector takes {taken} samples a frame, not {FRAME}."),
            ));
        }
        let options = VadSessionOptions { n_threads: 1 };
        Ok(Self(
            model.vad_session_with(&options).map_err(hearing_error)?,
        ))
    }
}

impl VoiceDetector for Silero {
    fn probability(&mut self, frame: &[f32]) -> Result<f32, EngineError> {
        let found = self.0.stream_feed(frame).map_err(hearing_error)?;
        Ok(found.probs.last().copied().unwrap_or(0.0))
    }

    fn reset(&mut self) {
        self.0.stream_reset();
    }
}

struct SmartTurn(TurnSession);

impl SmartTurn {
    fn load(root: &Path) -> Result<Self, EngineError> {
        let options = TurnSessionOptions {
            n_threads: thread_count(hearing_threads()),
        };
        load_model(root, SMART_TURN, Backend::Cpu)?
            .turn_session_with(&options)
            .map(Self)
            .map_err(hearing_error)
    }
}

impl TurnDetector for SmartTurn {
    fn ended(&mut self, audio: &[f32]) -> Result<bool, EngineError> {
        let found = self
            .0
            .run(audio, &TurnOptions::default())
            .map_err(hearing_error)?;
        Ok(found.ended)
    }
}

/// Stops a transcription. Closing the session stops every later one too.
#[derive(Clone, Default)]
struct StopSwitch {
    token: CancelToken,
    closed: Arc<AtomicBool>,
}

impl StopSwitch {
    fn close(&self) {
        self.closed.store(true, Ordering::SeqCst);
        self.token.cancel();
    }

    /// Ready for the next clip, unless the session closed: the order of the two steps lets no close slip between.
    fn rearm(&self) {
        self.token.reset();
        if self.closed.load(Ordering::SeqCst) {
            self.token.cancel();
        }
    }
}

struct CohereNano {
    session: Session,
    options: RunOptions,
    switch: StopSwitch,
}

impl CohereNano {
    fn load(root: &Path) -> Result<Self, EngineError> {
        let options = SessionOptions {
            n_threads: thread_count(hearing_threads()),
            ..SessionOptions::default()
        };
        let mut session = load_transcriber(root)?
            .session_with(&options)
            .map_err(hearing_error)?;
        let switch = StopSwitch::default();
        session.set_cancel_token(&switch.token);
        Ok(Self {
            session,
            // Left to guess, the model now and then writes a short clip in another language.
            options: RunOptions {
                language: Some("en".to_owned()),
                timestamps: TimestampKind::None,
                ..RunOptions::default()
            },
            switch,
        })
    }
}

impl Transcriber for CohereNano {
    fn transcribe(&mut self, audio: &[f32]) -> Result<String, EngineError> {
        self.switch.rearm();
        let limit = time_limit(clip_seconds(audio.len()));
        let (finished, watched) = channel::<()>();
        let result = std::thread::scope(|scope| {
            let token = &self.switch.token;
            scope.spawn(move || {
                if watched.recv_timeout(limit) == Err(RecvTimeoutError::Timeout) {
                    token.cancel();
                }
            });
            let result = self.session.run(audio, &self.options);
            drop(finished);
            result
        });
        match result {
            Ok(transcript) => Ok(transcript.text),
            // Said out loud, or on a slow processor every turn would vanish without a reason.
            Err(Error::Aborted { .. }) if !self.switch.closed.load(Ordering::SeqCst) => {
                Err(EngineError::new("timeout", "Speech to text took too long."))
            }
            Err(
                error @ (Error::Aborted { .. }
                | Error::OutputTruncated { .. }
                | Error::OutputRepetition { .. }),
            ) => Err(EngineError::new(RUNAWAY, error.to_string())),
            Err(error) => Err(hearing_error(error)),
        }
    }

    fn stopper(&self) -> Arc<dyn Fn() + Send + Sync> {
        let switch = self.switch.clone();
        Arc::new(move || switch.close())
    }
}

struct Phonon(Synth);

fn speaking_error(error: ptts::Error) -> EngineError {
    let kind = match error {
        ptts::Error::UnknownVoice { .. } => "unknown-voice",
        ptts::Error::NotFound(_) => "not-found",
        ptts::Error::InvalidData(_) => "invalid-data",
        ptts::Error::InvalidArgument(_) => "invalid-argument",
        ptts::Error::Unsupported(_) => "unsupported",
        ptts::Error::Io(_) => "io",
        _ => "synthesis",
    };
    EngineError::new(kind, error.to_string())
}

impl Phonon {
    fn load(root: &Path) -> Result<Self, EngineError> {
        static THREADS: Once = Once::new();
        // The pool takes its size from this when it is first used, and never changes it.
        THREADS.call_once(|| xn::set_num_threads(SPEAKING_THREADS));
        let config = read_config(root.join(PHONON_CONFIG)).map_err(speaking_error)?;
        let mut builder = SynthBuilder::new(config, root.join(PHONON_WEIGHTS), Lang::En)
            .tokenizer_file(root.join(PHONON_TOKENIZER))
            .device(DeviceKind::Cpu)
            .quant(Quant::Q80);
        for voice in installed_voices(root) {
            let path = voice_path(root, &voice);
            builder = builder.add_voice(voice, path);
        }
        let synth = builder.build().map_err(speaking_error)?;
        if synth.sample_rate() != SPEECH_RATE {
            return Err(EngineError::new(
                "sample-rate",
                format!("The voice makes {} samples a second.", synth.sample_rate()),
            ));
        }
        Ok(Self(synth))
    }
}

impl Synthesizer for Phonon {
    fn synthesize(
        &mut self,
        text: &str,
        voice: &str,
        on_audio: &mut dyn FnMut(&[f32]) -> bool,
    ) -> Result<(), EngineError> {
        let stream = self
            .0
            .stream_with(text, &SpeechOptions::default().voice(voice))
            .map_err(speaking_error)?;
        for sound in stream {
            // Leaving the loop drops the stream, which stops its two threads.
            if !on_audio(&sound.map_err(speaking_error)?) {
                break;
            }
        }
        Ok(())
    }
}
