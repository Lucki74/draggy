//! Checks that quotes attributed to a source appear in its page, as `citations.ts` does, and checks a report's
//! `[n1]` citations against the notes they name.

use std::collections::{BTreeSet, HashMap};

use draggy_js::words::{word_count, word_parts};
use serde::{Deserialize, Serialize};

use crate::normalize::{STOP_WORDS, normalise_for_match, truncate_chars};
use crate::types::{NoteConfidence, ResearchNote};

pub const MIN_QUOTE_WORDS: usize = 3;
pub const MAX_PAGE_CHARS: usize = 400_000;
pub const DEFAULT_NEAR_THRESHOLD: f64 = 0.6;
/// Claims this alike, by content-word Jaccard, are the same note said twice.
pub const DUPLICATE_CLAIM_SIMILARITY: f64 = 0.85;
/// Shorter claims share too many words by chance for the similarity test to mean anything.
pub const MIN_CLAIM_CONTENT_WORDS: usize = 4;
/// A report sentence with fewer words is a label or a transition, not a claim that needs a source.
pub const MIN_FACT_WORDS: usize = 5;
/// The share of factual sentences that must carry a citation for a report to pass.
pub const MIN_CITATION_RECALL: f64 = 0.8;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum CitationVerdict {
    Verified,
    Near,
    Unverified,
}

fn split_words(normalised: &str) -> Vec<&str> {
    normalised
        .split(' ')
        .filter(|word| !word.is_empty())
        .collect()
}

/// Shorter quotes stand on many pages by chance, so they prove nothing.
fn is_long_enough(quote: &str) -> bool {
    word_count(&normalise_for_match(quote)) >= MIN_QUOTE_WORDS
}

/// True when the quote appears verbatim in the page as whole words after normalisation.
pub fn quote_appears(quote: &str, page: &str) -> bool {
    // Space padding stops a short quote from matching inside a longer word.
    let padded = |text| format!(" {} ", word_parts(&normalise_for_match(text)).join(" "));
    is_long_enough(quote) && padded(page).contains(&padded(quote))
}

/// The longest contiguous run of quote words found in the page, as a share of the quote.
pub fn best_match_ratio(quote: &str, page: &str) -> f64 {
    const MAX_QUOTE_CHARS: usize = 4_000;
    let normal_quote = normalise_for_match(truncate_chars(quote, MAX_QUOTE_CHARS));
    let quote_words = word_parts(&normal_quote);
    if quote_words.is_empty() {
        return 0.0;
    }
    // Capped so a huge scraped page cannot make the quadratic scan run for seconds.
    let normal_page = normalise_for_match(truncate_chars(page, MAX_PAGE_CHARS));
    let mut places: HashMap<&str, Vec<usize>> = HashMap::new();
    for (place, word) in quote_words.iter().enumerate() {
        places.entry(word).or_default().push(place);
    }
    // For the page word at hand, each place it has in the quote with the length of the run that ends there.
    let mut runs: Vec<(usize, usize)> = Vec::new();
    let mut best = 0;
    for word in word_parts(&normal_page) {
        let mut before = std::mem::take(&mut runs).into_iter().peekable();
        for &place in places.get(word).into_iter().flatten() {
            while before.next_if(|(earlier, _)| earlier + 1 < place).is_some() {}
            let run = before
                .next_if(|(earlier, _)| earlier + 1 == place)
                .map_or(1, |(_, length)| length + 1);
            best = best.max(run);
            runs.push((place, run));
        }
    }
    best as f64 / quote_words.len() as f64
}

/// Verified when the quote appears verbatim, near when most of its words do, otherwise unverified.
pub fn judge_citation(quote: &str, page: &str, near_threshold: f64) -> CitationVerdict {
    if quote_appears(quote, page) {
        return CitationVerdict::Verified;
    }
    if !is_long_enough(quote) {
        return CitationVerdict::Unverified;
    }
    if best_match_ratio(quote, page) >= near_threshold {
        CitationVerdict::Near
    } else {
        CitationVerdict::Unverified
    }
}

