//! Which words of a reply the user heard before it stopped. Finished sentences count whole; the one that was playing
//! is cut by time, down to the last word heard whole, so it can be none.

use std::time::Instant;

use crate::event::StoppedTurn;

/// Longest text synthesized in one go, in characters.
pub const LONGEST_SENTENCE: usize = 220;
/// Sound needs about this long to reach the speaker. It is taken off when only the clock says what was played.
pub const LEAD_S: f64 = 0.1;
/// A sentence missing no more than this much of its end was heard.
const HEARD_SLACK_S: f64 = 0.05;
/// A guess at how long a character takes to say, for a sentence whose length is not known yet.
const SECONDS_PER_LETTER: f64 = 0.06;
const SHORTEST_CUT: usize = 40;

fn has_words(text: &str) -> bool {
    text.chars()
        .any(|letter| letter.is_alphanumeric() || letter == '_')
}

/// Full stops that end no sentence, as `ABBREVIATION` in `chunker.ts` has them. A cut there is heard as a breath.
const ABBREVIATIONS: [&str; 19] = [
    "mr", "mrs", "ms", "dr", "prof", "st", "vs", "etc", "e.g", "i.e", "approx", "fig", "inc",
    "ltd", "jr", "sr", "dept", "univ", "al",
];

fn ends_on_abbreviation(sentence: &[char]) -> bool {
    let Some((&'.', before)) = sentence.split_last() else {
        return false;
    };
    let start = before
        .iter()
        .rposition(|letter| letter.is_whitespace())
        .map_or(0, |at| at + 1);
    let word: String = before[start..].iter().collect::<String>().to_lowercase();
    let word = word.trim_start_matches(|letter: char| !letter.is_alphanumeric());
    ABBREVIATIONS.contains(&word)
}

/// Every piece of the text in order: sentences, and long ones cut at commas or spaces. Some may hold no words.
fn pieces(text: &str) -> Vec<String> {
    let mut found = Vec::new();
    let mut sentence: Vec<char> = Vec::new();
    for letter in text.chars() {
        let after_end = matches!(sentence.last(), Some('.' | '!' | '?' | '…'))
            && !ends_on_abbreviation(&sentence);
        if letter == '\n' || (letter.is_whitespace() && after_end) {
            split_long(&sentence, &mut found);
            sentence.clear();
        } else {
            sentence.push(letter);
        }
    }
    split_long(&sentence, &mut found);
    found
}

fn split_long(sentence: &[char], found: &mut Vec<String>) {
    let mut rest = trimmed(sentence);
    while rest.len() > LONGEST_SENTENCE {
        let last = |matches: &dyn Fn(usize) -> bool| {
            (SHORTEST_CUT..LONGEST_SENTENCE)
                .rev()
                .find(|&at| matches(at))
        };
        let comma = last(&|at| at + 1 < LONGEST_SENTENCE && rest[at] == ',' && rest[at + 1] == ' ');
        let cut = comma
            .map(|at| at + 1)
            .or_else(|| last(&|at| rest[at] == ' '))
            .unwrap_or(LONGEST_SENTENCE);
        found.push(trimmed(&rest[..cut]).iter().collect());
        rest = trimmed(&rest[cut..]);
    }
    if !rest.is_empty() {
        found.push(rest.iter().collect());
    }
}

fn trimmed(mut letters: &[char]) -> &[char] {
    while let [first, rest @ ..] = letters
        && first.is_whitespace()
    {
        letters = rest;
    }
    while let [rest @ .., last] = letters
        && last.is_whitespace()
    {
        letters = rest;
    }
    letters
}

/// The text in pieces to synthesize one at a time; those without a word are left out.
pub fn sentences(text: &str) -> Vec<String> {
    let mut found = pieces(text);
    found.retain(|piece| has_words(piece));
    found
}

