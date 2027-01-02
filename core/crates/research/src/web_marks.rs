//! Turns the marks a model writes after a statement, such as [s1], into marks checked against the pages read in this
//! turn. `app/src/research/webMarks.ts` is the same code; `shared/fixtures/research/webMarks.json` holds both to it.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::ops::Range;
use std::sync::LazyLock;

use fancy_regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use crate::normalize::is_js_space;
use crate::passages::{
    NOT_ABBREVIATED, PreparedPage, ReadPage, find_passage, pattern, prepare_page,
};

/// A page this reply read, kept on its step for the marks and the line of sources under the answer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CitedPage {
    pub id: String,
    pub title: String,
    /// The address that answered. The site is named by it, never by what the page calls itself.
    pub url: String,
    /// What each mark on this page stands on: mark s2.1 on `passages[0]`. Empty when no statement could be checked.
    pub passages: Vec<Vec<String>>,
}

/// The passages behind each page's marks, by the page's id: `[s2.1]` shows `cited["s2"][0]`.
pub type Passages = BTreeMap<String, Vec<Vec<String>>>;

/// What the reply shows, and the passages behind its marks.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct SettledMarks {
    pub text: String,
    pub cited: Passages,
}

/// One mark or several side by side, "[s1, s2]" or "[s1][s2]", but not a Markdown link.
static MARK: LazyLock<Regex> = LazyLock::new(|| {
    let one = r"\[s[0-9]+(?:\.[0-9]+)?(?:[ \t]*[,;][ \t]*s[0-9]+(?:\.[0-9]+)?)*\]";
    pattern(&format!(r"[ \t]*({one}(?:[ \t]*{one})*)(?!\()"))
});
static PAGE_ID: LazyLock<Regex> = LazyLock::new(|| pattern("s[0-9]+"));
/// A mark still being written, at the end of the text, or the space before one.
static OPEN_MARK: LazyLock<Regex> = LazyLock::new(|| pattern(r"[ \t]*(?:\[(?:s[0-9.,; \ts]*)?)?$"));
/// The same in a reply that was stopped or reached its limit there.
static CUT_MARK: LazyLock<Regex> = LazyLock::new(|| pattern(r"[ \t]*\[s[0-9][0-9.,; \ts]*$"));
/// Not before a small letter: "Crumb Inc. was founded" goes on.
static SENTENCE_END: LazyLock<Regex> = LazyLock::new(|| {
    let behind = r#"["”’»)*_]*(?=\s|$)(?!\s+\p{Ll})"#;
    pattern(&format!("[.!?…]+{}{behind}", *NOT_ABBREVIATED))
});
static CODE_OPENING: LazyLock<Regex> =
    LazyLock::new(|| pattern(r"(?:^|\n)[ \t]*(`{3,}|~{3,})|(`+)"));
/// A following sentence longer than this is not waited for, so a stream never stands still for long.
const MAX_WAIT_CHARS: usize = 200;

#[derive(Debug, Clone)]
struct Source {
    id: String,
    passages: Vec<String>,
}

#[derive(Debug, Clone)]
struct Mark {
    /// Where it stands in the output, which holds no marks yet.
    at: usize,
    sources: Vec<Source>,
}

/// Where the closing fence or backtick run after `from` ends.
fn code_end(text: &str, from: usize, fence: &str, is_block: bool) -> Option<usize> {
    let mark = fence.chars().next()?;
    if is_block {
        let mut at = from;
        while let Some(newline) = text[at..].find('\n') {
            at += newline + 1;
            let line = text[at..].split('\n').next().unwrap_or_default();
            let inner = line.trim_matches([' ', '\t']);
            if inner.len() >= fence.len() && inner.chars().all(|found| found == mark) {
                return Some(at + line.len());
            }
        }
        return None;
    }
    let mut at = from;
    while let Some(start) = text[at..].find('`') {
        let start = at + start;
        let run = text[start..].len() - text[start..].trim_start_matches('`').len();
        if run == fence.len() {
            return Some(start + run);
        }
        at = start + run;
    }
    None
}

/// Where code is, fenced or in backticks: a bracket in there is code. An open one runs to the end.
fn code_spans(text: &str) -> Vec<Range<usize>> {
    let mut spans = Vec::new();
    let mut from = 0;
    while let Ok(Some(found)) = CODE_OPENING.captures_from_pos(text, from) {
        let (fence, is_block) = match (found.get(1), found.get(2)) {
            (Some(block), _) => (block, true),
            (None, Some(inline)) => (inline, false),
            (None, None) => break,
        };
        let open_end = if is_block { text.len() } else { fence.end() };
        let end = code_end(text, fence.end(), fence.as_str(), is_block).unwrap_or(open_end);
        spans.push(fence.start()..end);
        from = end.max(fence.end());
    }
    spans
}

