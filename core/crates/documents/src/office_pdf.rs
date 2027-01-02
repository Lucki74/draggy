//! Reads the text of a PDF with lopdf, one section per page.
//! Lines break where the text moves vertically, which lopdf's own extraction does not do.

use std::sync::LazyLock;

use lopdf::content::Content;
use lopdf::{Dictionary, Document, Encoding, Object, ObjectId, Stream};

use crate::js::{Pattern, compile, replace_all, trim};
use crate::office_error::OfficeError;
use crate::office_files::{DOCUMENT_TEXT_LIMIT, MAX_PDF_PAGES};
use crate::office_pdf_letters::{FontLetters, Letters, limit_tables};
use crate::office_pdf_lines::{Lines, Place, Point};
use crate::office_pdf_loading::load;
use crate::office_pdf_streams::{NotInflated, STREAM_COST, inflate};
use crate::office_pdf_widths::FontWidths;

/// The most one stream, or one page's content, may inflate to. A few kilobytes of flate, filters chained, can inflate
/// to gigabytes.
#[cfg(not(test))]
pub(crate) const MAX_PDF_STREAM_BYTES: usize = 16 * 1024 * 1024;
/// The most all pages' content may inflate to together. Every page may point at the same small stream.
#[cfg(not(test))]
const MAX_PDF_DOCUMENT_BYTES: usize = 64 * 1024 * 1024;
/// Small under test, so the refusals can be shown with streams that are cheap to build.
#[cfg(test)]
pub(crate) const MAX_PDF_STREAM_BYTES: usize = 1024 * 1024;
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

/// How many forms may be drawn inside each other.
const MAX_FORM_DEPTH: usize = 12;
/// The most graphics states that are kept to go back to.
const MAX_SAVED_STATES: usize = 256;
/// How many levels up the page tree fonts and forms are looked for.
const MAX_RESOURCE_LEVELS: usize = 32;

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
    limit_blank_lines(&replace_all(&SPACES, raw, |_| " ".to_owned()))
}

fn limit_blank_lines(text: &str) -> String {
    let text = replace_all(&BLANK_LINES, text, |_| "\n\n".to_owned());
    trim(&text).to_owned()
}

/// How the text of a PDF ends when some of its pages were not read.
pub(crate) const PAGES_NOT_READ: &str = "further pages were not read ---";

/// Stands after the pages when some text was left out.
const TEXT_NOT_READ: &str =
    "--- Some text could not be read, because its font does not say which letters it shows ---";

