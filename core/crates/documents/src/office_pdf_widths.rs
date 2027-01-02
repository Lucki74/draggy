//! How wide the letters of a PDF's fonts are, which tells where a piece of text ends.

use std::collections::HashMap;

use lopdf::{Dictionary, Document, Object};

/// The most entries of width lists that are read from one document. Many fonts may point at the same long list.
const MAX_WIDTH_ENTRIES: usize = 1024 * 1024;
/// The width of a letter nothing is known about.
const USUAL: f32 = 0.5;

/// Widths are in ems, like the numbers in a PDF divided by 1000.
enum Table {
    Simple {
        first: usize,
        widths: Vec<f32>,
    },
    /// A standard font whose widths are not in the file, from the space on.
    Standard(&'static [u16; 95]),
    /// Ranges of two-byte codes in ascending order.
    Composite(Vec<(u16, u16, f32)>),
}

pub(crate) struct Widths {
    table: Table,
    other: f32,
    /// How large an em is for a font size of 1. Only the glyphs of a Type 3 font have a scale of their own.
    pub(crate) em: f32,
    /// The text runs from top to bottom.
    pub(crate) vertical: bool,
}

/// How far a string moves, in text space for a font size of 1.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Run {
    pub(crate) width: f32,
    pub(crate) codes: usize,
    pub(crate) spaces: usize,
}

impl Widths {
    fn new(document: &Document, font: &Dictionary, entries: &mut usize) -> Self {
        let subtype = font.get_deref(b"Subtype", document);
        match subtype.and_then(Object::as_name) {
            Ok(b"Type0") => Self::composite(document, font, entries),
            Ok(b"Type3") => Self::own_glyphs(document, font, entries),
            _ => Self::simple(document, font, entries),
        }
    }

    fn simple(document: &Document, font: &Dictionary, entries: &mut usize) -> Self {
        let table = match read_widths(document, font, 0.001, entries) {
            Some(table) => table,
            None => {
                let name = font.get_deref(b"BaseFont", document);
                match standard(name.and_then(Object::as_name).unwrap_or_default()) {
                    Some(widths) => Table::Standard(widths),
                    // Every letter of Courier has the same width.
                    None => Table::Simple {
                        first: 0,
                        widths: vec![0.6; 256],
                    },
                }
            }
        };
        let missing = font
            .get_deref(b"FontDescriptor", document)
            .and_then(Object::as_dict)
            .ok()
            .and_then(|descriptor| number(document, descriptor.get(b"MissingWidth").ok()?));
        Self {
            table,
            other: missing.map_or(USUAL, |width| width / 1000.0),
            em: 1.0,
            vertical: false,
        }
    }

    fn own_glyphs(document: &Document, font: &Dictionary, entries: &mut usize) -> Self {
        let scale = font
            .get_deref(b"FontMatrix", document)
            .and_then(Object::as_array)
            .ok()
            .and_then(|matrix| number(document, matrix.first()?))
            .unwrap_or(0.001);
        let table = read_widths(document, font, scale, entries).unwrap_or(Table::Simple {
            first: 0,
            widths: Vec::new(),
        });
        let mut sum = 0.0;
        let mut count = 0.0;
        if let Table::Simple { widths, .. } = &table {
            for width in widths.iter().filter(|width| **width > 0.0) {
                sum += width;
                count += 1.0;
            }
        }
        // Letters are about half an em wide.
        let em = if count > 0.0 { 2.0 * sum / count } else { 1.0 };
        Self {
            table,
            other: 0.0,
            em,
            vertical: false,
        }
    }

    fn composite(document: &Document, font: &Dictionary, entries: &mut usize) -> Self {
        let encoding = font.get_deref(b"Encoding", document);
        let vertical = encoding
            .and_then(Object::as_name)
            .is_ok_and(|name| name.ends_with(b"-V"));
        let glyphs = font
            .get_deref(b"DescendantFonts", document)
            .and_then(Object::as_array)
            .ok()
            .and_then(|fonts| document.dereference(fonts.first()?).ok()?.1.as_dict().ok());
        let mut widths = Vec::new();
        let mut other = 1.0;
        if let Some(glyphs) = glyphs.filter(|_| !vertical) {
            if let Ok(width) = glyphs.get(b"DW") {
                other = number(document, width).map_or(other, |width| width / 1000.0);
            }
            if let Ok(list) = glyphs.get_deref(b"W", document).and_then(Object::as_array) {
                read_ranges(document, list, &mut widths, entries);
                widths.sort_by_key(|range| range.0);
            }
        }
        Self {
            table: Table::Composite(widths),
            other,
            em: 1.0,
            vertical,
        }
    }

