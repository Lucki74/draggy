//! Reads the text of a PDF with lopdf, one section per page.
//! Lines break where the text moves vertically, which lopdf's own extraction does not do.

use std::collections::HashMap;
use std::sync::LazyLock;

use lopdf::content::Content;
use lopdf::{Dictionary, Document, Encoding, LoadOptions, Object, ObjectId};

use crate::js::{Pattern, compile, replace_all, trim};
use crate::office_error::OfficeError;
use crate::office_files::{DOCUMENT_TEXT_LIMIT, MAX_PDF_PAGES};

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

/// Past this many parsed fonts, only those of the current page are kept. A large ToUnicode map takes about half a
/// megabyte once parsed, and every page may bring its own.
const MAX_KEPT_FONTS: usize = 64;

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

/// The text of a PDF, one section per page, up to the text limit and the page limit. A last line counts the pages left out.
pub fn read_pdf(bytes: &[u8]) -> Result<String, OfficeError> {
    // lopdf reports a file it cannot parse in its own words. The reference's generic message covers all of them.
    let options = LoadOptions::with_max_decompressed_size(MAX_PDF_STREAM_BYTES);
    let document = Document::load_mem_with_options(bytes, options)
        .map_err(|_| OfficeError::PdfOpen("Invalid PDF structure.".to_owned()))?;
    // A document still carrying its encryption dictionary after loading has not been opened with an empty password.
    if document.is_encrypted() {
        return Err(OfficeError::PdfPassword);
    }

    let pages_by_number = document.get_pages();
    let total = pages_by_number.len();
    let mut reached = 0;
    let mut sections = Vec::new();
    let mut length = 0;
    let mut budget = MAX_PDF_DOCUMENT_BYTES;
    let mut encodings = FontEncodings::new();

    for (number, page_id) in pages_by_number.into_iter().take(MAX_PDF_PAGES) {
        if budget == 0 {
            tracing::debug!(target: "files.documents", "pdf inflate budget spent");
            break;
        }
        let text = normalize_page_text(&page_content_text(
            &document,
            page_id,
            &mut budget,
            &mut encodings,
        ));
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
        return Err(OfficeError::PdfNoText);
    }
    if total > reached {
        sections.push(format!("--- {} {PAGES_NOT_READ}", total - reached));
    }
    tracing::debug!(target: "files.documents", pages = reached, total, chars = length, "pdf pages read");
    Ok(sections.join("\n\n"))
}

/// The parsed encoding of each font read so far, None when it has none. Keyed by the address of the font's dictionary:
/// pages reuse names like /F1 for different fonts, and a font written inside a page has no object id.
type FontEncodings<'a> = HashMap<*const Dictionary, Option<Encoding<'a>>>;

