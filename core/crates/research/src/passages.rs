//! Finds where a page says what a statement says. `app/src/research/passages.ts` is the same code, and
//! `shared/fixtures/research/webMarks.json` holds both to it. It compares words, so it can't see a fact turned round.

use std::collections::HashSet;
use std::sync::LazyLock;

use fancy_regex::Regex;
use unicode_normalization::UnicodeNormalization;

use crate::normalize::js_trim;

/// A page as `read_url` returned it.
#[derive(Debug, Clone, Default)]
pub struct ReadPage {
    pub url: String,
    pub title: String,
    pub site: Option<String>,
    pub published: Option<String>,
    pub text: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TokenKind {
    Word,
    Name,
    Number,
}

#[derive(Debug, Clone)]
struct Sentence {
    text: String,
    keys: HashSet<String>,
    /// The heading it stands under, which often holds the version or the year.
    heading: usize,
}

/// A page cut into sentences once, since a reply asks about it many times.
#[derive(Debug, Clone, Default)]
pub struct PreparedPage {
    sentences: Vec<Sentence>,
    /// The words of each heading; the first entry is for text above any heading.
    headings: Vec<HashSet<String>>,
    /// The words of its title, address, site and date.
    about: HashSet<String>,
}

/// The share of a statement's weight a passage must hold. Lower finds more, but also what the page doesn't say.
const MIN_SHARE: f64 = 0.55;
/// The share the passage itself must hold, as a title can hold most words of a statement about the page.
const MIN_OWN_SHARE: f64 = 0.3;
/// A fact is often spread over neighbouring sentences: "Tern T3. Flight time: 46 minutes."
const MAX_SENTENCES: usize = 3;
/// Taken off per further sentence, so the shortest passage that says it wins.
const LENGTH_COST: f64 = 0.04;
/// Names and numbers say more about what a statement is about than ordinary words.
const NAME_WEIGHT: f64 = 1.5;
const MIN_TOKENS: usize = 2;
/// Long enough for retry and retries to differ, short enough for renamed and renames to meet.
const STEM_CHARS: usize = 5;
const MAX_PASSAGE_CHARS: usize = 400;

/// English and French words too common to tell two sentences apart.
static COMMON: LazyLock<HashSet<&str>> = LazyLock::new(|| {
    "a an and are as at be been but by can did do does for from had has have he her his how i if in into is it its \
     more most no not of on or our she so than that the their them then there these they this those to too was we \
     were what when where which while who will with would you your also just now one only about after before over \
     under both each such le la les un une des du de et en est sont au aux ce cette ces dans pour par sur avec que \
     qui il elle ils elles se sa son ses ne pas plus ou"
        .split_whitespace()
        .collect()
});

pub(crate) fn pattern(source: &str) -> Regex {
    Regex::new(source).expect("the pattern is valid")
}

static TOKEN: LazyLock<Regex> = LazyLock::new(|| {
    pattern(r"\p{Nd}{1,3}(?: \p{Nd}{3})+(?!\p{Nd})|\p{Nd}+(?:[.,:]\p{Nd}+)*|[\p{L}\p{M}]+")
});
static STARTS_WITH_DIGIT: LazyLock<Regex> = LazyLock::new(|| pattern(r"^\p{Nd}"));
static STARTS_WITH_CAPITAL: LazyLock<Regex> = LazyLock::new(|| pattern(r"^\p{Lu}"));
static CAPITAL: LazyLock<Regex> = LazyLock::new(|| pattern(r"\p{Lu}"));
static THOUSANDS: LazyLock<Regex> = LazyLock::new(|| pattern(r"^[1-9][0-9]{0,2}(\.[0-9]{3})+$"));
static LINK: LazyLock<Regex> = LazyLock::new(|| pattern(r"!?\[([^\]]*)\]\([^)]*\)"));
static LINE_MARK: LazyLock<Regex> =
    LazyLock::new(|| pattern(r"^[ \t]*(?:#{1,6}|[-*+>]|[0-9]+[.)])[ \t]+"));
/// Not the underscore inside a name such as max_retries.
static EMPHASIS: LazyLock<Regex> =
    LazyLock::new(|| pattern(r"[*`]|(?<![\p{L}\p{Nd}])_|_(?![\p{L}\p{Nd}])"));
static CELL_EDGE: LazyLock<Regex> = LazyLock::new(|| pattern(r"[ \t]*\|[ \t]*"));
static LINE_ENDS: LazyLock<Regex> = LazyLock::new(|| pattern(r"^[ ·:-]+|[ ·]+$"));
static HEADING: LazyLock<Regex> = LazyLock::new(|| pattern(r"^ {0,3}#{1,6}[ \t]"));
/// Not a dot behind a title or an initial, as in "Prof. J. Brand", which doesn't end a sentence.
pub(crate) static NOT_ABBREVIATED: LazyLock<String> = LazyLock::new(|| {
    let titles = [
        "Dr", "Prof", "Mr", "Mrs", "Ms", "Sr", "Sra", "St", r"\p{Lu}",
    ];
    let behind = titles.map(|title| format!(r"(?<!(?<![\p{{L}}\p{{Nd}}]){title}\.)"));
    behind.concat()
});
static SENTENCE_GAP: LazyLock<Regex> = LazyLock::new(|| {
    let ahead = r#"[ \t]+(?=[\p{Lu}\p{Nd}"“(])"#;
    pattern(&format!("(?<=[.!?]){}{ahead}", *NOT_ABBREVIATED))
});

fn matches(regex: &Regex, text: &str) -> bool {
    regex.is_match(text).unwrap_or(false)
}

/// "58,400", "58 400" and "58.400" are one number; "1.8" and "1,8" are too.
fn number_key(raw: &str) -> String {
    let dotted = raw.replace([',', ':', ' '], ".");
    if matches(&THOUSANDS, &dotted) {
        dotted.replace('.', "")
    } else {
        dotted
    }
}

fn word_key(word: &str) -> String {
    let letters = word.chars().count();
    if letters > STEM_CHARS {
        return word.chars().take(STEM_CHARS).collect();
    }
    match word.strip_suffix('s') {
        Some(singular) if letters > 3 => singular.to_owned(),
        _ => word.to_owned(),
    }
}

fn tokens_of(text: &str) -> Vec<(TokenKind, String)> {
    let normal: String = text.nfkc().collect();
    let mut tokens = Vec::new();
    for (index, found) in TOKEN.find_iter(&normal).flatten().enumerate() {
        let raw = found.as_str();
        if matches(&STARTS_WITH_DIGIT, raw) {
            tokens.push((TokenKind::Number, number_key(raw)));
            continue;
        }
        let lower = raw.to_lowercase();
        // The first word has a capital anyway, so only a second one makes it a name.
        let is_name = matches(&STARTS_WITH_CAPITAL, raw)
            && (index > 0 || CAPITAL.find_iter(raw).flatten().count() > 1);
        if is_name || (raw.encode_utf16().count() > 1 && !COMMON.contains(lower.as_str())) {
            let kind = if is_name {
                TokenKind::Name
            } else {
                TokenKind::Word
            };
            tokens.push((kind, word_key(&lower)));
        }
    }
    tokens
}

fn keys_of(text: &str) -> HashSet<String> {
    tokens_of(text).into_iter().map(|(_, key)| key).collect()
}

/// A line of Markdown as it reads, without links, emphasis and list marks.
fn plain_line(line: &str) -> String {
    let text = LINK.replace_all(line, "$1");
    let text = LINE_MARK.replace(&text, "");
    let text = EMPHASIS.replace_all(&text, "");
    let text = CELL_EDGE.replace_all(&text, " · ");
    LINE_ENDS.replace_all(&text, "").into_owned()
}

pub fn prepare_page(page: &ReadPage) -> PreparedPage {
    let mut prepared = PreparedPage {
        headings: vec![HashSet::new()],
        ..PreparedPage::default()
    };
    for line in page.text.split('\n') {
        let plain = plain_line(line);
        if plain.is_empty() {
            continue;
        }
        if matches(&HEADING, line) {
            prepared.headings.push(keys_of(&plain));
        }
        let mut from = 0;
        let gaps = SENTENCE_GAP.find_iter(&plain).flatten();
        let mut cuts: Vec<(usize, usize)> = gaps.map(|gap| (gap.start(), gap.end())).collect();
        cuts.push((plain.len(), plain.len()));
        for (end, next) in cuts {
            let text = js_trim(&plain[from..end]);
            if !text.is_empty() {
                prepared.sentences.push(Sentence {
                    text: text.to_owned(),
                    keys: keys_of(text),
                    heading: prepared.headings.len() - 1,
                });
            }
            from = next;
        }
    }
    let about = [
        Some(page.title.as_str()),
        page.site.as_deref(),
        Some(page.url.as_str()),
        page.published.as_deref(),
    ];
    let about: Vec<&str> = about
        .into_iter()
        .flatten()
        .filter(|part| !part.is_empty())
        .collect();
    prepared.about = keys_of(&about.join(" "));
    prepared
}

impl PreparedPage {
    /// Adds a further part of the same page.
    pub fn append(&mut self, further: Self) {
        let offset = self.headings.len();
        self.headings.extend(further.headings);
        self.sentences
            .extend(further.sentences.into_iter().map(|sentence| Sentence {
                heading: sentence.heading + offset,
                ..sentence
            }));
    }
}

/// The passage that says the statement, or `None`. Every name and number has to stand in the passage, its heading or
/// the page's title: a wrong number can't be told from one worked out from the page, so neither passes.
pub fn find_passage(statement: &str, page: &PreparedPage) -> Option<String> {
    let mut wanted: Vec<(String, TokenKind)> = Vec::new();
    for (kind, key) in tokens_of(statement) {
        match wanted.iter_mut().find(|(known, _)| *known == key) {
            Some(known) if kind != TokenKind::Word => known.1 = kind,
            Some(_) => {}
            None => wanted.push((key, kind)),
        }
    }
    if wanted.len() < MIN_TOKENS {
        return None;
    }
    let weight_of = |kind: TokenKind| {
        if kind == TokenKind::Word {
            1.0
        } else {
            NAME_WEIGHT
        }
    };
    let total: f64 = wanted.iter().map(|(_, kind)| weight_of(*kind)).sum();

    let mut best: Option<(f64, &[Sentence])> = None;
    for from in 0..page.sentences.len() {
        for to in from + 1..=(from + MAX_SENTENCES).min(page.sentences.len()) {
            let passage = &page.sentences[from..to];
            // The next section may be about another version, so a passage never runs into it.
            if passage[passage.len() - 1].heading != passage[0].heading {
                break;
            }
            let heading = &page.headings[passage[0].heading];
            let mut found = 0.0;
            let mut own = 0.0;
            let mut is_whole = true;
            for (key, kind) in &wanted {
                let in_passage = passage.iter().any(|sentence| sentence.keys.contains(key));
                if in_passage || page.about.contains(key) || heading.contains(key) {
                    found += weight_of(*kind);
                } else if *kind != TokenKind::Word {
                    is_whole = false;
                }
                if in_passage {
                    own += weight_of(*kind);
                }
            }
            let share = found / total;
            let value = share - (to - from - 1) as f64 * LENGTH_COST;
            let is_better = best.is_none_or(|(held, _)| value > held);
            let is_stated = share >= MIN_SHARE && own / total >= MIN_OWN_SHARE;
            if is_whole && is_stated && is_better {
                best = Some((value, passage));
            }
        }
    }
    let (_, passage) = best?;
    let sentences: Vec<&str> = passage.iter().map(|part| part.text.as_str()).collect();
    let text = sentences.join(" ");
    if text.chars().count() <= MAX_PASSAGE_CHARS {
        return Some(text);
    }
    let cut: String = text.chars().take(MAX_PASSAGE_CHARS).collect();
    Some(format!(
        "{}…",
        cut.trim_end_matches(crate::normalize::is_js_space)
    ))
}