    pub(crate) fn measure(&self, bytes: &[u8]) -> Run {
        let codes = bytes.chunks(match self.table {
            Table::Composite(_) => 2,
            _ => 1,
        });
        let mut run = Run {
            width: 0.0,
            codes: codes.len(),
            spaces: 0,
        };
        for code in codes {
            run.spaces += usize::from(code == b" ");
            let code = code.iter().fold(0, |sum, byte| sum << 8 | u16::from(*byte));
            run.width += self.of(code).unwrap_or(self.other);
        }
        run
    }

    fn of(&self, code: u16) -> Option<f32> {
        match &self.table {
            Table::Simple { first, widths } => {
                widths.get(usize::from(code).checked_sub(*first)?).copied()
            }
            Table::Standard(widths) => widths
                .get(usize::from(code).checked_sub(32)?)
                .map(|width| f32::from(*width) / 1000.0),
            Table::Composite(ranges) => {
                let after = ranges.partition_point(|range| range.0 <= code);
                let (_, last, width) = ranges.get(after.checked_sub(1)?)?;
                (code <= *last).then_some(*width)
            }
        }
    }
}

/// The widths in a font's own list, times `scale`.
fn read_widths(
    document: &Document,
    font: &Dictionary,
    scale: f32,
    entries: &mut usize,
) -> Option<Table> {
    let list = font.get_deref(b"Widths", document).ok()?.as_array().ok()?;
    let first = font.get_deref(b"FirstChar", document);
    let first = first.and_then(Object::as_i64).unwrap_or(0);
    // A font that is not composite has at most 256 codes.
    let count = list.len().min(256).min(*entries);
    *entries -= count;
    let widths = list[..count]
        .iter()
        .map(|width| number(document, width).unwrap_or(0.0) * scale)
        .collect();
    Some(Table::Simple {
        first: usize::try_from(first).unwrap_or(0),
        widths,
    })
}

/// Reads a /W list, which holds `first [width …]` and `first last width` in any order.
fn read_ranges(
    document: &Document,
    list: &[Object],
    ranges: &mut Vec<(u16, u16, f32)>,
    entries: &mut usize,
) {
    let code = |item: &Object| {
        let item = document.dereference(item).ok()?.1;
        u16::try_from(item.as_i64().ok()?).ok()
    };
    let mut list = &list[..list.len().min(*entries)];
    *entries -= list.len();
    while let [first, second, rest @ ..] = list {
        let Some(first) = code(first) else { return };
        if let Ok((_, Object::Array(widths))) = document.dereference(second) {
            let widths = &widths[..widths.len().min(*entries)];
            *entries -= widths.len();
            for (code, width) in (first..=u16::MAX).zip(widths) {
                let width = number(document, width).unwrap_or(1000.0);
                ranges.push((code, code, width / 1000.0));
            }
            list = rest;
        } else if let (Some(last), [width, rest @ ..]) = (code(second), rest) {
            let width = number(document, width).unwrap_or(1000.0);
            ranges.push((first, last, width / 1000.0));
            list = rest;
        } else {
            return;
        }
    }
}

fn number(document: &Document, object: &Object) -> Option<f32> {
    document.dereference(object).ok()?.1.as_float().ok()
}

/// The widths of the fonts read so far, by the font's place in memory.
pub(crate) struct FontWidths {
    fonts: HashMap<*const Dictionary, Widths>,
    entries: usize,
}

impl Default for FontWidths {
    fn default() -> Self {
        Self {
            fonts: HashMap::new(),
            entries: MAX_WIDTH_ENTRIES,
        }
    }
}

impl FontWidths {
    pub(crate) fn get(&mut self, document: &Document, font: &Dictionary) -> &Widths {
        self.fonts
            .entry(std::ptr::from_ref(font))
            .or_insert_with(|| Widths::new(document, font, &mut self.entries))
    }
}

/// The widths of the standard font a name stands for. None for a font whose letters all have the same width.
fn standard(name: &[u8]) -> Option<&'static [u16; 95]> {
    let has = |part: &str| {
        let part = part.as_bytes();
        name.windows(part.len())
            .any(|at| at.eq_ignore_ascii_case(part))
    };
    if has("Courier") {
        return None;
    }
    let slanted = has("Italic") || has("Oblique");
    Some(match (has("Times"), has("Bold"), slanted) {
        (true, false, false) => &TIMES,
        (true, true, false) => &TIMES_BOLD,
        (true, false, true) => &TIMES_ITALIC,
        (true, true, true) => &TIMES_BOLD_ITALIC,
        (false, false, _) => &HELVETICA,
        (false, true, _) => &HELVETICA_BOLD,
    })
}