/// The text shown on one page, in content order. A text line that moves to a new height starts a new line. A page
/// whose content cannot be decoded, or inflates past the limit, has no text here, as pdf.js reads on past such damage.
/// What the content inflates to comes out of `budget`; a page that hits its limit spends all of it.
fn page_content_text<'a>(
    document: &'a Document,
    page_id: ObjectId,
    budget: &mut usize,
    encodings: &mut FontEncodings<'a>,
) -> String {
    let limit = MAX_PDF_STREAM_BYTES.min(*budget);
    let fonts = document.get_page_fonts(page_id).unwrap_or_default();
    let mut evicted = FontEncodings::new();
    if encodings.len() > MAX_KEPT_FONTS {
        std::mem::swap(encodings, &mut evicted);
    }
    for &font in fonts.values() {
        let key = std::ptr::from_ref(font);
        encodings.entry(key).or_insert_with(|| {
            evicted.remove(&key).unwrap_or_else(|| {
                font.get_font_encoding_with_limit(document, MAX_PDF_STREAM_BYTES)
                    .ok()
            })
        });
    }
    drop(evicted);
    let inflated = document.get_page_content_with_limit(page_id, limit).ok();
    *budget -= inflated
        .as_ref()
        .map_or(limit, |content| content.len().min(limit));
    let decoded = inflated.and_then(|content| Content::decode(&content).ok());
    let Some(content) = decoded else {
        tracing::debug!(target: "files.documents", "pdf page content skipped");
        return String::new();
    };

    let mut text = String::new();
    let mut encoding: Option<&Encoding<'_>> = None;
    let mut line_y = 0.0_f32;
    let mut leading = 0.0_f32;
    let mut shown_at: Option<f32> = None;

    for operation in &content.operations {
        let operands = &operation.operands;
        match operation.operator.as_str() {
            "BT" => line_y = 0.0,
            "ET" => end_line(&mut text),
            "Tf" => {
                encoding = operands
                    .first()
                    .and_then(|font| font.as_name().ok())
                    .and_then(|name| fonts.get(name))
                    .and_then(|&font| encodings.get(&std::ptr::from_ref(font)))
                    .and_then(Option::as_ref);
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
                if let Some(encoding) = encoding {
                    show(&mut text, encoding, operands);
                }
            }
            _ => {}
        }
    }
    text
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
fn show(text: &mut String, encoding: &Encoding<'_>, operands: &[Object]) {
    for operand in operands {
        match operand {
            Object::String(bytes, _) => push_decoded(text, encoding, bytes),
            Object::Array(items) => {
                for item in items {
                    match item {
                        Object::String(bytes, _) => push_decoded(text, encoding, bytes),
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

fn push_decoded(text: &mut String, encoding: &Encoding<'_>, bytes: &[u8]) {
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

    /// A Type0 font whose ToUnicode map shows code 0x0041 as `letter`, among `padding` other codes.
    fn font_showing(document: &mut Document, letter: char, padding: u32) -> Dictionary {
        use lopdf::{Stream, dictionary};
        use std::fmt::Write;
        let mut map = String::from(
            "/CIDInit /ProcSet findresource begin\n12 dict begin\nbegincmap\n/CMapType 2 def\n\
             1 begincodespacerange\n<0000> <FFFF>\nendcodespacerange\n",
        );
        let _ = write!(
            map,
            "1 beginbfchar\n<0041> <{:04X}>\nendbfchar\n",
            u32::from(letter)
        );
        for code in 0x4E00..0x4E00 + padding {
            let _ = write!(map, "1 beginbfchar\n<{code:04X}> <{code:04X}>\nendbfchar\n");
        }
        map.push_str("endcmap\nCMapName currentdict /CMap defineresource pop\nend\nend\n");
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

    /// The text of every page, read with one set of encodings. Each must match the page read with a set of its own.
    fn page_texts(document: &Document) -> Vec<String> {
        let mut shared = FontEncodings::new();
        let mut read = Vec::new();
        for page_id in document.get_pages().into_values() {
            let mut budget = MAX_PDF_DOCUMENT_BYTES;
            let text = page_content_text(document, page_id, &mut budget, &mut shared);
            let mut fresh = FontEncodings::new();
            let alone = page_content_text(document, page_id, &mut budget, &mut fresh);
            assert_eq!(text, alone);
            read.push(text);
        }
        read
    }

    #[test]
    fn pages_that_share_a_font_with_a_large_map_all_read() {
        let mut document = Document::with_version("1.5");
        let font = font_showing(&mut document, 'Z', 3000);
        let font_id = document.add_object(font);
        let mut document = with_page_fonts(document, vec![font_id.into(); 3]);
        assert_eq!(page_texts(&document), ["Z\u{4E01}\n"; 3]);

        let mut bytes = Vec::new();
        document.save_to(&mut bytes).expect("saves");
        assert_eq!(
            read_pdf(&bytes).expect("reads"),
            "--- Page 1 ---\nZ\u{4E01}\n\n--- Page 2 ---\nZ\u{4E01}\n\n--- Page 3 ---\nZ\u{4E01}"
        );
    }

    #[test]
    fn a_font_is_parsed_once_for_all_its_pages() {
        let mut document = Document::with_version("1.5");
        let font = font_showing(&mut document, 'Z', 2);
        let font_id = document.add_object(font);
        let document = with_page_fonts(document, vec![font_id.into(); 2]);
        let pages: Vec<ObjectId> = document.get_pages().into_values().collect();
        let mut encodings = FontEncodings::new();
        let mut budget = MAX_PDF_DOCUMENT_BYTES;
        page_content_text(&document, pages[0], &mut budget, &mut encodings);
        assert_eq!(encodings.len(), 1);

        // A second parse would bring the text back.
        encodings.values_mut().for_each(|encoding| *encoding = None);
        let text = page_content_text(&document, pages[1], &mut budget, &mut encodings);
        assert_eq!(text, "");
    }

    #[test]
    fn pages_that_reuse_a_name_for_other_fonts_keep_them_apart() {
        let mut document = Document::with_version("1.5");
        let first = font_showing(&mut document, 'P', 2);
        let second = font_showing(&mut document, 'Q', 2);
        let first_id = document.add_object(first);
        let second_id = document.add_object(second);
        let fonts = vec![first_id.into(), second_id.into(), first_id.into()];
        let document = with_page_fonts(document, fonts);
        assert_eq!(
            page_texts(&document),
            ["P\u{4E01}\n", "Q\u{4E01}\n", "P\u{4E01}\n"]
        );
    }

    #[test]
    fn fonts_written_inside_their_pages_are_kept_apart() {
        let mut document = Document::with_version("1.5");
        let fonts = ['P', 'Q', 'R']
            .map(|letter| Object::Dictionary(font_showing(&mut document, letter, 2)))
            .to_vec();
        let document = with_page_fonts(document, fonts);
        assert_eq!(
            page_texts(&document),
            ["P\u{4E01}\n", "Q\u{4E01}\n", "R\u{4E01}\n"]
        );
    }

    #[test]
    fn a_damaged_font_reads_the_same_on_every_page() {
        use lopdf::{Stream, dictionary};
        let mut document = Document::with_version("1.5");
        let good = font_showing(&mut document, 'Z', 2);
        let good_id = document.add_object(good);
        let untyped_id = document.add_object(dictionary! { "Subtype" => "Type0" });
        let map_id = document.add_object(Stream::new(dictionary! {}, b"not a map".to_vec()));
        let bad_map_id = document.add_object(dictionary! {
            "Type" => "Font", "Encoding" => "Identity-H", "ToUnicode" => map_id,
        });
        let missing_id = document.new_object_id();
        let fonts = [untyped_id, bad_map_id, missing_id, good_id].repeat(2);
        let document = with_page_fonts(document, fonts.into_iter().map(Object::from).collect());

        let texts = page_texts(&document);
        assert_eq!(texts[..4], texts[4..]);
        // The standard encoding stands in for a map that cannot be parsed; the other two have no encoding.
        assert_eq!(texts[..4], ["", "AN\n", "", "Z\u{4E01}\n"]);
    }

    #[test]
    fn fonts_no_longer_in_use_are_dropped_past_the_limit() {
        let mut document = Document::with_version("1.5");
        let letters: Vec<char> = ('\u{100}'..).take(MAX_KEPT_FONTS * 3).collect();
        let fonts = letters
            .iter()
            .map(|&letter| Object::Dictionary(font_showing(&mut document, letter, 2)))
            .collect();
        let document = with_page_fonts(document, fonts);
        let expected: Vec<String> = letters
            .iter()
            .map(|letter| format!("{letter}\u{4E01}\n"))
            .collect();
        assert_eq!(page_texts(&document), expected);

        let mut encodings = FontEncodings::new();
        for page_id in document.get_pages().into_values() {
            page_content_text(
                &document,
                page_id,
                &mut { MAX_PDF_DOCUMENT_BYTES },
                &mut encodings,
            );
            assert!(encodings.len() <= MAX_KEPT_FONTS + 1);
        }
    }

    #[test]
    fn a_page_keeps_its_fonts_when_others_are_dropped() {
        let mut document = Document::with_version("1.5");
        let font = font_showing(&mut document, 'Z', 2);
        let font_id = document.add_object(font);
        let document = with_page_fonts(document, vec![font_id.into(); 2]);
        let pages: Vec<ObjectId> = document.get_pages().into_values().collect();
        let mut encodings = FontEncodings::new();
        let mut budget = MAX_PDF_DOCUMENT_BYTES;
        page_content_text(&document, pages[0], &mut budget, &mut encodings);
        encodings.values_mut().for_each(|encoding| *encoding = None);
        let others = vec![Dictionary::new(); MAX_KEPT_FONTS];
        encodings.extend(others.iter().map(|font| (std::ptr::from_ref(font), None)));

        let text = page_content_text(&document, pages[1], &mut budget, &mut encodings);
        assert_eq!(encodings.len(), 1);
        assert_eq!(text, "", "a second parse would bring the text back");
    }

    #[test]
    fn bytes_that_are_not_a_pdf_are_refused() {
        assert!(matches!(
            read_pdf(b"not a pdf"),
            Err(OfficeError::PdfOpen(_))
        ));
    }
}
