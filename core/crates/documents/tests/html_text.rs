//! Whatever text an HTML document shows is in the Office file made from it.

use std::path::PathBuf;

use draggy_documents::html::is_html;
use draggy_documents::office_error::OfficeError;
use draggy_documents::office_files::{extract_text, write_generated_file};

/// Writes `content` as a file of this type and gives the path back, in a folder of its own.
fn written(name: &str, content: &str) -> Result<PathBuf, OfficeError> {
    static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let number = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let folder =
        std::env::temp_dir().join(format!("draggy-html-text-{}-{number}", std::process::id()));
    std::fs::create_dir_all(&folder).expect("makes a folder");
    let path = folder.join(name);
    write_generated_file(&path, content).map(|()| path)
}

/// The text read back from the file made of `content`.
fn read_back(name: &str, content: &str) -> String {
    let path = written(name, content).unwrap_or_else(|error| panic!("{content}: {error}"));
    let bytes = std::fs::read(&path).expect("reads");
    std::fs::remove_dir_all(path.parent().expect("a folder")).expect("cleans up");
    extract_text(name, &bytes).expect("extracts")
}

/// One part of the Word file made of `content`.
fn word_part(content: &str, part: &str) -> String {
    let path = written("a.docx", content).expect("writes");
    let file = std::fs::File::open(&path).expect("opens");
    let mut archive = zip::ZipArchive::new(file).expect("a package");
    let xml = std::io::read_to_string(archive.by_name(part).expect("the part")).expect("reads");
    std::fs::remove_dir_all(path.parent().expect("a folder")).expect("cleans up");
    xml
}

const REPORT: &str = "<h1>Report</h1><section>Sales rose 12 percent.</section>\
    <div>Total: <b>500</b><p>Paid.</p>Thank you.</div>\
    <dl><dt>Term</dt><dd>30 days</dd></dl>\
    <figure><img src=\"a.png\"><figcaption>Sales by month</figcaption></figure>\
    <details><summary>More</summary>Hidden at first</details>";

#[test]
fn a_word_file_keeps_text_that_has_no_paragraph() {
    assert_eq!(
        read_back("a.docx", REPORT),
        "Report\nSales rose 12 percent.\nTotal: 500\nPaid.\nThank you.\nTerm\n30 days\nSales by month\nMore\nHidden at first\n"
    );
    assert_eq!(
        read_back(
            "a.docx",
            "<!DOCTYPE html>\n<html><head><title>T</title><style>p{}</style></head>\n<body>\n  Just this\n  line.\n</body></html>"
        ),
        "Just this line.\n"
    );
    assert_eq!(
        read_back(
            "a.docx",
            "<div><b><div>Bold block</div></b> and <i>more</i></div>"
        ),
        "Bold block\nand more\n"
    );
}

#[test]
fn a_slide_keeps_text_that_has_no_paragraph() {
    let text = read_back("a.pptx", REPORT);
    for part in [
        "Report",
        "Sales rose 12 percent.",
        "Total: 500",
        "Paid.",
        "Thank you.",
        "Term",
        "30 days",
        "Sales by month",
        "More",
        "Hidden at first",
    ] {
        assert!(text.contains(part), "{part} in {text}");
    }
    let slide = "<section><h2>Plan</h2><div>Loose words</div><blockquote>A quote</blockquote><pre>let a = 1;\nlet b = 2;</pre></section>";
    let text = read_back("a.pptx", slide);
    for part in ["Plan", "Loose words", "A quote", "let a = 1;", "let b = 2;"] {
        assert!(text.contains(part), "{part} in {text}");
    }
}

