//! Watches a growing task output for a pattern without cleaning and searching all of it at every chunk.

use std::time::{Duration, Instant};

use regex::Regex;

use crate::task_text::{LineFolder, visible_lines};

/// How far back a pattern that may span lines is searched at every chunk.
const LOOKBACK_BYTES: usize = 4096;
/// How often such a pattern is searched in the whole output.
const WHOLE_EVERY: Duration = Duration::from_millis(100);

/// Answers whether a pattern matches `clean_output` of everything printed so far. Finished lines are cleaned
/// once. Lines keep counting after memory drops them.
pub(crate) struct OutputSearch {
    regex: Regex,
    single_line: bool,
    cleaned: LineFolder,
    /// Where `cleaned.text` may be searched from: past the line break kept when its front was cut.
    floor: usize,
    /// Absolute byte offset of the first raw output that is not in `cleaned` yet.
    settled: usize,
    /// Absolute byte offset the last search read to.
    seen: Option<usize>,
    /// When the whole output was last searched, and up to which offset.
    whole: Option<(Instant, usize)>,
}

impl OutputSearch {
    pub(crate) fn new(regex: Regex, pattern: &str) -> Self {
        Self {
            regex,
            single_line: stays_on_one_line(pattern),
            cleaned: LineFolder::default(),
            floor: 0,
            settled: 0,
            seen: None,
            whole: None,
        }
    }

    /// `raw` is the output in memory and `dropped` the bytes cut before it. `last` is set when no other call
    /// follows, so nothing is left for later.
    pub(crate) fn matches(&mut self, raw: &str, dropped: usize, last: bool) -> bool {
        let end = dropped + raw.len();
        let whole_done = self.single_line || self.whole.is_some_and(|(_, offset)| offset == end);
        if self.seen == Some(end) && whole_done {
            return false;
        }
        // Unread output is gone, or one line outgrew the memory: start over from what is left.
        if self.settled < dropped {
            self.cleaned = LineFolder::default();
            self.floor = 0;
            self.settled = dropped;
        }
        self.trim(raw.len());

        let unsearched = self.cleaned.text.len();
        let mut open = &raw[self.settled - dropped..];
        let finished = finished_lines(open);
        if finished > 0 {
            for line in visible_lines(&open[..finished - 1]) {
                self.cleaned.push(line);
            }
            self.settled += finished;
            open = &open[finished..];
        }

        // The open part and the run of equal lines before it can still change, so they are taken back after the search.
        let kept = self.cleaned.text.len();
        let run = self.cleaned.run.clone();
        for line in visible_lines(open) {
            self.cleaned.push(line);
        }
        self.cleaned.finish();
        let now = Instant::now();
        let from = if self.single_line {
            unsearched
        } else if last
            || self
                .whole
                .is_none_or(|(at, _)| now.duration_since(at) >= WHOLE_EVERY)
        {
            self.whole = Some((now, end));
            self.floor
        } else {
            let mut from = unsearched.saturating_sub(LOOKBACK_BYTES);
            while !self.cleaned.text.is_char_boundary(from) {
                from -= 1;
            }
            from.max(self.floor)
        };
        let found = self.regex.is_match_at(&self.cleaned.text, from);
        self.cleaned.text.truncate(kept);
        self.cleaned.run = run;
        self.seen = Some(end);
        found
    }

    /// Cuts the cleaned text back to the size of the output in memory once it is twice that.
    fn trim(&mut self, size: usize) {
        let text = &mut self.cleaned.text;
        if text.len() <= 2 * size {
            return;
        }
        // The line break stays, so the first line left is not taken for the start of the output.
        let excess = text.len() - size;
        if let Some(at) = text.as_bytes()[excess..]
            .iter()
            .position(|byte| *byte == b'\n')
        {
            text.drain(..excess + at);
            self.floor = 1;
        }
    }
}

/// The length of the part of `raw` that ends in a line break and that later output cannot change.
fn finished_lines(raw: &str) -> usize {
    let mut end = raw.len();
    while let Some(line_break) = raw[..end].rfind('\n') {
        match raw[..line_break].rfind(['\x1b', '\x07']) {
            // Inside a title or hyperlink sequence, which vanishes as a whole once its terminator arrives.
            Some(escape) if raw[escape..].starts_with("\x1b]") => end = escape,
            _ => return line_break + 1,
        }
    }
    0
}

