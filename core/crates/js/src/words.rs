//! What counts as a word in any script, for comparing quotes, titles and search queries.

use unicode_normalization::UnicodeNormalization;
use unicode_normalization::char::is_combining_mark;

/// A letter, digit or combining mark of any script: JavaScript's `[\p{L}\p{N}\p{M}]`.
pub fn is_word_char(c: char) -> bool {
    c.is_alphanumeric() || is_combining_mark(c)
}

/// How many letters stand for one word in a script written without spaces. `None` where spaces part the words.
fn letters_per_word(c: char) -> Option<usize> {
    match c {
        // Han and hiragana
        '\u{3005}'..='\u{3007}'
        | '\u{3041}'..='\u{309F}'
        | '\u{3400}'..='\u{4DBF}'
        | '\u{4E00}'..='\u{9FFF}'
        | '\u{F900}'..='\u{FAFF}'
        | '\u{20000}'..='\u{3FFFF}' => Some(2),
        // Katakana spells loan words out, so one takes about as many letters as in the scripts below.
        '\u{30A0}'..='\u{30FF}' | '\u{31F0}'..='\u{31FF}' | '\u{FF66}'..='\u{FF9F}' => Some(4),
        // Thai and Lao, Myanmar, Khmer. Their digits stay together, or half a number would match.
        '\u{0E00}'..='\u{0EFF}' | '\u{1000}'..='\u{109F}' | '\u{1780}'..='\u{17FF}'
            if !c.is_numeric() =>
        {
            Some(4)
        }
        _ => None,
    }
}

/// The words of a text. In a script without spaces every letter, with its marks, is a part of its own.
pub fn word_parts(text: &str) -> Vec<&str> {
    let mut parts = Vec::new();
    let mut start: Option<usize> = None;
    let mut stands_alone = false;
    for (at, c) in text.char_indices() {
        let mark = is_combining_mark(c);
        let alone = !mark && letters_per_word(c).is_some();
        let ends = !is_word_char(c) || (!mark && (alone || stands_alone));
        if ends && let Some(from) = start.take() {
            parts.push(&text[from..at]);
        }
        if is_word_char(c) {
            start.get_or_insert(at);
        }
        if !mark {
            stands_alone = alone;
        }
    }
    parts.extend(start.map(|from| &text[from..]));
    parts
}

/// About how many words a text has: those between spaces, and one per few letters in a script without spaces.
pub fn word_count(text: &str) -> usize {
    const WORD: usize = 4;
    let quarters: usize = text
        .split_whitespace()
        .map(|word| {
            let letters = || {
                word.chars()
                    .filter(|c| c.is_alphanumeric() && !is_combining_mark(*c))
            };
            let unspaced: usize = letters()
                .filter_map(letters_per_word)
                .map(|n| WORD / n)
                .sum();
            let spaced = letters().any(|c| letters_per_word(c).is_none());
            unspaced + if spaced { WORD } else { 0 }
        })
        .sum();
    quarters / WORD
}

/// One key for a title in any script, whatever its case, punctuation and spacing. Empty when it has no letter or digit.
pub fn word_key(text: &str) -> String {
    let folded = text.nfkc().collect::<String>().to_lowercase();
    word_parts(&folded).join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parts_are_words_or_single_letters_with_their_marks() {
        assert_eq!(word_parts("the C64's end"), ["the", "C64", "s", "end"]);
        assert_eq!(
            word_parts("在2024年 发布"),
            ["在", "2024", "年", "发", "布"]
        );
        assert_eq!(word_parts("น้ำ ๖๖ km"), ["น้", "ำ", "๖๖", "km"]);
        assert_eq!(word_parts("हिन्दी"), ["हिन्दी"]);
        assert!(word_parts(" ?! ").is_empty());
    }

    #[test]
    fn counts_words_alike_in_scripts_with_and_without_spaces() {
        assert_eq!(word_count("global climate change"), 3);
        assert_eq!(word_count("version 3.4 isn't out — yet"), 5);
        assert_eq!(word_count("全球气候变化"), 3);
        assert_eq!(word_count("气候变化"), 2);
        assert_eq!(word_count("コンピュータ"), 1);
        assert_eq!(word_count("ประเทศ"), 1);
        assert_eq!(word_count("在2024年发布"), 3);
        assert_eq!(word_count("서울의 인구는 줄고"), 3);
    }

    #[test]
    fn a_title_key_ignores_case_spacing_and_accents_typed_apart() {
        assert_eq!(word_key("Климат, АРКТИКИ"), "климат арктики");
        assert_eq!(word_key("深度学习：综述"), word_key("深度学习 综述"));
        assert_eq!(word_key("\u{C9}tude"), word_key("E\u{301}tude"));
        assert_eq!(word_key("???"), "");
    }
}
