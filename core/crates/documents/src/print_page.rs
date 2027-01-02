//! The complete page that the PDF export prints, from Markdown or HTML.

use std::sync::LazyLock;

use regex::Captures;

use crate::html::html_document;
use crate::js::{Pattern, captures, ci, compile, is_match, replace_all};
use crate::markdown_html::{escape_html, markdown_to_html};

/// The stylesheet a document is laid out with.
pub const PRINT_STYLES: &str = include_str!("templates/print_styles.css");

/// Goes before all of a document, so no markup in it can hide the policy. Browsers look hosts up in advance despite
/// a policy, and once that is turned off a later tag cannot turn it on again.
const OFFLINE: &str = r##"<meta http-equiv="Content-Security-Policy" content="default-src 'none'; style-src 'unsafe-inline'; img-src data:; font-src data:;" />
<meta http-equiv="x-dns-prefetch-control" content="off" />"##;

static WHOLE_PAGE: Pattern = LazyLock::new(|| compile(r"(?i)<!doctype\b|<html\b"));
/// A doctype after nothing but space, comments and an XML header.
static DOCTYPE: Pattern =
    LazyLock::new(|| compile(r"(?is)\A(?:\s|<!--.*?-->|<\?[^>]*>)*(<!doctype\b[^>]*>)"));
/// The elements that can open a connection, up to the end of their name as an HTML parser reads it.
static REACHES_OUT: Pattern =
    LazyLock::new(|| compile(r"(?i-u)<(link|meta|iframe|frame|object|embed)([\t\n\x0C\r />])"));
static SCRIPT_TAG_NAME: Pattern =
    LazyLock::new(|| compile(&format!("<(/?{})(?-u:\\b)", ci("script"))));

/// Whether the text at `at` starts with `word`, ignoring ASCII case.
fn ascii_word_at(bytes: &[u8], at: usize, word: &str) -> bool {
    bytes
        .get(at..at + word.len())
        .is_some_and(|found| found.eq_ignore_ascii_case(word.as_bytes()))
}

/// Whether a byte continues a word, which is what a `\b` after a tag name must not see.
fn continues_word(byte: Option<&u8>) -> bool {
    byte.is_some_and(|b| b.is_ascii_alphanumeric() || *b == b'_')
}

/// The first `<script` at or after `from` whose name ends at a word boundary.
fn find_script_open(bytes: &[u8], from: usize) -> Option<usize> {
    (from..bytes.len()).find(|&i| {
        bytes[i] == b'<'
            && ascii_word_at(bytes, i + 1, "script")
            && !continues_word(bytes.get(i + 7))
    })
}

/// The first `</script` at or after `from` whose name ends at a word boundary.
fn find_script_close(bytes: &[u8], from: usize) -> Option<usize> {
    (from..bytes.len()).find(|&i| {
        bytes[i] == b'<'
            && bytes.get(i + 1) == Some(&b'/')
            && ascii_word_at(bytes, i + 2, "script")
            && !continues_word(bytes.get(i + 8))
    })
}

/// The end, exclusive, of the script element that opens at `start`, if one closes. The closing tag is the first
/// `</script` after the open tag, and it ends at the next `>`, whatever junk comes between.
fn script_element_end(bytes: &[u8], start: usize) -> Option<usize> {
    let close = find_script_close(bytes, start + 7)?;
    let gt = bytes.get(close + 8..)?.iter().position(|&b| b == b'>')?;
    Some(close + 8 + gt + 1)
}

/// One pass over the text: each script element becomes a space, which keeps the text either side apart.
fn remove_script_elements(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = String::with_capacity(text.len());
    let mut copied = 0;
    let mut search = 0;
    while let Some(start) = find_script_open(bytes, search) {
        match script_element_end(bytes, start) {
            Some(end) => {
                out.push_str(&text[copied..start]);
                out.push(' ');
                copied = end;
                search = end;
            }
            // Nothing after this one closes either.
            None => break,
        }
    }
    out.push_str(&text[copied..]);
    out
}

/// Takes every script element out of `html`, repeating until nothing changes, then escapes any `<script` left
/// over so a browser cannot run to the end of the page on it.
fn strip_scripts(html: &str) -> String {
    let mut current = html.to_owned();
    loop {
        let next = remove_script_elements(&current);
        if next == current {
            break;
        }
        current = next;
    }
    replace_all(&SCRIPT_TAG_NAME, &current, |caps| {
        format!("&lt;{}", &caps[1])
    })
}

