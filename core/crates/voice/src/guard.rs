//! Limits on speech to text. Unclear sound can send the model round in circles, so a clip gets a time and a word
//! limit, and one that goes over is dropped rather than tried again.

use std::time::Duration;

use crate::HEARING_RATE;

const FEWEST_REPEATS: usize = 4;
const LONGEST_UNIT: usize = 80;

pub fn clip_seconds(samples: usize) -> f64 {
    samples as f64 / f64::from(HEARING_RATE)
}

/// How long one clip may take before it is cancelled.
pub fn time_limit(clip_s: f64) -> Duration {
    Duration::from_secs_f64((1.5 + 0.6 * clip_s).clamp(2.0, 12.0))
}

/// More words than anyone can say in the clip.
pub fn word_limit(clip_s: f64) -> usize {
    12 + (10.0 * clip_s) as usize
}

/// Whether the model wrote more than could have been said.
pub fn is_runaway(text: &str, clip_s: f64) -> bool {
    text.split_whitespace().count() > word_limit(clip_s)
}

/// The transcript to pass on: empty when it has no words, or more than could have been said.
pub fn accepted(text: &str, clip_s: f64) -> String {
    if is_runaway(text, clip_s) {
        return String::new();
    }
    let text = unlooped(text);
    if text.chars().any(char::is_alphanumeric) {
        text
    } else {
        String::new()
    }
}

/// The text without the circles the model ended in: "So red. We don't. We don't. We don't. We don't. We d" is
/// "So red. We don't." A repeat with more speech after it, or of digits, is what someone said and stays.
pub fn unlooped(text: &str) -> String {
    let letters: Vec<char> = text.trim().chars().collect();
    let cut = (0..letters.len())
        .filter(|&start| start == 0 || letters[start - 1].is_whitespace())
        .find_map(|start| loop_end(&letters[start..]).map(|unit| start + unit));
    let kept: String = letters[..cut.unwrap_or(letters.len())].iter().collect();
    kept.trim_matches([' ', ',']).to_owned()
}

/// The length of the unit that `tail` repeats, whole, until it ends.
fn loop_end(tail: &[char]) -> Option<usize> {
    (1..=LONGEST_UNIT.min(tail.len() / FEWEST_REPEATS)).find(|&unit| {
        tail[..unit].iter().any(|letter| letter.is_alphabetic())
            && tail
                .iter()
                .enumerate()
                .all(|(index, letter)| *letter == tail[index % unit])
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_time_limit_grows_with_the_clip_between_two_and_twelve_seconds() {
        assert_eq!(time_limit(0.3), Duration::from_secs(2));
        assert_eq!(time_limit(5.0), Duration::from_secs_f64(4.5));
        assert_eq!(time_limit(30.0), Duration::from_secs(12));
    }

    #[test]
    fn more_words_than_could_be_said_are_dropped() {
        assert_eq!(word_limit(0.5), 17);
        let words: Vec<String> = (0..17).map(|index| format!("w{index}")).collect();
        assert_eq!(accepted(&words.join(" "), 0.5), words.join(" "));
        assert_eq!(accepted(&format!("{} more", words.join(" ")), 0.5), "");
    }

    #[test]
    fn a_transcript_without_words_is_empty() {
        assert_eq!(accepted(" ... ", 1.0), "");
        assert_eq!(accepted(" Stop. ", 0.5), "Stop.");
    }

    #[test]
    fn a_loop_at_the_end_is_cut_to_one_copy() {
        assert_eq!(
            unlooped("So red. We don't. We don't. We don't. We don't. We d"),
            "So red. We don't."
        );
        assert_eq!(unlooped("and, and, and, and, and,"), "and");
    }

    #[test]
    fn repeats_someone_meant_are_kept() {
        for said in [
            "ha ha ha ha that is funny",
            "no no no",
            "the code is 1111",
            "one two three",
        ] {
            assert_eq!(unlooped(said), said);
        }
    }
}
