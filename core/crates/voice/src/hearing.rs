//! From sound frames to whole utterances, without models or threads: the caller gives each frame its voice
//! probability, answers the questions this asks and carries out what it returns.

use crate::HEARING_RATE;

/// Samples in a frame: what Silero takes at 16 kHz.
pub const FRAME: usize = 512;
const FRAME_MS: u64 = FRAME as u64 * 1000 / HEARING_RATE as u64;
/// Sound kept in memory, 60 s. It is longer than any turn, so a turn is never overwritten.
const KEPT_SAMPLES: usize = 60 * HEARING_RATE as usize;
/// What Smart Turn listens to at most: the last 8 s of the turn.
const TURN_TAIL_SAMPLES: u64 = 128_000;

const fn samples(ms: u64) -> u64 {
    ms * HEARING_RATE as u64 / 1000
}

/// The thresholds, as measured on real speech.
#[derive(Clone, Copy, Debug)]
pub struct Rules {
    /// The voice probability that starts speech. At 0.5, a quarter of real one-word replies were missed.
    pub voice_on: f32,
    /// The one it must fall under to stop.
    pub voice_off: f32,
    /// Less voice than this is not speech and never reaches speech to text.
    pub min_speech_ms: u64,
    /// Real sound kept from before the first voice. Silence is never added: it cost short words.
    pub preroll_ms: u64,
    pub tail_ms: u64,
    /// Silence before the end-of-turn model is asked.
    pub pause_ms: u64,
    /// Silence that ends a turn whatever the model said.
    pub cap_ms: u64,
    pub max_turn_ms: u64,
    /// Voice without a break while the assistant speaks that counts as an interruption.
    pub barge_in_ms: u64,
}

impl Default for Rules {
    fn default() -> Self {
        Self {
            voice_on: 0.35,
            voice_off: 0.20,
            min_speech_ms: 100,
            preroll_ms: 150,
            tail_ms: 200,
            pause_ms: 280,
            cap_ms: 1_600,
            max_turn_ms: 30_000,
            barge_in_ms: 300,
        }
    }
}

/// What was going on in the app while a frame was recorded.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Situation {
    pub assistant_speaking: bool,
    pub barge_in_enabled: bool,
    /// The talk key is down, so only its release ends the turn.
    pub push_to_talk: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Action {
    /// Does the speaker sound finished? Answer with `Hearing::answer`.
    AskTurn { key: u64, audio: Vec<f32> },
    /// An utterance is over. `ended`: they finished or let go of the key, rather than fell silent or ran too long.
    Transcribe { audio: Vec<f32>, ended: bool },
    /// The talk key is still down after the longest clip: this is a part, and the rest follows.
    TranscribePart { audio: Vec<f32> },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    Quiet,
    Speech,
    CheckingTurn,
}

#[derive(Clone, Copy, Debug)]
struct Question {
    key: u64,
    answered: bool,
}

/// How long before now the voice of a turn began, pre-roll included, and stopped.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Spoken {
    pub began_ms_ago: u64,
    pub ended_ms_ago: u64,
}

/// Positions count samples since the last reset.
#[derive(Clone, Copy, Debug)]
struct Turn {
    start: u64,
    voice_end: u64,
    voiced_ms: u64,
    asked: Option<Question>,
}

pub struct Hearing {
    rules: Rules,
    ring: Vec<f32>,
    count: u64,
    turn: Option<Turn>,
    last_spoken: Spoken,
    /// Where the last turn's sound ended; the next turn's pre-roll does not reach back past it.
    last_end: u64,
    speaking: bool,
    sustained_ms: u64,
    barged: bool,
    next_key: u64,
}

impl Hearing {
    pub fn new(rules: Rules) -> Self {
        Self {
            rules,
            ring: vec![0.0; KEPT_SAMPLES],
            count: 0,
            turn: None,
            last_spoken: Spoken::default(),
            last_end: 0,
            speaking: false,
            sustained_ms: 0,
            barged: false,
            next_key: 1,
        }
    }

    pub fn speaking(&self) -> bool {
        self.speaking
    }