fn utf16_len(text: &str) -> usize {
    text.encode_utf16().count()
}

/// Where the sentence that ends the text starts, in the paragraph, list item or table row that starts at `block`.
fn sentence_start(text: &str, block: usize) -> usize {
    let line = text[block..].trim_end_matches(is_js_space);
    let ends = SENTENCE_END.find_iter(line).flatten().map(|end| end.end());
    block + ends.filter(|end| *end < line.len()).last().unwrap_or(0)
}

/// Where the first sentence of `line` ends, or the whole line.
fn first_sentence_end(line: &str) -> usize {
    match SENTENCE_END.find(line) {
        Ok(Some(end)) => end.end(),
        _ => line.len(),
    }
}

pub struct WebMarks {
    pages: HashMap<String, PreparedPage>,
    ids: HashMap<String, String>,
    found: HashMap<(String, String), Option<String>>,
    /// The passages of the marks in the text that is finished, which later passes number on from.
    kept: Passages,
    earlier: usize,
}

impl WebMarks {
    /// `earlier` is how many pages the chat's earlier replies read: ids go on from there, so an old mark never names a
    /// new page.
    pub fn new(earlier: usize) -> Self {
        Self {
            pages: HashMap::new(),
            ids: HashMap::new(),
            found: HashMap::new(),
            kept: Passages::new(),
            earlier,
        }
    }

    /// Keeps a page read in this turn and gives its id. A further part of the same page keeps the id.
    pub fn add(&mut self, page: &ReadPage) -> String {
        let next = format!("s{}", self.earlier + self.pages.len() + 1);
        let id = self.ids.entry(page.url.clone()).or_insert(next).clone();
        let prepared = prepare_page(page);
        match self.pages.get_mut(&id) {
            Some(held) => held.append(prepared),
            None => {
                self.pages.insert(id.clone(), prepared);
            }
        }
        self.found.clear();
        id
    }

    fn passage_for(&mut self, statement: &str, id: &str) -> Option<String> {
        let page = self.pages.get(id)?;
        self.found
            .entry((id.to_owned(), statement.to_owned()))
            .or_insert_with(|| find_passage(statement, page))
            .clone()
    }

    /// The text with only checked marks. While `streaming`, what could still change is held back from the end.
    /// Finished text is remembered, so call it once for each piece the model wrote.
    pub fn settle(&mut self, raw: &str, streaming: bool) -> SettledMarks {
        if self.pages.len() + self.earlier == 0 {
            return SettledMarks {
                text: raw.to_owned(),
                cited: self.kept.clone(),
            };
        }
        let code = code_spans(raw);
        let in_code = |at: usize| code.iter().any(|span| span.contains(&at));

        let mut source = raw;
        let open_mark = if streaming { &OPEN_MARK } else { &CUT_MARK };
        if let Ok(Some(open)) = open_mark.find(raw)
            && !in_code(open.start())
        {
            source = &raw[..open.start()];
        }

        let mut text = String::new();
        let mut from = 0;
        let mut last_mark = 0;
        let mut marks = Vec::new();
        for found in MARK.captures_iter(source).flatten() {
            let (Some(whole), Some(refs)) = (found.get(0), found.get(1)) else {
                continue;
            };
            // "[s1]: https://…" on a line of its own is the address of a Markdown link.
            let before = source[..refs.start()].rsplit('\n').next();
            let is_address = source[whole.end()..].starts_with(':')
                && before.is_none_or(|line| line.trim_matches([' ', '\t']).is_empty());
            if is_address || in_code(refs.start()) {
                continue;
            }
            text.push_str(&source[from..whole.start()]);
            from = whole.end();
            // "free [s1]." reads as "free." and then the mark.
            let rest = &source[from..];
            let stop = rest.len() - rest.trim_start_matches(['.', '!', '?', '…']).len();
            text.push_str(&rest[..stop]);
            from += stop;
            let block = text.rfind('\n').map_or(0, |newline| newline + 1);
            let start = sentence_start(&text, block);
            // Each half of "A [s1] and B [s2]" may stand on a page of its own.
            let mut statements = vec![text[start..].to_owned()];
            if last_mark > start && last_mark < text.len() {
                statements.push(text[last_mark..].to_owned());
            }
            last_mark = text.len();
            let mut seen = HashSet::new();
            let mut sources = Vec::new();
            for id in PAGE_ID.find_iter(refs.as_str()).flatten() {
                let id = id.as_str();
                if !seen.insert(id) {
                    continue;
                }
                let passage = statements
                    .iter()
                    .find_map(|statement| self.passage_for(statement, id));
                if let Some(passage) = passage {
                    sources.push(Source {
                        id: id.to_owned(),
                        passages: vec![passage],
                    });
                }
            }
            if !sources.is_empty() {
                marks.push(Mark {
                    at: text.len(),
                    sources,
                });
            }
        }
        text.push_str(&source[from..]);
        let (marks, end) = joined(&text, marks, streaming);
        let settled = self.write(&text, &marks, end, streaming);
        if !streaming {
            self.kept = settled.cited.clone();
        }
        settled
    }

