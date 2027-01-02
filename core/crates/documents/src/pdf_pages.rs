//! Puts a number on every page of a PDF that WebKit made, as Chromium prints by itself. On macOS the pages come one by
//! one and are first bound into one PDF, each on a sheet of paper and between margins.

use std::collections::HashSet;

use lopdf::{Dictionary, Document, Object, ObjectId, Stream, dictionary};

use crate::office_error::OfficeError;

/// A sheet and its margins, in points.
pub struct Paper {
    pub width: f64,
    pub height: f64,
    pub margin_ends: f64,
    pub margin_sides: f64,
}

/// Points, as in the footer Chromium prints: 8 CSS pixels, centred, grey.
const NUMBER_SIZE: f64 = 6.0;
const NUMBER_BASELINE: f64 = 20.0;
const NUMBER_GREY: f64 = 0.533;
/// Helvetica's widths, in font sizes. A slash is as wide as a space.
const DIGIT_WIDTH: f64 = 0.556;
const SPACE_WIDTH: f64 = 0.278;

fn failed(why: impl ToString) -> OfficeError {
    OfficeError::Build {
        format: "pdf",
        message: why.to_string(),
    }
}

/// Binds `captures`, each a PDF of one page, in the order given. Empty ones at the end are left out, because a margin
/// below the last line can reach onto one more sheet.
pub fn bind_pages(mut captures: &[Vec<u8>], paper: &Paper) -> Result<Vec<u8>, OfficeError> {
    if captures.is_empty() {
        return Err(failed("there is no page to bind"));
    }
    // One that cannot be read counts as drawn, and says why once it is bound.
    let backgrounds = backdrop(&captures[0]).map_or_else(|_| Vec::new(), |(fills, _)| fills);
    while let [before @ .., last] = captures
        && !before.is_empty()
        && backdrop(last).is_ok_and(|(fills, is_all)| is_all && backgrounds.starts_with(&fills))
    {
        captures = before;
    }
    let mut book = Document::with_version("1.7");
    let tree = book.new_object_id();
    let font = add_number_font(&mut book);
    let mut pages: Vec<Object> = Vec::with_capacity(captures.len());
    for (index, bytes) in captures.iter().enumerate() {
        let (mut capture, page) = page_alone(bytes, book.max_id + 1)?;
        book.max_id = capture.max_id;
        book.objects.append(&mut capture.objects);

        let text = format!("{} / {}", index + 1, captures.len());
        let number = add_number(&mut book, font, &text, paper.width);
        place(&mut book, page, number, paper).map_err(failed)?;
        book.get_object_mut(page)
            .and_then(Object::as_dict_mut)
            .map_err(failed)?
            .set("Parent", tree);
        pages.push(page.into());
    }
    book.set_object(
        tree,
        dictionary! { "Type" => "Pages", "Count" => pages.len() as i64, "Kids" => pages },
    );
    let catalog = book.add_object(dictionary! { "Type" => "Catalog", "Pages" => tree });
    book.trailer.set("Root", catalog);
    let mut bytes = Vec::new();
    book.save_to(&mut bytes)?;
    Ok(bytes)
}

/// Writes its number on every page of `printed`, a PDF whose pages are sheets with margins already.
pub fn number_pages(printed: &[u8]) -> Result<Vec<u8>, OfficeError> {
    let mut book = Document::load_mem(printed).map_err(failed)?;
    let font = add_number_font(&mut book);
    let pages: Vec<ObjectId> = book.page_iter().collect();
    for (index, &page) in pages.iter().enumerate() {
        let [_, _, paper_width, _] = book
            .get_dictionary(page)
            .and_then(|page| corners(page, b"MediaBox"))
            .map_err(failed)?;
        let text = format!("{} / {}", index + 1, pages.len());
        let number = add_number(&mut book, font, &text, paper_width);
        frame(&mut book, page, "q\n", number).map_err(failed)?;
    }
    let mut bytes = Vec::new();
    book.save_to(&mut bytes)?;
    Ok(bytes)
}

