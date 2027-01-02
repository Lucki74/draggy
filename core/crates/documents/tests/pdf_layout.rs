//! Where text stands on a PDF page decides what is one word, one line and one table row.

use std::fmt::Write as _;

use draggy_documents::office_error::OfficeError;
use draggy_documents::office_pdf::read_pdf;
use lopdf::{Dictionary, Document, Object, Stream, dictionary};

/// A one-page document. Its page can use the Helvetica /F1 and what `add` puts into its resources.
fn page(
    content: &str,
    add: impl FnOnce(&mut Document, &mut Dictionary),
) -> Result<String, OfficeError> {
    let mut document = Document::with_version("1.5");
    let mut resources = dictionary! { "Font" => dictionary! { "F1" => helvetica() } };
    add(&mut document, &mut resources);
    let content = document.add_object(Stream::new(dictionary! {}, content.into()));
    let pages = document.new_object_id();
    let page = document.add_object(dictionary! {
        "Type" => "Page", "Parent" => pages, "Contents" => content, "Resources" => resources,
    });
    let kids: Vec<Object> = vec![page.into()];
    document.objects.insert(
        pages,
        dictionary! { "Type" => "Pages", "Kids" => kids, "Count" => 1 }.into(),
    );
    let catalog = document.add_object(dictionary! { "Type" => "Catalog", "Pages" => pages });
    document.trailer.set("Root", catalog);
    let mut bytes = Vec::new();
    document.save_to(&mut bytes).expect("saves");
    read_pdf(&bytes)
}

fn helvetica() -> Dictionary {
    dictionary! {
        "Type" => "Font", "Subtype" => "Type1", "BaseFont" => "Helvetica", "Encoding" => "WinAnsiEncoding",
    }
}

/// The text of a page that shows `content`.
fn text(content: &str) -> String {
    let text = page(content, |_, _| {}).expect("reads");
    text.strip_prefix("--- Page 1 ---\n")
        .expect("a page")
        .to_owned()
}

/// The text of a page whose font /F1 has the letters of `alphabet` as codes 1, 2 and so on, each half an em wide.
fn text_in(alphabet: &str, content: &str) -> String {
    let mut table = String::from("/CMapType 2 def\n1 beginbfchar\n");
    for (code, letter) in (1..).zip(alphabet.chars()) {
        writeln!(table, "<{code:04X}> <{:04X}>", u32::from(letter)).expect("writes");
    }
    let table = format!(
        "/CIDInit /ProcSet findresource begin\n12 dict begin\nbegincmap\n{table}endbfchar\nendcmap\nCMapName currentdict /CMap defineresource pop\nend\nend\n"
    );
    let text = page(content, |document, resources| {
        let table = document.add_object(Stream::new(dictionary! {}, table.into()));
        let glyphs = dictionary! {
            "Type" => "Font", "Subtype" => "CIDFontType2", "BaseFont" => "Some", "DW" => 500,
        };
        let font = dictionary! {
            "Type" => "Font", "Subtype" => "Type0", "BaseFont" => "Some", "Encoding" => "Identity-H",
            "DescendantFonts" => vec![glyphs.into()], "ToUnicode" => table,
        };
        resources.set("Font", dictionary! { "F1" => font });
    });
    let text = text.expect("reads");
    text.strip_prefix("--- Page 1 ---\n")
        .expect("a page")
        .to_owned()
}

/// A form with this content and a dictionary of its own.
fn form(document: &mut Document, extra: Dictionary, content: &str) -> Object {
    let mut form = dictionary! { "Type" => "XObject", "Subtype" => "Form" };
    form.extend(&extra);
    document
        .add_object(Stream::new(form, content.into()))
        .into()
}

