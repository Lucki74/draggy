//! Looks through a PDF before lopdf loads it. lopdf reads an object once for every entry of the reference tables, and
//! whatever its length says, so a small file can ask for any amount of work.

use std::collections::BTreeSet;

use lopdf::{Document, Object, ObjectId, Stream};
use regex::bytes::Regex;

use crate::office_pdf::MAX_PDF_STREAM_BYTES;
use crate::office_pdf_streams::inflate;

/// How many times its own size a file may make lopdf read. Ordinary files stay below three.
const MAX_READS: usize = 8;
/// Room for small files, whose tables and dictionaries weigh more.
const SPARE_BYTES: usize = 64 * 1024;
/// What an object costs at least.
const OBJECT_COST: usize = 16;
/// The most the reference streams of a file may cost together, and the most objects they may name.
const MAX_TABLE_BYTES: usize = 4 * MAX_PDF_STREAM_BYTES;
const MAX_ENTRIES: usize = 4 * 1024 * 1024;
/// The most streams at the end of a file that have no end. lopdf looks for each end anew.
const MAX_OPEN_STREAMS: usize = 16;

/// lopdf unpacks an object stream by its type, and in an encrypted file any stream with this key. Both get another
/// name, so that it leaves them packed.
pub(crate) const FIRST: &[u8] = b"First";
pub(crate) const HIDDEN_FIRST: &[u8] = b"Firsx";
const OBJECT_STREAM: &[u8] = b"ObjStm";
pub(crate) const HIDDEN_OBJECT_STREAM: &[u8] = b"ObjStx";

/// The file from its header on, with the object streams hidden from lopdf. None when loading it could take far more time
/// or memory than its size calls for.
pub(crate) fn ready_to_load(bytes: &[u8]) -> Option<Vec<u8>> {
    let header = Regex::new("(?-u)%PDF-").ok()?.find(bytes);
    let bytes = &bytes[header.map_or(0, |header| header.start())..];
    let mut scan = Scan {
        bytes,
        left: bytes.len().saturating_mul(MAX_READS) + SPARE_BYTES,
        table_bytes: MAX_TABLE_BYTES,
        entries: Vec::new(),
        hidden: Vec::new(),
    };
    if has_open_streams(bytes)? {
        return None;
    }
    scan.read_objects()?;
    scan.read_tables()?;
    scan.weigh_objects()?;
    let mut ready = bytes.to_vec();
    for place in scan.hidden {
        // Both names change in their last letter.
        ready[place] = b'x';
    }
    Some(ready)
}

/// Whether more than a few streams begin after the last end of one.
fn has_open_streams(bytes: &[u8]) -> Option<bool> {
    let end = Regex::new("(?-u)endstream").ok()?.find_iter(bytes).last();
    let rest = &bytes[end.map_or(0, |end| end.end())..];
    let open = Regex::new("(?-u)stream[\r\n]").ok()?;
    Some(open.find_iter(rest).nth(MAX_OPEN_STREAMS).is_some())
}

struct Scan<'a> {
    bytes: &'a [u8],
    /// How many bytes lopdf may still read.
    left: usize,
    /// What the reference streams may still cost.
    table_bytes: usize,
    /// Where an object starts and the number a table gives it.
    entries: Vec<(usize, u32)>,
    /// Where the names to hide end.
    hidden: Vec<usize>,
}

/// An object that lopdf would read at some place.
struct Weighed {
    start: usize,
    /// Its own number, which may be another one than in the table.
    number: Option<u32>,
    cost: usize,
    length: Option<u32>,
    /// What it says when it is a number, as the length of a stream can be an object of its own.
    value: Option<usize>,
}

