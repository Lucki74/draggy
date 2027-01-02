//! Finds out which letters the codes of a PDF's fonts stand for. The letter tables (`ToUnicode`) are sized up before
//! lopdf reads them, because lopdf goes through every code of a table, however short the table is.

use std::collections::{HashMap, HashSet};

use lopdf::{Dictionary, Document, Encoding, Object, ObjectId, Stream, dictionary};

use crate::office_pdf::page_resources;
use crate::office_pdf_streams::inflate;

/// The most one table may cost to read, counted by [`add_cost`]. A table that names all 65,536 two-byte codes one by one
/// costs about 1.3 million.
const MAX_TABLE_COST: usize = 4 * 1024 * 1024;
/// The most the tables of all fonts may cost together.
#[cfg(not(test))]
const MAX_DOCUMENT_COST: usize = 64 * 1024 * 1024;
#[cfg(test)]
const MAX_DOCUMENT_COST: usize = 1024 * 1024;

/// How the codes in a font's strings become text.
pub(crate) enum Letters<'a> {
    /// The font's own table from codes to text. For a code it leaves out, the letter the font's encoding names, if any.
    Table(Encoding<'a>, Option<Encoding<'a>>),
    Named(Encoding<'a>),
    /// The codes only number the font's glyphs, so nothing says which letters they are.
    Unknown,
}

impl<'a> Letters<'a> {
    fn new(document: &'a Document, font: &'a Dictionary) -> Self {
        let table = read_table(document, font);
        if is_composite(font) {
            // Its codes are longer than one byte, and these are the only names for them that lopdf knows.
            let name = font.get_deref(b"Encoding", document);
            return match (table, name.and_then(Object::as_name)) {
                (Some(table), _) => Self::Table(table, None),
                (None, Ok(name @ (b"UniGB-UCS2-H" | b"UniGB-UTF16-H"))) => {
                    Self::Named(Encoding::SimpleEncoding(name))
                }
                _ => Self::Unknown,
            };
        }
        // The glyph names of a Type 3 font are its own.
        let own_names = matches!(font.get(b"Subtype").and_then(Object::as_name), Ok(b"Type3"));
        if let Some(table) = table {
            let names = (font.has(b"Encoding") && !own_names)
                .then(|| read_encoding(document, font))
                .flatten()
                .filter(|names| !matches!(names, Encoding::UnicodeMapEncoding(_)));
            return Self::Table(table, names);
        }
        match read_encoding(document, font) {
            // The table is damaged, and what lopdf offers in place of the glyph names is a guess.
            Some(Encoding::OneByteEncoding(_)) if own_names && font.has(b"ToUnicode") => {
                Self::Unknown
            }
            Some(encoding) => Self::Named(encoding),
            None => Self::Unknown,
        }
    }
}

fn is_composite(font: &Dictionary) -> bool {
    matches!(font.get(b"Subtype").and_then(Object::as_name), Ok(b"Type0"))
}

/// The letter table of `font`. lopdf reads it only for a font without an encoding, and reads an encoding with a name it
/// does not know as plain letters, which are the wrong ones. So it gets the table alone.
fn read_table<'a>(document: &Document, font: &Dictionary) -> Option<Encoding<'a>> {
    let table = font.get(b"ToUnicode").and_then(Object::as_reference).ok()?;
    let table_only = dictionary! { "Type" => "Font", "ToUnicode" => table };
    match read_encoding(document, &table_only)? {
        Encoding::UnicodeMapEncoding(table) => Some(Encoding::UnicodeMapEncoding(table)),
        _ => None,
    }
}

fn read_encoding<'a>(document: &'a Document, font: &'a Dictionary) -> Option<Encoding<'a>> {
    let mut encoding = font
        .get_font_encoding_with_limit(document, MAX_TABLE_COST)
        .ok()?;
    drop_reverse_list(&mut encoding);
    Some(encoding)
}

/// The letters of the fonts read so far, by the font's place in memory, which is the same for every page that uses it.
#[derive(Default)]
pub(crate) struct FontLetters<'a>(HashMap<*const Dictionary, Letters<'a>>);

impl<'a> FontLetters<'a> {
    /// Reads the letters of `font`, unless an earlier page already did.
    pub(crate) fn read(&mut self, document: &'a Document, font: &'a Dictionary) {
        self.0
            .entry(std::ptr::from_ref(font))
            .or_insert_with(|| Letters::new(document, font));
    }