/// The text of a PDF, one section per page, up to the text limit and the page limit. A last line counts the pages left out.
pub fn read_pdf(bytes: &[u8]) -> Result<String, OfficeError> {
    let mut document = load(bytes)?;
    // A document still carrying its encryption dictionary after loading has not been opened with an empty password.
    if document.is_encrypted() {
        return Err(OfficeError::PdfPassword);
    }

    let mut pages = document.get_pages();
    let total = pages.len();
    pages.retain(|&number, _| number as usize <= MAX_PDF_PAGES);
    let readable = limit_tables(&mut document, &pages.values().copied().collect::<Vec<_>>());
    let document = document;
    let mut fonts = Fonts::default();
    let mut reached = 0;
    let mut sections = Vec::new();
    let mut length = 0;
    let mut budget = MAX_PDF_DOCUMENT_BYTES;
    let mut unread = false;
    let mut damaged = false;

    for (number, page_id) in pages.into_iter().take(readable) {
        if budget == 0 {
            tracing::debug!(target: "files.documents", "pdf inflate budget spent");
            damaged = true;
            break;
        }
        let mut page = Page::new(&document, &mut fonts, budget);
        page.draw(page_id);
        budget = page.budget_left(budget);
        unread |= page.unread;
        damaged |= page.damaged;
        let text = limit_blank_lines(&page.lines.into_text());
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
        } else if damaged {
            OfficeError::PdfNotRead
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

/// What was read of the fonts so far.
#[derive(Default)]
struct Fonts<'a> {
    letters: FontLetters<'a>,
    widths: FontWidths,
}

/// The dictionaries a page takes its fonts and forms from, its own first.
pub(crate) fn page_resources(document: &Document, page: ObjectId) -> Vec<&Dictionary> {
    let mut found = Vec::new();
    let mut node = document.get_dictionary(page).ok();
    for _ in 0..MAX_RESOURCE_LEVELS {
        let Some(level) = node else { break };
        found.extend(document.get_dict_in_dict(level, b"Resources").ok());
        node = document.get_dict_in_dict(level, b"Parent").ok();
    }
    found
}

/// A matrix as a PDF writes it: `x' = a x + c y + e`, `y' = b x + d y + f`.
#[derive(Debug, Clone, Copy)]
struct Matrix([f32; 6]);

impl Matrix {
    const NONE: Self = Self([1.0, 0.0, 0.0, 1.0, 0.0, 0.0]);

    fn read(operands: &[Object]) -> Option<Self> {
        let mut matrix = [0.0; 6];
        for (index, value) in matrix.iter_mut().enumerate() {
            *value = number(operands, index)?;
        }
        Some(Self(matrix))
    }

    /// This matrix first, then `outer`.
    fn then(self, outer: Self) -> Self {
        let [a, b, c, d, e, f] = self.0;
        let x = outer.along(a, b);
        let y = outer.along(c, d);
        let origin = outer.along(e, f);
        Self([
            x.x,
            x.y,
            y.x,
            y.y,
            origin.x + outer.0[4],
            origin.y + outer.0[5],
        ])
    }

    fn moved(self, x: f32, y: f32) -> Self {
        Self([1.0, 0.0, 0.0, 1.0, x, y]).then(self)
    }

    /// Where a move by `x` and `y` leads, seen from the start.
    fn along(self, x: f32, y: f32) -> Point {
        let [a, b, c, d, ..] = self.0;
        Point {
            x: a * x + c * y,
            y: b * x + d * y,
        }
    }

    fn origin(self) -> Point {
        Point {
            x: self.0[4],
            y: self.0[5],
        }
    }
}

/// The part of the graphics state that says how text is set. `q` keeps it and `Q` brings it back.
#[derive(Clone, Copy)]
struct State<'a> {
    page: Matrix,
    font: Option<&'a Dictionary>,
    size: f32,
    letter_space: f32,
    word_space: f32,
    stretch: f32,
    leading: f32,
}

/// Reads the text of one page, in content order.
struct Page<'a, 'f> {
    document: &'a Document,
    fonts: &'f mut Fonts<'a>,
    lines: Lines,
    /// The most the text may grow to.
    limit: usize,
    /// What the content of the page and its forms may still inflate to, and how many values and commands it may still have.
    bytes: usize,
    parts: usize,
    /// The forms that are being drawn, each inside the one before it.
    forms: Vec<*const Stream>,
    /// The page shows text whose letters are not known.
    unread: bool,
    /// Some content cannot be decoded or passes a limit.
    damaged: bool,
}

impl<'a, 'f> Page<'a, 'f> {
    fn new(document: &'a Document, fonts: &'f mut Fonts<'a>, budget: usize) -> Self {
        let limit = MAX_PDF_STREAM_BYTES.min(budget);
        Self {
            document,
            fonts,
            lines: Lines::default(),
            limit,
            bytes: limit,
            parts: MAX_PDF_PAGE_PARTS,
            forms: Vec::new(),
            unread: false,
            damaged: false,
        }
    }

    /// What is left of the document's `budget`. The part of the text that is longer than the content counts too.
    fn budget_left(&self, budget: usize) -> usize {
        let content = self.limit - self.bytes;
        budget.saturating_sub(content.max(self.lines.written()))
    }

    fn draw(&mut self, page: ObjectId) {
        let resources = page_resources(self.document, page);
        let state = State {
            page: Matrix::NONE,
            font: None,
            size: 0.0,
            letter_space: 0.0,
            word_space: 0.0,
            stretch: 1.0,
            leading: 0.0,
        };
        let content = self.page_content(page);
        self.run(content, &resources, state);
    }