/// The first `share` of a text's words, ending in "…" when it is not all of them. Only words heard whole count.
pub fn cut_words(text: &str, share: f64) -> String {
    let words: Vec<&str> = text
        .strip_suffix('…')
        .unwrap_or(text)
        .split_whitespace()
        .collect();
    let heard = ((words.len() as f64 * share).floor().max(0.0) as usize).min(words.len());
    let mut kept = words[..heard].to_vec();
    if heard < words.len() || share < 1.0 {
        kept.push("…");
    }
    kept.join(" ")
}

/// The words heard when speaking broke off after `heard_s` seconds. The last sentence is cut by time.
pub fn spoken_part(parts: &[Part], heard_s: f64) -> String {
    let mut left = heard_s;
    let mut spoken = Vec::new();
    for part in parts {
        if left <= 0.0 {
            break;
        }
        if part.whole && left >= part.seconds - HEARD_SLACK_S {
            spoken.push(part.text.clone());
            left -= part.seconds;
            continue;
        }
        let full = if part.whole {
            part.seconds
        } else {
            let guess = part.text.chars().count() as f64 * SECONDS_PER_LETTER;
            part.seconds.max(guess)
        };
        spoken.push(cut_words(&part.text, (left / full).min(0.99)));
        break;
    }
    spoken.join(" ")
}

/// The text as it was written, cut after as many words as `said` has: what was spoken, and what was not.
pub fn split_spoken(text: &str, said: &str) -> (String, String) {
    let count = said
        .strip_suffix('…')
        .unwrap_or(said)
        .split_whitespace()
        .count();
    let text = text.trim();
    let mut end = 0;
    for word in text.split_whitespace().take(count) {
        end += text[end..].find(word).unwrap_or(0) + word.len();
    }
    let (spoken, unspoken) = text.split_at(end);
    (spoken.trim().to_owned(), unspoken.trim().to_owned())
}

/// One piece of a turn's text and the sound made for it so far.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Part {
    pub text: String,
    pub seconds: f64,
    /// All of its sound was made, so `seconds` is its length.
    pub whole: bool,
}

/// The text of one spoken turn, the sound made for it, and how much of that was played.
#[derive(Clone, Debug)]
pub struct TurnTracker {
    turn_id: String,
    text: String,
    parts: Vec<Part>,
    /// How fast the renderer plays the sound, for the estimate by the clock.
    rate: f64,
    first_sound: Option<Instant>,
    /// What the renderer's playback buffer says was played. It is exact, so it replaces the clock.
    reported_s: Option<f64>,
}

impl TurnTracker {
    pub fn new(turn_id: impl Into<String>, rate: f64) -> Self {
        Self {
            turn_id: turn_id.into(),
            text: String::new(),
            parts: Vec::new(),
            rate,
            first_sound: None,
            reported_s: None,
        }
    }

    pub fn turn_id(&self) -> &str {
        &self.turn_id
    }

    /// Adds text to say. A piece without words is kept, already whole and silent, so word counts match the text.
    pub fn push(&mut self, text: &str) {
        if !self.text.is_empty() && !self.text.ends_with(char::is_whitespace) {
            self.text.push(' ');
        }
        self.text.push_str(text);
        self.parts
            .extend(pieces(text).into_iter().map(|piece| Part {
                whole: !has_words(&piece),
                text: piece,
                seconds: 0.0,
            }));
    }

    pub fn part(&self, index: usize) -> Option<&Part> {
        self.parts.get(index)
    }

    pub fn note_sound(&mut self, index: usize, seconds: f64, now: Instant) {
        self.first_sound.get_or_insert(now);
        if let Some(part) = self.parts.get_mut(index) {
            part.seconds += seconds;
        }
    }

    pub fn note_whole(&mut self, index: usize) {
        if let Some(part) = self.parts.get_mut(index) {
            part.whole = true;
        }
    }

    /// Reports may arrive out of order, and what was heard stays heard.
    pub fn note_played(&mut self, seconds: f64) {
        if seconds.is_finite() {
            self.reported_s = Some(self.reported_s.unwrap_or(0.0).max(seconds));
        }
    }