#[test]
fn the_cells_of_a_table_row_stay_apart() {
    let moved = "BT /F1 12 Tf 50 700 Td (Revenue 2023) Tj 200 0 Td (1200) Tj 80 0 Td (3400) Tj \
                 -280 -20 Td (Costs) Tj 200 0 Td (800) Tj 80 0 Td (950) Tj ET";
    let expected = "Revenue 2023\t1200\t3400\nCosts\t800\t950";
    assert_eq!(text(moved), expected);

    // Every cell in a text object of its own, as spreadsheets are printed.
    let cells = "BT /F1 12 Tf 1 0 0 1 50 700 Tm (Revenue 2023) Tj ET BT 1 0 0 1 250 700 Tm (1200) Tj ET \
                 BT 1 0 0 1 330 700 Tm (3400) Tj ET BT 1 0 0 1 50 680 Tm (Costs) Tj ET \
                 q 1 0 0 1 250 680 cm BT (800) Tj ET Q q 1 0 0 1 330 680 cm BT (950) Tj ET Q";
    assert_eq!(text(cells), expected);

    // A kern in one array is a move as well.
    let kerned = "BT /F1 10 Tf [(Costs) -9000 (800) -3000 (950)] TJ ET";
    assert_eq!(text(kerned), "Costs\t800\t950");
}

#[test]
fn digits_in_narrow_columns_are_not_one_number() {
    assert_eq!(
        text("BT /F1 10 Tf (1) Tj 11 0 Td (2) Tj 11 0 Td (3) Tj 11 0 Td (4) Tj 11 0 Td (5) Tj ET"),
        "1 2 3 4 5"
    );
}

#[test]
fn kerned_letters_stay_one_word() {
    assert_eq!(
        text("BT /F1 12 Tf [(T) 120 (o) -30 (da) 15 (y) -278 (A) 74 (V)] TJ ET"),
        "Today AV"
    );
    // Letter by letter, each put where the one before it ends, a little off.
    assert_eq!(
        text("BT /F1 10 Tf (W) Tj 9.1 0 Td (a) Tj 5.9 0 Td (t) Tj 2.7 0 Td (er) Tj ET"),
        "Water"
    );
    // The first letter of a chapter, set large.
    assert_eq!(
        text("BT /F1 40 Tf (O) Tj /F1 10 Tf 34 0 Td (nce) Tj ET"),
        "Once"
    );
    // Two fonts in one word, each in a text object of its own.
    assert_eq!(
        text("BT /F1 10 Tf (every) Tj ET BT 1 0 0 1 24.5 0 Tm (thing) Tj ET"),
        "everything"
    );
}

#[test]
fn a_heading_in_wide_letters_reads_as_words() {
    let expected = "ANNUAL REPORT 2026";
    assert_eq!(
        text("BT /F1 10 Tf 4 Tc (ANNUAL REPORT 2026) Tj ET"),
        expected
    );

    let kerned: Vec<String> = expected
        .chars()
        .map(|letter| format!("({letter})"))
        .collect();
    assert_eq!(
        text(&format!("BT /F1 10 Tf [{}] TJ ET", kerned.join(" -300 "))),
        expected
    );

    // Without spaces in the file, only the wider gap tells the words apart.
    let words = "[(A) -300 (N) -310 (N) -300 (U) -290 (A) -300 (L) -900 (R) -300 (E) -300 (P) -280 (O) -300 (R) -300 (T)]";
    assert_eq!(
        text(&format!("BT /F1 10 Tf {words} TJ ET")),
        "ANNUAL REPORT"
    );
}

#[test]
fn justified_text_keeps_its_words() {
    assert_eq!(
        text("BT /F1 10 Tf 6 Tw (a wide line) Tj 0 -12 Td -1 Tw (a tight one) Tj ET"),
        "a wide line\na tight one"
    );
    assert_eq!(
        text(
            "BT /F1 10 Tf [(a) -720 (wide) -720 (line)] TJ 0 -12 Td [(a) -200 (tight) -200 (one)] TJ ET"
        ),
        "a wide line\na tight one"
    );
    // Every word is placed for itself.
    assert_eq!(
        text("BT /F1 10 Tf (every) Tj 32 0 Td (word) Tj 27.5 0 Td (here) Tj ET"),
        "every word here"
    );
}