/// Judges every note against the page of its source, in note order. A missing page is unverified.
pub fn verify_notes(
    notes: &[ResearchNote],
    pages: &HashMap<String, String>,
) -> Vec<(String, CitationVerdict)> {
    notes
        .iter()
        .map(|note| {
            let verdict = pages
                .get(&note.source_id)
                .map_or(CitationVerdict::Unverified, |page| {
                    judge_citation(&note.quote, page, DEFAULT_NEAR_THRESHOLD)
                });
            (note.id.clone(), verdict)
        })
        .collect()
}

fn content_words(text: &str) -> BTreeSet<String> {
    split_words(&normalise_for_match(text))
        .into_iter()
        .filter(|word| !STOP_WORDS.contains(word))
        .map(str::to_owned)
        .collect()
}

/// The note `candidate` repeats: the same quote for the same sub-question and source, or a claim that
/// only rewords an earlier one from the same source. Another source saying the same thing corroborates it.
pub fn is_duplicate_note<'a>(
    notes: &'a [ResearchNote],
    candidate: &ResearchNote,
) -> Option<&'a ResearchNote> {
    let quote = normalise_for_match(&candidate.quote);
    let claim = content_words(&candidate.claim);
    notes.iter().find(|note| {
        let same_quote = note.sub_question == candidate.sub_question
            && note.source_id == candidate.source_id
            && normalise_for_match(&note.quote) == quote;
        same_quote
            || note.source_id == candidate.source_id && {
                let other = content_words(&note.claim);
                let shared = claim.intersection(&other).count();
                let union = claim.union(&other).count();
                claim.len() >= MIN_CLAIM_CONTENT_WORDS
                    && other.len() >= MIN_CLAIM_CONTENT_WORDS
                    && shared as f64 / union as f64 >= DUPLICATE_CLAIM_SIMILARITY
            }
    })
}

/// One prose sentence of a report and the citation tokens attached to it, such as `n1` or `s2`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReportSentence {
    pub text: String,
    pub refs: Vec<String>,
}

impl ReportSentence {
    /// A sentence that states something a source should back: long enough, and not a question or a list lead-in.
    pub fn is_factual(&self) -> bool {
        word_count(&self.text) >= MIN_FACT_WORDS && !self.text.ends_with(['?', ':', '？', '：'])
    }
}

enum Segment {
    Text(String),
    Refs(Vec<String>),
}

/// `n1`, `s2`: lowercase `n` or `s` followed by digits. Anything else in brackets (such as `[RFC7231]`) is prose.
fn is_ref_token(token: &str) -> bool {
    let bytes = token.as_bytes();
    bytes.len() > 1
        && matches!(bytes[0], b'n' | b's')
        && bytes[1..].iter().all(|byte| byte.is_ascii_digit())
}

fn citation_group(inner: &str) -> Option<Vec<String>> {
    let tokens: Vec<String> = inner
        .split([',', ';'])
        .map(|token| token.trim().to_owned())
        .collect();
    tokens
        .iter()
        .all(|token| is_ref_token(token))
        .then_some(tokens)
}

/// Splits one paragraph into prose and citation groups, skipping inline code and link targets.
fn segments(unit: &str) -> Vec<Segment> {
    let characters: Vec<char> = unit.chars().collect();
    let mut segments = Vec::new();
    let mut text = String::new();
    let mut at = 0;
    while at < characters.len() {
        let character = characters[at];
        if character == '`' {
            let run = characters[at..]
                .iter()
                .take_while(|mark| **mark == '`')
                .count();
            let close = (at + run..characters.len()).find(|start| {
                characters[*start..]
                    .iter()
                    .take_while(|mark| **mark == '`')
                    .count()
                    == run
                    && (*start == 0 || characters[*start - 1] != '`')
            });
            if let Some(close) = close {
                text.extend(&characters[at + run..close]);
                at = close + run;
                continue;
            }
        }
        if character == '['
            && let Some(offset) = characters[at + 1..].iter().position(|mark| *mark == ']')
        {
            let close = at + 1 + offset;
            let inner: String = characters[at + 1..close].iter().collect();
            if characters.get(close + 1) == Some(&'(') {
                let mut depth = 0usize;
                let end = (close + 1..characters.len()).find(|index| {
                    match characters[*index] {
                        '(' => depth += 1,
                        ')' => depth -= 1,
                        _ => {}
                    }
                    depth == 0
                });
                if let Some(end) = end {
                    text.push_str(&inner);
                    at = end + 1;
                    continue;
                }
            } else if let Some(tokens) = citation_group(&inner) {
                segments.push(Segment::Text(std::mem::take(&mut text)));
                segments.push(Segment::Refs(tokens));
                at = close + 1;
                continue;
            }
        }
        text.push(character);
        at += 1;
    }
    segments.push(Segment::Text(text));
    segments
}