    /// Where the sound stopped, measured by the player. It overrides every report, even a later one.
    pub fn note_stopped(&mut self, seconds: f64) {
        if seconds.is_finite() {
            self.reported_s = Some(seconds.max(0.0));
        }
    }

    /// Seconds of sound made so far.
    pub fn made_s(&self) -> f64 {
        self.parts.iter().map(|part| part.seconds).sum()
    }

    /// Seconds of sound the user has heard: what the renderer reported, else what the clock allows.
    pub fn heard_s(&self, now: Instant) -> f64 {
        let clock = || {
            self.first_sound.map_or(0.0, |first| {
                now.saturating_duration_since(first).as_secs_f64() * self.rate - LEAD_S
            })
        };
        self.reported_s
            .unwrap_or_else(clock)
            .clamp(0.0, self.made_s())
    }

    /// The turn as it stands after `heard_s` seconds were heard.
    pub fn stopped(&self, heard_s: f64, interrupted: bool) -> StoppedTurn {
        let said = spoken_part(&self.parts, heard_s);
        let (spoken, unspoken) = split_spoken(&self.text, &said);
        StoppedTurn {
            turn_id: self.turn_id.clone(),
            interrupted,
            interrupted_at_s: (heard_s * 100.0).round() / 100.0,
            words_heard: spoken.split_whitespace().count(),
            spoken,
            unspoken,
        }
    }