    /// When the last turn was said, as seen from the moment it closed.
    pub fn last_spoken(&self) -> Spoken {
        self.last_spoken
    }

    pub fn phase(&self) -> Phase {
        match &self.turn {
            Some(turn) if turn.voiced_ms >= self.rules.min_speech_ms => match turn.asked {
                Some(question) if !question.answered => Phase::CheckingTurn,
                _ => Phase::Speech,
            },
            _ => Phase::Quiet,
        }
    }

    /// Takes one frame. The second value is true once for each interruption of the assistant.
    pub fn feed(
        &mut self,
        frame: &[f32; FRAME],
        probability: f32,
        situation: Situation,
    ) -> (Option<Action>, bool) {
        let frame_start = self.count;
        let at = (frame_start % KEPT_SAMPLES as u64) as usize;
        self.ring[at..at + FRAME].copy_from_slice(frame);
        self.count += FRAME as u64;
        let barge_in = self.note_barge_in(probability, situation);
        // Without barge-in the microphone hears the assistant, so what the user said before it is all there is.
        let deaf =
            situation.assistant_speaking && !situation.barge_in_enabled && !situation.push_to_talk;
        if deaf {
            let action = self.close(false);
            self.speaking = false;
            self.last_end = self.count;
            return (action, barge_in);
        }
        let threshold = if self.speaking {
            self.rules.voice_off
        } else {
            self.rules.voice_on
        };
        self.speaking = probability >= threshold;
        if self.speaking {
            let start = frame_start
                .saturating_sub(samples(self.rules.preroll_ms))
                .max(self.last_end);
            let turn = self.turn.get_or_insert(Turn {
                start,
                voice_end: 0,
                voiced_ms: 0,
                asked: None,
            });
            turn.voice_end = self.count;
            turn.voiced_ms += FRAME_MS;
            turn.asked = None;
        }
        (self.after_frame(situation), barge_in)
    }

    fn note_barge_in(&mut self, probability: f32, situation: Situation) -> bool {
        let over = situation.assistant_speaking
            && situation.barge_in_enabled
            && probability >= self.rules.voice_on;
        if !over {
            self.sustained_ms = 0;
            self.barged = false;
            return false;
        }
        self.sustained_ms += FRAME_MS;
        let fires = !self.barged && self.sustained_ms >= self.rules.barge_in_ms;
        self.barged |= fires;
        fires
    }

    fn after_frame(&mut self, situation: Situation) -> Option<Action> {
        let turn = self.turn?;
        if self.count - turn.start >= samples(self.rules.max_turn_ms) {
            let action = self.close_at(self.count, false);
            return match action {
                Some(Action::Transcribe { audio, .. }) if situation.push_to_talk => {
                    Some(Action::TranscribePart { audio })
                }
                action => action,
            };
        }
        if situation.push_to_talk {
            return None;
        }
        let silence = self.count - turn.voice_end;
        if silence >= samples(self.rules.cap_ms) {
            return self.close(false);
        }
        let due = silence >= samples(self.rules.pause_ms)
            && turn.asked.is_none()
            && turn.voiced_ms >= self.rules.min_speech_ms;
        if !due {
            return None;
        }
        let key = self.next_key;
        self.next_key += 1;
        self.turn = Some(Turn {
            asked: Some(Question {
                key,
                answered: false,
            }),
            ..turn
        });
        let from = turn.start.max(self.count.saturating_sub(TURN_TAIL_SAMPLES));
        Some(Action::AskTurn {
            key,
            audio: self.audio(from, self.count),
        })
    }

    /// Whether an answer to this question would still count.
    pub fn is_asking(&self, key: u64) -> bool {
        self.turn
            .and_then(|turn| turn.asked)
            .is_some_and(|question| question.key == key && !question.answered)
    }

    /// The end-of-turn model's answer. One that comes after the speaker went on is ignored.
    pub fn answer(&mut self, key: u64, ended: bool) -> Option<Action> {
        if !self.is_asking(key) {
            return None;
        }
        if ended {
            return self.close(true);
        }
        if let Some(question) = self.turn.as_mut().and_then(|turn| turn.asked.as_mut()) {
            question.answered = true;
        }
        None
    }