    fn write(&self, text: &str, marks: &[Mark], end: usize, streaming: bool) -> SettledMarks {
        let mut cited = self.kept.clone();
        let mut out = String::new();
        let mut from = 0;
        for mark in marks {
            out.push_str(&text[from..mark.at]);
            // Held back with the sentence it might move behind.
            if streaming && mark.at == end {
                return SettledMarks { text: out, cited };
            }
            let refs: Vec<String> = mark
                .sources
                .iter()
                .map(|source| {
                    let passages = cited.entry(source.id.clone()).or_default();
                    passages.push(source.passages.clone());
                    format!("{}.{}", source.id, passages.len())
                })
                .collect();
            out.push_str(&format!(" [{}]", refs.join(",")));
            from = mark.at;
        }
        out.push_str(&text[from..end]);
        SettledMarks { text: out, cited }
    }
}

/// Puts the passages behind a page's marks on the step that read it, given the step's further fields.
pub fn keep_passages(cited: &Passages, step: &mut Map<String, Value>) {
    let Some(page) = step.get_mut("cited") else {
        return;
    };
    let id = page["id"].as_str().unwrap_or_default();
    if let Some(passages) = cited.get(id) {
        page["passages"] = json!(passages);
    }
}

/// The highest page id the steps of the chat's replies hold, for [`WebMarks::new`].
pub fn pages_read<'a>(steps: impl Iterator<Item = &'a Map<String, Value>>) -> usize {
    steps
        .filter_map(|step| {
            step.get("cited")?["id"]
                .as_str()?
                .strip_prefix('s')?
                .parse()
                .ok()
        })
        .max()
        .unwrap_or(0)
}

/// Two sentences in a row from the same page need one mark, at the end of the second. Also gives where the text that
/// can no longer change ends.
fn joined(text: &str, mut marks: Vec<Mark>, streaming: bool) -> (Vec<Mark>, usize) {
    let mut kept = Vec::new();
    let mut end = text.len();
    let written = text.trim_end_matches(is_js_space).len();
    for index in 0..marks.len() {
        let mark = marks[index].clone();
        let line = text[mark.at..].split('\n').next().unwrap_or_default();
        let next_end = mark.at + first_sentence_end(line);
        let next_chars = utf16_len(&text[mark.at..next_end]);
        let Some(next) = marks.get_mut(index + 1) else {
            // The next sentence may still turn out to carry the mark for both.
            if streaming && next_end >= written && utf16_len(line) <= MAX_WAIT_CHARS {
                end = mark.at;
            }
            kept.push(mark);
            continue;
        };
        if next.at == mark.at {
            let mut sources = mark.sources;
            for source in &next.sources {
                if !sources.iter().any(|held| held.id == source.id) {
                    sources.push(source.clone());
                }
            }
            next.sources = sources;
            continue;
        }
        let same_pages = mark.sources.len() == next.sources.len()
            && (mark.sources.iter().zip(&next.sources)).all(|(one, other)| one.id == other.id);
        if same_pages && next.at == next_end && next_chars <= MAX_WAIT_CHARS {
            for (held, source) in mark.sources.into_iter().zip(&mut next.sources) {
                let mut passages = held.passages;
                for passage in source.passages.drain(..) {
                    if !passages.contains(&passage) {
                        passages.push(passage);
                    }
                }
                source.passages = passages;
            }
            continue;
        }
        kept.push(mark);
    }
    (kept, end)
}
