//! Reads the text of a PDF with lopdf, one section per page.
//! Lines break where the text moves vertically, which lopdf's own extraction does not do.

use std::sync::LazyLock;

use lopdf::content::Content;
use lopdf::{Document, Encoding, LoadOptions, Object, ObjectId};

use crate::js::{Pattern, compile, replace_all, trim};
use crate::office_error::OfficeError;
use crate::office_files::{DOCUMENT_TEXT_LIMIT, MAX_PDF_PAGES};
use crate::office_pdf_letters::{FontLetters, Letters, limit_tables};

/// The most one stream, or one page's content, may inflate to. A few kilobytes of flate, filters chained, can inflate
/// to gigabytes.
#[cfg(not(test))]
const MAX_PDF_STREAM_BYTES: usize = 16 * 1024 * 1024;
/// The most all pages' content may inflate to together. Every page may point at the same small stream.
#[cfg(not(test))]
const MAX_PDF_DOCUMENT_BYTES: usize = 64 * 1024 * 1024;
/// Small under test, so the refusals can be shown with streams that are cheap to build.
#[cfg(test)]
const MAX_PDF_STREAM_BYTES: usize = 1024 * 1024;
#[cfg(test)]
const MAX_PDF_DOCUMENT_BYTES: usize = 4 * 1024 * 1024;

/// How many bytes of a string are decoded at a time. One code may stand for many letters, so the text is measured in
/// between. A code has one to four bytes, and this is a multiple of each.
const DECODED_AT_ONCE: usize = 48 * 1024;

/// The most values and commands read from one page, counted by [`first_commands`]. This leaves room for a drawing of
/// about 260,000 lines.
#[cfg(not(test))]
const MAX_PDF_PAGE_PARTS: usize = 2 * 1024 * 1024;
#[cfg(test)]
const MAX_PDF_PAGE_PARTS: usize = 256 * 1024;

static SPACES: Pattern = LazyLock::new(|| compile(r"[ \t]+"));
static BLANK_LINES: Pattern = LazyLock::new(|| compile(r"\n{3,}"));

/// One text item of a page as pdf.js reports it. `text` is None when the item's text is not a string.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TextItem<'a> {
    pub text: Option<&'a str>,
    pub has_eol: bool,
}