    pub(crate) fn get(&self, font: &Dictionary) -> Option<&Letters<'a>> {
        self.0.get(&std::ptr::from_ref(font))
    }
}

/// lopdf also lists the codes by letter, both for a table and for the names in /Differences. Only writing text needs
/// that list, and it can take far more memory than everything else.
fn drop_reverse_list(encoding: &mut Encoding<'_>) {
    match encoding {
        Encoding::UnicodeMapEncoding(table) => {
            let ranges = std::mem::take(&mut table.bf_ranges);
            *table = Default::default();
            table.bf_ranges = ranges;
        }
        Encoding::Differences(differences) => {
            differences.inverse = Default::default();
            drop_reverse_list(&mut differences.base);
        }
        _ => {}
    }
}

/// Takes the tables that cost too much out of the document, so their fonts count as fonts without a table. Returns how
/// many of `pages` may be read: reading ends before the page whose tables pass the limit for the document. On the first
/// page, the tables that pass it are left out instead.
pub(crate) fn limit_tables(document: &mut Document, pages: &[ObjectId]) -> usize {
    let mut budget = MAX_DOCUMENT_COST;
    let mut fonts = HashSet::new();
    // None for a table that is left out.
    let mut costs: HashMap<ObjectId, Option<usize>> = HashMap::new();
    let mut readable = pages.len();
    let mut seen = HashSet::new();
    'pages: for (index, &page) in pages.iter().enumerate() {
        for font in fonts_of(document, page, &mut seen) {
            let table = font
                .get(b"ToUnicode")
                .and_then(|table| document.dereference(table));
            let Ok((Some(id), Object::Stream(table))) = table else {
                continue;
            };
            // Fonts that share a table each read it, so each one counts.
            if !fonts.insert(std::ptr::from_ref::<Dictionary>(font)) {
                continue;
            }
            if budget > 0 {
                costs.entry(id).or_insert_with(|| {
                    let (cost, fits) = table_cost(table);
                    if !fits {
                        budget = budget.saturating_sub(cost);
                    }
                    fits.then_some(cost)
                });
            }
            // The encoding of a font that is not composite may lead lopdf to the table a second time.
            let reads = if is_composite(font) { 1 } else { 2 };
            let left = match costs.get(&id) {
                Some(None) => continue,
                Some(Some(cost)) => budget.checked_sub(*cost * reads),
                None => None,
            };
            if let Some(left) = left {
                budget = left;
            } else if index == 0 {
                costs.insert(id, None);
            } else {
                tracing::debug!(target: "files.documents", "pdf letter table budget spent");
                readable = index;
                break 'pages;
            }
        }
    }
    let left_out = costs.iter().filter(|(_, cost)| cost.is_none());
    for (id, _) in left_out {
        tracing::debug!(target: "files.documents", "pdf letter table left out");
        document.objects.insert(*id, Object::Null);
    }
    readable
}

/// The fonts a page and the forms on it can use, without those of the dictionaries in `seen`.
fn fonts_of<'a>(
    document: &'a Document,
    page: ObjectId,
    seen: &mut HashSet<*const Dictionary>,
) -> Vec<&'a Dictionary> {
    let mut fonts = Vec::new();
    let mut resources = page_resources(document, page);
    resources.reverse();
    while let Some(next) = resources.pop() {
        if !seen.insert(std::ptr::from_ref(next)) {
            continue;
        }
        let named = |kind: &[u8]| {
            let named = document.get_dict_in_dict(next, kind).ok();
            let objects = named.into_iter().flat_map(|named| named.iter());
            objects.filter_map(|(_, object)| Some(document.dereference(object).ok()?.1))
        };
        fonts.extend(named(b"Font").filter_map(|font| font.as_dict().ok()));
        for object in named(b"XObject") {
            if let Object::Stream(form) = object {
                resources.extend(document.get_dict_in_dict(&form.dict, b"Resources").ok());
            }
        }
    }
    fonts
}

/// What a table costs, and whether lopdf may read it. For a table left out, that is the cost up to the refusal.
fn table_cost(table: &Stream) -> (usize, bool) {
    let (Ok(bytes), mut cost) = inflate(table, MAX_TABLE_COST) else {
        return (MAX_TABLE_COST, false);
    };
    let fits = add_cost(&String::from_utf8_lossy(&bytes), MAX_TABLE_COST, &mut cost).is_some();
    (cost, fits)
}

