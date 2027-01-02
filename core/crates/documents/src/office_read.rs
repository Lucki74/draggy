//! Reads the text of .docx, .pptx and .xlsx packages.
//! Word and PowerPoint text comes from the XML directly; Excel cells are resolved through the shared strings.

use std::collections::{HashMap, HashSet};
use std::sync::LazyLock;

use regex::Regex;

use crate::js::{Pattern, captures, compile, trim};
use crate::office_error::OfficeError;
use crate::office_files::DOCUMENT_TEXT_LIMIT;
use crate::office_number_format::{NumberFormat, date_time_text};
use crate::office_xml::{decode_xml_entities, without_root_prefix, xml_to_text};
use crate::office_zip::Package;

static SLIDE_PART: Pattern = LazyLock::new(|| compile(r"^ppt/slides/slide([0-9]+)\.xml$"));
static CELL: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"<c\b([^>]*?)(?:/>|>([\s\S]*?)</c>)").ok());
static ROW: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"<row\b(?:[^>]*[^/>])?>([\s\S]*?)</row>").ok());

/// The text of a Word document: the body, then the headers, footers and notes, each kind under a line that names it.
pub fn read_docx(bytes: &[u8]) -> Result<String, OfficeError> {
    let mut package = Package::open(bytes)?;
    let xml = package
        .text("word/document.xml")?
        .ok_or(OfficeError::NoBody)?;
    let mut notes = Notes::default();
    let mut text = word_text(&xml, &mut notes);
    // Callers keep the first DOCUMENT_TEXT_LIMIT characters.
    if text.len() >= DOCUMENT_TEXT_LIMIT * 4 {
        return Ok(text);
    }
    let relationships = package
        .text("word/_rels/document.xml.rels")?
        .unwrap_or_default();
    let targets = relationship_targets(&relationships, "word");
    for (title, tag) in [
        ("Header", "w:headerReference"),
        ("Footer", "w:footerReference"),
    ] {
        let mut seen = HashSet::new();
        for id in references(&xml, tag) {
            let Some(name) = targets.get(&id).filter(|name| seen.insert(*name)) else {
                continue;
            };
            if text.len() >= DOCUMENT_TEXT_LIMIT * 4 {
                return Ok(text);
            }
            let part = package.text(name)?.unwrap_or_default();
            let part = word_text(&part, &mut notes);
            add_section(&mut text, title, trim(&part));
        }
    }
    let footnotes = package.text("word/footnotes.xml")?.unwrap_or_default();
    add_section(
        &mut text,
        "Footnotes",
        &note_texts(&footnotes, "w:footnote", &notes.foot.ids),
    );
    let endnotes = package.text("word/endnotes.xml")?.unwrap_or_default();
    add_section(
        &mut text,
        "Endnotes",
        &note_texts(&endnotes, "w:endnote", &notes.end.ids),
    );
    Ok(text)
}

/// The notes a document refers to.
#[derive(Default)]
struct Notes {
    foot: NoteNumbers,
    end: NoteNumbers,
}

/// The ids of one kind of note, in the order they are numbered.
#[derive(Default)]
struct NoteNumbers {
    ids: Vec<String>,
    numbers: HashMap<String, usize>,
}

impl NoteNumbers {
    /// The number of the note that a reference names. A note that is named twice keeps its number.
    fn number(&mut self, reference: &str) -> Option<usize> {
        let id = attribute(reference, "w:id")?;
        let next = self.ids.len() + 1;
        let number = *self.numbers.entry(id.clone()).or_insert(next);
        if number == next {
            self.ids.push(id);
        }
        Some(number)
    }
}