#[test]
fn a_font_with_its_own_widths_is_measured_by_them() {
    let content = "BT /F2 10 Tf (AB) Tj 10 0 Td (AB) Tj 13 0 Td (AB) Tj 0 -12 Td /F3 1 Tf (AB) Tj 10 0 Td (AB) Tj 13 0 Td (AB) Tj ET";
    let read = page(content, |document, resources| {
        let widths = document.add_object(vec![Object::from(400), 600.into()]);
        let own = dictionary! {
            "Type" => "Font", "Subtype" => "TrueType", "BaseFont" => "Some", "Encoding" => "WinAnsiEncoding",
            "FirstChar" => 65, "Widths" => widths,
        };
        // The glyphs of this font are drawn ten times as large, for a font size of 1.
        let drawn = dictionary! {
            "Type" => "Font", "Subtype" => "Type3", "FirstChar" => 65, "Widths" => widths,
            "FontMatrix" => vec![Object::Real(0.01), 0.into(), 0.into(), Object::Real(0.01), 0.into(), 0.into()],
            "Encoding" => dictionary! { "Differences" => vec![65.into(), Object::Name(b"A".to_vec()), Object::Name(b"B".to_vec())] },
        };
        resources.set("Font", dictionary! { "F2" => own, "F3" => drawn });
    });
    assert_eq!(read.expect("reads"), "--- Page 1 ---\nABAB AB\nABAB AB");
}

#[test]
fn text_that_runs_up_the_page_is_read_in_lines() {
    assert_eq!(
        text(
            "BT /F1 10 Tf 0 1 -1 0 100 50 Tm (Costs) Tj 100 0 Td (800) Tj -100 -14 Td (per) Tj 18 0 Td (month) Tj ET"
        ),
        "Costs\t800\nper month"
    );
    // A side note beside the line, both on one height.
    assert_eq!(
        text("BT /F1 10 Tf 1 0 0 1 50 50 Tm (Total) Tj 0 1 -1 0 80 50 Tm (draft) Tj ET"),
        "Total\ndraft"
    );
}

#[test]
fn text_from_right_to_left_keeps_words_whole_and_apart() {
    // שלום עולם 2026, codes 1 to 9, with the digits as 8, 9, 8 and A. Each letter is 5 wide.
    let alphabet = "שלוםע 026";
    // Word by word, each to the left of the one before.
    let words = "BT /F1 10 Tf 1 0 0 1 200 700 Tm <0001000200030004> Tj 1 0 0 1 177 700 Tm <0005000300020004> Tj \
                 1 0 0 1 154 700 Tm <0008000700080009> Tj 1 0 0 1 131 700 Tm <0001000200030004> Tj ET";
    assert_eq!(text_in(alphabet, words), "שלום עולם 2026 שלום");
    // Letter by letter.
    let letters = "BT /F1 10 Tf 1 0 0 1 200 700 Tm <0001> Tj -5 0 Td <0002> Tj -5 0 Td <0003> Tj -5 0 Td <0004> Tj \
                   -8 0 Td <0005> Tj -5 0 Td <0003> Tj -5 0 Td <0002> Tj -5 0 Td <0004> Tj ET";
    assert_eq!(text_in(alphabet, letters), "שלום עולם");
}

#[test]
fn text_from_top_to_bottom_is_read_in_columns() {
    let content = "BT /F1 10 Tf 1 0 0 1 200 700 Tm <00010002> Tj 0 -20 Td <0003> Tj 1 0 0 1 180 700 Tm <0004> Tj ET";
    let read = page(content, |document, resources| {
        let map = "/CIDInit /ProcSet findresource begin\n12 dict begin\nbegincmap\n/CMapType 2 def\n1 beginbfrange\n\
                   <0001> <0004> <4E00>\nendbfrange\nendcmap\nCMapName currentdict /CMap defineresource pop\nend\nend\n";
        let map = document.add_object(Stream::new(dictionary! {}, map.into()));
        let font = dictionary! {
            "Type" => "Font", "Subtype" => "Type0", "BaseFont" => "Some", "Encoding" => "Identity-V", "ToUnicode" => map,
        };
        resources.set("Font", dictionary! { "F1" => font });
    });
    assert_eq!(
        read.expect("reads"),
        "--- Page 1 ---\n\u{4E00}\u{4E01}\u{4E02}\n\u{4E03}"
    );
}

#[test]
fn a_cell_drawn_back_on_the_line_does_not_join_the_one_before() {
    assert_eq!(
        text("BT /F1 10 Tf 1 0 0 1 300 700 Tm (1200) Tj 1 0 0 1 50 700 Tm (Costs) Tj ET"),
        "1200\nCosts"
    );
}