/// Whether no match of `pattern` can hold a line break. Syntax not known to be safe counts as spanning lines.
fn stays_on_one_line(pattern: &str) -> bool {
    if ["[^", "[:"].iter().any(|syntax| pattern.contains(syntax))
        || pattern.replace("(?:", "").contains("(?")
    {
        return false;
    }
    let mut letters = pattern.chars();
    while let Some(letter) = letters.next() {
        let safe = if letter == '\\' {
            letters.next().is_some_and(|escaped| {
                escaped.is_ascii_punctuation() || matches!(escaped, 'd' | 'w' | 'b' | 'B')
            })
        } else {
            letter >= ' '
        };
        if !safe {
            return false;
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::task_text::clean_output;
    use regex::RegexBuilder;

    const PIECES: [&str; 26] = [
        "a",
        "b",
        "ready",
        "Server ",
        "é",
        " ",
        "\n",
        "\n",
        "\n",
        "\r",
        "\r\n",
        "a\n",
        "a\n",
        "\n\n",
        "\x1b",
        "\x1b[32m",
        "\x1b[3",
        "2m",
        "[",
        "\x1b]0;ti\ntle",
        "\x1b]",
        "\x07",
        "\x1b\\",
        "\x08",
        "(x3)",
        "m",
    ];
    const PATTERNS: [&str; 22] = [
        "server ready",
        "ready$",
        "^ready",
        "^a",
        r"a\b",
        r"\bready\b",
        r"a \(x[45]\)",
        "b.*é",
        "[ab]m",
        "(?:ready|b)a",
        "title",
        r"ready\z",
        "32m",
        "$",
        r"a\nb",
        r"a\s+ready",
        "[^b]ready",
        r"(?s)b.*title",
        "(?m)^ready$",
        r"\Aa\n",
        r"b\W+b",
        r"(?s)\Aserver.*x3",
    ];

    fn regex(pattern: &str) -> Regex {
        RegexBuilder::new(pattern)
            .case_insensitive(true)
            .build()
            .expect("pattern")
    }

    /// A small xorshift, so every run checks the same outputs.
    struct Random(u64);

    impl Random {
        fn below(&mut self, limit: usize) -> usize {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            (self.0 % limit as u64) as usize
        }
    }

    /// Prints random output in random pieces and checks every answer against a search of all of it. `memory`
    /// is how many bytes stay in memory; matching goes on from what was printed, not from what is left.
    fn compare(seed: u64, memory: usize) {
        let mut random = Random(seed);
        let regexes = PATTERNS.map(regex);
        let mut answers = [0, 0];
        for round in 0..6_000 {
            let picked = random.below(PATTERNS.len());
            let (pattern, regex) = (PATTERNS[picked], &regexes[picked]);
            let mut search = OutputSearch::new(regex.clone(), pattern);
            let mut printed = String::new();
            let mut dropped = 0;
            for _ in 0..40 {
                for _ in 0..random.below(4) {
                    printed.push_str(PIECES[random.below(PIECES.len())]);
                }
                let mut cut = printed.len().saturating_sub(memory);
                while !printed.is_char_boundary(cut) {
                    cut += 1;
                }
                // A line longer than the memory starts over from what is left, as covered elsewhere.
                if cut > search.settled {
                    break;
                }
                dropped = dropped.max(cut);
                let expected = regex.is_match(&clean_output(&printed));
                let found = search.matches(&printed[dropped..], dropped, true);
                assert_eq!(found, expected, "round {round}: {pattern:?} in {printed:?}");
                if dropped > 0 || memory == usize::MAX {
                    answers[usize::from(found)] += 1;
                }
                if found {
                    break;
                }
            }
        }
        assert!(answers[0] > 1_000 && answers[1] > 100, "{answers:?}");
    }

    #[test]
    fn every_answer_equals_a_search_of_the_whole_cleaned_output() {
        compare(0x9e37_79b9_7f4a_7c15, usize::MAX);
    }

    #[test]
    fn output_dropped_from_memory_changes_no_answer() {
        compare(0x2545_f491_4f6c_dd1d, 60);
    }

    #[test]
    fn output_lost_before_it_was_read_starts_the_search_over() {
        let mut search = OutputSearch::new(regex("^ready"), "^ready");
        assert!(!search.matches("one\ntwo\n", 0, false));
        assert!(!search.matches("so ready\n", 500, false));
        assert!(search.matches("ready\n", 900, false));
    }

    #[test]
    fn a_match_over_many_lines_is_found_at_the_latest_by_the_last_search() {
        let pattern = "(?s)start.*ready";
        let mut search = OutputSearch::new(regex(pattern), pattern);
        let mut raw = format!("start\n{}", "building\nlinking\n".repeat(2_000));
        assert!(!search.matches(&raw, 0, false));
        raw.push_str("ready\n");
        search.whole = Some((Instant::now() + Duration::from_secs(60), 0));
        assert!(!search.matches(&raw, 0, false));
        assert!(search.matches(&raw, 0, true));
    }

    #[test]
    fn cleaned_text_does_not_grow_and_its_cut_front_is_not_the_start_of_the_output() {
        let pattern = r"^\s*(building|linking)";
        let mut search = OutputSearch::new(regex(pattern), pattern);
        let raw = "building\nlinking\n".repeat(10);
        assert!(!search.matches(&format!("start\n{raw}"), 0, true));
        for round in 1..1_000 {
            assert!(!search.matches(&raw, 6 + round * raw.len(), true));
            assert!(search.cleaned.text.len() <= 3 * raw.len());
        }
    }

    #[test]
    fn only_patterns_that_cannot_hold_a_line_break_count_as_single_line() {
        for pattern in [
            "ready",
            "a.*b$",
            r"\d+ \[ok\]",
            "(?:up|on) [a-z]+",
            r"\bup\b",
        ] {
            assert!(stays_on_one_line(pattern), "{pattern}");
        }
        let spanning = [
            r"a\sb",
            r"a\nb",
            "a\nb",
            "[^a]",
            "(?s)a.b",
            "(?s:.)",
            r"\W",
            r"\D",
            r"\x0a",
            r"\PL",
            "[[:space:]]",
            r"[\x00-z]",
            "(?x)a b",
        ];
        for pattern in spanning {
            assert!(!stays_on_one_line(pattern), "{pattern}");
        }
    }
}