/// The text of a Word part: tabs, line breaks and the marks of notes stand where they are shown.
fn word_text(xml: &str, notes: &mut Notes) -> String {
    // The tab stops of a paragraph use the same tag as a tab in its text, so they are passed over whole.
    static WORD: LazyLock<Option<Regex>> = LazyLock::new(|| {
        Regex::new(
            r"<w:tabs(?:\s[^>]*)?>[\s\S]*?</w:tabs>|<w:t(?:\s(?:[^>]*[^/>])?)?>([\s\S]*?)</w:t>|<(w:tab|w:ptab|w:br|w:cr|w:noBreakHyphen|w:footnoteReference|w:endnoteReference)\b([^>]*)>|</w:p>",
        )
        .ok()
    });
    let mut text = String::new();
    let Some(regex) = WORD.as_ref() else {
        return text;
    };
    for found in regex.captures_iter(xml) {
        if let Some(raw) = found.get(1) {
            text.push_str(&decode_xml_entities(raw.as_str()));
            continue;
        }
        let Some(tag) = found.get(2) else {
            if &found[0] == "</w:p>" {
                text.push('\n');
            }
            continue;
        };
        match tag.as_str() {
            "w:br" | "w:cr" => text.push('\n'),
            "w:noBreakHyphen" => text.push('-'),
            "w:footnoteReference" => {
                let number = notes.foot.number(&found[3]);
                text.extend(number.map(|number| format!("[^{number}]")));
            }
            "w:endnoteReference" => {
                let number = notes.end.number(&found[3]);
                text.extend(number.map(|number| format!("[^e{number}]")));
            }
            _ => text.push('\t'),
        }
    }
    text
}

/// The relationship ids of every element with this tag, in document order.
fn references(xml: &str, tag: &str) -> Vec<String> {
    let Ok(regex) = Regex::new(&format!(r"<{tag}\b([^>]*)>")) else {
        return Vec::new();
    };
    regex
        .captures_iter(xml)
        .filter_map(|found| attribute(&found[1], "r:id"))
        .collect()
}

/// The notes a document refers to, one paragraph each, with the marks they have in the text.
fn note_texts(xml: &str, tag: &str, ids: &[String]) -> String {
    let Ok(regex) = Regex::new(&format!(r"<{tag}\s([^>]*)>([\s\S]*?)</{tag}>")) else {
        return String::new();
    };
    let notes: HashMap<String, &str> = regex
        .captures_iter(xml)
        .filter_map(|found| Some((attribute(&format!(" {}", &found[1]), "w:id")?, found)))
        .map(|(id, found)| (id, found.get(2).map_or("", |body| body.as_str())))
        .collect();
    let kind = if tag == "w:endnote" { "e" } else { "" };
    let lines: Vec<String> = ids
        .iter()
        .enumerate()
        .filter_map(|(index, id)| {
            let text = word_text(notes.get(id)?, &mut Notes::default());
            Some(format!("[^{kind}{}]: {}", index + 1, trim(&text)))
        })
        .collect();
    lines.join("\n")
}

/// Adds a part that stands outside the body, unless it only holds a page number.
fn add_section(text: &mut String, title: &str, part: &str) {
    if part.chars().all(|ch| ch.is_numeric() || ch.is_whitespace()) {
        return;
    }
    text.push_str(&format!("\n--- {title} ---\n{part}\n"));
}

/// The text of a deck: one section per slide in the order they are shown, each headed by its number.
pub fn read_pptx(bytes: &[u8]) -> Result<String, OfficeError> {
    let mut package = Package::open(bytes)?;
    let slides = slide_parts(&mut package)?;
    if slides.is_empty() {
        return Err(OfficeError::NoSlides);
    }

    let mut sections = Vec::with_capacity(slides.len());
    // Callers keep the first DOCUMENT_TEXT_LIMIT characters; reading much past that only spends memory.
    let mut length = 0;
    for (index, name) in slides.iter().enumerate() {
        if length >= DOCUMENT_TEXT_LIMIT * 2 {
            break;
        }
        let xml = package.text(name)?.unwrap_or_default();
        let text = xml_to_text(
            &xml.replace("<a:br>", "</a:p>").replace("<a:br/>", "</a:p>"),
            "a:t",
            "</a:p>",
        )?;
        let section = format!("--- Slide {} ---\n{}", index + 1, trim(&text));
        length += section.len();
        sections.push(section);
    }
    Ok(sections.join("\n\n"))
}

