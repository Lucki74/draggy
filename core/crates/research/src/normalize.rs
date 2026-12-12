//! Text and URL normalisation shared by the run and the citation checks, matching `run.ts` and `citations.ts`.

use serde_json::Value;
use unicode_normalization::UnicodeNormalization;
use url::Url;

use crate::types::{Depth, ResearchPlan, SourceKind};

/// Filler words a query key drops, exactly the `STOP_WORDS` of `run.ts`.
pub const STOP_WORDS: [&str; 28] = [
    "a", "an", "and", "are", "as", "at", "be", "by", "for", "from", "how", "in", "is", "it", "of",
    "on", "or", "the", "to", "what", "when", "where", "which", "who", "why", "with", "vs",
    "versus",
];

/// Question words a topic label skips, exactly the `FILLER` of `run.ts`.
pub const FILLER: [&str; 34] = [
    "what", "which", "how", "why", "when", "where", "who", "whom", "whose", "is", "are", "was",
    "were", "does", "do", "did", "can", "could", "should", "would", "will", "the", "a", "an", "of",
    "for", "to", "in", "on", "and", "or", "its", "their", "there",
];

/// JavaScript's `\s`: Unicode White_Space without U+0085, plus the byte order mark.
pub fn is_js_space(character: char) -> bool {
    character == '\u{feff}' || (character.is_whitespace() && character != '\u{85}')
}

/// JavaScript's `[\p{L}\p{N}]`, close enough for text after NFKC.
fn is_word_char(character: char) -> bool {
    character.is_alphanumeric()
}

/// JavaScript's `trim`, which strips the same characters `\s` matches.
pub fn js_trim(text: &str) -> &str {
    text.trim_matches(is_js_space)
}

fn split_js_space(text: &str) -> impl Iterator<Item = &str> {
    text.split(is_js_space).filter(|word| !word.is_empty())
}

fn is_dash(character: char) -> bool {
    matches!(
        character,
        '\u{2010}' | '\u{2011}' | '\u{2012}' | '\u{2013}' | '\u{2014}' | '\u{2015}' | '\u{2212}'
    )
}

fn is_single_quote(character: char) -> bool {
    matches!(
        character,
        '\'' | '\u{2018}' | '\u{2019}' | '\u{201A}' | '\u{201B}' | '\u{2032}'
    )
}

fn is_double_quote(character: char) -> bool {
    matches!(
        character,
        '\u{201C}' | '\u{201D}' | '\u{201E}' | '\u{201F}' | '\u{2033}'
    )
}

/// Lowercase letters, digits and single spaces, so typography cannot break a quote match.
pub fn normalise_for_match(text: &str) -> String {
    let lowered = text.nfkc().collect::<String>().to_lowercase();
    let spaced: String = lowered
        .chars()
        .filter(|character| !is_single_quote(*character))
        .map(|character| {
            if is_double_quote(character)
                || is_dash(character)
                || !(is_word_char(character) || is_js_space(character))
            {
                ' '
            } else {
                character
            }
        })
        .collect();
    split_js_space(&spaced).collect::<Vec<_>>().join(" ")
}

/// Word order, case, punctuation and filler words do not make a new query.
pub fn normalise_query(query: &str) -> String {
    let lowered = query.nfkc().collect::<String>().to_lowercase();
    let spaced: String = lowered
        .chars()
        .map(|character| {
            if is_word_char(character) || is_js_space(character) {
                character
            } else {
                ' '
            }
        })
        .collect();
    let mut words: Vec<&str> = split_js_space(&spaced)
        .filter(|word| !STOP_WORDS.contains(word))
        .collect();
    words.sort_unstable();
    words.dedup();
    words.join(" ")
}

fn is_tracking_param(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    lower.starts_with("utm_")
        || matches!(
            lower.as_str(),
            "fbclid" | "gclid" | "ref" | "ref_src" | "mc_cid" | "mc_eid"
        )
}