impl Scan<'_> {
    fn spend(&mut self, cost: usize) -> Option<()> {
        self.left = self.left.checked_sub(cost)?;
        Some(())
    }

    /// Finds every place that starts an object, and takes the reference streams apart.
    fn read_objects(&mut self) -> Option<()> {
        for found in Regex::new("(?-u)obj").ok()?.find_iter(self.bytes) {
            if self.bytes[..found.start()].ends_with(b"end") {
                continue;
            }
            if let Some(entry) = header_before(self.bytes, found.start()) {
                self.entries.push(entry);
            }
            let mut tokens = Tokens(&self.bytes[found.end()..]);
            let body = Body::read(&mut tokens, self.bytes);
            // Dictionaries that never end, each inside the one before, would be read again and again.
            self.spend(self.bytes.len() - found.end() - tokens.0.len())?;
            if !body.is_stream {
                continue;
            }
            if body.has_odd_name {
                return None;
            }
            self.hidden.extend(&body.to_hide);
            if body.is_table {
                self.read_reference_stream(found.end(), &body, tokens.0)?;
            }
        }
        Some(())
    }

    /// Adds what a reference stream names. `rest` is the file after the word `stream`.
    fn read_reference_stream(&mut self, start: usize, body: &Body, rest: &[u8]) -> Option<()> {
        // lopdf inflates these on its own.
        if body.inflating > 1 || body.row_bytes() > MAX_PDF_STREAM_BYTES as u64 {
            return None;
        }
        let Some(Length::Bytes(length)) = body.length else {
            return Some(());
        };
        let blanks = rest.iter().take_while(|byte| b" \t".contains(byte)).count();
        let rest = &rest[blanks..];
        let content = [b"\r\n".as_slice(), b"\n", b"\r"]
            .iter()
            .find_map(|end| rest.strip_prefix(*end))
            .and_then(|content| content.get(..length));
        let dictionary = &self.bytes[start..self.bytes.len() - rest.len()];
        let Some(content) = content else {
            return Some(());
        };
        let stream = Stream::new(parsed(dictionary)?, content.to_vec());
        let (content, cost) = inflate(&stream, MAX_PDF_STREAM_BYTES);
        self.table_bytes = self.table_bytes.checked_sub(cost)?;
        let numbers = |key: &[u8]| -> Option<Vec<i64>> {
            let array = stream.dict.get(key).and_then(Object::as_array).ok()?;
            array.iter().map(|number| number.as_i64().ok()).collect()
        };
        let widths: Option<Vec<usize>> = numbers(b"W").and_then(|widths| {
            let width = |width: &i64| usize::try_from(*width).ok().filter(|width| *width <= 8);
            widths.iter().map(width).collect()
        });
        let Ok(content) = content else {
            // Nothing to add, as long as lopdf cannot read it either.
            let theirs = stream.decompressed_content_with_limit(MAX_PDF_STREAM_BYTES);
            return theirs.is_err().then_some(());
        };
        let Some(&[kind, place, last, ..]) = widths.as_deref() else {
            return Some(());
        };
        let size = stream.dict.get(b"Size").and_then(Object::as_i64);
        let sections = numbers(b"Index").unwrap_or_else(|| vec![0, size.unwrap_or(0)]);
        let mut content = content.as_slice();
        let mut field = |width: usize| {
            let (field, rest) = content.split_at_checked(width)?;
            content = rest;
            let value = field
                .iter()
                .fold(0_u32, |value, byte| (value << 8) | u32::from(*byte));
            Some(value)
        };
        if kind + place + last == 0 {
            return Some(());
        }
        for [first, count] in sections.as_chunks::<2>().0 {
            for index in 0..*count {
                let Some(kind) = (if kind == 0 { Some(1) } else { field(kind) }) else {
                    return Some(());
                };
                if kind > 2 {
                    continue;
                }
                let (Some(place), Some(_)) = (field(place), field(last)) else {
                    return Some(());
                };
                if kind == 1 {
                    self.name(place as usize, first.wrapping_add(index) as u32)?;
                }
            }
        }
        Some(())
    }

    fn name(&mut self, start: usize, number: u32) -> Option<()> {
        // A table may point at the space in front of an object.
        let rest = self.bytes.get(start..).unwrap_or_default();
        let start = self.bytes.len() - trim_start(rest).len();
        self.entries.push((start, number));
        (self.entries.len() <= MAX_ENTRIES).then_some(())
    }

    /// Adds what the tables in plain text name.
    fn read_tables(&mut self) -> Option<()> {
        for found in Regex::new("(?-u)xref").ok()?.find_iter(self.bytes) {
            if self.bytes[..found.start()].ends_with(b"start") {
                continue;
            }
            let mut tokens = Tokens(&self.bytes[found.end()..]);
            let mut number = 0;
            // Two numbers begin a section, and with an n or f after them they are an entry.
            while let (Some(first), Some(_)) = (tokens.number(), tokens.number()) {
                let rest = tokens.0;
                match tokens.next() {
                    Some(Token::Word(b"n")) => {
                        self.name(first, number)?;
                        number = number.wrapping_add(1);
                    }
                    Some(Token::Word(b"f")) => number = number.wrapping_add(1),
                    _ => {
                        tokens.0 = rest;
                        number = first as u32;
                    }
                }
            }
            self.spend(self.bytes.len() - found.end() - tokens.0.len())?;
        }
        Some(())
    }

    /// Adds up what lopdf reads for all entries.
    fn weigh_objects(&mut self) -> Option<()> {
        let mut entries = std::mem::take(&mut self.entries);
        entries.sort_unstable();
        entries.dedup();
        let ends: Vec<usize> = Regex::new("(?-u)endobj")
            .ok()?
            .find_iter(self.bytes)
            .map(|end| end.end())
            .collect();
        let mut objects: Vec<Weighed> = Vec::new();
        // The number of an object and its place in `objects`.
        let mut numbers = BTreeSet::new();
        let mut times: Vec<usize> = Vec::new();
        for (start, number) in entries {
            if objects.last().is_none_or(|object| object.start != start) {
                let object = self.weigh(start, &ends);
                numbers.extend(object.number.map(|number| (number, objects.len())));
                objects.push(object);
                times.push(0);
            }
            let place = objects.len() - 1;
            self.spend(objects[place].cost)?;
            numbers.insert((number, place));
            times[place] += 1;
        }
        for (object, times) in objects.iter().zip(times) {
            let Some(length) = object.length else {
                continue;
            };
            // The length is read for each stream. Anything but a number there could be read on and on.
            let whole = self.bytes.len();
            let cost = numbers
                .range((length, 0)..=(length, usize::MAX))
                .map(|(_, place)| &objects[*place])
                .map(|found| {
                    let value = found.value.unwrap_or(whole);
                    found.cost.saturating_add(value.min(whole))
                })
                .max();
            self.spend(cost.unwrap_or(OBJECT_COST).saturating_mul(times))?;
        }
        Some(())
    }

    /// What reading the object at `start` once costs, without a length that stands elsewhere.
    fn weigh(&self, start: usize, ends: &[usize]) -> Weighed {
        let rest = self.bytes.get(start..).unwrap_or_default();
        let mut tokens = Tokens(rest);
        let number = tokens.header();
        let mut weighed = Weighed {
            start,
            number,
            cost: OBJECT_COST,
            length: None,
            value: None,
        };
        if number.is_some() {
            let body = Body::read(&mut tokens, self.bytes);
            weighed.value = body.value;
            match body.length {
                Some(Length::Bytes(length)) => weighed.cost += length.min(rest.len()),
                Some(Length::Object(number)) => weighed.length = Some(number),
                None => {}
            }
            // In an encrypted file an object is kept up to its end mark, wherever that is.
            let end = ends.get(ends.partition_point(|end| *end <= start));
            weighed.cost += end.map_or(rest.len(), |end| end - start);
        }
        weighed.cost += rest.len() - tokens.0.len();
        weighed
    }
}

