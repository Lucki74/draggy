//! Markdown to HTML for the PDF export. The reader is a line walker: the fixtures pin its output byte for byte, and a
//! CommonMark parser would not reproduce it.

use std::sync::LazyLock;

use crate::js::{
    JS_DOT, Pattern, captures, ci, compile, is_match, replace_all, replace_first, trim,
};

/// Escapes the five characters that would change the markup. Nothing gives the empty string.
pub fn escape_html(value: Option<&str>) -> String {
    let mut out = String::new();
    for character in value.unwrap_or("").chars() {
        match character {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            other => out.push(other),
        }
    }
    out
}

static CODE: Pattern = LazyLock::new(|| compile("`([^`]+)`"));
static STRONG_EM: Pattern = LazyLock::new(|| compile(r"\*\*\*([^*]+)\*\*\*"));
static STRONG: Pattern = LazyLock::new(|| compile(r"\*\*([^*]+)\*\*"));
static EM: Pattern = LazyLock::new(|| compile(r"(^|[^*])\*([^*]+)\*"));
static DEL: Pattern = LazyLock::new(|| compile("~~([^~]+)~~"));
static IMAGE: Pattern = LazyLock::new(|| compile(r"!\[([^\]]*)\]\(([^){S}]+)\)"));
static LINK: Pattern = LazyLock::new(|| compile(r"\[([^\]]+)\]\(([^){S}]+)\)"));
static HTTP_HREF: Pattern = LazyLock::new(|| compile(&format!("^{}{}?://", ci("http"), ci("s"))));
static PLACEHOLDER: Pattern = LazyLock::new(|| compile(r"\x00([0-9]+)\x00"));

/// Emphasis, code spans and links. Code spans come out first and go back last, so a document about Markdown can
/// show the syntax it describes. Only http and https become links.
pub fn inline_html(text: &str) -> String {
    let mut spans: Vec<String> = Vec::new();
    let working = replace_all(&CODE, text, |caps| {
        spans.push(format!("<code>{}</code>", escape_html(Some(&caps[1]))));
        // A NUL sentinel, so a number in the text cannot be mistaken for a span index.
        format!("\u{0}{}\u{0}", spans.len() - 1)
    });
    let working = escape_html(Some(&working));
    let working = replace_all(&STRONG_EM, &working, |caps| {
        format!("<strong><em>{}</em></strong>", &caps[1])
    });
    let working = replace_all(&STRONG, &working, |caps| {
        format!("<strong>{}</strong>", &caps[1])
    });
    let working = replace_all(&EM, &working, |caps| {
        format!("{}<em>{}</em>", &caps[1], &caps[2])
    });
    let working = replace_all(&DEL, &working, |caps| format!("<del>{}</del>", &caps[1]));
    // The page may not load a picture from elsewhere, so its description stands in for it.
    let working = replace_all(&IMAGE, &working, |caps| {
        if caps[1].is_empty() {
            String::new()
        } else {
            format!("[{}]({})", &caps[1], &caps[2])
        }
    });
    let working = replace_all(&LINK, &working, |caps| {
        let label = &caps[1];
        let href = &caps[2];
        if is_match(&HTTP_HREF, href) {
            format!("<a href=\"{href}\">{label}</a>")
        } else {
            label.to_owned()
        }
    });
    // TS quirk: a NUL and digits typed by the model read back as a span, or as "undefined" with none.
    // The reference does this too, and the fixtures pin it.
    replace_all(&PLACEHOLDER, &working, |caps| {
        caps[1]
            .parse::<usize>()
            .ok()
            .and_then(|index| spans.get(index).cloned())
            .unwrap_or_else(|| "undefined".to_owned())
    })
}

static FENCE: Pattern = LazyLock::new(|| compile(r"^```+[{S}]*([a-zA-Z0-9+#-]*)[{S}]*$"));
static FENCE_CLOSE: Pattern = LazyLock::new(|| compile(r"^```+[{S}]*$"));
static RULE: Pattern = LazyLock::new(|| compile(r"^(-{3,}|\*{3,}|_{3,})$"));
// TS quirk: "." does not match a carriage return in JavaScript, so a lone CR stops a heading. Kept.
static HEADING: Pattern = LazyLock::new(|| compile(&format!(r"^(#{{1,6}})[{{S}}]+({JS_DOT}*)$")));
static ALIGNMENT_ROW: Pattern =
    LazyLock::new(|| compile(r"^[{S}]*\|?[{S}:-]*-[{S}:|-]*\|?[{S}]*$"));