/// The text of a page from its items. An item that ends a line adds a line break after it.
pub fn page_text(items: &[TextItem<'_>]) -> String {
    let mut out = String::new();
    for item in items {
        if let Some(text) = item.text {
            out.push_str(text);
            if item.has_eol {
                out.push('\n');
            }
        }
    }
    normalize_page_text(&out)
}

/// Collapses runs of spaces and tabs, keeps at most one blank line between paragraphs, and trims the ends.
pub fn normalize_page_text(raw: &str) -> String {
    let spaces = replace_all(&SPACES, raw, |_| " ".to_owned());
    let blanks = replace_all(&BLANK_LINES, &spaces, |_| "\n\n".to_owned());
    trim(&blanks).to_owned()
}

/// How the text of a PDF ends when some of its pages were not read.
pub(crate) const PAGES_NOT_READ: &str = "further pages were not read ---";

/// Stands after the pages when some text was left out.
const TEXT_NOT_READ: &str =
    "--- Some text could not be read, because its font does not say which letters it shows ---";

/// The text of a PDF, one section per page, up to the text limit and the page limit. A last line counts the pages left out.
pub fn read_pdf(bytes: &[u8]) -> Result<String, OfficeError> {
    // lopdf reports a file it cannot parse in its own words. The reference's generic message covers all of them.
    let options = LoadOptions::with_max_decompressed_size(MAX_PDF_STREAM_BYTES);
    let mut document = Document::load_mem_with_options(bytes, options)
        .map_err(|_| OfficeError::PdfOpen("Invalid PDF structure.".to_owned()))?;
    // A document still carrying its encryption dictionary after loading has not been opened with an empty password.
    if document.is_encrypted() {
        return Err(OfficeError::PdfPassword);
    }

    let mut pages = document.get_pages();
    let total = pages.len();
    pages.retain(|&number, _| number as usize <= MAX_PDF_PAGES);
    let readable = limit_tables(&mut document, &pages.values().copied().collect::<Vec<_>>());
    let document = document;
    let mut letters = FontLetters::default();
    let mut reached = 0;
    let mut sections = Vec::new();
    let mut length = 0;
    let mut budget = MAX_PDF_DOCUMENT_BYTES;
    let mut unread = false;

    for (number, page_id) in pages.into_iter().take(readable) {
        if budget == 0 {
            tracing::debug!(target: "files.documents", "pdf inflate budget spent");
            break;
        }
        let text = page_content_text(&document, page_id, &mut letters, &mut budget, &mut unread);
        let text = normalize_page_text(&text);
        reached += 1;
        if text.is_empty() {
            continue;
        }
        sections.push(format!("--- Page {number} ---\n{text}"));
        length += text.encode_utf16().count();
        if length >= DOCUMENT_TEXT_LIMIT {
            break;
        }
    }

    if sections.is_empty() {
        return Err(if unread {
            OfficeError::PdfUnknownLetters
        } else {
            OfficeError::PdfNoText
        });
    }
    if unread {
        sections.push(TEXT_NOT_READ.to_owned());
    }
    if total > reached {
        sections.push(format!("--- {} {PAGES_NOT_READ}", total - reached));
    }
    tracing::debug!(target: "files.documents", pages = reached, total, chars = length, "pdf pages read");
    Ok(sections.join("\n\n"))
}

/// The text shown on one page, in content order. A text line that moves to a new height starts a new line. A page
/// whose content cannot be decoded, or inflates past the limit, has no text here, as pdf.js reads on past such damage.
/// What the content inflates to comes out of `budget`; a page that hits its limit spends all of it. The text may grow to
/// the same limit, and the part of it that is longer than the content comes out of `budget` too. `unread` is set when the
/// page shows text whose letters are not known.
fn page_content_text<'a>(
    document: &'a Document,
    page_id: ObjectId,
    letters: &mut FontLetters<'a>,
    budget: &mut usize,
    unread: &mut bool,
) -> String {
    let limit = MAX_PDF_STREAM_BYTES.min(*budget);
    let fonts = document.get_page_fonts(page_id).unwrap_or_default();
    for &font in fonts.values() {
        letters.read(document, font);
    }
    let inflated = document.get_page_content_with_limit(page_id, limit).ok();
    let size = inflated
        .as_ref()
        .map_or(limit, |content| content.len().min(limit));
    *budget -= size;
    let decoded = inflated.and_then(|content| Content::decode(first_commands(&content)).ok());
    let Some(content) = decoded else {
        tracing::debug!(target: "files.documents", "pdf page content skipped");
        return String::new();
    };

    let mut text = String::new();
    let mut font: Option<&Letters<'_>> = None;
    let mut line_y = 0.0_f32;
    let mut leading = 0.0_f32;
    let mut shown_at: Option<f32> = None;

    for operation in &content.operations {
        let operands = &operation.operands;
        match operation.operator.as_str() {
            "BT" => line_y = 0.0,
            "ET" => end_line(&mut text),
            "Tf" => {
                font = operands
                    .first()
                    .and_then(|font| font.as_name().ok())
                    .and_then(|name| fonts.get(name))
                    .and_then(|font| letters.get(font));
            }
            "TL" => leading = number(operands, 0).unwrap_or(leading),
            "Td" | "TD" => {
                line_y += number(operands, 1).unwrap_or(0.0);
                if operation.operator == "TD" {
                    leading = -number(operands, 1).unwrap_or(0.0);
                }
            }
            "Tm" => line_y = number(operands, 5).unwrap_or(line_y),
            "T*" => {
                line_y -= leading;
                end_line(&mut text);
            }
            "Tj" | "TJ" | "'" | "\"" => {
                // A quote operator always starts a new line; other text starts one only when it moves.
                let quote = operation.operator == "'" || operation.operator == "\"";
                if quote || shown_at.is_some_and(|y| y != line_y) {
                    end_line(&mut text);
                }
                shown_at = Some(line_y);
                match font {
                    Some(Letters::Unknown) => *unread = true,
                    Some(font) => show(&mut text, limit, font, operands),
                    None => {}
                }
            }
            _ => {}
        }
    }
    *budget = budget.saturating_sub(text.len().saturating_sub(size));
    text
}

