//! Parses a web page into elements that nest only so deep.

use html5ever::driver::{self, Parser};
use html5ever::tendril::TendrilSink;
use scraper::{ElementRef, Html, HtmlTreeSink};

/// Pages that people read stay far below this. The parser looks through every open element for each new one, so
/// without a limit a small page of nothing but nested tags takes minutes.
const MAX_DEPTH: usize = 256;
/// How much is parsed between two looks at the depth.
const STEP: usize = 1024;

/// Parses a page. Elements deeper than the limit are closed early, so what follows them is kept, only less deep.
pub fn parse(html: &str) -> Html {
    let mut parser = driver::parse_document(
        HtmlTreeSink::new(Html::new_document()),
        driver::ParseOpts::default(),
    );
    let mut rest = html;
    while !rest.is_empty() {
        // A cut before a tag, so that the closing tags never land inside one.
        let tag = rest.bytes().skip(STEP).position(|byte| byte == b'<');
        let end = tag.map_or(rest.len(), |at| STEP + at);
        parser.process(rest[..end].into());
        rest = &rest[end..];
        let close = too_deep(&parser);
        if !close.is_empty() {
            parser.process(close.into());
        }
    }
    parser.finish()
}

/// The closing tags for the elements open at the end of the page so far, when they nest too deep.
fn too_deep(parser: &Parser<HtmlTreeSink>) -> String {
    let page = parser.tokenizer.sink.sink.0.borrow();
    let mut open = Vec::new();
    let mut last = page.tree.root().last_child();
    while let Some(node) = last {
        open.extend(ElementRef::wrap(node).map(|element| element.value().name().to_owned()));
        last = node.last_child();
    }
    // Closing a script early would show the rest of it as text, so that waits a little.
    let in_code = matches!(open.last().map(String::as_str), Some("script" | "style"));
    if open.len() <= MAX_DEPTH * if in_code { 2 } else { 1 } {
        return String::new();
    }
    let mut inside = open
        .into_iter()
        .skip_while(|name| matches!(name.as_str(), "html" | "body"));
    // The outermost stays open: it is the page's own frame, and what follows still belongs in it.
    inside.next();
    let names: Vec<String> = inside.collect();
    names
        .iter()
        .rev()
        .map(|name| format!("</{name}>"))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn depth(page: &Html) -> usize {
        page.tree
            .nodes()
            .map(|node| node.ancestors().count())
            .max()
            .unwrap_or(0)
    }

    #[test]
    fn a_page_read_in_steps_is_the_page_read_at_once() {
        let part = "<section class=\"a > b\"><h2>Größe &amp; Maß</h2><!-- <p>no</p> --><p>1 < 2, 你好 <b>bold<i>both</b>only</i>\
            <ul><li>one<li>two</ul><table><tr><td>cell<p>in it</table><script>if (a < b) { x = '<div>'; }</script></section>\n";
        let html = format!("<title>T</title><body>{}", part.repeat(40));
        assert_eq!(parse(&html).html(), Html::parse_document(&html).html());
    }

    #[test]
    fn a_page_nested_too_deep_keeps_all_its_text() {
        for (open, close) in [
            ("<div>", "</div>"),
            ("<font>", ""),
            ("<ul><li>", "</li></ul>"),
            ("<blockquote>", "</blockquote>"),
            ("<div><script>x</script>", "</div>"),
            ("<table><tr><td>", "</td></tr></table>"),
        ] {
            let html = format!(
                "<body><main>{}middle{}<h2>After</h2><p>The end.</main>",
                format!("{open}word ").repeat(3_000),
                close.repeat(3_000)
            );
            let page = parse(&html);
            let text: String = page.root_element().text().collect();
            assert!(depth(&page) < 1_000, "{open}: {}", depth(&page));
            assert_eq!(text.matches("word ").count(), 3_000, "{open}");
            assert!(text.ends_with("middleAfterThe end."), "{open}");
        }
    }
}