    /// The content of a page, which may be cut into many streams. None when it passes the limit. A stream that cannot be
    /// decoded is taken as it is, as lopdf does.
    fn page_content(&mut self, page: ObjectId) -> Option<Vec<u8>> {
        let document = self.document;
        let mut content = Vec::new();
        let mut kept = 0;
        for id in document.get_page_contents(page) {
            let stream = document.get_object(id).and_then(Object::as_stream);
            let Ok(stream) = stream else {
                self.spend(STREAM_COST)?;
                continue;
            };
            kept += stream.content.len();
            match self.inflate(stream) {
                Ok(part) => content.extend(part),
                Err(NotInflated::TooLarge) => return None,
                Err(NotInflated::Damaged) => {
                    self.spend(stream.content.len())?;
                    content.extend_from_slice(&stream.content);
                }
            }
            content.push(b'\n');
        }
        self.damaged |= is_lost(&content, kept);
        Some(content)
    }

    /// Takes `cost` out of the page's limit. None when that much is not left, which spends the rest.
    fn spend(&mut self, cost: usize) -> Option<()> {
        let left = self.bytes.checked_sub(cost);
        self.bytes = left.unwrap_or(0);
        left.map(|_| ())
    }

    /// What `stream` holds, paid for out of the page's limit.
    fn inflate(&mut self, stream: &Stream) -> Result<Vec<u8>, NotInflated> {
        let (content, cost) = inflate(stream, self.bytes);
        self.spend(cost).ok_or(NotInflated::TooLarge)?;
        content
    }