/// The colours that fill a whole captured page before anything else is drawn, and whether that is all there is. A
/// pattern is a colour without numbers.
fn backdrop(bytes: &[u8]) -> Result<(Vec<Vec<f64>>, bool), OfficeError> {
    let capture = Document::load_mem(bytes).map_err(failed)?;
    let page = first_page(&capture)?;
    let dictionary = capture.get_dictionary(page).map_err(failed)?;
    let paper = corners(dictionary, b"MediaBox").map_err(failed)?;
    let content = capture.get_and_decode_page_content(page).map_err(failed)?;
    let (mut colour, mut outer_colours, mut fills) = (Vec::new(), Vec::new(), Vec::new());
    let mut path: Vec<[f64; 2]> = Vec::new();
    for operation in content.operations {
        let numbers: Vec<f64> = operation
            .operands
            .iter()
            .filter_map(|operand| operand.as_float().ok().map(f64::from))
            .collect();
        match (operation.operator.as_str(), numbers.as_slice()) {
            ("q", _) => outer_colours.push(colour.clone()),
            ("Q", _) => colour = outer_colours.pop().unwrap_or_default(),
            ("cs" | "ri" | "gs" | "h" | "W" | "W*", _) => {}
            ("n", _) => path.clear(),
            ("sc" | "scn" | "g" | "rg", _) => colour = numbers,
            ("m" | "l", &[x, y]) => path.push([x, y]),
            ("re", &[x, y, width, height]) => {
                let (right, top) = (x + width, y + height);
                path.extend([[x, y], [right, y], [right, top], [x, top]]);
            }
            ("f" | "f*", _) => {
                let edges = |axis: usize| {
                    let along = path.iter().map(|point| point[axis]);
                    let end = along.clone().fold(f64::NEG_INFINITY, f64::max);
                    (along.fold(f64::INFINITY, f64::min), end)
                };
                let ((left, right), (bottom, top)) = (edges(0), edges(1));
                if path.len() == 4 && [left, bottom, right, top] == paper {
                    fills.push(colour.clone());
                } else if left < right && bottom < top {
                    return Ok((fills, false));
                }
                path.clear();
            }
            _ => return Ok((fills, false)),
        }
    }
    Ok((fills, true))
}

fn first_page(capture: &Document) -> Result<ObjectId, OfficeError> {
    capture
        .page_iter()
        .next()
        .ok_or_else(|| failed("a capture has no page"))
}

/// The page of a capture and what it needs, numbered from `first` on, without the catalog and the page tree around it.
fn page_alone(bytes: &[u8], first: u32) -> Result<(Document, ObjectId), OfficeError> {
    let mut capture = Document::load_mem(bytes).map_err(failed)?;
    drop_dead_references(&mut capture);
    capture.renumber_objects_with(first);
    let page = first_page(&capture)?;
    capture
        .get_object_mut(page)
        .and_then(Object::as_dict_mut)
        .map_err(failed)?
        .remove(b"Parent");
    capture.trailer = dictionary! { "Page" => page };
    capture.prune_objects();
    Ok((capture, page))
}

/// WebKit writes a link within the document as a reference to nothing, and in the bound file that number belongs to
/// something else.
fn drop_dead_references(capture: &mut Document) {
    let known: HashSet<ObjectId> = capture.objects.keys().copied().collect();
    capture.traverse_objects(|object| {
        if matches!(object, Object::Reference(id) if !known.contains(id)) {
            *object = Object::Null;
        }
    });
}

fn rectangle(corners: [f64; 4]) -> Object {
    Object::Array(corners.map(|corner| Object::Real(corner as f32)).to_vec())
}

fn corners(dictionary: &Dictionary, key: &[u8]) -> lopdf::Result<[f64; 4]> {
    let corners = dictionary.get(key)?.as_array()?;
    let corners: lopdf::Result<Vec<f64>> = corners
        .iter()
        .map(|corner| corner.as_float().map(f64::from))
        .collect();
    corners?
        .try_into()
        .map_err(|_| lopdf::Error::DictKey(String::from_utf8_lossy(key).into_owned()))
}

fn add_number_font(book: &mut Document) -> ObjectId {
    book.add_object(dictionary! {
        "Type" => "Font",
        "Subtype" => "Type1",
        "BaseFont" => "Helvetica",
    })
}

/// `text` at the foot of a sheet, as a drawing with a font of its own.
fn add_number(book: &mut Document, font: ObjectId, text: &str, paper_width: f64) -> ObjectId {
    let digits = text.bytes().filter(u8::is_ascii_digit).count();
    let width =
        NUMBER_SIZE * (DIGIT_WIDTH * digits as f64 + SPACE_WIDTH * (text.len() - digits) as f64);
    let left = (paper_width - width) / 2.0;
    let drawing = format!(
        "BT /Number {NUMBER_SIZE} Tf {NUMBER_GREY} g {left:.2} {NUMBER_BASELINE} Td ({text}) Tj ET"
    );
    book.add_object(Stream::new(
        dictionary! {
            "Type" => "XObject",
            "Subtype" => "Form",
            "BBox" => rectangle([0.0, 0.0, paper_width, NUMBER_BASELINE + NUMBER_SIZE]),
            "Resources" => dictionary! { "Font" => dictionary! { "Number" => font } },
        },
        drawing.into_bytes(),
    ))
}