/// The object that holds the length of the stream at `start`, when it is one in an object stream.
pub(crate) fn length_elsewhere(bytes: &[u8], start: usize) -> Option<ObjectId> {
    let mut tokens = Tokens(bytes.get(start..)?);
    tokens.header()?;
    match Body::read(&mut tokens, bytes).length? {
        Length::Object(number) => Some((number, 0)),
        Length::Bytes(_) => None,
    }
}

/// The start and the number of an object whose `obj` stands at `end`.
fn header_before(bytes: &[u8], end: usize) -> Option<(usize, u32)> {
    let digits_before = |end: usize| {
        let spaces = bytes[..end]
            .iter()
            .rev()
            .take_while(|byte| is_space(**byte));
        let end = end - spaces.count();
        let digits = bytes[..end]
            .iter()
            .rev()
            .take_while(|byte| byte.is_ascii_digit());
        let start = end - digits.count();
        (start < end).then_some((start, end))
    };
    let (generation, _) = digits_before(end)?;
    let (start, end) = digits_before(generation)?;
    let number = std::str::from_utf8(&bytes[start..end]).ok()?;
    Some((start, number.parse().ok()?))
}

/// A dictionary as lopdf reads it, out of a small file made around it.
fn parsed(dictionary: &[u8]) -> Option<lopdf::Dictionary> {
    let start = b"%PDF-1.5\n";
    let mut file = [start, b"1 0 obj\n".as_slice(), dictionary].concat();
    // What follows the dictionary is the word that begins the stream.
    let word = file.iter().rposition(|byte| *byte == b's')?;
    file.truncate(word);
    file.extend_from_slice(b"\nendobj\n");
    // lopdf looks for the table in the last 512 bytes, where nothing of the dictionary may stand.
    file.extend_from_slice(&[b'\n'; 512]);
    let table = file.len();
    let entry = start.len();
    let end = format!(
        "xref\n0 2\n0000000000 65535 f \n{entry:010} 00000 n \ntrailer\n<</Size 2/Root 1 0 R>>\n\
         startxref\n{table}\n%%EOF"
    );
    file.extend_from_slice(end.as_bytes());
    let document = Document::load_mem(&file).ok()?;
    document.get_dictionary((1, 0)).ok().cloned()
}