/// The TypeScript `sourceKey`: the same page reached through tracking links or a trailing slash is one source.
pub fn canonical_url(url: &str) -> String {
    let Ok(mut parsed) = Url::parse(url) else {
        return js_trim(url).to_owned();
    };
    parsed.set_fragment(None);
    let pairs: Vec<(String, String)> = parsed.query_pairs().into_owned().collect();
    let kept: Vec<&(String, String)> = pairs
        .iter()
        .filter(|(name, _)| !is_tracking_param(name))
        .collect();
    if kept.len() != pairs.len() {
        if kept.is_empty() {
            parsed.set_query(None);
        } else {
            let query = url::form_urlencoded::Serializer::new(String::new())
                .extend_pairs(kept)
                .finish();
            parsed.set_query(Some(&query));
        }
    }
    let path = parsed.path();
    let path = if path.chars().count() > 1 {
        path.trim_end_matches('/')
    } else {
        path
    };
    let host = parsed.host_str().unwrap_or("").to_lowercase();
    let host = host.strip_prefix("www.").unwrap_or(&host);
    let search = parsed
        .query()
        .filter(|query| !query.is_empty())
        .map(|query| format!("?{query}"))
        .unwrap_or_default();
    format!("{host}{path}{search}")
}

/// The lowercase host of a URL, or `None` when it has none.
pub fn host_of(url: &str) -> Option<String> {
    let parsed = Url::parse(url).ok()?;
    parsed
        .host_str()
        .filter(|host| !host.is_empty())
        .map(str::to_lowercase)
}

/// A two word label drawn from a question, for plans drafted without one.
pub fn topic_of(text: &str) -> String {
    let spaced: String = text
        .chars()
        .map(|character| {
            if "?.!,;:()\"".contains(character) {
                ' '
            } else {
                character
            }
        })
        .collect();
    let words: Vec<&str> = split_js_space(&spaced).collect();
    let kept: Vec<&str> = words
        .iter()
        .copied()
        .filter(|word| !FILLER.contains(&word.to_lowercase().as_str()))
        .take(2)
        .collect();
    let label = if kept.is_empty() {
        words.iter().take(2).copied().collect::<Vec<_>>().join(" ")
    } else {
        kept.join(" ")
    };
    let mut characters = label.chars();
    match characters.next() {
        Some(first) => first.to_uppercase().chain(characters).collect(),
        None => String::new(),
    }
}

/// JavaScript's `String(value ?? "")` for the shapes a tool argument takes.
fn js_string(value: Option<&Value>) -> String {
    match value {
        None | Some(Value::Null) => String::new(),
        Some(Value::String(text)) => text.clone(),
        Some(Value::Array(items)) => items
            .iter()
            .map(|item| js_string(Some(item)))
            .collect::<Vec<_>>()
            .join(","),
        Some(Value::Object(_)) => "[object Object]".to_owned(),
        Some(other) => other.to_string(),
    }
}

fn js_strings(value: Option<&Value>, split: impl Fn(&str) -> Vec<String>) -> Vec<String> {
    match value {
        Some(Value::Array(items)) => items.iter().map(|item| js_string(Some(item))).collect(),
        other => split(&js_string(other)),
    }
}

/// Drops a leading `-`, `*`, `1.` or `1)` list marker, as `^\s*(?:[-*]|\d+[.)])\s*` does.
fn strip_list_marker(line: &str) -> &str {
    let rest = line.trim_start_matches(is_js_space);
    let after = if let Some(stripped) = rest.strip_prefix(['-', '*']) {
        Some(stripped)
    } else {
        let digits = rest.len()
            - rest
                .trim_start_matches(|character: char| character.is_ascii_digit())
                .len();
        (digits > 0)
            .then(|| rest[digits..].strip_prefix(['.', ')']))
            .flatten()
    };
    match after {
        Some(stripped) => stripped.trim_start_matches(is_js_space),
        None => line,
    }
}