// The widths of the standard fonts from the space to the tilde. Files may leave them out.
#[rustfmt::skip]
static HELVETICA: [u16; 95] = [
    278, 278, 355, 556, 556, 889, 667, 222, 333, 333, 389, 584, 278, 333, 278, 278, 556, 556, 556,
    556, 556, 556, 556, 556, 556, 556, 278, 278, 584, 584, 584, 556, 1015, 667, 667, 722, 722, 667,
    611, 778, 722, 278, 500, 667, 556, 833, 722, 778, 667, 778, 722, 667, 611, 722, 667, 944, 667,
    667, 611, 278, 278, 278, 469, 556, 222, 556, 556, 500, 556, 556, 278, 556, 556, 222, 222, 500,
    222, 833, 556, 556, 556, 556, 333, 500, 278, 556, 500, 722, 500, 500, 500, 334, 260, 334, 584,
];
#[rustfmt::skip]
static HELVETICA_BOLD: [u16; 95] = [
    278, 333, 474, 556, 556, 889, 722, 278, 333, 333, 389, 584, 278, 333, 278, 278, 556, 556, 556,
    556, 556, 556, 556, 556, 556, 556, 333, 333, 584, 584, 584, 611, 975, 722, 722, 722, 722, 667,
    611, 778, 722, 278, 556, 722, 611, 833, 722, 778, 667, 778, 722, 667, 611, 722, 667, 944, 667,
    667, 611, 333, 278, 333, 584, 556, 278, 556, 611, 556, 611, 556, 333, 611, 611, 278, 278, 556,
    278, 889, 611, 611, 611, 611, 389, 556, 333, 611, 556, 778, 556, 556, 500, 389, 280, 389, 584,
];
#[rustfmt::skip]
static TIMES: [u16; 95] = [
    250, 333, 408, 500, 500, 833, 778, 333, 333, 333, 500, 564, 250, 333, 250, 278, 500, 500, 500,
    500, 500, 500, 500, 500, 500, 500, 278, 278, 564, 564, 564, 444, 921, 722, 667, 667, 722, 611,
    556, 722, 722, 333, 389, 722, 611, 889, 722, 722, 556, 722, 667, 556, 611, 722, 722, 944, 722,
    722, 611, 333, 278, 333, 469, 500, 333, 444, 500, 444, 500, 444, 333, 500, 500, 278, 278, 500,
    278, 778, 500, 500, 500, 500, 333, 389, 278, 500, 500, 722, 500, 500, 444, 480, 200, 480, 541,
];
#[rustfmt::skip]
static TIMES_BOLD: [u16; 95] = [
    250, 333, 555, 500, 500, 1000, 833, 333, 333, 333, 500, 570, 250, 333, 250, 278, 500, 500, 500,
    500, 500, 500, 500, 500, 500, 500, 333, 333, 570, 570, 570, 500, 930, 722, 667, 722, 722, 667,
    611, 778, 778, 389, 500, 778, 667, 944, 722, 778, 611, 778, 722, 556, 667, 722, 722, 1000, 722,
    722, 667, 333, 278, 333, 581, 500, 333, 500, 556, 444, 556, 444, 333, 500, 556, 278, 333, 556,
    278, 833, 556, 500, 556, 556, 444, 389, 333, 556, 500, 722, 500, 500, 444, 394, 220, 394, 520,
];
#[rustfmt::skip]
static TIMES_ITALIC: [u16; 95] = [
    250, 333, 420, 500, 500, 833, 778, 333, 333, 333, 500, 675, 250, 333, 250, 278, 500, 500, 500,
    500, 500, 500, 500, 500, 500, 500, 333, 333, 675, 675, 675, 500, 920, 611, 611, 667, 722, 611,
    611, 722, 722, 333, 444, 667, 556, 833, 667, 722, 611, 722, 611, 500, 556, 722, 611, 833, 611,
    556, 556, 389, 278, 389, 422, 500, 333, 500, 500, 444, 500, 444, 278, 500, 500, 278, 278, 444,
    278, 722, 500, 500, 500, 500, 389, 389, 278, 500, 444, 667, 444, 444, 389, 400, 275, 400, 541,
];
#[rustfmt::skip]
static TIMES_BOLD_ITALIC: [u16; 95] = [
    250, 389, 555, 500, 500, 833, 778, 333, 333, 333, 500, 570, 250, 333, 250, 278, 500, 500, 500,
    500, 500, 500, 500, 500, 500, 500, 333, 333, 570, 570, 570, 500, 832, 667, 667, 667, 722, 667,
    667, 722, 778, 389, 500, 667, 611, 889, 722, 722, 611, 722, 667, 556, 611, 722, 667, 889, 667,
    611, 611, 333, 278, 333, 570, 500, 333, 500, 500, 444, 500, 444, 333, 500, 556, 278, 278, 500,
    278, 778, 556, 500, 500, 500, 389, 389, 278, 556, 444, 667, 500, 444, 389, 348, 220, 348, 570,
];