/// The slide parts of a deck as they are shown. A deck without a list of its slides gives them by number.
fn slide_parts(package: &mut Package<'_>) -> Result<Vec<String>, OfficeError> {
    let mut parts: Vec<(u64, String)> = package
        .names()
        .into_iter()
        .filter_map(|name| {
            let number = captures(&SLIDE_PART, &name)?
                .get(1)?
                .as_str()
                .parse()
                .ok()?;
            Some((number, name))
        })
        .collect();
    parts.sort_by_key(|(number, _)| *number);
    let parts: Vec<String> = parts.into_iter().map(|(_, name)| name).collect();

    let deck = package.text("ppt/presentation.xml")?.unwrap_or_default();
    let relationships = package
        .text("ppt/_rels/presentation.xml.rels")?
        .unwrap_or_default();
    let mut left: HashSet<&str> = parts.iter().map(String::as_str).collect();
    let targets = relationship_targets(&relationships, "ppt");
    let shown: Vec<String> = references(&deck, "p:sldId")
        .iter()
        .filter_map(|id| targets.get(id))
        .filter(|name| left.remove(name.as_str()))
        .cloned()
        .collect();
    Ok(if shown.is_empty() { parts } else { shown })
}

/// The text of a workbook: one section per sheet, each row as a CSV line.
pub fn read_xlsx(bytes: &[u8]) -> Result<String, OfficeError> {
    let mut package = Package::open(bytes)?;
    let workbook = part(&mut package, "xl/workbook.xml")?
        .ok_or_else(|| OfficeError::Corrupt("the workbook part is missing".to_owned()))?;
    let relationships = part(&mut package, "xl/_rels/workbook.xml.rels")?.unwrap_or_default();
    let targets = relationship_targets(&relationships, "xl");
    let strings = shared_strings(&mut package)?;
    let styles = Styles {
        formats: number_formats(&part(&mut package, "xl/styles.xml")?.unwrap_or_default()),
        from_1904: counts_from_1904(&workbook),
    };

    let mut parts = Vec::new();
    // Callers keep the first DOCUMENT_TEXT_LIMIT characters; reading much past that only spends memory.
    let mut budget = DOCUMENT_TEXT_LIMIT * 2;
    for (index, sheet) in sheet_tags(&workbook).into_iter().enumerate() {
        if budget == 0 {
            break;
        }
        let target = targets
            .get(&sheet.relationship_id)
            .cloned()
            .unwrap_or_else(|| format!("xl/worksheets/sheet{}.xml", index + 1));
        parts.push(format!("--- Sheet: {} ---", sheet.name));
        let xml = part(&mut package, &target)?.unwrap_or_default();
        parts.extend(csv_rows(&xml, &strings, &styles, &mut budget)?);
    }
    Ok(parts.join("\n"))
}

/// One part of a workbook. Some programs write every element with a prefix, as in `<x:row>`, which is left out here.
fn part(package: &mut Package<'_>, name: &str) -> Result<Option<String>, OfficeError> {
    Ok(package.text(name)?.map(without_root_prefix))
}

/// How the workbook shows its numbers.
struct Styles {
    /// The format of each cell style, by its index in cellXfs.
    formats: Vec<NumberFormat>,
    from_1904: bool,
}

/// Whether the dates of a workbook count from 1904, as older Excel versions for the Mac write them.
fn counts_from_1904(workbook: &str) -> bool {
    static PROPERTIES: LazyLock<Option<Regex>> =
        LazyLock::new(|| Regex::new(r"<workbookPr\b[^>]*>").ok());
    PROPERTIES
        .as_ref()
        .and_then(|regex| regex.find(workbook))
        .and_then(|found| attribute(found.as_str(), "date1904"))
        .is_some_and(|value| value == "1" || value == "true")
}

struct SheetTag {
    name: String,
    relationship_id: String,
}

fn sheet_tags(workbook: &str) -> Vec<SheetTag> {
    static SHEET: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"<sheet\b[^>]*>").ok());
    let Some(regex) = SHEET.as_ref() else {
        return Vec::new();
    };
    regex
        .find_iter(workbook)
        .map(|found| SheetTag {
            name: attribute(found.as_str(), "name").unwrap_or_default(),
            relationship_id: prefixed_attribute(found.as_str(), "id").unwrap_or_default(),
        })
        .collect()
}

/// The value of one attribute in a start tag, with its entities decoded. The name must follow a space, so `id`
/// does not match inside `Target`.
fn attribute(tag: &str, name: &str) -> Option<String> {
    attribute_after(tag, name, char::is_whitespace)
}

/// The value of an attribute like `r:id`, whatever its prefix is.
fn prefixed_attribute(tag: &str, name: &str) -> Option<String> {
    attribute_after(tag, name, |ch| ch == ':')
}