/// The start of `content`, up to the most values and commands read from one page, as lopdf keeps each of them in memory.
/// A command counts twice, for the room it takes. Parts need no space between them, so a change between letters and
/// digits starts a new one. A command cut in half is not read.
fn first_commands(content: &[u8]) -> &[u8] {
    let mut parts = 0;
    let mut last = b' ';
    for (index, &byte) in content.iter().enumerate() {
        let kind = match byte {
            b' ' | b'\t' | b'\r' | b'\n' => b' ',
            b'0'..=b'9' => b'0',
            b'(' | b')' | b'<' | b'>' | b'[' | b']' | b'/' | b'%' | b'+' | b'-' | b'.' => b'(',
            _ => b'a',
        };
        if kind == b'(' || (kind != b' ' && kind != last) {
            parts += if kind == b'a' { 2 } else { 1 };
            if parts > MAX_PDF_PAGE_PARTS {
                tracing::debug!(target: "files.documents", "pdf page command limit reached");
                return &content[..index];
            }
        }
        last = kind;
    }
    content
}

fn number(operands: &[Object], index: usize) -> Option<f32> {
    match operands.get(index)? {
        Object::Integer(value) => Some(*value as f32),
        Object::Real(value) => Some(*value),
        _ => None,
    }
}

/// Starts a new line unless one is already started or nothing has been written yet.
fn end_line(text: &mut String) {
    if !text.is_empty() && !text.ends_with('\n') {
        text.push('\n');
    }
}

/// The decoded strings of a text-showing operation. A large negative kern inside an array reads as a space.
fn show(text: &mut String, limit: usize, font: &Letters<'_>, operands: &[Object]) {
    for operand in operands {
        match operand {
            Object::String(bytes, _) => push_decoded(text, limit, font, bytes),
            Object::Array(items) => {
                for item in items {
                    match item {
                        Object::String(bytes, _) => push_decoded(text, limit, font, bytes),
                        Object::Integer(kern) if *kern < -100 => text.push(' '),
                        Object::Real(kern) if *kern < -100.0 => text.push(' '),
                        _ => {}
                    }
                }
            }
            _ => {}
        }
    }
}

/// Adds the text of `bytes`, up to the part in which `text` passes `limit`.
fn push_decoded(text: &mut String, limit: usize, font: &Letters<'_>, bytes: &[u8]) {
    for part in bytes.chunks(DECODED_AT_ONCE) {
        if text.len() >= limit {
            tracing::debug!(target: "files.documents", "pdf page text limit reached");
            return;
        }
        match font {
            Letters::Table(Encoding::UnicodeMapEncoding(table), Some(names)) => {
                for &code in part {
                    match table.get(u32::from(code), 1) {
                        Some(units) => text.push_str(&String::from_utf16_lossy(&units)),
                        None => push_encoded(text, names, &[code]),
                    }
                }
            }
            Letters::Table(encoding, _) | Letters::Named(encoding) => {
                push_encoded(text, encoding, part);
            }
            Letters::Unknown => return,
        }
    }
}