/// Disarms the elements that can open a connection despite the policy: links, frames, a redirect in a meta tag, and
/// PDFs in WebKit's own viewer. Of two attributes with one name the first counts, so the document's own is ignored.
fn disarm(html: &str) -> String {
    replace_all(&REACHES_OUT, html, |tag: &Captures<'_>| {
        let first = match tag[1].to_ascii_lowercase().as_str() {
            "link" => "rel=none",
            "meta" => "http-equiv=none",
            "iframe" => "srcdoc=&nbsp;",
            "object" => "data type=none",
            "embed" => "src type=none",
            _ => "src=about:blank",
        };
        format!("<{} {first} {}", &tag[1], &tag[2])
    })
}

/// The page to print. HTML is framed with the policy and the print styles, Markdown is converted first. The policy,
/// `disarm` and the print window's refusal to leave the page keep it off the network together; none of them does alone.
pub fn build_document(content: Option<&str>, title: Option<&str>) -> String {
    let safe_title = escape_html(Some(title.filter(|t| !t.is_empty()).unwrap_or("Document")));
    let Some(html) = content.and_then(html_document) else {
        return page(&safe_title, &markdown_to_html(content));
    };
    let raw = disarm(&strip_scripts(html));
    if !is_match(&WHOLE_PAGE, &raw) {
        return page(&safe_title, &raw);
    }
    // Old pages rely on the layout an old or missing doctype asks for, so theirs goes first, if any.
    // The parser skips the second copy and merges the document's html, head and body into this page.
    let doctype = captures(&DOCTYPE, &raw)
        .and_then(|found| found.get(1))
        .map_or("", |tag| tag.as_str());
    format!("{doctype}\n{OFFLINE}\n<style>{PRINT_STYLES}</style>\n{raw}")
}