fn attribute_after(tag: &str, name: &str, before: impl Fn(char) -> bool) -> Option<String> {
    let mut rest = tag;
    while let Some(index) = rest.find(name) {
        let after = &rest[index + name.len()..];
        if rest[..index].ends_with(&before)
            && let Some(value) = after.trim_start().strip_prefix('=').map(str::trim_start)
            && let Some(quote) = value.chars().next().filter(|ch| matches!(ch, '"' | '\''))
        {
            let value = &value[1..];
            return Some(decode_xml_entities(&value[..value.find(quote)?]));
        }
        rest = after;
    }
    None
}

/// The part each relationship id points at. `folder` is the one the owning part is in.
fn relationship_targets(relationships: &str, folder: &str) -> HashMap<String, String> {
    static RELATIONSHIP: LazyLock<Option<Regex>> =
        LazyLock::new(|| Regex::new(r"<Relationship\b[^>]*/?>").ok());
    let Some(regex) = RELATIONSHIP.as_ref() else {
        return HashMap::new();
    };
    let mut targets = HashMap::new();
    for found in regex.find_iter(relationships) {
        let id = attribute(found.as_str(), "Id");
        let Some((id, target)) = id.zip(attribute(found.as_str(), "Target")) else {
            continue;
        };
        let part = match target.strip_prefix('/') {
            Some(absolute) => absolute.to_owned(),
            None => format!("{folder}/{target}"),
        };
        targets.entry(id).or_insert(part);
    }
    targets
}

/// The shared strings table, each entry's text joined across its rich-text runs. Phonetic runs are not part of the text.
fn shared_strings(package: &mut Package<'_>) -> Result<Vec<String>, OfficeError> {
    static ITEM: LazyLock<Option<Regex>> =
        LazyLock::new(|| Regex::new(r"<si>([\s\S]*?)</si>").ok());
    static PHONETIC: LazyLock<Option<Regex>> =
        LazyLock::new(|| Regex::new(r"<rPh\b[^>]*>[\s\S]*?</rPh>").ok());
    static TEXT: LazyLock<Option<Regex>> =
        LazyLock::new(|| Regex::new(r"<t(?:\s[^>]*)?>([\s\S]*?)</t>").ok());
    let Some(xml) = part(package, "xl/sharedStrings.xml")? else {
        return Ok(Vec::new());
    };
    let (Some(items), Some(phonetic), Some(texts)) =
        (ITEM.as_ref(), PHONETIC.as_ref(), TEXT.as_ref())
    else {
        return Ok(Vec::new());
    };
    Ok(items
        .captures_iter(&xml)
        .map(|item| {
            let body = phonetic.replace_all(item.get(1).map_or("", |m| m.as_str()), "");
            texts
                .captures_iter(&body)
                .map(|text| decode_xml_entities(text.get(1).map_or("", |m| m.as_str())))
                .collect()
        })
        .collect())
}

/// The number format of each cell style, by its index in cellXfs. Custom formats win over the built-in table.
fn number_formats(styles: &str) -> Vec<NumberFormat> {
    static NUMBER_FORMAT: LazyLock<Option<Regex>> =
        LazyLock::new(|| Regex::new(r"<numFmt\b[^>]*>").ok());
    static CELL_XFS: LazyLock<Option<Regex>> =
        LazyLock::new(|| Regex::new(r"<cellXfs\b[^>]*>([\s\S]*?)</cellXfs>").ok());
    static XF: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"<xf\b[^>]*>").ok());
    let (Some(formats), Some(cell_xfs), Some(xfs)) =
        (NUMBER_FORMAT.as_ref(), CELL_XFS.as_ref(), XF.as_ref())
    else {
        return Vec::new();
    };
    let custom: Vec<(u64, String)> = formats
        .find_iter(styles)
        .filter_map(|found| {
            let id = attribute(found.as_str(), "numFmtId")?.parse::<u64>().ok()?;
            Some((id, attribute(found.as_str(), "formatCode")?))
        })
        .collect();
    let body = cell_xfs
        .captures(styles)
        .and_then(|found| found.get(1))
        .map_or("", |m| m.as_str());
    xfs.find_iter(body)
        .map(|found| {
            let id = attribute(found.as_str(), "numFmtId")
                .and_then(|value| value.parse::<u64>().ok())
                .unwrap_or(0);
            let code = custom
                .iter()
                .find(|(custom_id, _)| *custom_id == id)
                .map(|(_, code)| code.as_str())
                .filter(|code| !code.is_empty());
            match code {
                Some(code) => NumberFormat::from_code(code),
                None => NumberFormat::built_in(id),
            }
        })
        .collect()
}

