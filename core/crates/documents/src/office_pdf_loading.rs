//! Opens a PDF. lopdf reads the file, and the streams that hold objects are unpacked here, where what they come to
//! together is limited.

use std::collections::{BTreeMap, BTreeSet};

use lopdf::xref::XrefEntry;
use lopdf::{Document, LoadOptions, Object, ObjectId, ObjectStream, Stream, encryption};

use crate::office_error::OfficeError;
use crate::office_pdf::MAX_PDF_STREAM_BYTES;
use crate::office_pdf_scan::{
    FIRST, HIDDEN_FIRST, HIDDEN_OBJECT_STREAM, Tokens, length_elsewhere, ready_to_load,
};
use crate::office_pdf_streams::inflate;

/// The most it may cost to inflate all object streams of a file and to read the objects in them.
#[cfg(not(test))]
const MAX_OBJECT_BYTES: usize = 512 * 1024 * 1024;
#[cfg(test)]
const MAX_OBJECT_BYTES: usize = 4 * 1024 * 1024;
/// The most names, numbers and other values they may hold, as each takes over a hundred bytes of memory. A large file
/// may have more of them, up to the second limit.
#[cfg(not(test))]
const FREE_OBJECT_PARTS: usize = 1024 * 1024;
#[cfg(test)]
const FREE_OBJECT_PARTS: usize = 256 * 1024;
const PARTS_PER_BYTE: usize = 4;
const MAX_OBJECT_PARTS: usize = 8 * 1024 * 1024;

/// The document in `bytes`. A file that would take too much time or memory is refused.
pub(crate) fn load(bytes: &[u8]) -> Result<Document, OfficeError> {
    let Some(ready) = ready_to_load(bytes) else {
        tracing::debug!(target: "files.documents", "pdf refused before loading");
        return Err(OfficeError::PdfNotRead);
    };
    let options = LoadOptions::with_max_decompressed_size(MAX_PDF_STREAM_BYTES);
    // lopdf reports a file it cannot parse in its own words. The reference's generic message covers all of them.
    let mut document = Document::load_mem_with_options(&ready, options)
        .map_err(|_| OfficeError::PdfOpen("Invalid PDF structure.".to_owned()))?;
    let done = unpack(&mut document, ready.len()).and_then(|()| read_late(&mut document, &ready));
    if done.is_none() {
        tracing::debug!(target: "files.documents", "pdf object limit reached");
        return Err(OfficeError::PdfNotRead);
    }
    Ok(document)
}

/// What the object streams of a file may still cost.
struct Budget {
    bytes: usize,
    parts: usize,
}

impl Budget {
    fn spend(&mut self, bytes: usize, parts: usize) -> Option<()> {
        self.bytes = self.bytes.checked_sub(bytes)?;
        self.parts = self.parts.checked_sub(parts)?;
        Some(())
    }

    /// The objects in `stream`, none when it is damaged. None when they cost too much.
    fn unpack(&mut self, stream: &Stream) -> Option<BTreeMap<ObjectId, Object>> {
        let (content, cost) = inflate(stream, MAX_PDF_STREAM_BYTES);
        self.spend(cost, 0)?;
        let first = stream.dict.get(FIRST).and_then(Object::as_i64);
        let first = first.ok().and_then(|first| usize::try_from(first).ok());
        let (Ok(content), Some(first)) = (content, first) else {
            return Some(BTreeMap::new());
        };
        let index = content.get(..first).unwrap_or_default();
        let mut places = index
            .split(u8::is_ascii_whitespace)
            .filter(|word| !word.is_empty())
            .map(|word| std::str::from_utf8(word).ok()?.parse::<u32>().ok());
        // Many entries may name one place, and lopdf reads the object there for each.
        while let (Some(_), Some(place)) = (places.next(), places.next()) {
            let Some(object) = place.and_then(|place| content.get(first + place as usize..)) else {
                self.spend(0, 1)?;
                continue;
            };
            let mut tokens = Tokens(object);
            let parts = tokens.skip_object();
            self.spend(object.len() - tokens.0.len(), parts)?;
        }
        let mut dict = stream.dict.clone();
        dict.remove(b"Filter");
        dict.remove(b"DecodeParms");
        let plain = Stream::new(dict, content);
        let unpacked = ObjectStream::new_with_limit(&plain, Some(MAX_PDF_STREAM_BYTES));
        Some(unpacked.map_or_else(|_| BTreeMap::new(), |stream| stream.objects))
    }
}