    /// Reads on past content that cannot be decoded, as pdf.js does.
    fn run(&mut self, content: Option<Vec<u8>>, resources: &[&'a Dictionary], state: State<'a>) {
        let decoded = content.and_then(|content| {
            let (start, parts) = first_commands(&content, self.parts);
            self.parts -= parts;
            self.damaged |= start.len() < content.len();
            Content::decode(start).ok()
        });
        let Some(content) = decoded else {
            tracing::debug!(target: "files.documents", "pdf page content skipped");
            self.damaged = true;
            return;
        };
        self.show_content(&content, resources, state);
    }

    fn show_content(&mut self, content: &Content, resources: &[&'a Dictionary], state: State<'a>) {
        let mut state = state;
        let mut saved = Vec::new();
        let mut not_saved = 0_usize;
        // Where the line and the next letter start.
        let mut line = Matrix::NONE;
        let mut pen = Matrix::NONE;
        for operation in &content.operations {
            let operands = &operation.operands;
            let value = |index| number(operands, index);
            match operation.operator.as_str() {
                "q" if saved.len() < MAX_SAVED_STATES => saved.push(state),
                "q" => not_saved += 1,
                "Q" if not_saved > 0 => not_saved -= 1,
                "Q" => state = saved.pop().unwrap_or(state),
                "cm" => {
                    if let Some(matrix) = Matrix::read(operands) {
                        state.page = matrix.then(state.page);
                    }
                }
                "Do" => {
                    let name = operands.first().and_then(|name| name.as_name().ok());
                    if let Some(name) = name {
                        self.draw_form(resources, name, state);
                    }
                }
                "BT" => (line, pen) = (Matrix::NONE, Matrix::NONE),
                "ET" => self.lines.end_object(),
                "Tf" => {
                    let name = operands.first().and_then(|name| name.as_name().ok());
                    state.font = name
                        .and_then(|name| find(self.document, resources, b"Font", name))
                        .and_then(|font| font.as_dict().ok());
                    state.size = value(1).unwrap_or(state.size);
                }
                "Tc" => state.letter_space = value(0).unwrap_or(state.letter_space),
                "Tw" => state.word_space = value(0).unwrap_or(state.word_space),
                "Tz" => state.stretch = value(0).map_or(state.stretch, |percent| percent / 100.0),
                "TL" => state.leading = value(0).unwrap_or(state.leading),
                "Td" | "TD" => {
                    let down = value(1).unwrap_or(0.0);
                    if operation.operator == "TD" {
                        state.leading = -down;
                    }
                    line = line.moved(value(0).unwrap_or(0.0), down);
                    pen = line;
                }
                "Tm" => {
                    line = Matrix::read(operands).unwrap_or(line);
                    pen = line;
                }
                "T*" => {
                    line = line.moved(0.0, -state.leading);
                    pen = line;
                    // Without a line height the text stays where it is.
                    if state.leading == 0.0 {
                        self.lines.end_line();
                    }
                }
                "Tj" | "TJ" => self.show(&state, &mut pen, operands),
                "'" | "\"" => {
                    if operation.operator == "\"" {
                        state.word_space = value(0).unwrap_or(state.word_space);
                        state.letter_space = value(1).unwrap_or(state.letter_space);
                    }
                    line = line.moved(0.0, -state.leading);
                    pen = line;
                    // Without a line height the text stays where it is.
                    if state.leading == 0.0 {
                        self.lines.end_line();
                    }
                    self.show(&state, &mut pen, operands);
                }
                _ => {}
            }
        }
    }

    /// Draws a form, which is a piece of a page kept as an object of its own. Its content comes out of the page's limits.
    fn draw_form(&mut self, resources: &[&'a Dictionary], name: &[u8], state: State<'a>) {
        let document = self.document;
        let Some(Object::Stream(form)) = find(document, resources, b"XObject", name) else {
            return;
        };
        let kind = form.dict.get_deref(b"Subtype", document);
        if !matches!(kind.and_then(Object::as_name), Ok(b"Form")) {
            return;
        }
        if self.forms.contains(&std::ptr::from_ref(form)) {
            return;
        }
        if self.forms.len() >= MAX_FORM_DEPTH || self.bytes < STREAM_COST || self.parts == 0 {
            tracing::debug!(target: "files.documents", "pdf form skipped");
            self.damaged = true;
            return;
        }
        let matrix = form.dict.get_deref(b"Matrix", document);
        let matrix = matrix
            .and_then(Object::as_array)
            .ok()
            .and_then(|matrix| Matrix::read(matrix));
        let state = State {
            page: matrix.unwrap_or(Matrix::NONE).then(state.page),
            ..state
        };
        let own = document.get_dict_in_dict(&form.dict, b"Resources").ok();
        let content = self.inflate(form).ok();
        let lost = |content: &Vec<u8>| is_lost(content, form.content.len());
        self.damaged |= content.as_ref().is_some_and(lost);
        self.forms.push(form);
        self.run(
            content,
            own.as_ref().map_or(resources, std::slice::from_ref),
            state,
        );
        self.forms.pop();
    }

    /// Shows the strings of a text-showing operation. A number between them moves the pen.
    fn show(&mut self, state: &State<'a>, pen: &mut Matrix, operands: &[Object]) {
        for operand in operands {
            match operand {
                Object::String(bytes, _) => self.show_string(state, pen, bytes),
                Object::Array(items) => {
                    for (index, item) in items.iter().enumerate() {
                        if let Object::String(bytes, _) = item {
                            self.show_string(state, pen, bytes);
                        } else if let Some(kern) = number(items, index) {
                            self.advance(state, pen, -kern / 1000.0 * state.size);
                        }
                    }
                }
                _ => {}
            }
        }
    }

    fn show_string(&mut self, state: &State<'a>, pen: &mut Matrix, bytes: &[u8]) {
        if bytes.is_empty() {
            return;
        }
        let Some(font) = state.font else {
            self.unread = true;
            return;
        };
        let widths = self.fonts.widths.get(self.document, font);
        let run = widths.measure(bytes);
        let em = widths.em * state.size;
        let vertical = widths.vertical;
        let from = pen.then(state.page);
        let em = if vertical {
            from.along(0.0, -em)
        } else {
            from.along(em * state.stretch, 0.0)
        };
        let start = from.origin();
        let spaces = run.codes as f32 * state.letter_space + run.spaces as f32 * state.word_space;
        self.advance(state, pen, run.width * state.size + spaces);
        let end = pen.then(state.page).origin();

        self.fonts.letters.read(self.document, font);
        let mut text = String::new();
        match self.fonts.letters.get(font) {
            Some(Letters::Unknown) | None => self.unread = true,
            Some(letters) => {
                let left = self.limit.saturating_sub(self.lines.written());
                push_decoded(&mut text, left, letters, bytes);
            }
        }
        self.lines.add(&text, Place { start, end, em });
    }

    /// Moves the pen in the direction of writing.
    fn advance(&mut self, state: &State<'a>, pen: &mut Matrix, distance: f32) {
        let vertical = state
            .font
            .is_some_and(|font| self.fonts.widths.get(self.document, font).vertical);
        *pen = if vertical {
            pen.moved(0.0, -distance)
        } else {
            pen.moved(distance * state.stretch, 0.0)
        };
    }
}

/// lopdf gives nothing for a damaged stream. An empty one is only a few bytes long in the file.
fn is_lost(content: &[u8], kept: usize) -> bool {
    content.trim_ascii().is_empty() && kept > 16
}

/// The font or form called `name`.
fn find<'a>(
    document: &'a Document,
    resources: &[&'a Dictionary],
    kind: &[u8],
    name: &[u8],
) -> Option<&'a Object> {
    resources.iter().find_map(|resources| {
        let named = document.get_dict_in_dict(resources, kind).ok()?;
        Some(document.dereference(named.get(name).ok()?).ok()?.1)
    })
}

/// The start of `content`, up to the most values and commands read from one page, as lopdf keeps each of them in memory.
/// A command counts twice, for the room it takes. Parts need no space between them, so a change between letters and
/// digits starts a new one. A command cut in half is not read. Returns how many it counted as well.
fn first_commands(content: &[u8], most: usize) -> (&[u8], usize) {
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
            if parts > most {
                tracing::debug!(target: "files.documents", "pdf page command limit reached");
                return (&content[..index], most);
            }
        }
        last = kind;
    }
    (content, parts)
}