/// The CSV lines of one sheet. A row counts only when one of its cells holds a value. Every column up to the last
/// cell in the row is kept, as the reference's cell walk does.
fn csv_rows(
    xml: &str,
    strings: &[String],
    styles: &Styles,
    budget: &mut usize,
) -> Result<Vec<String>, OfficeError> {
    let (Some(rows), Some(cells)) = (ROW.as_ref(), CELL.as_ref()) else {
        return Ok(Vec::new());
    };
    let mut lines = Vec::new();
    for row in rows.captures_iter(xml) {
        if *budget == 0 {
            break;
        }
        let body = row.get(1).map_or("", |m| m.as_str());
        let mut values: Vec<(usize, Option<String>)> = Vec::new();
        for cell in cells.captures_iter(body) {
            let attributes = cell.get(1).map_or("", |m| m.as_str());
            let inner = cell.get(2).map_or("", |m| m.as_str());
            let style = attribute(attributes, "s").and_then(|style| style.parse::<usize>().ok());
            let read = cell_read(attributes, inner, strings, styles, style.unwrap_or(0))?;
            let text = match read {
                // A cell with no value and no style is not in the row at all.
                CellRead::Absent => continue,
                CellRead::Empty => None,
                CellRead::Text(text) => Some(text),
            };
            let column = match attribute(attributes, "r") {
                Some(reference) => column_index(&reference)?,
                None => values.len() + 1,
            };
            values.push((column, text));
        }
        if values.iter().all(|(_, text)| text.is_none()) {
            continue;
        }
        let width = values.iter().map(|(column, _)| *column).max().unwrap_or(0);
        let mut slots: Vec<Option<String>> = vec![None; width];
        for (column, text) in values {
            if let Some(slot) = slots.get_mut(column.saturating_sub(1)) {
                *slot = text;
            }
        }
        let line = slots
            .iter()
            .map(|slot| csv_cell(slot.as_deref().unwrap_or("")))
            .collect::<Vec<_>>()
            .join(",");
        *budget = budget.saturating_sub(line.len() + 1);
        lines.push(line);
    }
    Ok(lines)
}

/// What a `<c>` element holds: nothing at all (not in the row), a styled empty cell, or the text it shows.
enum CellRead {
    Absent,
    Empty,
    Text(String),
}

/// Reads one cell: a value by its type, a formula by the result kept with it.
fn cell_read(
    attributes: &str,
    inner: &str,
    strings: &[String],
    styles: &Styles,
    style: usize,
) -> Result<CellRead, OfficeError> {
    let kind = attribute(attributes, "t").unwrap_or_default();
    let value = if kind == "inlineStr" {
        inline_text(inner)
    } else {
        value_of(inner)
            .filter(|raw| !raw.is_empty())
            .map(|raw| typed_text(&kind, &raw, strings, styles, style))
            .transpose()?
    };
    Ok(match value {
        Some(text) => CellRead::Text(text),
        // A formula that was never worked out still counts as a value.
        None if has_formula(inner) => CellRead::Text(String::new()),
        None if style != 0 => CellRead::Empty,
        None => CellRead::Absent,
    })
}

/// The text of a value, by its type. A shared string index with no entry is a failure in the reference.
fn typed_text(
    kind: &str,
    raw: &str,
    strings: &[String],
    styles: &Styles,
    style: usize,
) -> Result<String, OfficeError> {
    Ok(match kind {
        "s" => {
            let index = js_parse_int(raw);
            let found = (index >= 0.0 && index.fract() == 0.0)
                .then(|| strings.get(index as usize))
                .flatten();
            match found {
                Some(text) => text.clone(),
                None => return Err(OfficeError::SharedStringMissing),
            }
        }
        "str" => xml_decode_named(&decode_xml_entities(raw)),
        "b" => (if js_parse_int(raw) == 0.0 {
            "false"
        } else {
            "true"
        })
        .to_owned(),
        // An error is kept under its name, like #DIV/0!.
        "e" => decode_xml_entities(raw),
        "d" => date_time_text(raw),
        _ => {
            let format = styles.formats.get(style).copied();
            number_text(raw, format.unwrap_or(NumberFormat::Number), styles)
        }
    })
}