fn has_words(text: &str) -> bool {
    text.chars().any(char::is_alphanumeric)
}

fn close_sentence(sentences: &mut Vec<ReportSentence>, text: &mut String, refs: &mut Vec<String>) {
    let joined = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if has_words(&joined) || !refs.is_empty() {
        sentences.push(ReportSentence {
            text: joined,
            refs: std::mem::take(refs),
        });
    }
    text.clear();
}

/// Breaks a paragraph into sentences. A citation after the full stop belongs to the sentence before it.
fn sentences_of(unit: &str, sentences: &mut Vec<ReportSentence>) {
    let first = sentences.len();
    let mut text = String::new();
    let mut refs = Vec::new();
    for segment in segments(unit) {
        match segment {
            Segment::Refs(tokens) => {
                let earlier = sentences.len() > first;
                match sentences.last_mut() {
                    Some(previous) if earlier && !has_words(&text) => previous.refs.extend(tokens),
                    _ => refs.extend(tokens),
                }
            }
            Segment::Text(prose) => {
                let mut characters = prose.chars().peekable();
                while let Some(character) = characters.next() {
                    text.push(character);
                    let ends = matches!(character, '.' | '!' | '?')
                        && characters.peek().is_none_or(|next| next.is_whitespace())
                        || matches!(character, '。' | '！' | '？');
                    if ends {
                        close_sentence(sentences, &mut text, &mut refs);
                    }
                }
            }
        }
    }
    close_sentence(sentences, &mut text, &mut refs);
}

fn fence_of(line: &str) -> Option<(char, usize, bool)> {
    let trimmed = line.trim_start();
    let mark = ['`', '~']
        .into_iter()
        .find(|mark| trimmed.starts_with(&mark.to_string().repeat(3)))?;
    let count = trimmed.chars().take_while(|ch| *ch == mark).count();
    let rest = trimmed[count..].trim();
    Some((mark, count, !rest.is_empty()))
}

fn list_item(line: &str) -> Option<&str> {
    let trimmed = line.trim_start();
    if let Some(rest) = trimmed.strip_prefix(['-', '*', '+', '>'])
        && (rest.is_empty() || rest.starts_with(' '))
    {
        return Some(rest);
    }
    let digits = trimmed.len()
        - trimmed
            .trim_start_matches(|character: char| character.is_ascii_digit())
            .len();
    let rest = trimmed[digits..].strip_prefix(['.', ')'])?;
    (digits > 0 && (rest.is_empty() || rest.starts_with(' '))).then_some(rest)
}

fn is_source_list(heading: &str) -> bool {
    let title = heading
        .trim_start_matches('#')
        .trim()
        .trim_end_matches(':')
        .to_lowercase();
    matches!(title.as_str(), "sources" | "references")
}