/// Opens the page with `open`, closes it again and draws `number` on top. Fenced in, so nothing the page leaves set
/// moves or colours the number.
fn frame(book: &mut Document, page: ObjectId, open: &str, number: ObjectId) -> lopdf::Result<()> {
    let dictionary = book.get_dictionary(page)?;
    // A page may inherit its resources, and the dictionary lopdf would add for the number would hide them.
    book.dereference(dictionary.get(b"Resources")?)?
        .1
        .as_dict()?;
    let mut contents = vec![book.add_object(Stream::new(Dictionary::new(), open.into()))];
    contents.extend(book.get_page_contents(page));
    let close = b"\nQ /DraggyNumber Do".to_vec();
    contents.push(book.add_object(Stream::new(Dictionary::new(), close)));
    book.add_xobject(page, "DraggyNumber", number)?;
    let contents: Vec<Object> = contents.into_iter().map(Object::Reference).collect();
    book.get_object_mut(page)?
        .as_dict_mut()?
        .set("Contents", contents);
    Ok(())
}

/// Turns a captured page into a sheet: what it shows goes between the margins, its links with it.
fn place(
    book: &mut Document,
    page: ObjectId,
    number: ObjectId,
    paper: &Paper,
) -> lopdf::Result<()> {
    let dictionary = book.get_dictionary(page)?;
    let [x_start, y_start, x_end, y_end] = corners(dictionary, b"MediaBox")?;
    let (width, height) = (x_end - x_start, y_end - y_start);
    if width <= 0.0 || height <= 0.0 {
        return Err(lopdf::Error::DictKey("MediaBox".to_owned()));
    }
    let scale = (paper.width - 2.0 * paper.margin_sides) / width;
    let left = paper.margin_sides - x_start * scale;
    let bottom = paper.height - paper.margin_ends - y_end * scale;

    // Clipped to the capture, because WebKit may draw past its edge.
    let open = format!(
        "q {scale} 0 0 {scale} {left} {bottom} cm {x_start} {y_start} {width} {height} re W n\n"
    );
    frame(book, page, &open, number)?;

    let links = match book.get_dictionary(page)?.get(b"Annots") {
        Ok(links) => book.dereference(links)?.1.as_array()?.clone(),
        Err(_) => Vec::new(),
    };
    for link in links {
        let link = book.get_object_mut(link.as_reference()?)?.as_dict_mut()?;
        let [x_start, y_start, x_end, y_end] = corners(link, b"Rect")?;
        link.set(
            "Rect",
            rectangle([
                left + x_start * scale,
                bottom + y_start * scale,
                left + x_end * scale,
                bottom + y_end * scale,
            ]),
        );
    }
    let dictionary = book.get_object_mut(page)?.as_dict_mut()?;
    dictionary.set("MediaBox", rectangle([0.0, 0.0, paper.width, paper.height]));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::office_pdf::read_pdf;

    /// Half the width of a 400 point capture fits between the margins, so everything is drawn at half its size.
    const PAPER: Paper = Paper {
        width: 300.0,
        height: 500.0,
        margin_ends: 60.0,
        margin_sides: 50.0,
    };

    /// A page as WebKit captures it, 400 by 700, with the text "Body {number}" and one link.
    fn capture(number: usize, inherits: bool) -> Vec<u8> {
        // It moves the origin and never moves it back, as a page may.
        let text = format!("1 0 0 1 50 50 cm BT /Body 12 Tf (Body {number}) Tj ET");
        capture_of(text, inherits)
    }

    fn capture_of(content: String, inherits: bool) -> Vec<u8> {
        let mut document = Document::with_version("1.3");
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
        let content = document.add_object(Stream::new(Dictionary::new(), content.into_bytes()));
        let link = document.add_object(dictionary! {
            "Type" => "Annot",
            "Subtype" => "Link",
            "Rect" => rectangle([10.0, 600.0, 110.0, 620.0]),
            // WebKit's own dead reference, to an object the capture does not have.
            "Dest" => Object::Reference((12, 0)),
        });
        let links = document.add_object(vec![link.into()]);
        let mut page = dictionary! {
            "Type" => "Page",
            "Parent" => tree,
            "Contents" => content,
            "MediaBox" => vec![0.into(), 0.into(), 400.into(), 700.into()],
            "Annots" => links,
        };
        if !inherits {
            page.set("Resources", resources);
        }
        let page = document.add_object(page);
        document.set_object(
            tree,
            dictionary! {
                "Type" => "Pages",
                "Count" => 1,
                "Kids" => vec![page.into()],
                "Resources" => resources,
            },
        );
        let catalog = document.add_object(dictionary! { "Type" => "Catalog", "Pages" => tree });
        document.trailer.set("Root", catalog);
        let mut bytes = Vec::new();
        document.save_to(&mut bytes).expect("a capture");
        bytes
    }

    fn bind(count: usize) -> Document {
        let captures: Vec<_> = (1..=count).map(|number| capture(number, false)).collect();
        let bytes = bind_pages(&captures, &PAPER).expect("a book");
        Document::load_mem(&bytes).expect("a pdf")
    }

    fn drawn(document: &Document, page: ObjectId) -> String {
        String::from_utf8(document.get_page_content(page)).expect("text")
    }

    #[test]
    fn captures_become_sheets_in_order() {
        let captures: Vec<_> = (1..=12).map(|number| capture(number, false)).collect();
        let bytes = bind_pages(&captures, &PAPER).expect("a book");
        let text = read_pdf(&bytes).expect("text");
        for number in 1..=12 {
            let page = format!("--- Page {number} ---\nBody {number}");
            assert!(text.contains(&page), "{text}");
        }
        let document = Document::load_mem(&bytes).expect("a pdf");
        for page in document.page_iter() {
            let page = document.get_dictionary(page).expect("a page");
            assert_eq!(
                corners(page, b"MediaBox").expect("a size"),
                [0.0, 0.0, 300.0, 500.0]
            );
        }
    }

    #[test]
    fn a_capture_is_scaled_between_the_margins_and_fenced_in() {
        let document = bind(1);
        let content = drawn(&document, document.get_pages()[&1]);
        // The top edge of the capture, 700 high at half size, lands on the top margin at 440.
        assert!(
            content.starts_with("q 0.5 0 0 0.5 50 90 cm 0 0 400 700 re W n\n"),
            "{content}"
        );
        assert!(
            content.trim_end().ends_with("\nQ /DraggyNumber Do"),
            "{content}"
        );
    }

    #[test]
    fn links_move_with_the_page() {
        let document = bind(2);
        for page in document.page_iter() {
            let links = document.get_page_annotations(page).expect("links");
            assert_eq!(links.len(), 1);
            assert_eq!(
                corners(links[0], b"Rect").expect("an area"),
                [55.0, 390.0, 105.0, 400.0]
            );
            assert!(links[0].get(b"Dest").is_ok_and(Object::is_null));
        }
    }

    #[test]
    fn every_sheet_draws_its_own_number_in_the_middle() {
        let captures: Vec<_> = (1..=10).map(|number| capture(number, false)).collect();
        let bytes = bind_pages(&captures, &PAPER).expect("a book");
        let raw = String::from_utf8_lossy(&bytes);
        for number in 1..=10 {
            assert_eq!(raw.matches(&format!("({number} / 10) Tj")).count(), 1);
        }
        // "1 / 10" is 15.01 points wide, so it starts 7.51 left of the middle.
        assert!(raw.contains("142.49 20 Td (1 / 10) Tj"));
    }

    /// Pages as WebKitGTK prints them: one file, resources and a size on every page, one font for all.
    fn printed(count: usize) -> Vec<u8> {
        let mut document = Document::with_version("1.5");
        let tree = document.new_object_id();
        let font = document.add_object(dictionary! {
            "Type" => "Font",
            "Subtype" => "Type1",
            "BaseFont" => "Courier",
            "Encoding" => "WinAnsiEncoding",
        });
        let pages: Vec<Object> = (1..=count)
            .map(|number| {
                let text = format!("1 0 0 1 50 50 cm BT /Body 12 Tf (Body {number}) Tj ET");
                let content = Stream::new(Dictionary::new(), text.into_bytes());
                let content = document.add_object(content);
                let page = dictionary! {
                    "Type" => "Page",
                    "Parent" => tree,
                    "Contents" => content,
                    "MediaBox" => rectangle([0.0, 0.0, 300.0, 500.0]),
                    "Resources" => dictionary! { "Font" => dictionary! { "Body" => font } },
                };
                document.add_object(page).into()
            })
            .collect();
        document.set_object(
            tree,
            dictionary! { "Type" => "Pages", "Count" => count as i64, "Kids" => pages },
        );
        let catalog = document.add_object(dictionary! { "Type" => "Catalog", "Pages" => tree });
        document.trailer.set("Root", catalog);
        let mut bytes = Vec::new();
        document.save_to(&mut bytes).expect("a print");
        bytes
    }

    #[test]
    fn printed_pages_keep_their_text_and_get_the_same_numbers() {
        let bytes = number_pages(&printed(10)).expect("numbered");
        let text = read_pdf(&bytes).expect("text");
        for number in 1..=10 {
            let page = format!("--- Page {number} ---\n");
            let page = text.split(&page).nth(1).expect("the page");
            let page = page.split("--- Page").next().unwrap_or_default();
            assert!(page.contains(&format!("Body {number}\n")), "{text}");
            assert!(page.contains(&format!("{number} / 10")), "{text}");
        }
        // The same place as on a bound sheet of this width, whatever the page moved.
        assert!(String::from_utf8_lossy(&bytes).contains("142.49 20 Td (1 / 10) Tj"));
        let document = Document::load_mem(&bytes).expect("a pdf");
        for page in document.page_iter() {
            let content = drawn(&document, page);
            assert!(content.starts_with("q\n"), "{content}");
            assert!(
                content.trim_end().ends_with("\nQ /DraggyNumber Do"),
                "{content}"
            );
        }
    }

    #[test]
    fn what_cannot_be_numbered_is_refused() {
        assert!(number_pages(b"not a pdf").is_err());
        assert!(number_pages(&capture(1, true)).is_err());
    }

    #[test]
    fn nothing_of_the_captures_is_left_over() {
        let document = bind(3);
        let kinds = |kind: &[u8]| {
            let objects = document.objects.values();
            objects
                .filter(|object| object.type_name().is_ok_and(|name| name == kind))
                .count()
        };
        assert_eq!(
            (kinds(b"Catalog"), kinds(b"Pages"), kinds(b"Page")),
            (1, 1, 3)
        );
    }

    #[test]
    fn only_empty_sheets_at_the_end_are_left_out() {
        // What WebKit writes for a page with nothing on it, and what a page may add.
        let sheet = "0 700 m 400 700 l 400 0 l 0 0 l h f\n";
        let pattern = format!("/Pattern cs /P2 scn {sheet}");
        let empty = format!("q Q q /Cs1 cs 1 1 1 sc {sheet}-500 700 0 0 re f ");
        let line = "BT /Body 12 Tf (x) Tj ET ";
        let first = format!("{empty}{sheet}0 0 1 sc {sheet}/Pattern cs /P1 scn {sheet}{line}Q");
        let blue = format!("{sheet}0 0 1 sc {sheet}");
        for (added, count) in [
            (String::new(), 1),
            (sheet.to_owned(), 1),
            (blue.clone(), 1),
            (format!("{blue}{pattern}"), 1),
            (format!("{blue}{pattern}{pattern}"), 2),
            (pattern.clone(), 2),
            (format!("q 1 0 0 sc Q {sheet}"), 1),
            (format!("1 0 0 sc {sheet}"), 2),
            ("0 0 400 1 re f ".to_owned(), 2),
            ("0 0 1 1 re 399 699 1 1 re f ".to_owned(), 2),
            ("/Im1 Do ".to_owned(), 2),
            (line.to_owned(), 2),
        ] {
            let last = capture_of(format!("{empty}{added}Q"), false);
            let bytes = bind_pages(&[capture_of(first.clone(), false), last], &PAPER);
            let document = Document::load_mem(&bytes.expect("a book")).expect("a pdf");
            assert_eq!(document.page_iter().count(), count, "{added}");
        }
        let plain = capture_of(format!("{empty}{line}Q"), false);
        let last = capture_of(format!("{empty}{pattern}Q"), false);
        let bytes = bind_pages(&[plain, last], &PAPER).expect("a book");
        let document = Document::load_mem(&bytes).expect("a pdf");
        assert_eq!(
            document.page_iter().count(),
            2,
            "a picture as large as the sheet"
        );
        let blank = || capture_of(format!("{empty}Q"), false);
        for (captures, count) in [
            (vec![blank(), blank()], 1),
            (vec![blank(), capture_of(first, false), blank(), blank()], 2),
        ] {
            let bytes = bind_pages(&captures, &PAPER).expect("a book");
            let document = Document::load_mem(&bytes).expect("a pdf");
            assert_eq!(document.page_iter().count(), count);
        }
    }

    #[test]
    fn a_capture_that_cannot_be_placed_is_refused() {
        assert!(bind_pages(&[], &PAPER).is_err());
        assert!(bind_pages(&[capture(1, true)], &PAPER).is_err());
        assert!(bind_pages(&[capture(1, false), b"not a pdf".to_vec()], &PAPER).is_err());
    }
}