fn page(safe_title: &str, body: &str) -> String {
    format!(
        "<!doctype html>\n<html>\n<head>\n<meta charset=\"utf-8\" />\n{OFFLINE}\n<title>{safe_title}</title>\n\
         <style>{PRINT_STYLES}</style>\n</head>\n<body>\n{body}\n</body>\n</html>"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_printable_document_is_a_complete_page_that_carries_the_content() {
        let html = build_document(Some("# Title\n\nBody text."), Some("report"));
        assert!(html.starts_with("<!doctype html>"));
        assert!(html.contains("</html>"));
        assert!(html.contains("<h1>Title</h1>"));
        assert!(html.contains("<p>Body text.</p>"));
        assert!(html.contains("<title>report</title>"));
        assert!(html.contains("default-src 'none'"));
        assert!(html.contains("@page"));
        assert!(html.contains("A4"));
    }

    #[test]
    fn escapes_a_title_that_contains_markup() {
        assert!(
            build_document(Some("x"), Some("<script>")).contains("<title>&lt;script&gt;</title>")
        );
    }

    #[test]
    fn frames_an_html_fragment_inside_the_body() {
        let fragment = r#"<h1 style="color: blue;">Direct HTML</h1><p>Styled text</p>"#;
        let doc = build_document(Some(fragment), Some("styled"));
        assert!(doc.contains(r#"<h1 style="color: blue;">Direct HTML</h1>"#));
        assert!(doc.contains("<p>Styled text</p>"));
        assert!(doc.contains("default-src 'none'"));
    }

    #[test]
    fn strips_script_tags_from_html_content() {
        let doc = build_document(
            Some(r#"<h1>Hello</h1><script>alert("hack")</script>"#),
            Some("safe"),
        );
        assert!(doc.contains("<h1>Hello</h1>"));
        assert!(!doc.contains("alert"));
        assert!(!doc.contains("<script>"));
    }

    #[test]
    fn removing_one_script_does_not_join_the_text_around_it_into_another() {
        let joined = [
            "<scr<script></script>ipt>alert(1)</script>",
            "<scr<script></script><script></script>ipt>alert(1)</script>",
            "<<script></script>script>alert(1)</script>",
            "<scr<script>x</script>ipt>alert(1)</scr<script>x</script>ipt>",
        ];
        for html in joined {
            let doc = build_document(Some(&format!("<h1>Hi</h1>{html}")), Some("t"));
            assert!(!doc.to_lowercase().contains("<script"), "{html}");
            assert!(!doc.to_lowercase().contains("</script"), "{html}");
        }
    }

    #[test]
    fn an_unclosed_script_is_escaped_not_run_to_the_end() {
        let doc = build_document(Some(r#"<h1>Hi</h1><script>alert("hack")"#), Some("t"));
        assert!(!doc.to_lowercase().contains("<script"));
        assert!(doc.contains("&lt;script"));
        assert!(doc.contains("<h1>Hi</h1>"));
    }

    #[test]
    fn a_closing_tag_with_junk_or_a_newline_still_ends_the_script() {
        for dangerous in [
            "<h1>Hello</h1><script>alert(\"hack\")</script foo>",
            "<h1>Hello</h1><script>alert(\"hack\")</script\n>",
        ] {
            let doc = build_document(Some(dangerous), Some("safe"));
            assert!(doc.contains("<h1>Hello</h1>"));
            assert!(!doc.contains("alert"));
            assert!(!doc.contains("<script"));
        }
    }

    #[test]
    fn the_print_stylesheet_is_the_reference_one() {
        assert!(PRINT_STYLES.starts_with("\n  @page { size: A4;"));
    }

    #[test]
    fn the_policy_comes_before_anything_a_document_says() {
        for document in [
            "<!doctype html><html><head></head><body>x</body></html>",
            "<!doctype html><!-- <head> --><html><head></head><body>x</body></html>",
            "<html><head title=\"> \"></head><body>x</body></html>",
            "<html><img src=\"https://x.test/a\"><head></head></html>",
            "<p>x</p>",
            "# Markdown",
        ] {
            let page = build_document(Some(document), Some("t"));
            let policy = page.find(OFFLINE).expect("the policy");
            let before = page[..policy].replace("<meta charset=\"utf-8\" />", "");
            let tags: Vec<&str> = before.split_whitespace().collect();
            assert!(
                matches!(
                    tags[..],
                    [] | ["<!doctype", "html>"] | ["<!doctype", "html>", "<html>", "<head>"]
                ),
                "{document}: {tags:?}"
            );
        }
    }

    #[test]
    fn a_whole_document_keeps_its_language_title_and_styles() {
        let document = "<!doctype html><html lang=\"ar\" dir=\"rtl\"><head><title>T</title><style>p{color:red}</style></head><body>x</body></html>";
        let page = build_document(Some(document), Some("t"));
        assert!(page.ends_with(document));
        // The document's own styles come after the print styles, so they win.
        let print_styles = page.find("size: A4").expect("the print styles");
        assert!(print_styles < page.find("p{color:red}").expect("its own styles"));
    }

    #[test]
    fn a_whole_document_keeps_the_layout_its_doctype_asks_for() {
        let old = "<!DOCTYPE HTML PUBLIC \"-//W3C//DTD HTML 4.01 Transitional//EN\">";
        for (document, doctype) in [
            (format!("{old}<html><p>x</p></html>"), old),
            (
                format!("<?xml version=\"1.0\"?>\n<!-- a -->{old}<html></html>"),
                old,
            ),
            ("<!doctype html><html></html>".to_owned(), "<!doctype html>"),
            (format!("\u{feff}{old}<html></html>"), old),
            ("<html><p>x</p></html>".to_owned(), ""),
            (
                "<html><p>&lt;!doctype html> <!doctype html></p></html>".to_owned(),
                "",
            ),
        ] {
            let page = build_document(Some(&document), Some("t"));
            let before = &page[..page.find(OFFLINE).expect("the policy")];
            assert_eq!(before.trim(), doctype, "{document}");
        }
    }

    #[test]
    fn elements_that_reach_out_get_a_harmless_attribute_first() {
        for (written, disarmed) in [
            ("<link rel=preconnect href=//x.test>", "<link rel=none "),
            ("<LINK\nrel=preconnect href=//x.test>", "<LINK rel=none "),
            ("<link/rel=preconnect href=//x.test>", "<link rel=none "),
            (
                "<link =\"x\" rel=preconnect href=//x.test>",
                "<link rel=none ",
            ),
            (
                "<meta http-equiv=refresh content=0;url=//x.test>",
                "<meta http-equiv=none ",
            ),
            (
                "<iframe srcdoc=\"&lt;link rel=preconnect&gt;\"></iframe>",
                "<iframe srcdoc=&nbsp; ",
            ),
            ("<iFrame/src=//x.test></iframe>", "<iFrame srcdoc=&nbsp; "),
            (
                "<frameset><frame src=//x.test></frameset>",
                "<frameset><frame src=about:blank ",
            ),
            (
                "<object type=application/pdf data=//x.test>a</object>",
                "<object data type=none ",
            ),
            (
                "<EMBED TYPE=application/pdf SRC=//x.test>",
                "<EMBED src type=none ",
            ),
        ] {
            let page = build_document(Some(&format!("<p>x</p>{written}")), Some("t"));
            let body = &page[page.find("<p>x</p>").expect("the body") + 8..];
            assert!(body.starts_with(disarmed), "{written}: {body}");
        }
    }

    #[test]
    fn other_elements_and_escaped_text_stay_as_they_are() {
        let document =
            "<p>x</p><link-card>a</link-card><iframe-box>b</iframe-box><p>&lt;link rel=x&gt;</p>";
        assert!(build_document(Some(document), Some("t")).contains(document));
    }
}