/// Where the length of a stream stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Length {
    Bytes(usize),
    Object(u32),
}

/// What an object says about reading it. How deep in the object a name stands is only looked at for the length.
#[derive(Default)]
struct Body {
    value: Option<usize>,
    is_stream: bool,
    /// A stream with entries of a reference table.
    is_table: bool,
    length: Option<Length>,
    inflating: usize,
    columns: u64,
    colors: u64,
    bits: u64,
    /// The last letters of the names to hide, as places in the file.
    to_hide: Vec<usize>,
    /// One of them in an unusual spelling.
    has_odd_name: bool,
}

impl Body {
    /// Reads one object of `file`, up to the word `stream` when it is one.
    fn read(tokens: &mut Tokens<'_>, file: &[u8]) -> Self {
        let mut body = Self::default();
        let mut length = Vec::new();
        let mut depth = 0;
        let mut last = Vec::new();
        loop {
            let Some(token) = tokens.next() else {
                return body;
            };
            match token {
                Token::Open => {
                    depth += 1;
                    if depth > 1 && last == b"Length" {
                        last.clear();
                    }
                }
                Token::Close => depth -= 1,
                Token::Name(name) => {
                    match name.as_slice() {
                        b"W" => body.is_table = true,
                        b"FlateDecode" | b"LZWDecode" | b"RunLengthDecode" | b"BrotliDecode" => {
                            body.inflating += 1;
                        }
                        b"Length" if depth == 1 => length.clear(),
                        FIRST | OBJECT_STREAM => {
                            let end = file.len() - tokens.0.len();
                            if file[..end].ends_with(&name) {
                                body.to_hide.push(end - 1);
                            } else {
                                body.has_odd_name = true;
                            }
                        }
                        _ => {}
                    }
                    last = name;
                }
                Token::Word(word) if depth == 0 => {
                    body.value = size(word);
                    return body;
                }
                Token::Word(word) => match last.as_slice() {
                    b"Length" if depth == 1 => length.push(word),
                    // lopdf takes the usual size when the value stands elsewhere, and so does this.
                    b"Columns" => body.columns = body.columns.max(whole(word)),
                    b"Colors" => body.colors = body.colors.max(whole(word)),
                    b"BitsPerComponent" => body.bits = body.bits.max(whole(word)),
                    _ => {}
                },
                Token::Text => {}
            }
            if depth <= 0 {
                break;
            }
        }
        let refers = length.iter().skip(1).any(|word| word.contains(&b'R'));
        body.length = length.first().and_then(|word| {
            if refers {
                u32::try_from(size(word)?).ok().map(Length::Object)
            } else {
                size(word).map(Length::Bytes)
            }
        });
        let rest = tokens.0;
        body.is_stream = tokens.next() == Some(Token::Word(b"stream"));
        if !body.is_stream {
            tokens.0 = rest;
            body.length = None;
        }
        body
    }

    /// How many bytes one row of predicted data has.
    fn row_bytes(&self) -> u64 {
        let bits = if self.bits == 0 { 8 } else { self.bits };
        let samples = self.columns.max(1).saturating_mul(self.colors.max(1));
        samples.saturating_mul(bits).div_ceil(8)
    }
}

/// A number that counts something. Some files write one as `42.`.
fn size(word: &[u8]) -> Option<usize> {
    let number: f64 = std::str::from_utf8(word).ok()?.parse().ok()?;
    (number >= 0.0).then_some(number as usize)
}

fn whole(word: &[u8]) -> u64 {
    size(word).map_or(0, |size| size as u64)
}

#[derive(Debug, PartialEq, Eq)]
enum Token<'a> {
    /// The start of a dictionary or an array.
    Open,
    Close,
    Name(Vec<u8>),
    /// A number or a keyword.
    Word(&'a [u8]),
    Text,
}

/// The parts of a PDF object, one after the other.
pub(crate) struct Tokens<'a>(pub(crate) &'a [u8]);

