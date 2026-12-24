//! What a voice session tells the app. The names and fields are the renderer's contract.

use std::sync::Arc;

use serde::Serialize;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum HearingState {
    Listening,
    Speech,
    CheckingTurn,
    Transcribing,
}

/// What the user heard of a turn that was stopped, and what they did not.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StoppedTurn {
    pub turn_id: String,
    pub interrupted: bool,
    pub interrupted_at_s: f64,
    pub spoken: String,
    pub unspoken: String,
    pub words_heard: usize,
}

/// Which engine a failure came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Stage {
    VoiceDetection,
    EndOfTurn,
    SpeechToText,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(untagged, rename_all_fields = "camelCase")]
pub enum VoiceEvent {
    BargeIn(StoppedTurn),
    Utterance {
        text: String,
        duration_s: f64,
        transcribe_ms: u64,
        turn_ms: u64,
        /// How long before this event the voice began and stopped. An echo stops with the voice it repeats.
        began_ms_ago: u64,
        ended_ms_ago: u64,
        ended: bool,
    },
    HearingState {
        state: HearingState,
    },
    TtsFrames {
        turn_id: String,
        pcm: Vec<i16>,
        sample_rate: u32,
        sentence_index: usize,
        duration_s: f64,
    },
    TtsDone {
        turn_id: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        error: Option<String>,
        total_duration_s: f64,
        /// For the log: the failure without its message.
        #[serde(skip)]
        error_kind: Option<String>,
    },
    /// The pipeline carries on without the answer. `kind` names the failure and holds no words.
    EngineFailed {
        stage: Stage,
        kind: String,
    },
}

impl VoiceEvent {
    /// The channel the renderer listens on.
    pub fn channel(&self) -> &'static str {
        match self {
            Self::BargeIn(_) => "voice:barge-in",
            Self::Utterance { .. } => "voice:utterance",
            Self::HearingState { .. } => "voice:hearing-state",
            Self::TtsFrames { .. } => "voice:tts-frames",
            Self::TtsDone { .. } => "voice:tts-done",
            Self::EngineFailed { .. } => "voice:engine-failed",
        }
    }
}

/// Where events go. It is called from the worker threads and must not call back into the session.
pub type EventSink = Arc<dyn Fn(VoiceEvent) + Send + Sync>;

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{json, to_value};

    #[test]
    fn events_have_the_fields_the_renderer_reads() {
        let barge = VoiceEvent::BargeIn(StoppedTurn {
            turn_id: "t1".into(),
            interrupted: true,
            interrupted_at_s: 1.5,
            spoken: "One".into(),
            unspoken: "two".into(),
            words_heard: 1,
        });
        assert_eq!(barge.channel(), "voice:barge-in");
        assert_eq!(
            to_value(barge).unwrap(),
            json!({"turnId": "t1", "interrupted": true, "interruptedAtS": 1.5, "spoken": "One",
                   "unspoken": "two", "wordsHeard": 1})
        );
        let utterance = VoiceEvent::Utterance {
            text: "Stop.".into(),
            duration_s: 0.5,
            transcribe_ms: 120,
            turn_ms: 50,
            began_ms_ago: 900,
            ended_ms_ago: 450,
            ended: true,
        };
        assert_eq!(
            to_value(utterance).unwrap(),
            json!({"text": "Stop.", "durationS": 0.5, "transcribeMs": 120, "turnMs": 50, "beganMsAgo": 900, "endedMsAgo": 450, "ended": true})
        );
        let state = VoiceEvent::HearingState {
            state: HearingState::CheckingTurn,
        };
        assert_eq!(to_value(state).unwrap(), json!({"state": "checking_turn"}));
        let frames = VoiceEvent::TtsFrames {
            turn_id: "t1".into(),
            pcm: vec![1, -1],
            sample_rate: 24_000,
            sentence_index: 2,
            duration_s: 0.25,
        };
        assert_eq!(
            to_value(frames).unwrap(),
            json!({"turnId": "t1", "pcm": [1, -1], "sampleRate": 24000, "sentenceIndex": 2, "durationS": 0.25})
        );
        let failed = VoiceEvent::EngineFailed {
            stage: Stage::SpeechToText,
            kind: "Backend".into(),
        };
        assert_eq!(failed.channel(), "voice:engine-failed");
        assert_eq!(
            to_value(failed).unwrap(),
            json!({"stage": "speech_to_text", "kind": "Backend"})
        );
        let done = |error: Option<&str>| VoiceEvent::TtsDone {
            turn_id: "t1".into(),
            error: error.map(str::to_owned),
            total_duration_s: 2.0,
            error_kind: error.map(str::to_owned),
        };
        assert_eq!(
            to_value(done(None)).unwrap(),
            json!({"turnId": "t1", "totalDurationS": 2.0})
        );
        assert_eq!(
            to_value(done(Some("x"))).unwrap(),
            json!({"turnId": "t1", "error": "x", "totalDurationS": 2.0})
        );
    }
}
