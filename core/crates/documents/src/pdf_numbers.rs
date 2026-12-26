//! Writes "2 / 5" at the foot of each page of a finished PDF. Chromium prints that by itself and WebKitGTK does not.

use lopdf::{Dictionary, Document, Object, ObjectId, Stream, dictionary};

use crate::office_error::OfficeError;

/// Points, as in the footer Chromium prints: 8 CSS pixels, centred, grey.
const SIZE: f32 = 6.0;
const BASELINE: f32 = 20.0;
const GREY: f32 = 0.533;
/// Helvetica's widths, in font sizes. A slash is as wide as a space.
const DIGIT_WIDTH: f32 = 0.556;
const SPACE_WIDTH: f32 = 0.278;
const FONT: &str = "DraggyNumber";

/// `bytes` with a number on every page. What the pages show stays as it is.
pub fn number_pages(bytes: &[u8]) -> Result<Vec<u8>, OfficeError> {
    let mut document = Document::load_mem(bytes).map_err(failed)?;
    let font = document.add_object(dictionary! {
        "Type" => "Font",
        "Subtype" => "Type1",
        "BaseFont" => "Helvetica",
        "Encoding" => "WinAnsiEncoding",
    });
    let pages: Vec<ObjectId> = document.page_iter().collect();
    for (index, &page) in pages.iter().enumerate() {
        let text = format!("{} / {}", index + 1, pages.len());
        write_foot(&mut document, page, font, &text).map_err(failed)?;
    }
    let mut numbered = Vec::new();
    document.save_to(&mut numbered)?;
    Ok(numbered)
}

fn failed(why: lopdf::Error) -> OfficeError {
    OfficeError::Build {
        format: "pdf",
        message: why.to_string(),
    }
}

fn write_foot(
    document: &mut Document,
    page: ObjectId,
    font: ObjectId,
    text: &str,
) -> lopdf::Result<()> {
    let sheet = inherited(document, page, b"MediaBox")?;
    let corner = |at: usize| sheet.as_array()?.get(at).ok_or(no(b"MediaBox"))?.as_float();
    let (left, bottom, right) = (corner(0)?, corner(1)?, corner(2)?);
    let digits = text.bytes().filter(u8::is_ascii_digit).count();
    let width = SIZE * (DIGIT_WIDTH * digits as f32 + SPACE_WIDTH * (text.len() - digits) as f32);
    let x = f32::midpoint(left, right) - width / 2.0;
    let y = bottom + BASELINE;

    // Pages may share these, so this one gets a copy of its own with the font added.
    let mut resources = match inherited(document, page, b"Resources") {
        Ok(found) => found.as_dict()?.clone(),
        Err(_) => Dictionary::new(),
    };
    let mut fonts = match resources.get(b"Font") {
        Ok(found) => document.dereference(found)?.1.as_dict()?.clone(),
        Err(_) => Dictionary::new(),
    };
    fonts.set(FONT, font);
    resources.set("Font", fonts);

    // Fenced in, so nothing the page leaves set moves or colours the number.
    let mut contents = vec![document.add_object(Stream::new(Dictionary::new(), b"q\n".to_vec()))];
    contents.extend(document.get_page_contents(page));
    let foot = format!("\nQ BT /{FONT} {SIZE} Tf {GREY} g {x:.2} {y:.2} Td ({text}) Tj ET");
    contents.push(document.add_object(Stream::new(Dictionary::new(), foot.into_bytes())));

    let contents: Vec<Object> = contents.into_iter().map(Object::Reference).collect();
    let dictionary = document.get_object_mut(page)?.as_dict_mut()?;
    dictionary.set("Resources", resources);
    dictionary.set("Contents", contents);
    Ok(())
}

fn no(key: &[u8]) -> lopdf::Error {
    lopdf::Error::DictKey(String::from_utf8_lossy(key).into_owned())
}

/// What a page or, when it says nothing, the nearest part of the page tree above it sets for `key`.
fn inherited(document: &Document, page: ObjectId, key: &[u8]) -> lopdf::Result<Object> {
    let mut node = document.get_dictionary(page)?;
    // A damaged file can name a page as its own parent.
    for _ in 0..64 {
        if let Ok(found) = node.get(key) {
            return Ok(document.dereference(found)?.1.clone());
        }
        node = document.get_dictionary(node.get(b"Parent")?.as_reference()?)?;
    }
    Err(no(key))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::office_pdf::read_pdf;

    /// Three pages that share one font. The second and third inherit it and their size from the page tree.
    fn report() -> Vec<u8> {
        let mut document = Document::with_version("1.5");
        let tree = document.new_object_id();
        let font = document.add_object(dictionary! {
            "Type" => "Font",
            "Subtype" => "Type1",
            "BaseFont" => "Courier",
            "Encoding" => "WinAnsiEncoding",
        });
        let resources = document.add_object(dictionary! {
            "Font" => dictionary! { "Body" => font },
        });
        let sheet = vec![0.into(), 0.into(), 595.into(), 842.into()];
        let mut pages: Vec<Object> = Vec::new();
        for number in 1..=3 {
            // It moves the origin and never moves it back, as a page may.
            let text = format!("1 0 0 1 50 700 cm BT /Body 12 Tf (Body {number}) Tj ET");
            let content = document.add_object(Stream::new(Dictionary::new(), text.into_bytes()));
            let mut page = dictionary! {
                "Type" => "Page",
                "Parent" => tree,
                "Contents" => content,
            };
            if number == 1 {
                page.set("Resources", resources);
                page.set("MediaBox", sheet.clone());
            }
            pages.push(document.add_object(page).into());
        }
        document.set_object(
            tree,
            dictionary! {
                "Type" => "Pages",
                "Count" => 3,
                "Kids" => pages,
                "Resources" => resources,
                "MediaBox" => sheet,
            },
        );
        let catalog = document.add_object(dictionary! { "Type" => "Catalog", "Pages" => tree });
        document.trailer.set("Root", catalog);
        let mut bytes = Vec::new();
        document.save_to(&mut bytes).expect("a report");
        bytes
    }

    #[test]
    fn every_page_keeps_its_text_and_gets_its_number() {
        let text = read_pdf(&number_pages(&report()).expect("numbered")).expect("a pdf");
        for number in 1..=3 {
            let page = text
                .split("--- Page ")
                .find(|page| page.starts_with(&number.to_string()))
                .expect("the page");
            assert!(page.contains(&format!("Body {number}")), "{text}");
            assert!(page.contains(&format!("{number} / 3")), "{text}");
        }
    }

    #[test]
    fn the_number_stands_centred_whatever_the_page_moved() {
        let numbered = number_pages(&report()).expect("numbered");
        let document = Document::load_mem(&numbered).expect("a pdf");
        let page = document.page_iter().nth(1).expect("page two");
        let drawn = document.get_page_content(page);
        let drawn = String::from_utf8(drawn).expect("text");
        assert!(drawn.trim_start().starts_with("q\n"), "{drawn}");
        assert!(
            drawn
                .trim_end()
                .ends_with("Q BT /DraggyNumber 6 Tf 0.533 g 291.66 20.00 Td (2 / 3) Tj ET"),
            "{drawn}"
        );
    }

    #[test]
    fn what_is_no_pdf_is_an_error() {
        assert!(number_pages(b"not a pdf").is_err());
    }
}