impl<'a> Tokens<'a> {
    /// Reads the number of an object up to its `obj`.
    fn header(&mut self) -> Option<u32> {
        self.skip_space();
        let number = self.digits();
        self.skip_space();
        let generation = self.digits();
        self.skip_space();
        self.0 = self.0.strip_prefix(b"obj")?;
        let number = std::str::from_utf8(number).ok()?.parse().ok()?;
        (!generation.is_empty()).then_some(number)
    }

    fn digits(&mut self) -> &'a [u8] {
        let end = self.0.iter().position(|byte| !byte.is_ascii_digit());
        let (digits, rest) = self.0.split_at(end.unwrap_or(self.0.len()));
        self.0 = rest;
        digits
    }

    fn number(&mut self) -> Option<usize> {
        match self.next()? {
            Token::Word(word) => std::str::from_utf8(word).ok()?.parse().ok(),
            _ => None,
        }
    }

    /// Passes over one object and returns how many parts it has.
    pub(crate) fn skip_object(&mut self) -> usize {
        let mut parts = 1;
        let mut depth = 0;
        while let Some(token) = self.next() {
            match token {
                Token::Open => depth += 1,
                Token::Close => depth -= 1,
                _ => {}
            }
            if depth <= 0 {
                break;
            }
            parts += 1;
        }
        parts
    }

    fn next(&mut self) -> Option<Token<'a>> {
        self.skip_space();
        let (&first, rest) = self.0.split_first()?;
        match first {
            b'<' | b'>' if rest.first() == Some(&first) => {
                self.0 = &rest[1..];
                Some(if first == b'<' {
                    Token::Open
                } else {
                    Token::Close
                })
            }
            b'<' => {
                self.skip_past(b'>');
                Some(Token::Text)
            }
            b'(' => {
                self.skip_string();
                Some(Token::Text)
            }
            b'[' | b']' => {
                self.0 = rest;
                Some(if first == b'[' {
                    Token::Open
                } else {
                    Token::Close
                })
            }
            b'/' => {
                self.0 = rest;
                Some(Token::Name(plain_name(self.regular())))
            }
            b'>' | b')' | b'{' | b'}' => None,
            _ => Some(Token::Word(self.regular())),
        }
    }

    fn skip_space(&mut self) {
        loop {
            self.0 = trim_start(self.0);
            if self.0.first() != Some(&b'%') {
                return;
            }
            let end = self.0.iter().position(|byte| matches!(byte, b'\r' | b'\n'));
            self.0 = &self.0[end.unwrap_or(self.0.len())..];
        }
    }

    fn skip_past(&mut self, last: u8) {
        let end = self.0.iter().position(|byte| *byte == last);
        self.0 = &self.0[end.map_or(self.0.len(), |end| end + 1)..];
    }

    /// Passes over a string in brackets, which may have more of them inside.
    fn skip_string(&mut self) {
        let mut depth = 0;
        let mut escaped = false;
        let end = self.0.iter().position(|byte| {
            match byte {
                _ if escaped => {
                    escaped = false;
                    return false;
                }
                b'\\' => escaped = true,
                b'(' => depth += 1,
                b')' => depth -= 1,
                _ => {}
            }
            depth == 0
        });
        self.0 = &self.0[end.map_or(self.0.len(), |end| end + 1)..];
    }

    /// The bytes up to the next space or bracket.
    fn regular(&mut self) -> &'a [u8] {
        let is_end = |byte: &u8| is_space(*byte) || b"()<>[]{}/%".contains(byte);
        let end = self.0.iter().position(is_end).unwrap_or(self.0.len());
        let (word, rest) = self.0.split_at(end);
        self.0 = rest;
        word
    }
}

fn is_space(byte: u8) -> bool {
    matches!(byte, b' ' | b'\t' | b'\r' | b'\n' | b'\x0C' | 0)
}

fn trim_start(bytes: &[u8]) -> &[u8] {
    let start = bytes.iter().position(|byte| !is_space(*byte));
    &bytes[start.unwrap_or(bytes.len())..]
}

/// A name with its `#41` parts as the letters they stand for.
fn plain_name(name: &[u8]) -> Vec<u8> {
    let mut plain = Vec::new();
    let mut rest = name;
    while let Some((&first, after)) = rest.split_first() {
        let digits = after
            .get(..2)
            .and_then(|digits| std::str::from_utf8(digits).ok());
        let letter = digits.and_then(|digits| u8::from_str_radix(digits, 16).ok());
        match letter {
            Some(letter) if first == b'#' => {
                plain.push(letter);
                rest = &after[2..];
            }
            _ => {
                plain.push(first);
                rest = after;
            }
        }
    }
    plain
}