/// A number as its format shows it. What is not a number, or not a date the format could show, stays as it is.
fn number_text(raw: &str, format: NumberFormat, styles: &Styles) -> String {
    let raw = raw.trim();
    let Some(number) = raw.parse::<f64>().ok().filter(|number| number.is_finite()) else {
        return decode_xml_entities(raw);
    };
    if let Some(shown) = format.show(number, styles.from_1904) {
        return shown;
    }
    // A long whole number has more digits than a float can hold.
    if raw.bytes().all(|byte| byte.is_ascii_digit()) {
        return raw.to_owned();
    }
    js_number_text(number)
}

fn has_formula(inner: &str) -> bool {
    static FORMULA: LazyLock<Option<Regex>> =
        LazyLock::new(|| Regex::new(r"<f(?:\s[^>]*)?/?>").ok());
    FORMULA.as_ref().is_some_and(|regex| regex.is_match(inner))
}

/// The raw text of a cell's value, still entity-encoded, so each reader decodes it once.
fn value_of(inner: &str) -> Option<String> {
    static VALUE: LazyLock<Option<Regex>> =
        LazyLock::new(|| Regex::new(r"<v(?:\s[^>]*)?>([^<]*)</v>|<v\s*/>").ok());
    let regex = VALUE.as_ref()?;
    let found = regex.captures(inner)?;
    Some(found.get(1).map_or("", |m| m.as_str()).to_owned())
}

/// The text of an inline string: every text element in the cell, joined. None when the cell has no text at all.
fn inline_text(inner: &str) -> Option<String> {
    static TEXT: LazyLock<Option<Regex>> =
        LazyLock::new(|| Regex::new(r"<t(?:\s[^>]*)?>([\s\S]*?)</t>").ok());
    if !inner.contains("<is") {
        return None;
    }
    let regex = TEXT.as_ref()?;
    let joined: String = regex
        .captures_iter(inner)
        .map(|text| decode_xml_entities(text.get(1).map_or("", |m| m.as_str())))
        .collect();
    (!joined.is_empty()).then_some(joined)
}

/// Decodes the five named entities in one pass, as the reference's `xmlDecode` does. Numbers stay as they are.
fn xml_decode_named(text: &str) -> String {
    static NAMED: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"&[a-z]*;").ok());
    let Some(regex) = NAMED.as_ref() else {
        return text.to_owned();
    };
    regex
        .replace_all(text, |found: &regex::Captures| match &found[0] {
            "&lt;" => "<".to_owned(),
            "&gt;" => ">".to_owned(),
            "&amp;" => "&".to_owned(),
            "&apos;" => "'".to_owned(),
            "&quot;" => "\"".to_owned(),
            other => other.to_owned(),
        })
        .into_owned()
}

/// A cell reference's column as a number, A is 1 and AA is 27. Past the last column of a sheet the reference throws.
fn column_index(reference: &str) -> Result<usize, OfficeError> {
    let letters: String = reference
        .chars()
        .take_while(|ch| ch.is_ascii_uppercase())
        .collect();
    let column = letters.chars().fold(0usize, |n, ch| {
        n.saturating_mul(26)
            .saturating_add(ch as usize - 'A' as usize + 1)
    });
    if column > MAX_COLUMNS {
        return Err(OfficeError::ColumnOutOfBounds(letters));
    }
    Ok(column)
}

/// The number of columns in a worksheet.
const MAX_COLUMNS: usize = 16384;

/// JavaScript's `parseInt(text, 10)`: the whole number at the start of the text, or NaN.
fn js_parse_int(raw: &str) -> f64 {
    static INTEGER: LazyLock<Option<Regex>> = LazyLock::new(|| compile(r"^[{S}]*([+-]?[0-9]+)"));
    crate::js::captures(&INTEGER, raw)
        .and_then(|found| found.get(1))
        .and_then(|digits| digits.as_str().parse::<f64>().ok())
        .unwrap_or(f64::NAN)
}