fn number(operands: &[Object], index: usize) -> Option<f32> {
    match operands.get(index)? {
        Object::Integer(value) => Some(*value as f32),
        Object::Real(value) => Some(*value),
        _ => None,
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
    use lopdf::dictionary;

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
        use lopdf::{SaveOptions, Stream, StringFormat};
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
        use lopdf::{Dictionary, Stream};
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
            let (start, _) = first_commands(&content, MAX_PDF_PAGE_PARTS);
            assert!(start.len() < content.len(), "{filler}");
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
        let (start, _) = first_commands(&content, MAX_PDF_PAGE_PARTS);
        assert_eq!(start.len(), content.len());
        let bytes = pdf_with_page(content, 16);
        assert_eq!(read_pdf(&bytes).expect("reads"), "--- Page 1 ---\nHello");
    }

    /// `count` pages with the same content, in a font whose code 1 stands for `letters` and code 2 for an X.
    fn pdf_with_long_letters(content: Vec<u8>, letters: &str, count: usize) -> Vec<u8> {
        use lopdf::Stream;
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
        use lopdf::Stream;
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
        assert!(matches!(read_pdf(&bytes), Err(OfficeError::PdfNotRead)));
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

    /// `count` pages with this content, which can draw a form /X that holds `form`, with fonts of its own.
    fn pdf_with_form(content: &str, count: usize, form: Vec<u8>, table: &str) -> Vec<u8> {
        let mut document =
            Document::load_mem(&pdf_with_pages(content.into(), 0, count)).expect("loads");
        let table = document.add_object(Stream::new(dictionary! {}, table.into()));
        let own = dictionary! {
            "Type" => "Font", "Subtype" => "Type0", "BaseFont" => "Sample", "Encoding" => "Identity-H",
            "ToUnicode" => table,
        };
        let plain = dictionary! {
            "Type" => "Font", "Subtype" => "Type1", "BaseFont" => "Helvetica", "Encoding" => "WinAnsiEncoding",
        };
        let fonts = dictionary! { "F1" => plain.clone(), "F2" => own };
        let mut form = Stream::new(
            dictionary! { "Subtype" => "Form", "Resources" => dictionary! { "Font" => fonts } },
            form,
        );
        form.compress().expect("compresses");
        let form = document.add_object(form);
        let pages: Vec<ObjectId> = document.page_iter().collect();
        for page in pages {
            let page = document.get_dictionary_mut(page).expect("a page");
            page.set(
                "Resources",
                dictionary! {
                    "Font" => dictionary! { "F1" => plain.clone() },
                    "XObject" => dictionary! { "X" => form },
                },
            );
        }
        let mut bytes = Vec::new();
        document.save_to(&mut bytes).expect("saves");
        bytes
    }

    #[test]
    fn forms_count_towards_the_limits_of_the_page_and_the_document() {
        let mut form = HELLO.to_vec();
        form.resize(MAX_PDF_STREAM_BYTES / 4, b' ');
        // Every page has room for three forms beside its own content. The fourth is over the limit.
        let content = format!(
            "{} BT /F1 12 Tf 0 -200 Td (End) Tj ET",
            "1 0 0 1 0 -20 cm /X Do ".repeat(10)
        );
        let bytes = pdf_with_form(&content, 10, form, "");
        assert!(bytes.len() < 64 * 1024, "the bomb is small on disk");
        let text = read_pdf(&bytes).expect("reads");
        let page = "Hello\nHello\nHello\nEnd";
        let pages: Vec<String> = (1..=4)
            .map(|number| format!("--- Page {number} ---\n{page}"))
            .collect();
        assert_eq!(
            text,
            pages.join("\n\n") + "\n\n--- 6 further pages were not read ---"
        );
    }

    /// Less than the limit of a page, which would refuse it.
    const HOLLOW_BYTES: usize = MAX_PDF_STREAM_BYTES - 64 * 1024;

    /// A stream that comes out empty: `size` blanks as hexadecimal digits, compressed.
    fn hollow(size: usize) -> Stream {
        let mut stream = Stream::new(Dictionary::new(), vec![b' '; size]);
        stream.compress().expect("compresses");
        let filters = [b"FlateDecode".as_slice(), b"ASCIIHexDecode"];
        let filters = filters.map(|name| Object::Name(name.to_vec()));
        stream.dict.set("Filter", filters.to_vec());
        stream
    }

    /// Ten pages that say Hello, changed by `change`.
    fn ten_pages(change: impl Fn(&mut Document, ObjectId)) -> Vec<u8> {
        let bytes = pdf_with_form("BT /F1 12 Tf (Hello) Tj ET /X Do", 10, Vec::new(), "");
        let mut document = Document::load_mem(&bytes).expect("loads");
        let pages: Vec<ObjectId> = document.page_iter().collect();
        for page in pages {
            change(&mut document, page);
        }
        let mut bytes = Vec::new();
        document.save_to(&mut bytes).expect("saves");
        bytes
    }

    /// Four pages may each inflate to the page limit before the limit of the document is reached.
    fn assert_stops_after_four_pages(bytes: &[u8]) {
        assert!(bytes.len() < 256 * 1024, "the bomb is small on disk");
        let pages: Vec<String> = (1..=4)
            .map(|number| format!("--- Page {number} ---\nHello\n\n"))
            .collect();
        assert_eq!(
            read_pdf(bytes).expect("reads"),
            pages.concat() + "--- 6 further pages were not read ---"
        );
    }

    #[test]
    fn a_form_that_comes_out_empty_pays_for_what_was_inflated() {
        // The ten pages draw one form, again and again.
        let mut document = Document::load_mem(&ten_pages(|_, _| ())).expect("loads");
        let form = document.add_object(form_of(hollow(HOLLOW_BYTES)));
        let pages: Vec<ObjectId> = document.page_iter().collect();
        for page in pages {
            draw_forms(&mut document, page, &[form; 10]);
        }
        let mut bytes = Vec::new();
        document.save_to(&mut bytes).expect("saves");
        assert_stops_after_four_pages(&bytes);
    }

    #[test]
    fn many_small_forms_that_come_out_empty_pay_as_one_does() {
        let bytes = ten_pages(|document, page| {
            let forms: Vec<ObjectId> = (0..10)
                .map(|_| document.add_object(form_of(hollow(HOLLOW_BYTES))))
                .collect();
            draw_forms(document, page, &forms);
        });
        assert_stops_after_four_pages(&bytes);
    }

    #[test]
    fn page_content_in_many_pieces_pays_for_what_was_inflated() {
        let bytes = ten_pages(|document, page| {
            let mut contents = vec![
                document
                    .add_object(Stream::new(Dictionary::new(), HELLO.to_vec()))
                    .into(),
            ];
            contents.extend((0..16).map(|_| Object::from(document.add_object(hollow(200 * 1024)))));
            let page = document.get_dictionary_mut(page).expect("a page");
            page.set("Contents", contents);
        });
        assert!(bytes.len() < 256 * 1024, "the bomb is small on disk");
        let text = read_pdf(&bytes).expect("reads");
        assert_eq!(text.matches("Hello").count(), 4);
        assert!(text.ends_with(PAGES_NOT_READ));
    }

    #[test]
    fn rows_wider_than_the_limit_are_refused() {
        for columns in [i64::MAX, 1 << 45, MAX_PDF_STREAM_BYTES as i64 + 1] {
            let bytes = ten_pages(|document, page| {
                let mut form = Stream::new(Dictionary::new(), vec![b' '; 4096]);
                form.compress().expect("compresses");
                let params = dictionary! { "Predictor" => 12, "Columns" => columns };
                form.dict.set("DecodeParms", params);
                let form = document.add_object(form_of(form));
                draw_forms(document, page, &[form]);
            });
            let text = read_pdf(&bytes).expect("reads");
            assert_eq!(text.matches("Hello").count(), 10);
        }
    }

    #[test]
    fn rows_that_come_to_nothing_pay_for_what_was_inflated() {
        // The first row does not say how it was predicted, so all that was inflated is thrown away.
        let bytes = ten_pages(|document, page| {
            let mut form = Stream::new(Dictionary::new(), vec![b' '; HOLLOW_BYTES]);
            form.compress().expect("compresses");
            let params = dictionary! { "Predictor" => 12, "Columns" => 4 };
            form.dict.set("DecodeParms", params);
            let form = document.add_object(form_of(form));
            draw_forms(document, page, &[form; 10]);
        });
        assert_stops_after_four_pages(&bytes);
    }

    #[test]
    fn a_large_page_under_two_filters_is_read() {
        // Numbers that hardly repeat, so that every step is long.
        let mut seed = 7_u32;
        let mut content = String::from_utf8_lossy(HELLO).into_owned();
        while content.len() < MAX_PDF_STREAM_BYTES - 64 * 1024 {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            content.push_str(&format!("({seed:x}{seed:x}) Tx\n"));
        }
        let mut stream = Stream::new(Dictionary::new(), content.into_bytes());
        stream.compress().expect("compresses");
        let filters = [b"ASCII85Decode".as_slice(), b"FlateDecode"];
        let filters = filters.map(|name| Object::Name(name.to_vec()));
        stream.dict.set("Filter", filters.to_vec());
        stream.set_content(ascii85(&stream.content));
        let mut document = Document::load_mem(&ten_pages(|_, _| ())).expect("loads");
        let content = document.add_object(stream);
        let pages: Vec<ObjectId> = document.page_iter().collect();
        for page in pages {
            let page = document.get_dictionary_mut(page).expect("a page");
            page.set("Contents", content);
        }
        let mut bytes = Vec::new();
        document.save_to(&mut bytes).expect("saves");
        let text = read_pdf(&bytes).expect("reads");
        assert_eq!(text.matches("Hello").count(), 4);
    }

    fn ascii85(bytes: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        for chunk in bytes.chunks(4) {
            let mut group = [0; 4];
            group[..chunk.len()].copy_from_slice(chunk);
            let value = u32::from_be_bytes(group);
            let digits = [85_u32.pow(4), 85_u32.pow(3), 85_u32.pow(2), 85, 1];
            let digits = digits.map(|power| (value / power % 85) as u8 + b'!');
            out.extend_from_slice(&digits[..=chunk.len()]);
        }
        out.extend_from_slice(b"~>");
        out
    }

    fn form_of(mut stream: Stream) -> Stream {
        stream.dict.set("Subtype", Object::Name(b"Form".to_vec()));
        stream
    }

    /// Lets `page` draw these forms after its text.
    fn draw_forms(document: &mut Document, page: ObjectId, forms: &[ObjectId]) {
        let mut content = HELLO.to_vec();
        let mut named = Dictionary::new();
        for (index, form) in forms.iter().enumerate() {
            content.extend(format!("/X{index} Do ").bytes());
            named.set(format!("X{index}"), *form);
        }
        let content = document.add_object(Stream::new(Dictionary::new(), content));
        let font = dictionary! {
            "Type" => "Font", "Subtype" => "Type1", "BaseFont" => "Helvetica", "Encoding" => "WinAnsiEncoding",
        };
        let page = document.get_dictionary_mut(page).expect("a page");
        page.set("Contents", content);
        page.set(
            "Resources",
            dictionary! { "Font" => dictionary! { "F1" => font }, "XObject" => named },
        );
    }

    #[test]
    fn letter_tables_that_come_out_empty_pay_for_what_was_inflated() {
        let codes: Vec<&str> = vec!["<0001> <0001> <0058>"; 200];
        let bytes = pdf_with_letter_tables(&codes, 10);
        let mut document = Document::load_mem(&bytes).expect("loads");
        for object in document.objects.values_mut() {
            if let Object::Stream(stream) = object
                && stream.content.starts_with(b"/CIDInit")
            {
                *stream = hollow(900 * 1024);
            }
        }
        let mut bytes = Vec::new();
        document.save_to(&mut bytes).expect("saves");
        assert!(bytes.len() < 512 * 1024, "the bomb is small on disk");
        let document = &mut Document::load_mem(&bytes).expect("loads");
        let pages: Vec<ObjectId> = document.page_iter().collect();
        assert_eq!(pages.len(), 20);
        assert!(limit_tables(document, &pages) < 20);
    }

    #[test]
    fn a_form_shares_the_command_limit_of_the_page() {
        let commands = "1 g ".repeat(MAX_PDF_PAGE_PARTS / 8);
        let content = "/X Do ".repeat(10);
        let form = format!("BT /F1 12 Tf (Hello) Tj ET {commands}");
        let bytes = pdf_with_form(&content, 1, form.into_bytes(), "");
        let text = read_pdf(&bytes).expect("reads");
        assert_eq!(text.matches("Hello").count(), 3);
    }

    #[test]
    fn a_letter_table_in_a_form_is_held_to_the_limit() {
        let table = "/CIDInit /ProcSet findresource begin\n12 dict begin\nbegincmap\n/CMapType 2 def\n\
             1 beginbfrange\n<00000000> <03FFFFFF> <0058>\nendbfrange\n\
             endcmap\nCMapName currentdict /CMap defineresource pop\nend\nend\n";
        let form = b"BT /F1 12 Tf (Hello) Tj /F2 12 Tf <0001> Tj ET".to_vec();
        let bytes = pdf_with_form("/X Do", 1, form, table);
        assert_eq!(
            read_pdf(&bytes).expect("reads"),
            format!("--- Page 1 ---\nHello\n\n{TEXT_NOT_READ}")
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
        use lopdf::Stream;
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
        use lopdf::Stream;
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
        use lopdf::Stream;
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
