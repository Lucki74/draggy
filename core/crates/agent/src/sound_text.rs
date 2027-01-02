//! What a turn says about an attached sound, ported from `app/src/chat/soundRef.ts`.
//! `shared/fixtures/agent/soundText.json` pins both.

use serde::Deserialize;

use crate::task_manager::Attachment;
use crate::video_handle::{VIDEO_REF_PREFIX, format_duration};

#[derive(Deserialize)]
struct Sound {
    duration_s: Option<f64>,
    words: Option<String>,
}

pub fn is_sound(attachment: &Attachment) -> bool {
    attachment.kind.starts_with("audio/")
}

fn sound_of(attachment: &Attachment) -> Option<Sound> {
    let json = attachment.content.strip_prefix(VIDEO_REF_PREFIX)?;
    serde_json::from_str(json).ok()
}

/// The words heard in it, or nothing when there are none or they were never written down.
pub fn sound_words(attachment: &Attachment) -> Option<String> {
    sound_of(attachment)?
        .words
        .filter(|words| !words.is_empty())
}

/// The model gets the words of a sound and never the sound, and is told so.
pub fn sound_text(attachment: &Attachment) -> String {
    let name = &attachment.name;
    let Some(sound) = sound_of(attachment) else {
        return format!("[Attached sound: {name}. It could not be read.]");
    };
    let title = match sound.duration_s {
        Some(seconds) => format!("{name} ({})", format_duration(seconds)),
        None => name.clone(),
    };
    match sound.words.as_deref() {
        None => format!(
            "[Attached sound: {title}. You cannot hear it and its words were not written down, so say that instead of guessing its contents.]"
        ),
        Some("") => format!(
            "[Attached sound: {title}. You cannot hear it and speech recognition found no words in it, so say that instead of guessing its contents.]"
        ),
        Some(words) => format!(
            "--- ATTACHED SOUND: {title} ---\nYou cannot hear this file. Speech recognition on the user's computer wrote down these words, and some may be wrong:\n{words}\n--- END ATTACHED SOUND ---"
        ),
    }
}