#[test]
fn text_beside_marked_slides_becomes_slides() {
    let deck = "<body><h1>The deck</h1><section><h2>One</h2><p>a</p></section>\n<section><h2>Two</h2></section><footer>The end</footer></body>";
    let text = read_back("a.pptx", deck);
    let order: Vec<_> = [
        "Slide 1", "The deck", "Slide 2", "One", "Slide 3", "Two", "Slide 4", "The end",
    ]
    .iter()
    .map(|part| {
        text.find(part)
            .unwrap_or_else(|| panic!("{part} in {text}"))
    })
    .collect();
    assert!(order.is_sorted(), "{text}");
    // A wrapper with a class like "slides" is not one big slide.
    let deck = "<div class=\"slides\"><section><p>a</p></section><section><p>b</p></section></div>";
    assert!(read_back("a.pptx", deck).contains("--- Slide 2 ---"));
}

const LISTS: &str = "<ul><li>Kitchen<ol><li>Paint</li><li>Floor</li></ol></li><li><p>Bath</p><p>In spring</p></li></ul>\
    <ol start=\"4\"><li>Fourth</li></ol><ol><li>First</li></ol>";

#[test]
fn nested_lists_keep_their_items_and_levels() {
    assert_eq!(
        read_back("a.docx", LISTS),
        "Kitchen\nPaint\nFloor\nBath\nIn spring\nFourth\nFirst\n"
    );
    let xml = word_part(LISTS, "word/document.xml");
    let item = |text: &str| {
        let end = xml.find(text).expect("the item");
        let start = xml[..end]
            .rfind("<w:p ")
            .or_else(|| xml[..end].rfind("<w:p>"))
            .expect("a paragraph");
        let value = |tag: &str| {
            let at = xml[start..end].find(tag)? + start + tag.len();
            xml[at..].split('"').nth(1).map(str::to_owned)
        };
        (value("<w:ilvl"), value("<w:numId"))
    };
    let level = |text: &str| item(text).0;
    assert_eq!(level("Kitchen").as_deref(), Some("0"));
    assert_eq!(level("Paint").as_deref(), Some("1"));
    assert_eq!(level("Bath").as_deref(), Some("0"));
    assert_eq!(level("In spring"), None);
    // Every numbered list counts for itself.
    let lists = [item("Paint").1, item("Fourth").1, item("First").1];
    assert_eq!(item("Floor").1, lists[0]);
    assert!(lists[0] != lists[1] && lists[1] != lists[2] && lists[0] != lists[2]);
    let numbering = word_part(LISTS, "word/numbering.xml");
    assert!(numbering.contains("<w:startOverride w:val=\"4\""));

    let slide = read_back("a.pptx", LISTS);
    for line in [
        "• Kitchen",
        "    • Paint",
        "    • Floor",
        "• Bath",
        "In spring",
    ] {
        assert!(slide.contains(line), "{line} in {slide}");
    }
}

#[test]
fn blocks_in_quotes_and_cells_stay_apart() {
    assert_eq!(
        read_back(
            "a.docx",
            "<blockquote><p>First.</p><p>Second.</p></blockquote>"
        ),
        "First.\nSecond.\n"
    );
    let table = "<table><caption>Costs</caption><tr><td><p>One</p><p>Two</p></td><td>Main Street 1<br>Berlin</td>\
        <td><table><tr><td>Inner</td></tr></table></td></tr></table>";
    let text = read_back("a.docx", table);
    assert!(text.starts_with("Costs\nOne\nTwo\nMain Street 1"), "{text}");
    assert!(text.contains("Inner"), "{text}");
    let sheet = read_back("a.xlsx", table);
    assert!(
        sheet.contains("\"One\nTwo\",\"Main Street 1\nBerlin\",Inner"),
        "{sheet}"
    );
}

#[test]
fn a_less_than_sign_is_kept() {
    let text = "a < b, 3<4 and x <- y\n";
    assert_eq!(
        read_back("a.docx", &format!("<p>{}</p>", text.trim_end())),
        text
    );
}