/// Adds the codes of `table` to `cost`, each as often as its letters are long. None before that would pass `limit`, or
/// when an entry may not be what lopdf reads.
fn add_cost(table: &str, limit: usize, cost: &mut usize) -> Option<()> {
    let mut seen = HashSet::new();
    let mut longest_list = 0;
    let mut spend = |more: usize| {
        *cost = cost.checked_add(more).filter(|sum| *sum <= limit)?;
        Some(())
    };
    for section in table.split("begin").skip(1) {
        let (is_range, section) = match section.strip_prefix("bfrange") {
            Some(ranges) => (true, ranges),
            None => match section.strip_prefix("bfchar") {
                Some(chars) => (false, chars),
                None => continue,
            },
        };
        let (mut rest, _) = section.split_once("end")?;
        // Comments are not followed here, so a section that has one is refused.
        if rest.contains('%') {
            return None;
        }
        while !rest.trim_start().is_empty() {
            let (width, first) = take_code(&mut rest)?;
            let last = if is_range {
                take_code(&mut rest)?.1
            } else {
                first
            };
            let codes = usize::try_from(last.checked_sub(first)?)
                .ok()?
                .saturating_add(1);
            let target = rest.trim_start();
            let list = target.strip_prefix('[');
            let (letters, after) = match list {
                Some(list) => list.split_once(']')?,
                None => target.strip_prefix('<')?.split_once('>')?,
            };
            rest = after;
            // A code of a list has one string of it, and the smallest string is <0000>. lopdf reads a list with only one
            // string as that string, which every code then has.
            let (each, once) = match list {
                Some(_) if letters.matches('<').count() > 1 => (4, letters.len()),
                _ => (letters.trim_matches(['<', '>', ' ', '\t']).len(), 0),
            };
            longest_list = longest_list.max(once);
            if each == 0 {
                return None;
            }
            spend(codes.saturating_mul(each).saturating_add(once))?;
            let mut again = false;
            for code in first..=last {
                again |= !seen.insert((width, code));
            }
            // A code given again splits the range that had it, and lopdf then copies the range's whole list.
            if again {
                spend(longest_list.saturating_mul(8))?;
            }
        }
    }
    Some(())
}

/// The code at the start of `rest`, with the number of its digits.
fn take_code(rest: &mut &str) -> Option<(usize, u32)> {
    let (digits, after) = rest.trim_start().strip_prefix('<')?.split_once('>')?;
    *rest = after;
    Some((digits.len(), u32::from_str_radix(digits, 16).ok()?))
}

#[cfg(test)]
mod tests {
    use super::*;

    const LIMIT: usize = 100_000;

    fn cost(sections: &str) -> Option<usize> {
        let mut cost = 0;
        add_cost(sections, LIMIT, &mut cost).map(|()| cost)
    }

    fn ranges(entries: &str) -> String {
        format!("1 beginbfrange\n{entries}\nendbfrange\n")
    }

    #[test]
    fn a_font_is_read_once_for_all_its_pages() {
        let document = Document::with_version("1.5");
        let font = dictionary! { "Type" => "Font" };
        let mut letters = FontLetters::default();
        letters.read(&document, &font);
        assert!(matches!(letters.get(&font), Some(Letters::Named(_))));

        // A second read would bring the encoding back.
        letters
            .0
            .values_mut()
            .for_each(|letters| *letters = Letters::Unknown);
        letters.read(&document, &font);
        assert!(matches!(letters.get(&font), Some(Letters::Unknown)));
    }

    #[test]
    fn a_font_keeps_its_letter_names_without_the_reverse_list() {
        let names = ["ffi", "Lslash"].map(|name| Object::Name(name.into()));
        let font = dictionary! {
            "Type" => "Font",
            "Encoding" => dictionary! { "Type" => "Encoding", "Differences" => names.to_vec() },
        };
        let document = Document::with_version("1.5");
        let mut encoding = font.get_font_encoding(&document).expect("reads");
        let before = encoding.bytes_to_string(&[0, 1, b'A']).expect("decodes");
        assert_eq!(before, "\u{FB03}\u{141}A");
        drop_reverse_list(&mut encoding);
        let after = encoding.bytes_to_string(&[0, 1, b'A']).expect("decodes");
        assert_eq!(after, before);
        assert!(matches!(encoding, Encoding::Differences(names) if names.inverse.is_empty()));
    }