/// A cell quoted for CSV when it holds a quote, a comma or a line break.
fn csv_cell(value: &str) -> String {
    if value.contains(['"', ',', '\n']) {
        format!("\"{}\"", value.replace('"', "\"\""))
    } else {
        value.to_owned()
    }
}

/// A number as JavaScript's `String` writes it: no exponent in the common range, `e+` above and `e-` below.
pub(crate) fn js_number_text(value: f64) -> String {
    if value.is_nan() {
        return "NaN".to_owned();
    }
    if value.is_infinite() {
        return if value > 0.0 { "Infinity" } else { "-Infinity" }.to_owned();
    }
    if value == 0.0 {
        return "0".to_owned();
    }
    let magnitude = value.abs();
    if (1e-6..1e21).contains(&magnitude) {
        return format!("{value}");
    }
    let formatted = format!("{value:e}");
    match formatted.split_once('e') {
        Some((mantissa, exponent)) if exponent.starts_with('-') => format!("{mantissa}e{exponent}"),
        Some((mantissa, exponent)) => format!("{mantissa}e+{exponent}"),
        None => formatted,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn column_letters_count_from_a() {
        assert_eq!(column_index("A1").ok(), Some(1));
        assert_eq!(column_index("Z9").ok(), Some(26));
        assert_eq!(column_index("AA3").ok(), Some(27));
        assert_eq!(column_index("XFD1").ok(), Some(16384));
    }

    #[test]
    fn columns_past_the_sheet_limit_are_refused() {
        assert!(matches!(
            column_index("XFE1"),
            Err(OfficeError::ColumnOutOfBounds(letters)) if letters == "XFE"
        ));
        assert!(column_index("ZZZZZZZZZZZZZZZZZZZZ1").is_err());
    }

    #[test]
    fn js_numbers_print_like_javascript() {
        assert_eq!(js_number_text(1200.0), "1200");
        assert_eq!(js_number_text(340.5), "340.5");
        assert_eq!(js_number_text(1e21), "1e+21");
        assert_eq!(js_number_text(1.5e-7), "1.5e-7");
        assert_eq!(js_number_text(-0.0), "0");
    }

    #[test]
    fn a_missing_slide_part_is_refused() {
        let mut zip = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
        let options = zip::write::SimpleFileOptions::default();
        zip.start_file("other.xml", options).expect("starts");
        std::io::Write::write_all(&mut zip, b"<x/>").expect("writes");
        let bytes = zip.finish().expect("finishes").into_inner();
        assert!(matches!(read_pptx(&bytes), Err(OfficeError::NoSlides)));
    }

    /// A deck of `count` slides, each `slide` bytes of XML, deflated.
    fn deck(count: usize, slide: impl Fn(usize) -> String) -> Vec<u8> {
        let mut zip = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
        let options = zip::write::SimpleFileOptions::default();
        for index in 1..=count {
            zip.start_file(format!("ppt/slides/slide{index}.xml"), options)
                .expect("starts");
            std::io::Write::write_all(&mut zip, slide(index).as_bytes()).expect("writes");
        }
        zip.finish().expect("finishes").into_inner()
    }

    #[test]
    fn slides_that_together_inflate_past_the_package_limit_are_refused() {
        // Each slide is under the part limit; only their sum is too large.
        let filler = " ".repeat(900 * 1024);
        let bytes = deck(16, |_| format!("<p:sld>{filler}</p:sld>"));
        assert!(bytes.len() < 256 * 1024, "the bomb is small on disk");
        assert!(matches!(read_pptx(&bytes), Err(OfficeError::Corrupt(_))));
    }

    #[test]
    fn a_deck_stops_once_its_text_passes_the_budget() {
        let words = "word ".repeat(DOCUMENT_TEXT_LIMIT / 5 / 4);
        let bytes = deck(12, |_| format!("<a:p><a:t>{words}</a:t></a:p>"));
        let text = read_pptx(&bytes).expect("reads");
        assert!(text.starts_with("--- Slide 1 ---\nword word"));
        assert!(!text.contains("--- Slide 12 ---"));
    }

    #[test]
    fn bytes_that_are_not_a_zip_are_refused() {
        assert!(matches!(
            read_docx(b"not a zip"),
            Err(OfficeError::NotAPackage)
        ));
    }
}
