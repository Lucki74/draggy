//! One open voice session: the ears and the mouth, and what one does to the other. Dropping it ends both threads and
//! frees every model.

use crate::ears::{Ears, Heard};
use crate::engine::{EngineError, Engines};
use crate::event::{EventSink, StoppedTurn, VoiceEvent};
use crate::hearing::Situation;
use crate::mouth::Mouth;

pub struct VoiceSession {
    ears: Ears,
    mouth: Mouth,
    voices: Vec<String>,
    events: EventSink,
}

/// The error for a voice that has no file here. Nothing ever looks for one on the network.
pub fn unknown_voice(voice: &str, installed: &[String]) -> EngineError {
    let installed = if installed.is_empty() {
        "none".to_owned()
    } else {
        installed.join(", ")
    };
    EngineError::new(
        "unknown-voice",
        format!("No voice named \"{voice}\" is installed. Installed: {installed}."),
    )
}

/// `voice` if it is installed.
pub fn installed_voice(voice: &str, installed: &[String]) -> Result<String, EngineError> {
    if installed.iter().any(|name| name == voice) {
        Ok(voice.to_owned())
    } else {
        Err(unknown_voice(voice, installed))
    }
}

impl VoiceSession {
    pub fn start(
        engines: Engines,
        voices: Vec<String>,
        active_voice: &str,
        events: EventSink,
    ) -> Result<Self, EngineError> {
        let active_voice = installed_voice(active_voice, &voices)?;
        let no_thread = |error: std::io::Error| EngineError::new("thread", error.to_string());
        let ears = Ears::start(
            engines.voice,
            engines.turn,
            engines.transcriber,
            EventSink::clone(&events),
        )
        .map_err(no_thread)?;
        let mouth = Mouth::start(engines.synthesizer, active_voice, EventSink::clone(&events))
            .map_err(no_thread)?;
        Ok(Self {
            ears,
            mouth,
            voices,
            events,
        })
    }

    /// Takes 16 kHz mono sound of any length. An interruption stops the voice before this returns.
    pub fn feed(&self, pcm: &[f32], situation: Situation) -> Heard {
        let heard = self.ears.feed(pcm, situation);
        if heard.barge_in
            && let Some(stopped) = self.mouth.interrupt()
        {
            (self.events)(VoiceEvent::BargeIn(stopped));
        }
        heard
    }

    /// Whether something said is still on its way to being an utterance.
    pub fn commit(&self) -> bool {
        self.ears.commit()
    }

    pub fn reset_hearing(&self) {
        self.ears.reset();
    }

    pub fn voices(&self) -> &[String] {
        &self.voices
    }

    pub fn active_voice(&self) -> String {
        self.mouth.active_voice()
    }

    pub fn set_voice(&self, voice: &str) -> Result<(), EngineError> {
        self.mouth
            .set_active_voice(installed_voice(voice, &self.voices)?);
        Ok(())
    }

    pub fn speak_start(
        &self,
        turn_id: &str,
        voice: Option<&str>,
        rate: f64,
    ) -> Result<(), EngineError> {
        let voice = voice
            .map(|voice| installed_voice(voice, &self.voices))
            .transpose()?;
        self.mouth.begin(turn_id, voice, rate);
        Ok(())
    }

    pub fn speak_push(&self, turn_id: &str, text: &str) -> bool {
        self.mouth.push(turn_id, text)
    }

    pub fn speak_flush(&self, turn_id: &str) -> bool {
        self.mouth.flush(turn_id)
    }

    pub fn speak_stop(
        &self,
        turn_id: &str,
        played_s: Option<f64>,
        interrupted: Option<bool>,
    ) -> StoppedTurn {
        self.mouth.stop(turn_id, played_s, interrupted)
    }

    pub fn note_played(&self, turn_id: &str, played_s: f64) {
        self.mouth.note_played(turn_id, played_s);
    }

    /// Blocks until the sound is made, or until `is_wanted` says it need not be.
    pub fn preview(
        &self,
        voice: &str,
        text: &str,
        is_wanted: impl Fn() -> bool + Send + 'static,
    ) -> Result<Vec<i16>, EngineError> {
        let voice = installed_voice(voice, &self.voices)?;
        self.mouth
            .preview(text.to_owned(), voice, Box::new(is_wanted))
            .recv()
            .unwrap_or_else(|_| Err(EngineError::new("closed", "voice was closed")))
    }
}