    #[test]
    fn every_way_lopdf_reads_an_entry_counts_the_same() {
        let plain = cost(&ranges("<0000> <00FF> <0041>\n<0100> <01FF> <0041>"));
        assert_eq!(plain, Some(2 * 256 * 4));
        for entries in [
            "<0000><00ff><0041>\r<0100>\t<01fF>  <0041>",
            "<0000> <00FF> <0041> <0100> <01FF> <0041>",
        ] {
            assert_eq!(cost(&ranges(entries)), plain, "{entries}");
        }
        let sections = ranges("<0000> <00FF> <0041>") + &ranges("<0100> <01FF> <0041>");
        assert_eq!(cost(&sections), plain);
        assert_eq!(cost("1 beginbfchar\n<01> <0041>\nendbfchar"), Some(4));
        assert_eq!(cost("0 beginbfrange\nendbfrange"), Some(0));
    }

    #[test]
    fn a_list_with_one_string_counts_like_the_string() {
        let long = "0041".repeat(256);
        let string = cost(&ranges(&format!("<0000> <000F> <{long}>")));
        assert_eq!(string, Some(16 * 1024));
        for list in [format!("[<{long}>]"), format!("[ <{long}>\t]")] {
            assert_eq!(cost(&ranges(&format!("<0000> <000F> {list}"))), string);
            assert_eq!(cost(&ranges(&format!("<0000> <00FF> {list}"))), None);
        }
        // With two strings, each belongs to one code.
        let two = cost(&ranges(&format!("<0000> <00FF> [<{long}> <{long}>]")));
        assert_eq!(two, Some(256 * 4 + 2 * 1026 + 1));
    }

    #[test]
    fn a_table_over_the_limit_is_refused_however_it_is_written() {
        for entries in [
            "<00000000> <FFFFFFFF> <0041>",
            "<000000><ffffff><0041>",
            "<0000> <FFFF> <0041>",
            "<0000> <4000> <0041>\n<4001> <8000> <0041>",
            "<0000> <4000> <0041> <0000> <4000> <0041>",
            "<000000> <FFFFFF> [<0041> <0042>]",
        ] {
            assert_eq!(cost(&ranges(entries)), None, "{entries}");
        }
    }

    #[test]
    fn a_table_that_leaves_doubt_is_refused() {
        for entries in [
            "<00> % note\n<01> <0041>",
            "<00> <01> <0041> % note",
            "<0 0> <01> <0041>",
            "<01> <00> <0041>",
            "<00> <01>",
            "<00> <01> <>",
            "<00> <01> [<>]",
            "<00> <01> []",
            "<00> <01> [<0041>",
            "00 01 0041",
        ] {
            assert_eq!(cost(&ranges(entries)), None, "{entries}");
        }
        assert_eq!(cost("1 beginbfrange\n<00> <01> <0041>\n"), None);
    }

    #[test]
    fn a_section_with_a_comment_is_refused() {
        for entries in [
            "<00><00><0041%><00><00>[<0041>\n> <0000><0FFF><0041> <00><00><0041%]<00><00><0041\n>",
            "<00><00><0041%<00>end\n>\n<0000> <0FFF> <0041>",
            "<00><00><0041%<00>begin\n>\n<0000> <0FFF> <0041>",
            "<00><00><0041%<00>end begin\n>\n<0000> <0FFF> <0041>",
            "<00> <00> <0041> % note\n<0000> <0FFF> <0041>",
        ] {
            assert_eq!(cost(&ranges(entries)), None, "{entries}");
        }
    }

    #[test]
    fn a_code_given_again_counts_the_lists_it_may_copy() {
        let list = format!("<0000> <00FF> [{}]", "<0041> ".repeat(256));
        let once = cost(&ranges(&list)).expect("fits");
        let other = cost(&ranges(&format!("{list}\n<0100> <0100> <0042>"))).expect("fits");
        assert_eq!(other, once + 4);
        let again = cost(&ranges(&format!("{list}\n<0010> <0010> <0042>"))).expect("fits");
        assert!(again > other + 256 * 7);
        assert_eq!(
            cost(&ranges(&format!(
                "{list}\n{}",
                "<0010> <0010> <0042>\n".repeat(10)
            ))),
            None
        );
    }
}
