use super::*;
use crate::office_read::{read_docx, read_pptx, read_xlsx};
use crate::office_zip::Package;

fn part(bytes: &[u8], name: &str) -> String {
    let mut package = Package::open(bytes).expect("opens");
    package.text(name).expect("reads").expect("has the part")
}

#[test]
fn a_part_that_inflates_past_the_cap_is_refused_not_read() {
    let (bytes, _) = docx_from_html(&format!("<p>{}</p>", "a".repeat(2_000_000))).expect("writes");
    assert!(matches!(read_docx(&bytes), Err(OfficeError::Corrupt(_))));
}

#[test]
fn thousands_of_nested_elements_convert_without_overflowing_the_stack() {
    let html = format!(
        "{}<p>deep</p>{}",
        "<div>".repeat(5_000),
        "</div>".repeat(5_000)
    );
    let (bytes, _) = docx_from_html(&html).expect("writes");
    assert!(read_docx(&bytes).is_ok());
    let spans = format!("{}deep", "<span>".repeat(5_000));
    assert!(docx_from_html(&spans).is_ok());
}

#[test]
fn heading_and_run_colours_reach_the_document() {
    let (bytes, _) = docx_from_html(
            r#"<h1 style="color: #FF0000;">Styled Document</h1><p>A <strong style="color: #008000;">green bold</strong> line.</p><table><tr><th>H</th></tr><tr><td>V</td></tr></table>"#,
        )
        .expect("writes");
    let xml = part(&bytes, "word/document.xml");
    assert!(xml.contains(r#"w:color w:val="FF0000""#));
    assert!(xml.contains(r#"w:color w:val="008000""#));
    assert!(xml.contains("w:tbl"));
    let text = read_docx(&bytes).expect("reads back");
    assert!(text.contains("green bold"));
    assert!(text.contains('V'));
}

#[test]
fn a_heading_keeps_its_size_and_a_size_the_html_asks_for_is_kept() {
    let (plain, _) = docx_from_html("<h1>Big</h1><p>Small</p>").expect("writes");
    assert!(!part(&plain, "word/document.xml").contains(r#"w:sz w:val="22""#));
    let (sized, _) = docx_from_html(r#"<p style="font-size: 18pt">Large</p>"#).expect("writes");
    assert!(part(&sized, "word/document.xml").contains(r#"w:sz w:val="36""#));
}

#[test]
fn the_default_typeface_is_aptos() {
    let (bytes, _) = docx_from_html("<p>Plain</p>").expect("writes");
    assert!(part(&bytes, "word/styles.xml").contains("Aptos"));
}

#[test]
fn preformatted_lines_stay_separate_paragraphs() {
    let (bytes, blocks) = docx_from_html("<pre>first\nsecond\nthird</pre>").expect("writes");
    assert_eq!(blocks, 3);
    let text = read_docx(&bytes).expect("reads back");
    assert!(text.find("first") < text.find("second"));
}

#[test]
fn a_wrapping_div_keeps_its_headings_lists_and_tables() {
    let (bytes, _) = docx_from_html(
            "<div class=\"page\"><h1>Report</h1><p>Opening.</p><ul><li>One</li></ul><table><tr><td>Cell</td></tr></table></div>",
        )
        .expect("writes");
    let xml = part(&bytes, "word/document.xml");
    assert!(xml.contains(r#"w:pStyle w:val="Heading1""#));
    assert!(xml.contains("w:tbl"));
    assert!(xml.contains("w:numPr") || xml.contains("w:numId"));
}

#[test]
fn a_workbook_from_a_table_reads_back_its_cells() {
    let (bytes, sheets) = xlsx_from_html(
            r#"<table><tr><th style="width: 150px; background-color: #4f46e5;">Name</th><th>Score</th></tr><tr><td>Ada Lovelace</td><td>98.5</td></tr></table>"#,
        )
        .expect("writes");
    assert_eq!(sheets, 1);
    let text = read_xlsx(&bytes).expect("reads back");
    assert!(text.contains("Ada Lovelace,98.5"));
}

#[test]
fn a_deck_from_sections_reads_back_its_titles_and_bullets() {
    let (bytes, slides) = pptx_from_html(
            r#"<section style="background-color: #f0f0f0;"><h2 style="color: #000080;">Introduction Slide</h2><p>Key takeaway</p><ul><li>First bullet point</li></ul></section><section><h2>Data Slide</h2><p>Summary</p></section>"#,
        )
        .expect("writes");
    assert_eq!(slides, 2);
    let text = read_pptx(&bytes).expect("reads back");
    assert!(text.contains("Introduction Slide"));
    assert!(text.contains("• First bullet point"));
    assert!(text.contains("Data Slide"));
}

#[test]
fn a_document_without_tables_is_refused_as_a_workbook() {
    let written = xlsx_from_html("<p>no tables here</p>");
    assert!(matches!(written, Err(OfficeError::NoTable)));
}

#[test]
fn spans_are_read_as_numbers_and_default_to_one() {
    assert_eq!(span(None), 1);
    assert_eq!(span(Some(&"3".to_owned())), 3);
    assert_eq!(span(Some(&"0".to_owned())), 1);
    assert_eq!(span(Some(&"x".to_owned())), 1);
}

#[test]
fn borders_read_their_colour_and_width() {
    assert_eq!(
        parse_border(Some("3px solid #FF0000")),
        Some(("FF0000".to_owned(), 24))
    );
    assert_eq!(
        parse_border(Some("solid")),
        Some((DEFAULT_BORDER.to_owned(), 4))
    );
    assert_eq!(parse_border(Some("  ")), None);
}