fn push_encoded(text: &mut String, encoding: &Encoding<'_>, bytes: &[u8]) {
    match Document::decode_text(encoding, bytes) {
        Ok(decoded) => text.push_str(&decoded),
        Err(error) => {
            tracing::debug!(target: "files.documents", error = %error, "pdf text not decoded")
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn items_join_and_end_lines() {
        let items = [
            TextItem {
                text: Some("a"),
                has_eol: false,
            },
            TextItem {
                text: Some("b"),
                has_eol: true,
            },
        ];
        assert_eq!(page_text(&items), "ab");
    }

    #[test]
    fn a_non_string_item_is_skipped() {
        let items = [
            TextItem {
                text: None,
                has_eol: true,
            },
            TextItem {
                text: Some("kept"),
                has_eol: false,
            },
        ];
        assert_eq!(page_text(&items), "kept");
    }

    /// A one-page PDF saved with object streams. Its content stream holds `content`, flate-compressed, with
    /// Helvetica as /F1. A `title` of that many spaces lands inside the compressed object stream.
    fn pdf_with_page(content: Vec<u8>, title: usize) -> Vec<u8> {
        pdf_with_pages(content, title, 1)
    }

    /// Like `pdf_with_page`, with `count` pages that all show the same content stream.
    fn pdf_with_pages(content: Vec<u8>, title: usize, count: usize) -> Vec<u8> {
        use lopdf::{SaveOptions, Stream, StringFormat, dictionary};
        let mut document = Document::with_version("1.5");
        let pages_id = document.new_object_id();
        let font_id = document.add_object(dictionary! {
            "Type" => "Font", "Subtype" => "Type1", "BaseFont" => "Helvetica", "Encoding" => "WinAnsiEncoding",
        });
        let mut stream = Stream::new(dictionary! {}, content);
        stream.compress().expect("compresses");
        let content_id = document.add_object(stream);
        let kids: Vec<Object> = (0..count)
            .map(|_| {
                document
                    .add_object(dictionary! {
                        "Type" => "Page", "Parent" => pages_id, "Contents" => content_id,
                        "Resources" => dictionary! { "Font" => dictionary! { "F1" => font_id } },
                    })
                    .into()
            })
            .collect();
        document.objects.insert(
            pages_id,
            Object::Dictionary(
                dictionary! { "Type" => "Pages", "Kids" => kids, "Count" => count as i64 },
            ),
        );
        let catalog_id = document.add_object(dictionary! {
            "Type" => "Catalog", "Pages" => pages_id,
            "PageLabels" => Object::String(vec![b' '; title], StringFormat::Literal),
        });
        document.trailer.set("Root", catalog_id);
        let options = SaveOptions::builder()
            .use_object_streams(true)
            .use_xref_streams(true)
            .compression_level(9)
            .build();
        let mut bytes = Vec::new();
        document
            .save_with_options(&mut bytes, options)
            .expect("saves");
        bytes
    }

    const HELLO: &[u8] = b"BT /F1 12 Tf 72 720 Td (Hello) Tj ET\n";

    #[test]
    fn page_text_is_read() {
        let bytes = pdf_with_page(HELLO.to_vec(), 16);
        assert_eq!(read_pdf(&bytes).expect("reads"), "--- Page 1 ---\nHello");
    }

    /// Shows code 1 once in each of the fonts /F0, /F1 and so on, whose letter tables hold these ranges. `per_page` of
    /// them stand on each page.
    fn pdf_with_letter_tables(ranges: &[&str], per_page: usize) -> Vec<u8> {
        use lopdf::{Dictionary, Stream, dictionary};
        let content: String = (0..per_page)
            .map(|font| format!("BT /F{font} 12 Tf <0001> Tj ET\n"))
            .collect();
        let count = ranges.len().div_ceil(per_page);
        let bytes = pdf_with_pages(content.into(), 0, count);
        let mut document = Document::load_mem(&bytes).expect("loads");
        let pages: Vec<ObjectId> = document.page_iter().collect();
        for (page, ranges) in pages.into_iter().zip(ranges.chunks(per_page)) {
            let mut fonts = Dictionary::new();
            for (index, ranges) in ranges.iter().enumerate() {
                let table = format!(
                    "/CIDInit /ProcSet findresource begin\n12 dict begin\nbegincmap\n/CMapType 2 def\n\
                     1 beginbfrange\n{ranges}\nendbfrange\n\
                     endcmap\nCMapName currentdict /CMap defineresource pop\nend\nend\n"
                );
                let table = document.add_object(Stream::new(dictionary! {}, table.into()));
                fonts.set(
                    format!("F{index}"),
                    dictionary! {
                        "Type" => "Font", "Subtype" => "Type0", "BaseFont" => "Sample",
                        "Encoding" => "Identity-H", "ToUnicode" => table,
                    },
                );
            }
            document
                .get_object_mut(page)
                .and_then(Object::as_dict_mut)
                .expect("a page")
                .set("Resources", dictionary! { "Font" => fonts });
        }
        let mut bytes = Vec::new();
        document.save_to(&mut bytes).expect("saves");
        bytes
    }

    #[test]
    fn a_letter_table_over_the_limit_is_left_out_and_the_rest_is_read() {
        let tables = [
            "<00000000> <03FFFFFF> <0058>\n<0001> <0001> <0058>",
            "<0001> <0001> <0059>",
            "<0000> <FFFF> <0059>",
        ];
        let bytes = pdf_with_letter_tables(&tables, 3);
        assert!(bytes.len() < 4 * 1024);
        assert_eq!(
            read_pdf(&bytes).expect("reads"),
            format!("--- Page 1 ---\nY\nZ\n\n{TEXT_NOT_READ}")
        );
    }

    // Under test the limit for the document holds three tables of this size.
    const FULL_TABLE: &str = "<0000> <FFFF> <0057>";

    #[test]
    fn reading_ends_before_the_page_whose_letter_tables_pass_the_document_limit() {
        let bytes = pdf_with_letter_tables(&[FULL_TABLE; 5], 1);
        assert_eq!(
            read_pdf(&bytes).expect("reads"),
            "--- Page 1 ---\nX\n\n--- Page 2 ---\nX\n\n--- Page 3 ---\nX\n\n--- 2 further pages were not read ---"
        );
    }

    #[test]
    fn a_first_page_past_the_document_limit_reads_the_fonts_that_fit() {
        let bytes = pdf_with_letter_tables(&[FULL_TABLE; 5], 5);
        assert_eq!(
            read_pdf(&bytes).expect("reads"),
            format!("--- Page 1 ---\nX\nX\nX\n\n{TEXT_NOT_READ}")
        );
    }

    #[test]
    fn a_page_keeps_the_text_before_the_command_limit() {
        for filler in ["1 g ", "1g", "[1]", "0 0 l\n", "()Tj"] {
            let mut content = HELLO.to_vec();
            content.extend(filler.repeat(MAX_PDF_PAGE_PARTS / 2).into_bytes());
            content.truncate(MAX_PDF_STREAM_BYTES - 1024);
            assert!(first_commands(&content).len() < content.len(), "{filler}");
            content.extend(b" BT 72 700 Td (Later) Tj ET\n");
            let bytes = pdf_with_page(content, 16);
            let text = read_pdf(&bytes).expect("reads");
            assert_eq!(text, "--- Page 1 ---\nHello", "{filler}");
        }
    }

    #[test]
    fn a_detailed_drawing_stays_under_the_command_limit() {
        let mut content = "123.45 678.9 l\n".repeat(30_000).into_bytes();
        content.extend(HELLO);
        assert_eq!(first_commands(&content).len(), content.len());
        let bytes = pdf_with_page(content, 16);
        assert_eq!(read_pdf(&bytes).expect("reads"), "--- Page 1 ---\nHello");
    }

    /// `count` pages with the same content, in a font whose code 1 stands for `letters` and code 2 for an X.
    fn pdf_with_long_letters(content: Vec<u8>, letters: &str, count: usize) -> Vec<u8> {
        use lopdf::{Stream, dictionary};
        let letters: String = letters
            .encode_utf16()
            .map(|unit| format!("{unit:04X}"))
            .collect();
        let table = format!(
            "/CIDInit /ProcSet findresource begin\n12 dict begin\nbegincmap\n/CMapType 2 def\n\
             2 beginbfchar\n<01> <{letters}>\n<02> <0058>\nendbfchar\n\
             endcmap\nCMapName currentdict /CMap defineresource pop\nend\nend\n"
        );
        let bytes = pdf_with_pages(content, 0, count);
        let mut document = Document::load_mem(&bytes).expect("loads");
        let table = document.add_object(Stream::new(dictionary! {}, table.into()));
        let font = document.add_object(dictionary! {
            "Type" => "Font", "Subtype" => "Type1", "BaseFont" => "Sample", "ToUnicode" => table,
        });
        let pages: Vec<ObjectId> = document.page_iter().collect();
        for page in pages {
            document
                .get_object_mut(page)
                .and_then(Object::as_dict_mut)
                .expect("a page")
                .set(
                    "Resources",
                    dictionary! { "Font" => dictionary! { "F1" => font } },
                );
        }
        let mut bytes = Vec::new();
        document.save_to(&mut bytes).expect("saves");
        bytes
    }

    /// Shows `codes` as one string.
    fn show_codes(codes: &[u8]) -> Vec<u8> {
        [b"BT /F1 12 Tf (".as_slice(), codes, b") Tj ET\n"].concat()
    }

    #[test]
    fn a_code_may_stand_for_several_letters() {
        let bytes = pdf_with_long_letters(show_codes(&[1, 2, 1]), "ffi", 1);
        assert_eq!(read_pdf(&bytes).expect("reads"), "--- Page 1 ---\nffiXffi");
        let codes = [1, 2].repeat(DECODED_AT_ONCE);
        let bytes = pdf_with_long_letters(show_codes(&codes), "fi", 1);
        let expected = "fiX".repeat(DECODED_AT_ONCE);
        assert_eq!(
            read_pdf(&bytes).expect("reads"),
            format!("--- Page 1 ---\n{expected}")
        );
    }

    #[test]
    fn a_page_stops_at_the_text_limit() {
        let bytes =
            pdf_with_long_letters(show_codes(&[1; 4 * DECODED_AT_ONCE]), &"f".repeat(100), 1);
        let text = read_pdf(&bytes).expect("reads");
        assert!(text.len() > MAX_PDF_STREAM_BYTES);
        assert!(text.len() < 2 * 100 * DECODED_AT_ONCE);
    }

    #[test]
    fn text_longer_than_its_content_counts_towards_the_document_limit() {
        // The spaces fall away afterwards, so the limit on the text returned does not end the reading.
        let codes = [&[2][..], &[1; DECODED_AT_ONCE]].concat();
        let bytes = pdf_with_long_letters(show_codes(&codes), &" ".repeat(100), 3);
        assert_eq!(
            read_pdf(&bytes).expect("reads"),
            "--- Page 1 ---\nX\n\n--- 2 further pages were not read ---"
        );
    }

    /// `content` on a page with two fonts: /F1 is WinAnsi with a table for `table`, /F2 has codes that only number glyphs.
    fn pdf_with_two_fonts(content: &str, table: &str) -> Vec<u8> {
        use lopdf::{Stream, dictionary};
        let mut document = Document::load_mem(&pdf_with_page(content.into(), 0)).expect("loads");
        let table = document.add_object(Stream::new(dictionary! {}, table.into()));
        let page = document.page_iter().next().expect("a page");
        let fonts = dictionary! {
            "F1" => dictionary! {
                "Type" => "Font", "Subtype" => "TrueType", "BaseFont" => "Some", "Encoding" => "WinAnsiEncoding",
                "ToUnicode" => table,
            },
            "F2" => dictionary! {
                "Type" => "Font", "Subtype" => "Type0", "BaseFont" => "Other", "Encoding" => "Identity-H",
            },
        };
        let page = document.get_dictionary_mut(page).expect("a page");
        page.set("Resources", dictionary! { "Font" => fonts });
        let mut bytes = Vec::new();
        document.save_to(&mut bytes).expect("saves");
        bytes
    }

    #[test]
    fn a_letter_the_table_leaves_out_comes_from_the_encoding() {
        let table = "/CIDInit /ProcSet findresource begin\n12 dict begin\nbegincmap\n/CMapType 2 def\n\
            1 begincodespacerange\n<00> <FF>\nendcodespacerange\n\
            1 beginbfchar\n<01> <00660066>\nendbfchar\nendcmap\nCMapName currentdict /CMap defineresource pop\nend\nend";
        let bytes = pdf_with_two_fonts("BT /F1 12 Tf (o\\001ice) Tj ET", table);
        assert_eq!(read_pdf(&bytes).expect("reads"), "--- Page 1 ---\noffice");
    }

    #[test]
    fn text_in_unknown_letters_is_said_to_be_missing() {
        let bytes = pdf_with_two_fonts("BT /F1 12 Tf (Hi) Tj /F2 12 Tf <00240025> Tj ET", "");
        assert_eq!(
            read_pdf(&bytes).expect("reads"),
            format!("--- Page 1 ---\nHi\n\n{TEXT_NOT_READ}")
        );

        // Only the text counts, not a font that shows none.
        let bytes = pdf_with_two_fonts("BT /F1 12 Tf (Hi) Tj ET", "");
        assert_eq!(read_pdf(&bytes).expect("reads"), "--- Page 1 ---\nHi");

        let bytes = pdf_with_two_fonts("BT /F2 12 Tf <00240025> Tj ET", "");
        assert!(matches!(
            read_pdf(&bytes),
            Err(OfficeError::PdfUnknownLetters)
        ));
    }

    #[test]
    fn a_page_that_inflates_past_the_limit_reads_as_empty() {
        let mut content = HELLO.to_vec();
        content.resize(MAX_PDF_STREAM_BYTES + 1024, b' ');
        let bytes = pdf_with_page(content, 16);
        assert!(bytes.len() < 64 * 1024, "the bomb is small on disk");
        assert!(matches!(read_pdf(&bytes), Err(OfficeError::PdfNoText)));
    }

    #[test]
    fn pages_that_share_one_stream_stop_at_the_document_limit() {
        // Each page inflates to just under the page limit, so only four fit in the document limit.
        let mut content = HELLO.to_vec();
        content.resize(MAX_PDF_STREAM_BYTES - 1024, b' ');
        let bytes = pdf_with_pages(content, 16, 10);
        assert!(bytes.len() < 64 * 1024, "the bomb is small on disk");
        let text = read_pdf(&bytes).expect("reads");
        assert!(text.contains("--- Page 4 ---"));
        assert!(!text.contains("--- Page 5 ---"));
        assert!(
            text.ends_with(PAGES_NOT_READ),
            "{}",
            &text[text.len() - 80..]
        );
    }

    #[test]
    fn a_read_stopped_by_the_text_limit_counts_the_pages_left() {
        let line = "x".repeat(DOCUMENT_TEXT_LIMIT / 2);
        let content = format!("BT /F1 12 Tf 72 720 Td ({line}) Tj ET\n");
        let bytes = pdf_with_pages(content.into_bytes(), 16, 5);
        let text = read_pdf(&bytes).expect("reads");
        assert!(text.ends_with("\n\n--- 3 further pages were not read ---"));
    }

    #[test]
    fn an_object_stream_that_inflates_past_the_limit_is_not_read() {
        let bytes = pdf_with_page(HELLO.to_vec(), MAX_PDF_STREAM_BYTES + 1024);
        assert!(bytes.len() < 64 * 1024, "the bomb is small on disk");
        assert!(read_pdf(&bytes).is_err());
    }

    /// A Type0 font whose ToUnicode map shows code 0x0041 as `letter`.
    fn font_showing(document: &mut Document, letter: char) -> lopdf::Dictionary {
        use lopdf::{Stream, dictionary};
        let map = format!(
            "/CIDInit /ProcSet findresource begin\n12 dict begin\nbegincmap\n/CMapType 2 def\n\
             2 beginbfchar\n<0041> <{:04X}>\n<4E01> <4E01>\nendbfchar\n\
             endcmap\nCMapName currentdict /CMap defineresource pop\nend\nend\n",
            u32::from(letter)
        );
        let map_id = document.add_object(Stream::new(dictionary! {}, map.into_bytes()));
        dictionary! {
            "Type" => "Font", "Subtype" => "Type0", "BaseFont" => "Test",
            "Encoding" => "Identity-H", "ToUnicode" => map_id,
        }
    }

    /// Adds a page per entry of `fonts`, which is the page's /F1. Every page shows the codes 0x0041 and 0x4E01.
    fn with_page_fonts(mut document: Document, fonts: Vec<Object>) -> Document {
        use lopdf::{Stream, dictionary};
        let content = b"BT /F1 12 Tf 72 720 Td <00414E01> Tj ET\n".to_vec();
        let content_id = document.add_object(Stream::new(dictionary! {}, content));
        let pages_id = document.new_object_id();
        let count = fonts.len() as i64;
        let kids: Vec<Object> = fonts
            .into_iter()
            .map(|font| {
                document
                    .add_object(dictionary! {
                        "Type" => "Page", "Parent" => pages_id, "Contents" => content_id,
                        "Resources" => dictionary! { "Font" => dictionary! { "F1" => font } },
                    })
                    .into()
            })
            .collect();
        document.objects.insert(
            pages_id,
            Object::Dictionary(dictionary! { "Type" => "Pages", "Kids" => kids, "Count" => count }),
        );
        let catalog_id =
            document.add_object(dictionary! { "Type" => "Catalog", "Pages" => pages_id });
        document.trailer.set("Root", catalog_id);
        document
    }

    fn read(mut document: Document) -> String {
        let mut bytes = Vec::new();
        document.save_to(&mut bytes).expect("saves");
        read_pdf(&bytes).expect("reads")
    }

    #[test]
    fn pages_that_reuse_a_name_for_other_fonts_keep_them_apart() {
        let mut document = Document::with_version("1.5");
        let first = font_showing(&mut document, 'P');
        let second = font_showing(&mut document, 'Q');
        let first_id = document.add_object(first);
        let second_id = document.add_object(second);
        let fonts = vec![first_id.into(), second_id.into(), first_id.into()];
        let document = with_page_fonts(document, fonts);
        assert_eq!(
            read(document),
            "--- Page 1 ---\nP\u{4E01}\n\n--- Page 2 ---\nQ\u{4E01}\n\n--- Page 3 ---\nP\u{4E01}"
        );
    }

    #[test]
    fn fonts_written_inside_their_pages_are_kept_apart() {
        let mut document = Document::with_version("1.5");
        let fonts = ['P', 'Q', 'R']
            .map(|letter| Object::Dictionary(font_showing(&mut document, letter)))
            .to_vec();
        let document = with_page_fonts(document, fonts);
        assert_eq!(
            read(document),
            "--- Page 1 ---\nP\u{4E01}\n\n--- Page 2 ---\nQ\u{4E01}\n\n--- Page 3 ---\nR\u{4E01}"
        );
    }

    #[test]
    fn a_damaged_font_reads_the_same_on_every_page() {
        use lopdf::{Stream, dictionary};
        let mut document = Document::with_version("1.5");
        let good = font_showing(&mut document, 'Z');
        let good_id = document.add_object(good);
        let untyped_id = document.add_object(dictionary! { "Subtype" => "Type0" });
        let map_id = document.add_object(Stream::new(dictionary! {}, b"not a map".to_vec()));
        let bad_map_id = document.add_object(dictionary! {
            "Type" => "Font", "Encoding" => "Identity-H", "ToUnicode" => map_id,
        });
        let missing_id = document.new_object_id();
        let fonts = [untyped_id, bad_map_id, missing_id, good_id].repeat(2);
        let document = with_page_fonts(document, fonts.into_iter().map(Object::from).collect());

        // The standard encoding stands in for a map that cannot be parsed. The composite font without a map shows text
        // in unknown letters.
        assert_eq!(
            read(document),
            format!(
                "--- Page 2 ---\nAN\n\n--- Page 4 ---\nZ\u{4E01}\n\n--- Page 6 ---\nAN\n\n--- Page 8 ---\nZ\u{4E01}\n\n\
                 {TEXT_NOT_READ}"
            )
        );
    }

    #[test]
    fn a_font_that_is_not_marked_as_composite_keeps_its_two_byte_codes() {
        let mut document = Document::with_version("1.5");
        let mut font = font_showing(&mut document, 'P');
        font.set("Subtype", "TrueType");
        let font_id = document.add_object(font);
        let document = with_page_fonts(document, vec![font_id.into()]);
        assert_eq!(read(document), "--- Page 1 ---\nP\u{4E01}");
    }

    #[test]
    fn bytes_that_are_not_a_pdf_are_refused() {
        assert!(matches!(
            read_pdf(b"not a pdf"),
            Err(OfficeError::PdfOpen(_))
        ));
    }
}
