//! Which parts of parsed HTML are blocks, and the text a reader sees in them.

use crate::html::Node;

/// Tags that stand on lines of their own.
const BLOCK_TAGS: &[&str] = &[
    "address",
    "article",
    "aside",
    "blockquote",
    "body",
    "caption",
    "center",
    "dd",
    "details",
    "dialog",
    "div",
    "dl",
    "dt",
    "fieldset",
    "figcaption",
    "figure",
    "footer",
    "form",
    "h1",
    "h2",
    "h3",
    "h4",
    "h5",
    "h6",
    "head",
    "header",
    "hgroup",
    "hr",
    "html",
    "legend",
    "li",
    "main",
    "menu",
    "nav",
    "ol",
    "p",
    "pre",
    "section",
    "summary",
    "table",
    "tbody",
    "tfoot",
    "thead",
    "tr",
    "ul",
];

/// Whether an element stands on lines of its own.
pub(crate) fn is_block(node: &Node) -> bool {
    match node {
        Node::Root { .. } => true,
        Node::Element(element) => BLOCK_TAGS.contains(&element.tag.as_str()),
        Node::Text { .. } => false,
    }
}

/// Whether a node is a block or holds one.
pub(crate) fn has_block(node: &Node) -> bool {
    is_block(node)
        || matches!(node, Node::Element(element) if element.children.iter().any(has_block))
}

/// Whether a browser shows nothing of a node on the page.
pub(crate) fn is_hidden(node: &Node) -> bool {
    matches!(node, Node::Element(element)
        if matches!(element.tag.as_str(), "script" | "style" | "template" | "title"))
}

/// Inline nodes with their spaces and line ends as a browser shows them: one space each, and none at the start and the
/// end. Empty when there is no text.
pub(crate) fn tidy_spaces(nodes: &[&Node]) -> Vec<Node> {
    let mut nodes: Vec<Node> = nodes.iter().map(|node| (*node).clone()).collect();
    let mut after_space = true;
    let mut any_text = false;
    for node in &mut nodes {
        tidy(node, &mut after_space, &mut any_text);
    }
    if !any_text {
        return Vec::new();
    }
    trim_last(&mut nodes);
    nodes
}

fn tidy(node: &mut Node, after_space: &mut bool, any_text: &mut bool) {
    match node {
        Node::Text { text } => {
            let mut out = String::with_capacity(text.len());
            for letter in text.chars() {
                if !is_space(letter) {
                    out.push(letter);
                    *any_text = true;
                } else if !*after_space {
                    out.push(' ');
                }
                *after_space = is_space(letter);
            }
            *text = out;
        }
        Node::Element(element) if element.tag == "br" => *after_space = true,
        Node::Element(element) => {
            for child in &mut element.children {
                tidy(child, after_space, any_text);
            }
        }
        Node::Root { .. } => {}
    }
}

/// Takes the space off the end. False when there was no text to look at yet.
fn trim_last(nodes: &mut [Node]) -> bool {
    nodes.iter_mut().rev().any(|node| match node {
        Node::Text { text } => {
            let end = text.trim_end_matches(is_space).len();
            text.truncate(end);
            !text.is_empty()
        }
        Node::Element(element) => element.tag != "br" && trim_last(&mut element.children),
        Node::Root { .. } => false,
    })
}

fn is_space(letter: char) -> bool {
    matches!(letter, ' ' | '\t' | '\n' | '\r' | '\u{c}')
}

/// The text of a node as it is shown, with a new line for each block and break inside it.
pub(crate) fn flow_text(node: &Node) -> String {
    let mut out = String::new();
    write_text(node, false, &mut out);
    out.truncate(out.trim_end().len());
    out
}

fn write_text(node: &Node, kept_spaces: bool, out: &mut String) {
    let (tag, children) = match node {
        Node::Text { text } if kept_spaces => return out.push_str(text),
        Node::Text { text } => {
            for letter in text.chars() {
                if !is_space(letter) {
                    out.push(letter);
                } else if !out.is_empty() && !out.ends_with(is_space) {
                    out.push(' ');
                }
            }
            return;
        }
        _ if is_hidden(node) => return,
        Node::Root { children } => ("", children),
        Node::Element(element) => (element.tag.as_str(), &element.children),
    };
    if tag == "br" {
        return new_line(out, true);
    }
    let block = is_block(node);
    if block {
        new_line(out, false);
    }
    for child in children {
        write_text(child, kept_spaces || tag == "pre", out);
    }
    if block {
        new_line(out, false);
    } else if matches!(tag, "td" | "th") {
        out.push(' ');
    }
}

/// Starts a new line. A break also leaves an empty one.
fn new_line(out: &mut String, always: bool) {
    out.truncate(out.trim_end_matches([' ', '\t']).len());
    if !out.is_empty() && (always || !out.ends_with('\n')) {
        out.push('\n');
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::html::parse_html;

    #[test]
    fn text_is_read_as_a_browser_shows_it() {
        for (html, expected) in [
            (
                "<td>\n  Main Street 1<br>\n  12345   Berlin\n</td>",
                "Main Street 1\n12345 Berlin",
            ),
            ("<td><p>One</p><p>Two <b>bold</b></p></td>", "One\nTwo bold"),
            (
                "<td><ul><li>Kitchen<ul><li>Paint</li></ul></li></ul></td>",
                "Kitchen\nPaint",
            ),
            ("<div>a<br><br>b</div>", "a\n\nb"),
            ("<pre>one\n  two</pre>", "one\n  two"),
            (
                "<style>p{}</style><title>T</title><script>if (a<b) c()</script>shown",
                "shown",
            ),
        ] {
            assert_eq!(flow_text(&parse_html(html)), expected, "{html}");
        }
    }

    #[test]
    fn spaces_between_inline_nodes_are_kept_once() {
        let Node::Root { children } = parse_html("\n  Total: <b> 500 </b>\n  euros <i> </i>\n")
        else {
            panic!("a root");
        };
        let nodes = tidy_spaces(&children.iter().collect::<Vec<_>>());
        let text: String = nodes.iter().map(crate::html::node_text).collect();
        assert_eq!(text, "Total: 500 euros");
        assert!(
            tidy_spaces(&[&Node::Text {
                text: " \n ".to_owned()
            }])
            .is_empty()
        );
    }
}