/// Adds the objects in object streams to the document, by the same rules as lopdf.
fn unpack(document: &mut Document, size: usize) -> Option<()> {
    let is_encrypted = document.encryption_state.is_some();
    let table = &document.reference_table.entries;
    let containers: BTreeMap<u32, u32> = table
        .iter()
        .filter_map(|(number, entry)| match entry {
            XrefEntry::Compressed { container, .. } => Some((*number, *container)),
            _ => None,
        })
        .collect();
    let named: BTreeSet<ObjectId> = containers.values().map(|number| (*number, 0)).collect();
    let mut budget = Budget {
        bytes: MAX_OBJECT_BYTES,
        parts: (FREE_OBJECT_PARTS + size.saturating_mul(PARTS_PER_BYTE)).min(MAX_OBJECT_PARTS),
    };
    let mut unpacked = Vec::new();
    for (id, object) in &mut document.objects {
        let Object::Stream(stream) = object else {
            continue;
        };
        if let Some(first) = stream.dict.remove(HIDDEN_FIRST) {
            stream.dict.set(FIRST, first);
        }
        let holds_objects = if is_encrypted {
            named.contains(id)
        } else {
            stream.dict.has_type(HIDDEN_OBJECT_STREAM)
        };
        if !holds_objects {
            continue;
        }
        // An older copy of an object may stand in a stream that the table no longer names for it.
        let is_current = |number: u32| match containers.get(&number) {
            Some(container) => *container == id.0,
            None => !is_encrypted,
        };
        let objects = budget.unpack(stream)?;
        unpacked.extend(
            objects
                .into_iter()
                .filter(|((number, _), _)| is_current(*number)),
        );
    }
    for (id, object) in unpacked {
        if is_encrypted {
            document.objects.insert(id, object);
        } else {
            document.objects.entry(id).or_insert(object);
        }
    }
    Some(())
}

/// Reads the streams whose length stands in an object stream, which lopdf could not look up.
fn read_late(document: &mut Document, bytes: &[u8]) -> Option<()> {
    let mut late = Vec::new();
    let mut left = bytes.len();
    for (id, object) in &document.objects {
        let Object::Stream(stream) = object else {
            continue;
        };
        let (true, Some(start)) = (stream.content.is_empty(), stream.start_position) else {
            continue;
        };
        let (start, length) = match document.reference_table.get(id.0) {
            // In an encrypted file lopdf counts from the start of the object, and has put 0 for the length.
            Some(XrefEntry::Normal { offset, .. }) if document.encryption_state.is_some() => {
                let object = *offset as usize;
                (
                    start.saturating_add(object),
                    length_elsewhere(bytes, object),
                )
            }
            _ => {
                let length = stream.dict.get(b"Length").and_then(Object::as_reference);
                (start, length.ok())
            }
        };
        let length = length.and_then(|id| document.get_object(id).and_then(Object::as_i64).ok());
        let Some(length) = length.and_then(|length| usize::try_from(length).ok()) else {
            continue;
        };
        let content = bytes.get(start..).and_then(|rest| rest.get(..length));
        if let Some(content) = content.filter(|content| !content.is_empty()) {
            left = left.checked_sub(content.len())?;
            late.push((*id, content));
        }
    }
    for (id, content) in late {
        let Some(Object::Stream(stream)) = document.objects.get_mut(&id) else {
            continue;
        };
        let mut read = Object::Stream(Stream::new(stream.dict.clone(), content.to_vec()));
        if let Some(state) = &document.encryption_state {
            // Its texts were decrypted before, so only the content is taken from here.
            encryption::decrypt_object(state, id, &mut read).ok();
        }
        if let Object::Stream(read) = read {
            stream.content = read.content;
        }
    }
    Some(())
}

#[cfg(test)]
mod tests {
    use lopdf::{EncryptionState, EncryptionVersion, Permissions};

    use super::*;
    use crate::office_pdf::read_pdf;

    const HELLO: &[u8] = b"BT /F1 12 Tf (Hello) Tj ET";
    const FONT: &str = "<</Type/Font/Subtype/Type1/BaseFont/Helvetica/Encoding/WinAnsiEncoding>>";