    /// The talk key was let go: whatever was said is the utterance.
    pub fn commit(&mut self) -> Option<Action> {
        self.speaking = false;
        self.close(true)
    }

    /// Forgets the turn and everything heard before now.
    pub fn reset(&mut self) {
        self.turn = None;
        self.last_end = self.count;
        self.speaking = false;
        self.sustained_ms = 0;
        self.barged = false;
    }

    /// Ends the turn a little after its last voice.
    fn close(&mut self, ended: bool) -> Option<Action> {
        let turn = self.turn?;
        let end = (turn.voice_end + samples(self.rules.tail_ms)).min(self.count);
        self.close_at(end, ended)
    }

    fn close_at(&mut self, end: u64, ended: bool) -> Option<Action> {
        let turn = self.turn.take()?;
        self.last_end = end;
        let ms_ago = |position: u64| (self.count - position) * 1000 / u64::from(HEARING_RATE);
        self.last_spoken = Spoken {
            began_ms_ago: ms_ago(turn.start),
            ended_ms_ago: ms_ago(turn.voice_end),
        };
        (turn.voiced_ms >= self.rules.min_speech_ms).then(|| Action::Transcribe {
            audio: self.audio(turn.start, end),
            ended,
        })
    }

    fn audio(&self, from: u64, to: u64) -> Vec<f32> {
        (from..to)
            .map(|position| self.ring[(position % KEPT_SAMPLES as u64) as usize])
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const HANDS_FREE: Situation = Situation {
        assistant_speaking: false,
        barge_in_enabled: true,
        push_to_talk: false,
    };
    const OVER_ASSISTANT: Situation = Situation {
        assistant_speaking: true,
        ..HANDS_FREE
    };
    const TALK_KEY: Situation = Situation {
        push_to_talk: true,
        ..HANDS_FREE
    };

    /// Feeds `count` frames whose samples are all `level`, and returns what came of them.
    fn frames(
        hearing: &mut Hearing,
        count: usize,
        probability: f32,
        level: f32,
        situation: Situation,
    ) -> (Vec<Action>, usize) {
        let mut actions = Vec::new();
        let mut barges = 0;
        for _ in 0..count {
            let (action, barge) = hearing.feed(&[level; FRAME], probability, situation);
            actions.extend(action);
            barges += usize::from(barge);
        }
        (actions, barges)
    }

    fn only_key(actions: &[Action]) -> u64 {
        match actions {
            [Action::AskTurn { key, .. }] => *key,
            other => panic!("expected one question, got {} actions", other.len()),
        }
    }

    #[test]
    fn a_pause_asks_the_model_and_its_yes_ends_the_turn() {
        let mut hearing = Hearing::new(Rules::default());
        frames(&mut hearing, 20, 0.0, 0.1, HANDS_FREE);
        assert_eq!(hearing.phase(), Phase::Quiet);
        let (actions, _) = frames(&mut hearing, 10, 0.9, 0.5, HANDS_FREE);
        assert!(actions.is_empty() && hearing.speaking());
        assert_eq!(hearing.phase(), Phase::Speech);
        // 280 ms of silence is nine frames.
        assert!(
            frames(&mut hearing, 8, 0.0, 0.2, HANDS_FREE).0.is_empty(),
            "asked too early"
        );
        let (actions, _) = frames(&mut hearing, 1, 0.0, 0.2, HANDS_FREE);
        let key = only_key(&actions);
        assert_eq!(hearing.phase(), Phase::CheckingTurn);
        let Some(Action::Transcribe { audio, ended }) = hearing.answer(key, true) else {
            panic!("the turn did not end");
        };
        assert!(ended);
        // 150 ms of the real sound before it, the speech, and 200 ms after it.
        assert_eq!(audio.len(), 2_400 + 10 * FRAME + 3_200);
        assert_eq!(audio[0], 0.1);
        assert_eq!(audio[2_400], 0.5);
        assert_eq!(audio[audio.len() - 1], 0.2);
        assert_eq!(hearing.phase(), Phase::Quiet);
    }

    #[test]
    fn a_no_keeps_the_turn_until_the_silence_cap() {
        let mut hearing = Hearing::new(Rules::default());
        frames(&mut hearing, 10, 0.9, 0.5, HANDS_FREE);
        let (asked, _) = frames(&mut hearing, 9, 0.0, 0.0, HANDS_FREE);
        assert_eq!(hearing.answer(only_key(&asked), false), None);
        assert_eq!(hearing.phase(), Phase::Speech);
        // 1600 ms is fifty frames, nine of them already gone. The same pause asks only once.
        assert!(frames(&mut hearing, 40, 0.0, 0.0, HANDS_FREE).0.is_empty());
        let (actions, _) = frames(&mut hearing, 1, 0.0, 0.0, HANDS_FREE);
        assert!(matches!(
            actions[..],
            [Action::Transcribe { ended: false, .. }]
        ));
    }

    #[test]
    fn speaking_on_makes_the_answer_stale_and_the_next_pause_asks_again() {
        let mut hearing = Hearing::new(Rules::default());
        frames(&mut hearing, 10, 0.9, 0.5, HANDS_FREE);
        let first = only_key(&frames(&mut hearing, 9, 0.0, 0.0, HANDS_FREE).0);
        frames(&mut hearing, 5, 0.9, 0.5, HANDS_FREE);
        assert!(!hearing.is_asking(first));
        assert_eq!(hearing.answer(first, true), None);
        let second = only_key(&frames(&mut hearing, 9, 0.0, 0.0, HANDS_FREE).0);
        assert_ne!(first, second);
        assert!(hearing.answer(second, true).is_some());
    }

    #[test]
    fn speech_starts_at_the_high_threshold_and_holds_to_the_low_one() {
        let mut hearing = Hearing::new(Rules::default());
        frames(&mut hearing, 5, 0.34, 0.5, HANDS_FREE);
        assert!(!hearing.speaking());
        frames(&mut hearing, 1, 0.35, 0.5, HANDS_FREE);
        assert!(hearing.speaking());
        frames(&mut hearing, 5, 0.20, 0.5, HANDS_FREE);
        assert!(hearing.speaking());
        frames(&mut hearing, 1, 0.19, 0.5, HANDS_FREE);
        assert!(!hearing.speaking());
    }

    #[test]
    fn less_than_a_tenth_of_a_second_of_voice_goes_nowhere() {
        let mut hearing = Hearing::new(Rules::default());
        frames(&mut hearing, 3, 0.9, 0.5, HANDS_FREE);
        assert_eq!(hearing.phase(), Phase::Quiet);
        assert!(frames(&mut hearing, 60, 0.0, 0.0, HANDS_FREE).0.is_empty());
        frames(&mut hearing, 3, 0.9, 0.5, HANDS_FREE);
        assert_eq!(hearing.commit(), None);
    }

    #[test]
    fn the_model_hears_at_most_the_last_eight_seconds() {
        let mut hearing = Hearing::new(Rules::default());
        frames(&mut hearing, 400, 0.9, 0.5, HANDS_FREE);
        let (actions, _) = frames(&mut hearing, 9, 0.0, 0.0, HANDS_FREE);
        let [Action::AskTurn { audio, .. }] = &actions[..] else {
            panic!("no question");
        };
        assert_eq!(audio.len(), 128_000);
    }

    #[test]
    fn a_turn_is_cut_at_thirty_seconds_and_the_next_one_joins_on() {
        let mut hearing = Hearing::new(Rules::default());
        let (actions, _) = frames(&mut hearing, 1_000, 0.9, 0.5, HANDS_FREE);
        let [Action::Transcribe { audio, ended }] = &actions[..] else {
            panic!("not cut once");
        };
        assert!(!ended);
        assert_eq!(audio.len(), 938 * FRAME);
        let Some(Action::Transcribe { audio, .. }) = hearing.commit() else {
            panic!("the rest was lost");
        };
        assert_eq!(audio.len(), 62 * FRAME);
    }

    #[test]
    fn sound_survives_the_ring_wrapping_round() {
        let mut hearing = Hearing::new(Rules::default());
        frames(&mut hearing, 1_870, 0.0, 0.1, HANDS_FREE);
        frames(&mut hearing, 20, 0.9, 0.5, HANDS_FREE);
        let Some(Action::Transcribe { audio, .. }) = hearing.commit() else {
            panic!("nothing");
        };
        assert_eq!(audio.len(), 2_400 + 20 * FRAME);
        assert!(audio[..2_400].iter().all(|sample| *sample == 0.1));
        assert!(audio[2_400..].iter().all(|sample| *sample == 0.5));
    }

    #[test]
    fn three_tenths_of_a_second_without_a_break_interrupts_once() {
        let mut hearing = Hearing::new(Rules::default());
        assert_eq!(frames(&mut hearing, 9, 0.9, 0.5, OVER_ASSISTANT).1, 0);
        assert_eq!(frames(&mut hearing, 1, 0.34, 0.5, OVER_ASSISTANT).1, 0);
        assert_eq!(frames(&mut hearing, 9, 0.9, 0.5, OVER_ASSISTANT).1, 0);
        assert_eq!(frames(&mut hearing, 1, 0.9, 0.5, OVER_ASSISTANT).1, 1);
        assert_eq!(frames(&mut hearing, 50, 0.9, 0.5, OVER_ASSISTANT).1, 0);
    }

    #[test]
    fn nothing_interrupts_an_assistant_that_is_silent_or_may_not_be_interrupted() {
        let mut hearing = Hearing::new(Rules::default());
        assert_eq!(frames(&mut hearing, 50, 0.9, 0.5, HANDS_FREE).1, 0);
        let off = Situation {
            barge_in_enabled: false,
            ..OVER_ASSISTANT
        };
        let mut hearing = Hearing::new(Rules::default());
        let (actions, barges) = frames(&mut hearing, 100, 0.9, 0.5, off);
        assert!(actions.is_empty(), "the assistant's own voice was heard");
        assert_eq!(barges, 0);
        assert!(!hearing.speaking());
    }

    #[test]
    fn what_was_said_before_an_uninterruptible_assistant_spoke_is_kept() {
        let mut hearing = Hearing::new(Rules::default());
        frames(&mut hearing, 10, 0.9, 0.5, HANDS_FREE);
        let off = Situation {
            barge_in_enabled: false,
            ..OVER_ASSISTANT
        };
        let (actions, _) = frames(&mut hearing, 5, 0.9, 0.7, off);
        let [Action::Transcribe { audio, .. }] = &actions[..] else {
            panic!("lost");
        };
        assert!(audio[..10 * FRAME].iter().all(|sample| *sample == 0.5));
    }

    #[test]
    fn a_held_talk_key_waits_through_silence_for_its_release() {
        let mut hearing = Hearing::new(Rules::default());
        frames(&mut hearing, 10, 0.9, 0.5, TALK_KEY);
        assert!(frames(&mut hearing, 200, 0.0, 0.0, TALK_KEY).0.is_empty());
        assert!(matches!(
            hearing.commit(),
            Some(Action::Transcribe { ended: true, .. })
        ));
        assert_eq!(hearing.commit(), None);
    }

    #[test]
    fn a_talk_key_held_past_the_longest_clip_gives_parts_until_its_release() {
        let mut hearing = Hearing::new(Rules::default());
        let (actions, _) = frames(&mut hearing, 1_000, 0.9, 0.5, TALK_KEY);
        assert!(matches!(actions[..], [Action::TranscribePart { .. }]));
        assert!(matches!(
            hearing.commit(),
            Some(Action::Transcribe { ended: true, .. })
        ));
    }

    #[test]
    fn a_reset_forgets_the_turn_and_the_sound_before_it() {
        let mut hearing = Hearing::new(Rules::default());
        frames(&mut hearing, 10, 0.9, 0.5, HANDS_FREE);
        hearing.reset();
        assert_eq!(hearing.phase(), Phase::Quiet);
        frames(&mut hearing, 5, 0.9, 0.7, HANDS_FREE);
        let Some(Action::Transcribe { audio, .. }) = hearing.commit() else {
            panic!("nothing");
        };
        assert_eq!(audio.len(), 5 * FRAME);
        assert!(audio.iter().all(|sample| *sample == 0.7));
    }
}