static PIPE_LEAD: Pattern = LazyLock::new(|| compile(r"^[{S}]*\|"));
static PIPE_TRAIL: Pattern = LazyLock::new(|| compile(r"\|[{S}]*$"));
static QUOTE: Pattern = LazyLock::new(|| compile(&format!(r"^>[{{S}}]?({JS_DOT}*)$")));
static ORDERED: Pattern = LazyLock::new(|| compile(&format!(r"^([0-9]+)[.)][{{S}}]+({JS_DOT}*)$")));
static BULLET: Pattern = LazyLock::new(|| compile(&format!(r"^[-*+][{{S}}]+({JS_DOT}*)$")));

/// Whether a line can be a table row: it has a pipe and some text.
fn is_table_row(line: &str) -> bool {
    line.contains('|') && !trim(line).is_empty()
}

/// The cells of a table row, without its outer pipes, each trimmed.
fn table_row_cells(line: &str) -> Vec<String> {
    let without_lead = replace_first(&PIPE_LEAD, line, |_| String::new());
    let inner = replace_first(&PIPE_TRAIL, &without_lead, |_| String::new());
    inner.split('|').map(|cell| trim(cell).to_owned()).collect()
}

/// How many columns further in a line must start to belong to a list item above it.
const ITEM_INDENT: usize = 2;
/// The most lists inside each other. Deeper items join the last one.
const MAX_LISTS: usize = 16;

/// A list that is still open, with its last item.
struct List {
    tag: &'static str,
    /// The column its markers start at.
    indent: usize,
    /// How many blocks were written when the last item had only its own text.
    blocks: usize,
}

/// The HTML written so far and the lists that are still open, the innermost last.
#[derive(Default)]
struct Page {
    blocks: Vec<String>,
    lists: Vec<List>,
}

impl Page {
    fn close_item(&mut self, blocks: usize) {
        let only_text = self.blocks.len() == blocks;
        match self.blocks.last_mut().filter(|_| only_text) {
            Some(item) => item.push_str("</li>"),
            None => self.blocks.push("</li>".to_owned()),
        }
    }

    fn close_list(&mut self) {
        if let Some(list) = self.lists.pop() {
            self.close_item(list.blocks);
            self.blocks.push(format!("</{}>", list.tag));
        }
    }

    /// Closes the lists that a line starting at `indent` is not inside of.
    fn close_lists_beside(&mut self, indent: usize) {
        let is_beside = |list: &List| indent < list.indent + ITEM_INDENT;
        while self.lists.last().is_some_and(is_beside) {
            self.close_list();
        }
    }

    /// Adds a block, which belongs to the item above it when it is indented.
    fn block(&mut self, indent: usize, html: String) {
        self.close_lists_beside(indent);
        self.blocks.push(html);
    }

    /// Adds an item. A list that starts late, after text between its items, goes on counting.
    fn item(&mut self, indent: usize, number: Option<&str>, html: &str) {
        // The outermost list goes on even when this item starts further left than the ones before.
        while self.lists.len() > 1 && self.lists.last().is_some_and(|list| indent < list.indent) {
            self.close_list();
        }
        let tag = if number.is_some() { "ol" } else { "ul" };
        let is_inside = |list: &List| indent >= list.indent + ITEM_INDENT;
        let nests = self.lists.last().is_none_or(is_inside) && self.lists.len() < MAX_LISTS;
        let mut goes_on = None;
        if !nests {
            goes_on = self.lists.last_mut().filter(|list| list.tag == tag);
        }
        if let Some(list) = goes_on {
            list.indent = indent;
            let blocks = list.blocks;
            self.close_item(blocks);
        } else {
            // The other kind of list, at the same place, takes over from the one before.
            if !nests {
                self.close_list();
            }
            let start = number.and_then(|number| number.parse::<i32>().ok());
            let start = start.filter(|start| *start != 1);
            let start = start.map_or(String::new(), |start| format!(" start=\"{start}\""));
            self.blocks.push(format!("<{tag}{start}>"));
            self.lists.push(List {
                tag,
                indent,
                blocks: 0,
            });
        }
        self.blocks.push(format!("<li>{html}"));
        if let Some(list) = self.lists.last_mut() {
            list.blocks = self.blocks.len();
        }
    }

    /// Adds a line of text. Right after an item it goes on with that item, wherever it starts.
    fn text(&mut self, indent: usize, after_blank: bool, html: &str) {
        let is_open = |list: &List| list.blocks == self.blocks.len();
        if !after_blank && self.lists.last().is_some_and(is_open) {
            if let Some(item) = self.blocks.last_mut() {
                item.push_str("<br />");
                item.push_str(html);
            }
            return;
        }
        self.block(indent, format!("<p>{html}</p>"));
    }
}

/// The column a line starts at, with a tab stop every four.
fn indent_of(line: &str) -> usize {
    let mut column = 0;
    for ch in line.chars() {
        match ch {
            ' ' => column += 1,
            '\t' => column += 4 - column % 4,
            _ => break,
        }
    }
    column
}