    fn stream(dict: &str, content: &[u8]) -> Vec<u8> {
        let head = format!("<<{dict}/Length {}>>stream\n", content.len());
        [head.as_bytes(), content, b"\nendstream"].concat()
    }

    fn compressed(dict: &str, content: Vec<u8>) -> Vec<u8> {
        let mut plain = lopdf::Stream::new(lopdf::Dictionary::new(), content);
        plain.compress().expect("compresses");
        // lopdf leaves a short one as it is.
        let filter = if plain.is_compressed() {
            "/Filter/FlateDecode"
        } else {
            ""
        };
        stream(&format!("{dict}{filter}"), &plain.content)
    }

    /// A page that says Hello, its objects first and `more` after them.
    fn objects_with(more: &[Vec<u8>]) -> Vec<Vec<u8>> {
        let page =
            format!("<</Type/Page/Parent 2 0 R/Contents 4 0 R/Resources<</Font<</F1 {FONT}>>>>>>");
        let mut objects = vec![
            b"<</Type/Catalog/Pages 2 0 R>>".to_vec(),
            b"<</Type/Pages/Kids[3 0 R]/Count 1>>".to_vec(),
            page.into_bytes(),
            stream("", HELLO),
        ];
        objects.extend_from_slice(more);
        objects
    }

    /// The objects one after the other, and where each starts.
    fn body_of(objects: &[Vec<u8>]) -> (Vec<u8>, Vec<usize>) {
        let mut file = b"%PDF-1.5\n".to_vec();
        let mut places = Vec::new();
        for (index, object) in objects.iter().enumerate() {
            places.push(file.len());
            file.extend(format!("{} 0 obj\n", index + 1).bytes());
            file.extend_from_slice(object);
            file.extend_from_slice(b"\nendobj\n");
        }
        (file, places)
    }

    /// The page and `more`. The table names the last object `times` times.
    fn pdf_with(more: &[Vec<u8>], times: usize) -> Vec<u8> {
        let (mut file, mut places) = body_of(&objects_with(more));
        places.extend(vec![places[places.len() - 1]; times - 1]);
        let start = file.len();
        let size = places.len() + 1;
        file.extend(format!("xref\n0 {size}\n0000000000 65535 f \n").bytes());
        for place in places {
            file.extend(format!("{place:010} 00000 n \n").bytes());
        }
        let end = format!("trailer\n<</Size {size}/Root 1 0 R>>\nstartxref\n{start}\n%%EOF");
        file.extend(end.bytes());
        file
    }

    /// The objects with a reference stream, which can name the last one many times in a few bytes. The numbers in
    /// `packed` stand in object 5.
    fn pdf_with_reference_stream(objects: &[Vec<u8>], times: usize, packed: &[u32]) -> Vec<u8> {
        let (mut file, mut places) = body_of(objects);
        let number = places.len() + 1;
        places.extend(vec![places[places.len() - 1]; times - 1]);
        let start = file.len();
        let mut entries = Vec::new();
        let mut sections = format!("1 {}", places.len());
        for place in places {
            entries.push(1);
            entries.extend((place as u32).to_be_bytes());
        }
        for number in packed {
            sections += &format!(" {number} 1");
            entries.extend([2, 0, 0, 0, 5]);
        }
        let dict = format!("/Type/XRef/Size 999999/Root 1 0 R/W[1 4 0]/Index[{sections}]");
        file.extend(format!("{number} 0 obj\n").bytes());
        file.extend(compressed(&dict, entries));
        file.extend(format!("\nendobj\nstartxref\n{start}\n%%EOF").bytes());
        file
    }

    fn assert_refused(bytes: &[u8]) {
        assert!(bytes.len() < 256 * 1024, "small on disk");
        assert!(matches!(read_pdf(bytes), Err(OfficeError::PdfNotRead)));
    }

    fn assert_reads(bytes: &[u8]) {
        let text = read_pdf(bytes).expect("reads");
        assert_eq!(text, "--- Page 1 ---\nHello");
    }

    #[test]
    fn a_page_in_an_object_stream_is_read() {
        let mut objects = objects_with(&[]);
        let content = [b"9 0 ".as_slice(), &objects[2]].concat();
        objects.push(compressed("/Type/ObjStm/N 1/First 4", content));
        objects[1] = b"<</Type/Pages/Kids[9 0 R]/Count 1>>".to_vec();
        assert_reads(&pdf_with_reference_stream(&objects, 1, &[9]));
        assert_reads(&pdf_with_reference_stream(&objects, 1, &[]));
    }