/// Every prose sentence of a Markdown report with its citations, in order. Code blocks, headings, link
/// targets and a trailing Sources or References section are skipped.
pub fn parse_report_citations(report: &str) -> Vec<ReportSentence> {
    let mut sentences = Vec::new();
    let mut paragraph = String::new();
    let mut fence: Option<(char, usize)> = None;
    for line in report.lines() {
        if let Some((open_mark, open_len)) = fence {
            if let Some((mark, len, has_info)) = fence_of(line)
                && mark == open_mark
                && len >= open_len
                && !has_info
            {
                fence = None;
            }
            continue;
        }
        if let Some((mark, len, _)) = fence_of(line) {
            sentences_of(&std::mem::take(&mut paragraph), &mut sentences);
            fence = Some((mark, len));
            continue;
        }
        let trimmed = line.trim();
        if trimmed.starts_with('#') {
            sentences_of(&std::mem::take(&mut paragraph), &mut sentences);
            if is_source_list(trimmed) {
                return sentences;
            }
            continue;
        }
        if trimmed.is_empty() {
            sentences_of(&std::mem::take(&mut paragraph), &mut sentences);
        } else if let Some(item) = list_item(line) {
            sentences_of(&std::mem::take(&mut paragraph), &mut sentences);
            paragraph.push_str(item);
        } else if trimmed.starts_with('|') {
            sentences_of(&std::mem::take(&mut paragraph), &mut sentences);
            sentences_of(&trimmed.replace('|', " "), &mut sentences);
        } else {
            paragraph.push(' ');
            paragraph.push_str(trimmed);
        }
    }
    sentences_of(&paragraph, &mut sentences);
    sentences
}

/// What a report's citations add up to against the run's notes.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReportCheck {
    /// Every citation token in the report, repeats included.
    pub citations: usize,
    /// Tokens naming a note whose quote was verified on its page.
    pub supported: usize,
    /// Note ids no note has, such as `n99`.
    pub dangling: Vec<String>,
    /// Tokens that are not note ids, such as a source id `s1`.
    pub malformed: Vec<String>,
    /// Notes cited whose quote was not found on the page.
    pub unverified: Vec<String>,
    /// Notes cited that are disputed or in a recorded contradiction; allowed, but the report should say so.
    pub disputed: Vec<String>,
    /// Factual sentences without a citation.
    pub uncited: Vec<String>,
    pub citation_precision: f64,
    pub citation_recall: f64,
    pub passed: bool,
}

fn push_once(list: &mut Vec<String>, value: &str) {
    if !list.iter().any(|seen| seen == value) {
        list.push(value.to_owned());
    }
}

/// Checks every citation of a report against the notes: precision is supported tokens over all tokens,
/// recall is cited factual sentences over factual sentences.
pub fn verify_report(report: &str, notes: &[ResearchNote]) -> ReportCheck {
    let mut check = ReportCheck::default();
    let mut factual = 0usize;
    let mut cited_factual = 0usize;
    for sentence in parse_report_citations(report) {
        if sentence.is_factual() {
            factual += 1;
            if sentence.refs.is_empty() {
                check.uncited.push(sentence.text.clone());
            } else {
                cited_factual += 1;
            }
        }
        for token in &sentence.refs {
            check.citations += 1;
            let is_note_id = token.strip_prefix('n').is_some_and(|digits| {
                !digits.is_empty() && digits.bytes().all(|byte| byte.is_ascii_digit())
            });
            if !is_note_id {
                push_once(&mut check.malformed, token);
                continue;
            }
            let Some(note) = notes.iter().find(|note| note.id == *token) else {
                push_once(&mut check.dangling, token);
                continue;
            };
            if note.confidence == NoteConfidence::Disputed || !note.contradicts.is_empty() {
                push_once(&mut check.disputed, token);
            }
            if note.verified == Some(true) {
                check.supported += 1;
            } else {
                push_once(&mut check.unverified, token);
            }
        }
    }
    check.citation_precision = if check.citations == 0 {
        0.0
    } else {
        check.supported as f64 / check.citations as f64
    };
    check.citation_recall = if factual == 0 {
        1.0
    } else {
        cited_factual as f64 / factual as f64
    };
    check.passed = check.citations > 0
        && check.dangling.is_empty()
        && check.malformed.is_empty()
        && check.unverified.is_empty()
        && check.citation_recall >= MIN_CITATION_RECALL;
    check
}
