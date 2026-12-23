//! What the pipeline needs from its engines. The real ones are in `native`; tests bring fakes.

use std::sync::Arc;

/// The kind of error for a clip that sent speech to text round in circles, which noise can do.
pub const RUNAWAY: &str = "runaway";

/// Why an engine failed. `kind` names the failure and may be logged; `message` is for the screen only.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{message}")]
pub struct EngineError {
    pub kind: String,
    pub message: String,
}

impl EngineError {
    pub fn new(kind: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            kind: kind.into(),
            message: message.into(),
        }
    }
}

pub trait VoiceDetector: Send {
    /// How likely the next 512 samples of the stream are voice, 0 to 1.
    fn probability(&mut self, frame: &[f32]) -> Result<f32, EngineError>;
    /// The stream broke; the next frame starts a new one.
    fn reset(&mut self);
}

pub trait TurnDetector: Send {
    /// Whether the speaker sounds finished at the end of `audio`.
    fn ended(&mut self, audio: &[f32]) -> Result<bool, EngineError>;
}

pub trait Transcriber: Send {
    /// The words in `audio`, or "" when there are none. It is never tried again after an error.
    fn transcribe(&mut self, audio: &[f32]) -> Result<String, EngineError>;
    /// Ends the transcription that is running and any that follows, from another thread.
    fn stopper(&self) -> Arc<dyn Fn() + Send + Sync>;
}

pub trait Synthesizer: Send {
    /// Speaks `text`, handing over 24 kHz sound as it is made. It stops at once when `on_audio` returns false.
    fn synthesize(
        &mut self,
        text: &str,
        voice: &str,
        on_audio: &mut dyn FnMut(&[f32]) -> bool,
    ) -> Result<(), EngineError>;
}

/// One of each, ready to use.
pub struct Engines {
    pub voice: Box<dyn VoiceDetector>,
    pub turn: Box<dyn TurnDetector>,
    pub transcriber: Box<dyn Transcriber>,
    pub synthesizer: Box<dyn Synthesizer>,
}