    #[test]
    fn an_older_copy_of_an_object_stays_out() {
        let mut objects = objects_with(&[]);
        let content = [b"9 0 ".as_slice(), &objects[2]].concat();
        objects.push(compressed("/Type/ObjStm/N 1/First 4", content));
        objects.push(compressed(
            "/Type/ObjStm/N 1/First 4",
            b"9 0 <</A 1>>".into(),
        ));
        objects[1] = b"<</Type/Pages/Kids[9 0 R]/Count 1>>".to_vec();
        // The table says that object 9 stands in object 5.
        objects.swap(4, 5);
        let text = read_pdf(&pdf_with_reference_stream(&objects, 1, &[9]));
        assert!(!text.is_ok_and(|text| text.contains("Hello")));
        objects.swap(4, 5);
        assert_reads(&pdf_with_reference_stream(&objects, 1, &[9]));
    }

    #[test]
    fn a_length_in_an_object_stream_is_found() {
        let content = format!("9 0 {}", HELLO.len());
        let packed = compressed("/Type/ObjStm/N 1/First 4", content.into());
        let mut objects = objects_with(&[packed]);
        objects[3] = [b"<</Length 9 0 R>>stream\n", HELLO, b"\nendstream"].concat();
        assert_reads(&pdf_with_reference_stream(&objects, 1, &[9]));
        assert_reads(&pdf_with_reference_stream(&objects, 1, &[]));
    }

    #[test]
    fn a_length_in_an_encrypted_object_stream_is_found() {
        let mut document = Document::new();
        let id = lopdf::Object::string_literal("0123456789abcdef");
        document.trailer.set("ID", vec![id.clone(), id]);
        let state = EncryptionState::try_from(EncryptionVersion::V1 {
            document: &document,
            owner_password: "",
            user_password: "",
            permissions: Permissions::all(),
        })
        .expect("a key");
        let encrypted = |number: u32, content: &[u8]| {
            let mut object = Object::Stream(Stream::new(lopdf::Dictionary::new(), content.into()));
            encryption::encrypt_object(&state, (number, 0), &mut object).expect("encrypts");
            object.as_stream().expect("a stream").content.clone()
        };
        let packed = encrypted(5, format!("9 0 {}", HELLO.len()).as_bytes());
        let dict = state.encode().expect("a dictionary");
        let entry = |name: &str| match dict.get(name.as_bytes()).expect("an entry") {
            Object::String(text, _) => {
                let digits: String = text.iter().map(|byte| format!("{byte:02x}")).collect();
                format!("/{name}<{digits}>")
            }
            number => format!("/{name} {}", number.as_i64().expect("a number")),
        };
        let entries: String = ["V", "R", "P", "O", "U"].map(entry).concat();
        let mut objects = objects_with(&[
            stream("/Type/ObjStm/N 1/First 4", &packed),
            format!("<</Filter/Standard{entries}>>").into_bytes(),
        ]);
        let content = encrypted(4, HELLO);
        objects[3] = [
            b"<</Length 9 0 R>>stream\n",
            content.as_slice(),
            b"\nendstream",
        ]
        .concat();
        let file = pdf_with_reference_stream(&objects, 1, &[9]);
        // The reference stream is the last object, so what is added there moves nothing.
        let root = b"/Root 1 0 R";
        let place = file.windows(root.len()).rposition(|part| part == root);
        let (head, tail) = file.split_at(place.expect("a root"));
        let id = "/Encrypt 6 0 R/ID[(0123456789abcdef)(0123456789abcdef)]";
        assert_reads(&[head, id.as_bytes(), tail].concat());
    }

    #[test]
    fn an_object_stream_with_very_many_values_is_refused() {
        let mut content = b"9 0 [".to_vec();
        content.resize(MAX_PDF_STREAM_BYTES - 1, b'1');
        content
            .iter_mut()
            .skip(5)
            .step_by(2)
            .for_each(|byte| *byte = b' ');
        let packed = compressed("/Type/ObjStm/N 1/First 4", content);
        assert_refused(&pdf_with(&[packed], 1));
    }

