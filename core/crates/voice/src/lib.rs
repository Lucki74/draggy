//! Talking with Draggy on this machine's CPU: voice detection, end of turn, speech to text and text to speech.
//! Nothing here logs. What was heard and said leaves only through the events the app asked for.

pub mod cutpoint;
pub mod download;
pub mod ears;
pub mod engine;
pub mod event;
pub mod guard;
pub mod hearing;
pub mod manifest;
pub mod mouth;
#[cfg(feature = "native")]
pub mod native;
pub mod session;

/// Samples a second the hearing takes: mono f32 in -1 to 1.
pub const HEARING_RATE: u32 = 16_000;
/// Samples a second the voice makes.
pub const SPEECH_RATE: u32 = 24_000;