/// `Topic | question` puts a short label before the question, as `^([^|]{1,40}?)\s*\|\s*(.+)$` reads it.
fn split_topic(bare: &str) -> Option<(&str, &str)> {
    let (before, after) = bare.split_once('|')?;
    let label = before.trim_end_matches(is_js_space);
    let line_break = |character: char| matches!(character, '\n' | '\r' | '\u{2028}' | '\u{2029}');
    let fits = !before.is_empty() && label.chars().count() <= 40;
    (fits && !after.is_empty() && !after.contains(line_break))
        .then(|| (label, after.trim_start_matches(is_js_space)))
}

/// Trims the plan to what the depth allows, so a model that drafts twelve questions still fits the budget.
pub fn read_plan(raw: &Value) -> Option<ResearchPlan> {
    let question = js_trim(&js_string(raw.get("question"))).to_owned();
    if question.is_empty() {
        return None;
    }
    let depth = raw
        .get("depth")
        .and_then(Value::as_str)
        .and_then(Depth::parse)
        .unwrap_or_default();
    let lines = js_strings(raw.get("subQuestions"), |text| {
        text.split('\n').map(str::to_owned).collect()
    });
    let given: &[Value] = raw
        .get("topics")
        .and_then(Value::as_array)
        .map_or(&[], Vec::as_slice);
    let mut pairs: Vec<(String, String)> = Vec::new();
    for (index, line) in lines.iter().enumerate() {
        let bare = js_trim(strip_list_marker(line));
        let split = split_topic(bare);
        let text = js_trim(split.map_or(bare, |(_, text)| text));
        let given_label = given
            .get(index)
            .and_then(Value::as_str)
            .map(js_trim)
            .filter(|label| !label.is_empty());
        let label = given_label.or_else(|| split.map(|(label, _)| js_trim(label)));
        if !text.is_empty() && !pairs.iter().any(|(seen, _)| seen == text) {
            let topic = match label.filter(|label| !label.is_empty()) {
                Some(label) => label.to_owned(),
                None => topic_of(text),
            };
            pairs.push((text.to_owned(), topic));
        }
    }
    pairs.truncate(depth.spec().max_questions);
    let kinds = js_strings(raw.get("sources"), |text| {
        text.split(|character: char| is_js_space(character) || character == ',')
            .map(str::to_owned)
            .collect()
    });
    let sources: Vec<SourceKind> = SourceKind::ALL
        .into_iter()
        .filter(|kind| kinds.iter().any(|given| given == kind.as_str()))
        .collect();
    let (sub_questions, topics): (Vec<String>, Vec<String>) = if pairs.is_empty() {
        (vec![question.clone()], vec![topic_of(&question)])
    } else {
        pairs.into_iter().unzip()
    };
    Some(ResearchPlan {
        question,
        sub_questions,
        topics,
        depth,
        sources: if sources.is_empty() {
            vec![SourceKind::Web]
        } else {
            sources
        },
    })
}

/// Dates arrive as the page wrote them; a full timestamp is cut to its day.
pub fn day_of(published: &str) -> String {
    let bytes = published.as_bytes();
    let is_day = bytes.len() >= 10
        && bytes[..10].iter().enumerate().all(|(i, byte)| match i {
            4 | 7 => *byte == b'-',
            _ => byte.is_ascii_digit(),
        });
    if is_day {
        published[..10].to_owned()
    } else {
        published.to_owned()
    }
}

/// The first `max` characters of `text`, never splitting one.
pub fn truncate_chars(text: &str, max: usize) -> &str {
    match text.char_indices().nth(max) {
        Some((end, _)) => &text[..end],
        None => text,
    }
}

/// `text` cut to `max` characters with an ellipsis in the last place, like the TypeScript `clip`.
pub fn clip_ellipsis(text: &str, max: usize) -> String {
    if text.chars().count() > max {
        format!("{}\u{2026}", truncate_chars(text, max.saturating_sub(1)))
    } else {
        text.to_owned()
    }
}