    /// The turn as it stands when it played to its end.
    pub fn finished(&self) -> StoppedTurn {
        let text = self.text.trim();
        StoppedTurn {
            turn_id: self.turn_id.clone(),
            interrupted: false,
            interrupted_at_s: (self.made_s() * 100.0).round() / 100.0,
            spoken: text.to_owned(),
            unspoken: String::new(),
            words_heard: text.split_whitespace().count(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    fn part(text: &str, seconds: f64, whole: bool) -> Part {
        Part {
            text: text.into(),
            seconds,
            whole,
        }
    }

    #[test]
    fn text_is_split_at_sentence_ends_and_new_lines() {
        assert_eq!(
            sentences("Hello there. How are you?\nFine… I think! v1.2 is out"),
            [
                "Hello there.",
                "How are you?",
                "Fine…",
                "I think!",
                "v1.2 is out"
            ]
        );
        assert_eq!(sentences("One.\n---\nTwo."), ["One.", "Two."]);
        assert!(sentences(" ... ").is_empty());
    }

    #[test]
    fn an_abbreviation_ends_no_sentence() {
        for text in [
            "Ask Dr. Smith about it.",
            "Use a tool, e.g. ripgrep, for that.",
            "It is faster vs. the old one.",
            "Pick an editor (e.g. Zed) first.",
        ] {
            assert_eq!(sentences(text), [text]);
        }
        assert_eq!(sentences("I see. It works."), ["I see.", "It works."]);
        assert_eq!(
            sentences("No. That will not work."),
            ["No.", "That will not work."]
        );
    }

    #[test]
    fn a_long_sentence_is_cut_at_its_last_comma_then_at_a_space_then_anywhere() {
        let commas = format!("{}, {}", "a".repeat(100), "b".repeat(200));
        let found = sentences(&commas);
        assert_eq!(found[0], format!("{},", "a".repeat(100)));
        assert_eq!(found[1], "b".repeat(200));
        let spaces = "word ".repeat(100);
        assert!(
            sentences(&spaces)
                .iter()
                .all(|found| found.chars().count() <= 220)
        );
        assert_eq!(sentences(&spaces).join(" "), spaces.trim());
        let solid = "é".repeat(500);
        let lengths: Vec<usize> = sentences(&solid)
            .iter()
            .map(|found| found.chars().count())
            .collect();
        assert_eq!(lengths, [220, 220, 60]);
    }

    #[test]
    fn a_cut_keeps_only_the_words_heard_whole() {
        for (text, share, want) in [
            ("one two three", 0.66, "one …"),
            ("one two three", 0.2, "…"),
            ("one", 0.99, "…"),
            ("a b c d", 0.99, "a b c …"),
            ("a b c …", 0.5, "a …"),
            ("a b", 1.0, "a b"),
        ] {
            assert_eq!(cut_words(text, share), want);
        }
    }

    #[test]
    fn the_text_is_split_as_written_where_speech_broke_off() {
        for (text, said, want) in [
            (
                "One, two three.  Four five",
                "One, two …",
                ("One, two", "three.  Four five"),
            ),
            (
                "Hello there.\nHow are you?",
                "Hello there. How …",
                ("Hello there.\nHow", "are you?"),
            ),
            ("All of it", "All of it", ("All of it", "")),
            ("Nothing heard", "", ("", "Nothing heard")),
            ("Nothing heard", "…", ("", "Nothing heard")),
            ("a ab a", "a ab …", ("a ab", "a")),
        ] {
            assert_eq!(split_spoken(text, said), (want.0.into(), want.1.into()));
        }
    }

    #[test]
    fn finished_sentences_count_whole_and_the_playing_one_is_cut_by_time() {
        let parts = [
            part("One two.", 1.0, true),
            part("Three four five six.", 2.0, true),
            part("Seven.", 0.0, false),
        ];
        assert_eq!(spoken_part(&parts, 0.0), "");
        assert_eq!(spoken_part(&parts, 0.96), "One two.");
        assert_eq!(spoken_part(&parts, 1.4), "One two. …");
        assert_eq!(spoken_part(&parts, 2.0), "One two. Three four …");
        assert_eq!(spoken_part(&parts, 3.0), "One two. Three four five six.");
    }

    #[test]
    fn a_sentence_still_being_made_is_measured_by_its_text() {
        // 20 letters are about 1.2 s, though only 0.4 s of it exists yet.
        let parts = [part("aaaa bbbb cccc dddd.", 0.4, false)];
        assert_eq!(spoken_part(&parts, 0.4), "aaaa …");
    }

    #[test]
    fn the_clock_minus_the_lead_says_what_was_heard_until_the_renderer_does() {
        let start = Instant::now();
        let mut turn = TurnTracker::new("t1", 1.0);
        turn.push("One two three four.");
        turn.note_sound(0, 4.0, start);
        turn.note_whole(0);
        let after = |ms: u64| start + Duration::from_millis(ms);
        assert_eq!(turn.heard_s(after(50)), 0.0);
        assert!((turn.heard_s(after(2_100)) - 2.0).abs() < 1e-6);
        assert_eq!(turn.heard_s(after(60_000)), 4.0);
        turn.note_played(1.25);
        assert_eq!(turn.heard_s(after(2_100)), 1.25);
        turn.note_played(f64::NAN);
        assert_eq!(turn.heard_s(after(2_100)), 1.25);
        // A report that was overtaken changes nothing; the player's word on where it stopped does.
        turn.note_played(0.5);
        assert_eq!(turn.heard_s(after(2_100)), 1.25);
        turn.note_stopped(1.0);
        assert_eq!(turn.heard_s(after(2_100)), 1.0);
        turn.note_stopped(1.25);
        let cut = turn.stopped(1.25, true);
        assert_eq!(
            (cut.spoken.as_str(), cut.unspoken.as_str()),
            ("One", "two three four.")
        );
        assert_eq!((cut.words_heard, cut.interrupted_at_s), (1, 1.25));
    }

    #[test]
    fn pieces_without_words_do_not_shift_the_cut() {
        let now = Instant::now();
        let mut turn = TurnTracker::new("t1", 1.0);
        turn.push("One two.\n---\nThree four.");
        turn.push("Five.");
        for index in [0, 2] {
            turn.note_sound(index, 1.0, now);
            turn.note_whole(index);
        }
        assert!(turn.part(1).is_some_and(|dashes| dashes.whole));
        let cut = turn.stopped(1.6, true);
        assert_eq!(cut.spoken, "One two.\n---\nThree");
        assert_eq!(cut.unspoken, "four. Five.");
    }
}