#[test]
fn markdown_that_mentions_a_tag_stays_markdown() {
    let note = "# Notes\n\nUse Map<p> here, or `<div>`.\n\n<div>not this</div>";
    assert!(!is_html(Some(note)));
    let text = read_back("a.docx", note);
    assert!(
        text.contains("Notes\n") && text.contains("Use Map<p> here"),
        "{text}"
    );
    for html in [
        "<!-- by hand -->\n<p>x</p>",
        "<?xml version=\"1.0\"?><html></html>",
        "<body>x</body>",
        "<H2 class=\"a\">x</H2>",
        "```html\n<p>x</p>\n```",
    ] {
        assert!(is_html(Some(html)), "{html}");
    }
    for text in [
        "<b>x</b> y",
        "<p",
        "<paper>",
        "<p-a>",
        "`<p>`",
        "<!-- <p> -->",
        "",
        "<",
    ] {
        assert!(!is_html(Some(text)), "{text}");
    }
    // A model may put its HTML into a code fence.
    assert_eq!(
        read_back("a.docx", "```html\n<h1>Letter</h1><p>Dear all</p>\n```"),
        "Letter\nDear all\n"
    );
}

#[test]
fn a_sheet_without_a_table_is_refused() {
    assert!(matches!(
        written("a.xlsx", "<p>no tables here</p>"),
        Err(OfficeError::NoTable)
    ));
}

#[test]
fn any_table_name_gives_a_sheet() {
    let table = |name: &str| format!("<table id=\"{name}\"><tr><td>x</td></tr></table>");
    let names = [
        "Costs 2025/26",
        "Costs",
        "costs",
        "Sheet1",
        "",
        "''",
        "[a]:*?\\",
        "History",
    ];
    let long = "x".repeat(40);
    let html: String = names.iter().map(|name| table(name)).collect();
    let text = read_back("a.xlsx", &format!("{html}{}{}", table(&long), table(&long)));
    let sheets: Vec<&str> = text
        .lines()
        .filter_map(|line| line.strip_prefix("--- Sheet: ")?.strip_suffix(" ---"))
        .collect();
    let cut = format!("{} (2)", "x".repeat(27));
    assert_eq!(
        sheets,
        [
            "Costs 2025 26",
            "Costs",
            "costs (2)",
            "Sheet1",
            "Sheet2",
            "Sheet3",
            "a",
            "Sheet4",
            &"x".repeat(31),
            &cut
        ]
    );
}

#[test]
fn spans_that_run_into_each_other_do_not_stop_the_file() {
    let html = "<table><tr><td>a</td><td rowspan=\"3\">b</td></tr><tr><td colspan=\"99999999\">c</td></tr>\
        <tr><td rowspan=\"99999999\" colspan=\"2\">d</td></tr></table>";
    let text = read_back("a.xlsx", html);
    for cell in ["a", "b", "c", "d"] {
        assert!(text.contains(cell), "{cell} in {text}");
    }
}

#[test]
fn long_numbers_in_a_table_keep_their_digits() {
    let html = "<table><tr><td>1234567890123456789</td><td>-1234567890123456789</td><td>42</td></tr></table>";
    assert!(read_back("a.xlsx", html).ends_with("\n1234567890123456789,-1234567890123456789,42"));
}

/// The converters call themselves once per level, on threads with 2 MiB of stack.
#[test]
fn deep_nesting_does_not_overflow_the_stack() {
    let work = || {
        for (open, close) in [
            ("<div>", "</div>"),
            ("<ul><li>", "</li></ul>"),
            ("<blockquote>x", "</blockquote>"),
            ("<table><tr><td>", "</td></tr></table>"),
            ("<b>", "</b>"),
        ] {
            let html = format!("<div>{}deep{}</div>", open.repeat(60), close.repeat(60));
            assert!(read_back("a.docx", &html).contains("deep"), "{open}");
            assert!(read_back("a.pptx", &html).contains("deep"), "{open}");
        }
    };
    let thread = std::thread::Builder::new()
        .stack_size(2 * 1024 * 1024)
        .spawn(work);
    thread.expect("starts").join().expect("ends well");
}