    #[test]
    fn an_object_stream_that_names_one_object_many_times_is_refused() {
        let with_index = |times: usize| {
            let index = "9 0 ".repeat(times);
            let mut content = format!("{index}[{}]", "(a)".repeat(20_000)).into_bytes();
            content.push(b' ');
            compressed(
                &format!("/Type/ObjStm/N {times}/First {}", index.len()),
                content,
            )
        };
        assert_reads(&pdf_with(&[with_index(2)], 1));
        assert_refused(&pdf_with(&[with_index(200)], 1));
    }

    #[test]
    fn object_streams_that_inflate_to_too_much_are_refused() {
        let mut content = b"9 0 1".to_vec();
        content.resize(MAX_PDF_STREAM_BYTES - 1, b' ');
        let packed = compressed("/Type/ObjStm/N 1/First 4", content);
        assert_reads(&pdf_with(&[packed.clone(), packed.clone()], 1));
        // One of them that the table names often is unpacked once.
        assert_reads(&pdf_with(std::slice::from_ref(&packed), 10));
        assert_refused(&pdf_with(&vec![packed; 10], 1));
    }

    #[test]
    fn an_object_that_the_table_names_many_times_is_refused() {
        let letters = [stream("", &[b'a'; 32 * 1024])];
        let objects = objects_with(&letters);
        assert_reads(&pdf_with(&letters, 2));
        assert_refused(&pdf_with(&letters, 100));
        assert_reads(&pdf_with_reference_stream(&objects, 2, &[]));
        assert_refused(&pdf_with_reference_stream(&objects, 100_000, &[]));
    }

    #[test]
    fn streams_that_look_for_their_length_in_a_large_object_are_refused() {
        let long = format!("[{}]", "1 ".repeat(10_000)).into_bytes();
        let of_length = |object: Vec<u8>, count: usize| {
            let mut more = vec![object];
            let stream = b"<</Length 5 0 R>>stream\nabc\nendstream".to_vec();
            more.extend(vec![stream; count]);
            pdf_with(&more, 1)
        };
        assert_reads(&of_length(b"3".to_vec(), 500));
        assert_reads(&of_length(long.clone(), 1));
        assert_refused(&of_length(long, 500));
    }

    #[test]
    fn dictionaries_that_ask_for_too_much_are_refused() {
        let refused = [
            "/W[1 2 1]/Size 9/Filter[/RunLengthDecode/BrotliDecode]",
            "/#57[1 2 1]/Size 9/Filter[/Fl#61teDecode %)>>\n/LZWDecode]",
            "/B<3E3E>/W[1 2 1]/DecodeParms<</Columns 9999/BitsPerComponent 9999>>",
            "/A(\\)>>stream(()))/W[1 2 1]/DecodeParms<</Predictor 2/Col#75mns 99999/Colors 99>>",
            "/W[1 2 1]/DecodeParms<</Columns 9999999/Columns 5>>",
            // lopdf would unpack these on its own.
            "/Type/ObjStm/N 1/F#69rst 4",
            "/Type/Obj#53tm/N 1/First 4",
        ];
        for dict in refused {
            assert_refused(&pdf_with(&[stream(dict, b"abc")], 1));
        }
        let allowed = [
            "/Subtype/Image/Filter[/FlateDecode/RunLengthDecode]",
            "/Subtype/Image/DecodeParms<</Predictor 15/Columns 9999999>>",
            "/W[1 2 1]/Size 9/Filter/FlateDecode/DecodeParms<</Predictor 12/Columns 4>>",
            "/Type/ObjStm/Filter[/ASCII85Decode/FlateDecode]",
            "/Type/ObjStm/N 1/First 4/Filter/FlateDecode/DecodeParms<</Predictor 12/Columns 99999999999>>",
        ];
        for dict in allowed {
            assert_reads(&pdf_with(&[stream(dict, b"abc")], 1));
        }
    }

    #[test]
    fn what_never_ends_is_given_up_on() {
        for part in [
            "5 0 obj<</A(",
            "5 0 obj%",
            "5 0 obj<</Length 9 0 R>>stream\n",
        ] {
            assert_refused(&pdf_with(&[stream("", part.repeat(8_000).as_bytes())], 1));
        }
        let mut open = pdf_with(&[], 1);
        open.extend_from_slice(b"stream\n".repeat(1_000).as_slice());
        assert_refused(&open);
    }
}