#[test]
fn text_inside_forms_is_read() {
    let read = page(
        "BT /F1 12 Tf 50 700 Td (Before) Tj ET q 1 0 0 1 0 -100 cm /Letter Do Q BT 50 500 Td (After) Tj ET",
        |document, resources| {
            let own = dictionary! { "Font" => dictionary! { "F9" => helvetica() } };
            let inner = form(
                document,
                dictionary! { "Resources" => own },
                "BT /F9 12 Tf 200 700 Td (800) Tj ET",
            );
            let own = dictionary! {
                "Font" => dictionary! { "F1" => helvetica() }, "XObject" => dictionary! { "Inner" => inner },
            };
            let moved = vec![1.into(), 0.into(), 0.into(), 1.into(), 10.into(), 0.into()];
            let letter = form(
                document,
                dictionary! { "Resources" => own, "Matrix" => moved },
                "BT /F1 12 Tf 50 700 Td (Costs) Tj ET /Inner Do BT 50 680 Td (Dear customer) Tj ET",
            );
            resources.set("XObject", dictionary! { "Letter" => letter });
        },
    );
    assert_eq!(
        read.expect("reads"),
        "--- Page 1 ---\nBefore\nCosts\t800\nDear customer\nAfter"
    );
}

#[test]
fn a_form_without_resources_uses_those_of_the_page() {
    let read = page("/Letter Do", |document, resources| {
        let letter = form(
            document,
            dictionary! {},
            "BT /F1 12 Tf (Dear customer) Tj ET",
        );
        resources.set("XObject", dictionary! { "Letter" => letter });
    });
    assert_eq!(read.expect("reads"), "--- Page 1 ---\nDear customer");
}

#[test]
fn a_form_that_draws_itself_is_read_once() {
    let read = page("/Loop Do", |document, resources| {
        let loops = form(
            document,
            dictionary! {},
            "BT /F1 12 Tf (Once) Tj ET /Loop Do /Loop Do",
        );
        resources.set("XObject", dictionary! { "Loop" => loops });
    });
    assert_eq!(read.expect("reads"), "--- Page 1 ---\nOnce");
}

#[test]
fn forms_that_double_at_every_level_end_soon() {
    let start = std::time::Instant::now();
    let read = page(
        "BT /F1 12 Tf (Start) Tj ET /X0 Do",
        |document, resources| {
            let mut forms = Dictionary::new();
            for level in 0..40 {
                let next = format!("/X{} Do ", level + 1).repeat(64);
                forms.set(format!("X{level}"), form(document, dictionary! {}, &next));
            }
            resources.set("XObject", forms);
        },
    );
    assert_eq!(read.expect("reads"), "--- Page 1 ---\nStart");
    assert!(start.elapsed().as_secs() < 20);
}

#[test]
fn a_pdf_is_called_a_scan_only_when_it_shows_no_text() {
    let read = page("0 0 100 100 re f", |_, _| {});
    assert!(matches!(read, Err(OfficeError::PdfNoText)));
    // The font is missing, but there is text.
    let read = page("BT /F7 12 Tf (Dear customer) Tj ET", |_, _| {});
    assert!(matches!(read, Err(OfficeError::PdfUnknownLetters)));
    let read = page("/Broken Do", |document, resources| {
        let broken = form(
            document,
            dictionary! { "Filter" => "FlateDecode" },
            "These bytes were never deflated.",
        );
        resources.set("XObject", dictionary! { "Broken" => broken });
    });
    assert!(matches!(read, Err(OfficeError::PdfNotRead)));
}

#[test]
fn fonts_the_pages_share_are_found_on_the_page_tree() {
    let mut document = Document::with_version("1.5");
    let content = document.add_object(Stream::new(
        dictionary! {},
        b"BT /F1 12 Tf (Shared) Tj ET".to_vec(),
    ));
    let pages = document.new_object_id();
    let page = document
        .add_object(dictionary! { "Type" => "Page", "Parent" => pages, "Contents" => content });
    let kids: Vec<Object> = vec![page.into()];
    let shared = dictionary! { "Font" => dictionary! { "F1" => helvetica() } };
    document.objects.insert(
        pages,
        dictionary! { "Type" => "Pages", "Kids" => kids, "Count" => 1, "Resources" => shared }
            .into(),
    );
    let catalog = document.add_object(dictionary! { "Type" => "Catalog", "Pages" => pages });
    document.trailer.set("Root", catalog);
    let mut bytes = Vec::new();
    document.save_to(&mut bytes).expect("saves");
    assert_eq!(read_pdf(&bytes).expect("reads"), "--- Page 1 ---\nShared");
}