/// A line of code without the spaces in front of its fence.
fn without_indent(line: &str, indent: usize) -> &str {
    let blanks = line.bytes().take(indent).take_while(|byte| *byte == b' ');
    &line[blanks.count()..]
}

/// Converts a Markdown document one block at a time. The only state carried is which lists are open.
pub fn markdown_to_html(markdown: Option<&str>) -> String {
    let text = markdown.unwrap_or("").replace("\r\n", "\n");
    let lines: Vec<&str> = text.split('\n').collect();
    let mut page = Page::default();
    let mut index = 0;

    while index < lines.len() {
        let line = trim(lines[index]);
        let indent = indent_of(lines[index]);

        if let Some(fence) = captures(&FENCE, line) {
            let language = &fence[1];
            let mut body: Vec<&str> = Vec::new();
            index += 1;
            while index < lines.len() && !is_match(&FENCE_CLOSE, trim(lines[index])) {
                body.push(without_indent(lines[index], indent));
                index += 1;
            }
            index += 1;
            let language_attr = if language.is_empty() {
                String::new()
            } else {
                format!(" data-language=\"{}\"", escape_html(Some(language)))
            };
            let code = escape_html(Some(&body.join("\n")));
            page.block(
                indent,
                format!("<pre{language_attr}><code>{code}</code></pre>"),
            );
            continue;
        }

        if line.is_empty() {
            index += 1;
            continue;
        }

        if is_match(&RULE, line) {
            page.block(indent, "<hr />".to_owned());
            index += 1;
            continue;
        }

        if let Some(heading) = captures(&HEADING, line) {
            let level = heading[1].len();
            let text = inline_html(&heading[2]);
            page.block(indent, format!("<h{level}>{text}</h{level}>"));
            index += 1;
            continue;
        }

        // A table needs its separator row; without it the pipes are only punctuation in a sentence.
        if is_table_row(line)
            && index + 1 < lines.len()
            && is_match(&ALIGNMENT_ROW, lines[index + 1])
            && lines[index + 1].contains('-')
        {
            let header = table_row_cells(line);
            index += 2;
            let mut body: Vec<Vec<String>> = Vec::new();
            while index < lines.len()
                && is_table_row(lines[index])
                && !trim(lines[index]).is_empty()
            {
                body.push(table_row_cells(lines[index]));
                index += 1;
            }
            let head: String = header
                .iter()
                .map(|cell| format!("<th>{}</th>", inline_html(cell)))
                .collect();
            let rows: String = body
                .iter()
                .map(|cells| {
                    let tds: String = cells
                        .iter()
                        .map(|cell| format!("<td>{}</td>", inline_html(cell)))
                        .collect();
                    format!("<tr>{tds}</tr>")
                })
                .collect();
            page.block(
                indent,
                format!("<table><thead><tr>{head}</tr></thead><tbody>{rows}</tbody></table>"),
            );
            continue;
        }

        if let Some(quote) = captures(&QUOTE, line) {
            let text = inline_html(&quote[1]);
            page.block(indent, format!("<blockquote>{text}</blockquote>"));
        } else if let Some(item) = captures(&ORDERED, line) {
            page.item(indent, Some(&item[1]), &inline_html(&item[2]));
        } else if let Some(item) = captures(&BULLET, line) {
            page.item(indent, None, &inline_html(&item[1]));
        } else {
            let after_blank = index > 0 && trim(lines[index - 1]).is_empty();
            page.text(indent, after_blank, &inline_html(line));
        }
        index += 1;
    }

    while !page.lists.is_empty() {
        page.close_list();
    }
    page.blocks.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn escapes_the_characters_that_would_change_the_markup() {
        assert_eq!(
            escape_html(Some("<script>&\"'")),
            "&lt;script&gt;&amp;&quot;&#39;"
        );
        assert_eq!(escape_html(Some("plain words")), "plain words");
        assert_eq!(escape_html(None), "");
    }

    #[test]
    fn renders_bold_italic_and_both_together() {
        assert_eq!(inline_html("**b**"), "<strong>b</strong>");
        assert_eq!(inline_html("*i*"), "<em>i</em>");
        assert_eq!(inline_html("***x***"), "<strong><em>x</em></strong>");
    }

    #[test]
    fn renders_strikethrough_and_code_spans() {
        assert_eq!(inline_html("~~gone~~"), "<del>gone</del>");
        assert_eq!(
            inline_html("run `npm test` now"),
            "run <code>npm test</code> now"
        );
    }

    #[test]
    fn leaves_markup_inside_a_code_span_literal() {
        assert_eq!(inline_html("`**not bold**`"), "<code>**not bold**</code>");
    }

    #[test]
    fn does_not_mistake_a_number_for_a_code_span() {
        assert_eq!(inline_html("I have 3 apples"), "I have 3 apples");
        assert_eq!(
            inline_html("`a` and 0 and `b`"),
            "<code>a</code> and 0 and <code>b</code>"
        );
    }

    #[test]
    fn escapes_html_the_model_wrote() {
        assert!(inline_html("<img src=x onerror=alert(1)>").contains("&lt;img"));
        assert!(!inline_html("<b>hi</b>").contains("<b>"));
    }

    #[test]
    fn links_http_and_https_and_drops_any_other_scheme() {
        assert_eq!(
            inline_html("[site](https://example.com)"),
            r#"<a href="https://example.com">site</a>"#
        );
        assert_eq!(inline_html("[click](javascript:alert)"), "click");
        assert_eq!(inline_html("[file](file:///etc/passwd)"), "file");
        assert!(!inline_html("[x](data:text/html,<script>)").contains("<a "));
    }

    #[test]
    fn stops_a_link_at_the_first_closing_bracket() {
        assert_eq!(
            inline_html("[a](https://e.com/x(1))"),
            r#"<a href="https://e.com/x(1">a</a>)"#
        );
    }

    #[test]
    fn renders_headings_at_every_level() {
        assert_eq!(markdown_to_html(Some("# One")), "<h1>One</h1>");
        assert_eq!(markdown_to_html(Some("###### Six")), "<h6>Six</h6>");
    }

    #[test]
    fn groups_consecutive_bullets_and_numbers() {
        assert_eq!(
            markdown_to_html(Some("- a\n- b\n- c")),
            "<ul>\n<li>a</li>\n<li>b</li>\n<li>c</li>\n</ul>"
        );
        assert_eq!(
            markdown_to_html(Some("1. a\n2. b")),
            "<ol>\n<li>a</li>\n<li>b</li>\n</ol>"
        );
    }

    #[test]
    fn closes_a_list_when_the_prose_resumes() {
        assert_eq!(
            markdown_to_html(Some("- a\n\nAfter.")),
            "<ul>\n<li>a</li>\n</ul>\n<p>After.</p>"
        );
    }

    #[test]
    fn starts_a_new_list_when_the_kind_changes() {
        let html = markdown_to_html(Some("- a\n1. b"));
        assert!(html.contains("</ul>"));
        assert!(html.contains("<ol>"));
    }

    #[test]
    fn renders_rules_and_blockquotes() {
        assert_eq!(markdown_to_html(Some("---")), "<hr />");
        assert_eq!(markdown_to_html(Some("***")), "<hr />");
        assert_eq!(
            markdown_to_html(Some("> quoted")),
            "<blockquote>quoted</blockquote>"
        );
    }

    #[test]
    fn keeps_a_fenced_block_verbatim_and_unformatted() {
        let html = markdown_to_html(Some("```js\nconst a = 1 < 2;\n```"));
        assert!(html.contains(r#"data-language="js""#));
        assert!(html.contains("const a = 1 &lt; 2;"));
        let plain = markdown_to_html(Some("```\n**not bold**\n```"));
        assert!(plain.contains("**not bold**"));
        assert!(!plain.contains("<strong>"));
    }

    #[test]
    fn very_deep_lists_stay_within_bounds() {
        let deep: String = (0..200)
            .map(|level| format!("{}- x\n", " ".repeat(level * 2)))
            .collect();
        let html = markdown_to_html(Some(&deep));
        assert_eq!(html.matches("<ul>").count(), MAX_LISTS);
        assert_eq!(html.matches("</ul>").count(), MAX_LISTS);
        assert_eq!(html.matches("<li>x").count(), 200);
        assert_eq!(html.matches("</li>").count(), 200);
    }

    #[test]
    fn closes_an_unterminated_fence_at_the_end() {
        assert!(
            markdown_to_html(Some("```\nstill code"))
                .contains("<pre><code>still code</code></pre>")
        );
    }

    #[test]
    fn renders_a_table_with_its_header() {
        let html = markdown_to_html(Some("| a | b |\n| --- | --- |\n| 1 | 2 |"));
        assert!(html.contains("<th>a</th>"));
        assert!(html.contains("<td>1</td>"));
    }

    #[test]
    fn needs_the_separator_row_before_it_calls_something_a_table() {
        assert_eq!(
            markdown_to_html(Some("a | b is a choice")),
            "<p>a | b is a choice</p>"
        );
    }

    #[test]
    fn handles_an_empty_document_and_crlf_line_endings() {
        assert_eq!(markdown_to_html(Some("")), "");
        assert_eq!(markdown_to_html(None), "");
        assert_eq!(
            markdown_to_html(Some("# A\r\n\r\nB")),
            "<h1>A</h1>\n<p>B</p>"
        );
    }
}
