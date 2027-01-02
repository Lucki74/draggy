//! Finds a model stuck repeating itself, so the reply can be stopped: a port of `src/agent/repetition.ts`. Lengths count
//! UTF-16 units, as JavaScript does, so cut points match.

use std::collections::HashSet;
use std::sync::OnceLock;

use crate::js::{
    CaseFold, Flags, JsRegex, cached, is_js_space, trim_end_js, trim_start_js, utf16_len,
};
use crate::parsing::has_tool_marker;

/// Copies in a row before anything counts as a loop. A page may well hold nine equal rows of a sudoku.
const LOOP_COPIES: usize = 12;
/// UTF-16 units the copies hold together. The equal squares of a game board or the rows of an empty map stay below.
const LOOP_UNITS: usize = 4000;
/// The same inside code. The 81 fields of a sudoku take over 8,000 when their quotes are escaped in a call.
const CODE_LOOP_UNITS: usize = 10_000;
/// Nobody writes one sentence twelve times in a row, so plain words outside code are stopped much sooner.
const PROSE_LOOP_UNITS: usize = 400;
/// Different words, since a list or a row of a table repeats one or two of them.
const PROSE_WORDS: usize = 3;
/// The longest part that is seen to repeat: a sentence, a paragraph or a block of lines.
const MAX_PART_UNITS: usize = 1000;

static REDACTED_MARKER: OnceLock<Option<JsRegex>> = OnceLock::new();
const REDACTED_MARKER_SOURCE: &str = r"==\s*\[REDACTED\]\s*==";
const REDACTED_LABEL: &str = "== [REDACTED] ==";

/// The outcome of a repetition check. `pattern` is the repeated text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RepetitionResult {
    pub has_loop: bool,
    pub pattern: Option<String>,
    pub repeat_count: Option<usize>,
    pub trimmed_text: String,
}

/// Scans the end of a stream for degenerate repetition and returns the text cut before it.
pub fn detect_repetition(text: &str) -> RepetitionResult {
    find_repetition(text).unwrap_or_else(|| no_loop(text))
}

/// `detect_repetition` for a caller that checks every chunk: nothing is copied while the text is healthy.
pub(crate) fn find_repetition(text: &str) -> Option<RepetitionResult> {
    redacted_loop(text).or_else(|| tail_loop(trim_end_js(text)))
}

fn no_loop(text: &str) -> RepetitionResult {
    RepetitionResult {
        has_loop: false,
        pattern: None,
        repeat_count: None,
        trimmed_text: text.to_string(),
    }
}

fn looped(pattern: String, repeat_count: Option<usize>, trimmed_text: String) -> RepetitionResult {
    RepetitionResult {
        has_loop: true,
        pattern: Some(pattern),
        repeat_count,
        trimmed_text,
    }
}

/// Refusal loops that repeat the redaction marker. Two markers are enough.
fn redacted_loop(text: &str) -> Option<RepetitionResult> {
    // The pattern reads the whole text, so it only runs once a bracket follows a pair of equals signs.
    text.match_indices('[')
        .find(|&(at, _)| trim_end_js(&text[..at]).ends_with("=="))?;
    let marker = cached(
        &REDACTED_MARKER,
        REDACTED_MARKER_SOURCE,
        Flags {
            case: CaseFold::AsciiOnly,
            dot_all: false,
        },
    )?;
    let spans = marker.find_all(text);
    if spans.len() < 2 {
        return None;
    }
    let before_first = trim_end_js(&text[..spans[0].0]);
    let trimmed = if before_first.is_empty() {
        trim_end_js(&text[..spans[1].0])
    } else {
        before_first
    };
    Some(looped(
        REDACTED_LABEL.to_string(),
        Some(spans.len()),
        trimmed.to_string(),
    ))
}

/// The part that repeats at the end of `body`, which ends in no space.
fn tail_loop(body: &str) -> Option<RepetitionResult> {
    let last = body.chars().next_back()?;
    let mut units = 0;
    let mut covered = body.len();
    for (start, c) in body.char_indices().rev() {
        units += c.len_utf16();
        if units > MAX_PART_UNITS {
            break;
        }
        // An earlier copy would end right before this one, in the same character. Most starts go no further.
        if start >= covered || is_js_space(c) || !trim_end_js(&body[..start]).ends_with(last) {
            continue;
        }
        let part = &body[start..];
        let (copies, first) = count_copies(body, part);
        if copies > 1 {
            // Up to half of what repeats, a longer part is only several copies of this one.
            covered = body.len() - (body.len() - first) / 2;
        }
        if copies < LOOP_COPIES {
            continue;
        }
        let length = utf16_len(&body[first..]);
        if length < PROSE_LOOP_UNITS || (length < LOOP_UNITS && !is_prose(part)) {
            continue;
        }
        // Reads the whole text, so it comes last.
        if length >= CODE_LOOP_UNITS || !ends_in_code(body) {
            return Some(looped(
                part.to_string(),
                Some(copies),
                body[..first + part.len()].to_string(),
            ));
        }
    }
    None
}

/// How often `part` stands at the end of `body` in a row, space between the copies aside, and where the first begins.
fn count_copies(body: &str, part: &str) -> (usize, usize) {
    let mut copies = 1;
    let mut first = body.len() - part.len();
    while let Some(before) = trim_end_js(&body[..first]).strip_suffix(part) {
        first = before.len();
        copies += 1;
    }
    (copies, first)
}

/// Plain words. A bracket, an equals sign or a semicolon marks code, and a bar marks a table.
fn is_prose(part: &str) -> bool {
    let plain = |c: char| {
        c.is_alphabetic()
            || c.is_numeric()
            || is_js_space(c)
            || ".,!?:'\"*#-".contains(c)
            || matches!(
                c,
                '\u{2013}'
                    | '\u{2014}'
                    | '\u{2018}'
                    | '\u{2019}'
                    | '\u{201C}'
                    | '\u{201D}'
                    | '\u{2026}'
            )
            || matches!(c, '\u{3000}'..='\u{303F}' | '\u{FF00}'..='\u{FF0F}' | '\u{FF1A}' | '\u{FF1F}')
    };
    part.chars().all(plain) && different_words(part) >= PROSE_WORDS
}

/// Chinese and Japanese put no spaces between words, so each character counts as one.
fn different_words(unit: &str) -> usize {
    let alone = |c: char| matches!(c, '\u{3040}'..='\u{30FF}' | '\u{3400}'..='\u{9FFF}');
    let spaced = unit
        .split(|c: char| alone(c) || !c.is_alphabetic())
        .filter(|word| !word.is_empty());
    let single = unit
        .char_indices()
        .filter(|&(_, c)| alone(c))
        .map(|(at, c)| &unit[at..at + c.len_utf8()]);
    spaced.chain(single).collect::<HashSet<_>>().len()
}

/// Whether the text ends inside a code block or a tool call, where a line may well repeat and a wrong stop loses a file.
fn ends_in_code(text: &str) -> bool {
    let is_fence = |line: &&str| trim_start_js(line).starts_with("```");
    has_tool_marker(text) || text.split('\n').filter(is_fence).count() % 2 == 1
}
