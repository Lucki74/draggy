//! Writes HTML as a .docx, .xlsx or .pptx: the walk over the parsed HTML that decides which
//! paragraphs, runs, tables, sheets and slides a document gets. Parsing and the CSS readers are in html.rs.

use std::collections::{BTreeMap, BTreeSet};
use std::io::Cursor;
use std::sync::LazyLock;

use docx_rs::{
    AlignmentType, BorderType, BreakType, Docx, IndentLevel, LevelOverride, LineSpacing, Numbering,
    NumberingId, Paragraph, ParagraphBorder, ParagraphBorderPosition, ParagraphBorders, Run,
    Shading, ShdType, Table, TableBorder, TableBorderPosition, TableBorders, TableCell, TableRow,
    WidthType,
};
use regex::Regex;
use rust_xlsxwriter::{Color, Format, FormatAlign, FormatBorder, Workbook};

use crate::html::{
    Element, Node, Width, node_text, parse_color, parse_html, parse_pt, parse_width,
};
use crate::html_text::{flow_text, has_block, is_hidden, tidy_spaces};
use crate::office_docx::{
    BULLET_LIST, LIST_INDENT, LIST_LEVELS, ORDERED_LIST, build_error, fonts, rule_borders,
    styled_document, with_body_colour,
};
use crate::office_error::OfficeError;
use crate::office_markdown::{EMOJI, EMOJI_FONT};
use crate::office_pptx;
use crate::office_read::js_number_text;
use crate::office_style::{BODY_FONT, HEADING_FONT, MONO_FONT, SHEET_FONT, docx_styles, pt};
use crate::office_xlsx::cell_number;
use crate::office_xml::escape_xml;

/// The fill of a header cell that the HTML does not colour itself.
const HEADER_FILL: &str = "F2F2F4";
/// The colour of the borders the writers draw.
const GRID_LINE: &str = "D0D0D8";
/// The colour a border gets when its style names none.
const DEFAULT_BORDER: &str = "3182CE";

static HEADING: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"^h([1-6])$").ok());

/// The run formatting that a tag and its CSS hand down to the text inside it.
#[derive(Debug, Clone, Default)]
struct RunStyle {
    bold: bool,
    italics: bool,
    underline: bool,
    strike: bool,
    color: Option<String>,
    size: Option<f64>,
    font: Option<String>,
}

/// One block of a Word body: a paragraph, or a table.
enum Block {
    Paragraph(Box<Paragraph>),
    Table(Box<Table>),
}

/// The package bytes for an HTML document as a .docx, and how many blocks the body has.
pub fn docx_from_html(html: &str) -> Result<(Vec<u8>, usize), OfficeError> {
    let root = parse_html(html);
    let mut body = Body::default();
    body.flow(std::slice::from_ref(&root), &mut Place::default());
    if body.blocks.is_empty() {
        body.blocks
            .push(Block::Paragraph(Box::new(paragraph_with(Vec::new()))));
    }
    let count = body.blocks.len();

    let mut docx: Docx = styled_document();
    for (index, start) in body.ordered_lists.into_iter().enumerate().skip(1) {
        let numbering = Numbering::new(ORDERED_LIST + index, ORDERED_LIST)
            .add_override(LevelOverride::new(0).start(start));
        docx = docx.add_numbering(numbering);
    }
    for block in body.blocks {
        docx = match block {
            Block::Paragraph(paragraph) => docx.add_paragraph(*paragraph),
            Block::Table(table) => docx.add_table(*table),
        };
    }
    let mut buffer = Cursor::new(Vec::new());
    docx.pack(&mut buffer)
        .map_err(|error| build_error(error.to_string()))?;
    let bytes = with_body_colour(
        buffer.into_inner(),
        docx_styles().default.document.run.color,
    )?;
    Ok((bytes, count))
}

/// How far a quote and what belongs to a term stand in, in twips.
const QUOTE_INDENT: i32 = 720;

/// What the elements around a block hand down to it.
#[derive(Debug, Clone, Default)]
struct Place {
    style: RunStyle,
    align: Option<String>,
    /// How far the block stands in, in twips.
    indent: i32,
    /// The list the block is in, and its level there.
    list: Option<(usize, usize)>,
    /// The next paragraph is the first of its list item, which gets the bullet or number.
    starts_item: bool,
}

/// The body of a Word document as it is put together.
#[derive(Default)]
struct Body {
    blocks: Vec<Block>,
    /// The number each ordered list starts with. Each list counts for itself.
    ordered_lists: Vec<usize>,
}

impl Body {
    /// Writes a row of nodes: blocks for themselves, and the text between them as paragraphs.
    fn flow(&mut self, nodes: &[Node], place: &mut Place) {
        let mut inline: Vec<&Node> = Vec::new();
        for node in nodes {
            if is_hidden(node) {
                continue;
            }
            if !has_block(node) {
                inline.push(node);
                continue;
            }
            self.loose_text(&mut inline, place);
            match node {
                Node::Root { children } => self.flow(children, place),
                Node::Element(element) => self.block(node, element, place),
                Node::Text { .. } => {}
            }
        }
        self.loose_text(&mut inline, place);
    }

    /// Text that stands beside blocks, or in an element without a paragraph of its own.
    fn loose_text(&mut self, inline: &mut Vec<&Node>, place: &mut Place) {
        let nodes = tidy_spaces(&std::mem::take(inline));
        if nodes.is_empty() {
            return;
        }
        let mut runs = Vec::new();
        for node in &nodes {
            push_runs(node, &place.style, &mut runs);
        }
        let paragraph = aligned(paragraph_with(runs), place.align.as_deref());
        self.paragraph(paragraph, place, true);
    }

    /// Adds a paragraph where its list and indent put it. `plain` is false for one with a style of its own.
    fn paragraph(&mut self, mut paragraph: Paragraph, place: &mut Place, plain: bool) {
        if let Some((list, level)) = place.list {
            if plain {
                paragraph = paragraph.style("ListParagraph");
            }
            paragraph = if std::mem::take(&mut place.starts_item) {
                paragraph.numbering(NumberingId::new(list), IndentLevel::new(level))
            } else {
                let indent = LIST_INDENT * (level as i32 + 1) + place.indent;
                paragraph.indent(Some(indent), None, None, None)
            };
        } else if place.indent > 0 {
            paragraph = paragraph.indent(Some(place.indent), None, None, None);
        }
        self.blocks.push(Block::Paragraph(Box::new(paragraph)));
    }

    fn block(&mut self, node: &Node, element: &Element, place: &mut Place) {
        if let Some(level) = heading_level(&element.tag) {
            let paragraph = heading_paragraph(node, element).style(&format!("Heading{level}"));
            self.paragraph(paragraph, place, false);
            return;
        }
        // A p or div wrapping other blocks is a container, not a paragraph.
        let holds_blocks = element.children.iter().any(has_block);
        match element.tag.as_str() {
            "p" | "div" if !holds_blocks => {
                let paragraph = text_paragraph(node, element, &place.style);
                self.paragraph(paragraph, place, true);
            }
            "hr" => self.blocks.push(Block::Paragraph(Box::new(
                Paragraph::new().set_borders(rule_borders()),
            ))),
            // Line breaks are the whole point of preformatted text, so each line is its own paragraph.
            "pre" => {
                let text = node_text(node);
                for line in text.trim_end_matches('\n').split('\n') {
                    let run = Run::new()
                        .add_text(line)
                        .fonts(fonts(MONO_FONT))
                        .size(pt(9.5) as usize);
                    let paragraph = Paragraph::new()
                        .line_spacing(LineSpacing::new().after(0).line(240))
                        .add_run(run);
                    self.paragraph(paragraph, place, false);
                }
            }
            "ul" | "ol" | "menu" => self.list(element, place),
            "table" => self.table(node, element, place),
            tag => {
                let mut inside = place.clone();
                inside.style = element_style(element, &place.style);
                if let Some(align) = alignment(element) {
                    inside.align = Some(align.to_owned());
                }
                if tag == "blockquote" {
                    inside.style.italics = true;
                }
                if matches!(tag, "blockquote" | "dd") {
                    inside.indent += QUOTE_INDENT;
                }
                self.flow(&element.children, &mut inside);
                place.starts_item = inside.starts_item;
            }
        }
    }

    fn list(&mut self, element: &Element, place: &mut Place) {
        let level = place.list.map_or(0, |(_, level)| level + 1);
        let list = if element.tag == "ol" {
            let start = parse_int(value(&element.attrs, "start"));
            let start = start.and_then(|start| usize::try_from(start).ok());
            self.ordered_lists.push(start.unwrap_or(1));
            ORDERED_LIST + self.ordered_lists.len() - 1
        } else {
            BULLET_LIST
        };
        let mut inside = place.clone();
        inside.list = Some((list, level.min(LIST_LEVELS - 1)));
        inside.starts_item = false;
        let mut between: Vec<Node> = Vec::new();
        for child in &element.children {
            let Node::Element(item) = child else {
                between.push(child.clone());
                continue;
            };
            if item.tag != "li" {
                between.push(child.clone());
                continue;
            }
            self.flow(&std::mem::take(&mut between), &mut inside);
            let mut inside = inside.clone();
            inside.style = element_style(item, &place.style);
            inside.starts_item = true;
            let before = self.blocks.len();
            self.flow(&item.children, &mut inside);
            if self.blocks.len() == before {
                self.paragraph(paragraph_with(Vec::new()), &mut inside, true);
            }
        }
        self.flow(&between, &mut inside);
    }

    /// A table: its rows from every `tr` below it, with shaded headers and sized, aligned cells. The caption goes first.
    fn table(&mut self, node: &Node, element: &Element, place: &mut Place) {
        for child in &element.children {
            if let Node::Element(caption) = child
                && caption.tag == "caption"
            {
                self.flow(&caption.children, place);
            }
        }
        let mut rows = Vec::new();
        for tr in find_rows(node) {
            let Node::Element(row) = tr else { continue };
            let cells: Vec<TableCell> = row
                .children
                .iter()
                .filter_map(|cell| match cell {
                    Node::Element(cell) if cell.tag == "th" || cell.tag == "td" => {
                        Some(self.cell(cell))
                    }
                    _ => None,
                })
                .collect();
            if !cells.is_empty() {
                rows.push(TableRow::new(cells));
            }
        }
        if rows.is_empty() {
            return;
        }
        let table = Table::new(rows)
            .width(5000, WidthType::Pct)
            .set_borders(grid_borders());
        self.blocks.push(Block::Table(Box::new(table)));
    }

    fn cell(&mut self, cell: &Element) -> TableCell {
        let is_header = cell.tag == "th";
        let cell_style = &cell.style;
        let base = RunStyle {
            bold: is_header,
            size: Some(parse_pt(
                value(cell_style, "font-size"),
                if is_header { 11.0 } else { 10.0 },
            )),
            ..RunStyle::default()
        };
        let mut place = Place {
            style: element_style(cell, &base),
            align: alignment(cell).map(str::to_owned),
            ..Place::default()
        };
        // The cell is put together like a body of its own.
        let outside = std::mem::take(&mut self.blocks);
        self.flow(&cell.children, &mut place);
        let blocks = std::mem::replace(&mut self.blocks, outside);

        let mut table_cell = TableCell::new();
        // Word wants a paragraph at the end of every cell.
        let ends_open = !matches!(blocks.last(), Some(Block::Paragraph(_)));
        for block in blocks {
            table_cell = match block {
                Block::Paragraph(paragraph) => table_cell.add_paragraph(*paragraph),
                Block::Table(table) => table_cell.add_table(*table),
            };
        }
        if ends_open {
            table_cell = table_cell.add_paragraph(paragraph_with(Vec::new()));
        }
        let background = value(cell_style, "background-color")
            .or_else(|| value(cell_style, "background"))
            .or_else(|| value(&cell.attrs, "bgcolor"))
            .and_then(|raw| parse_color(Some(raw)));
        if let Some(fill) = background {
            table_cell = table_cell.shading(solid_shading(&fill));
        } else if is_header {
            table_cell = table_cell.shading(solid_shading(HEADER_FILL));
        }
        if let Some(Width::Px { value: width }) =
            parse_width(value(cell_style, "width").or_else(|| value(&cell.attrs, "width")))
        {
            table_cell = table_cell.width(twips(width), WidthType::Dxa);
        }
        table_cell
    }
}

fn heading_paragraph(node: &Node, element: &Element) -> Paragraph {
    let mut inherited = RunStyle {
        bold: true,
        ..RunStyle::default()
    };
    if let Some(color) = value(&element.style, "color").and_then(|raw| parse_color(Some(raw))) {
        inherited.color = Some(color);
    }
    if let Some(family) = value(&element.style, "font-family") {
        inherited.font = Some(first_font(family));
    }
    if let Some(size) = value(&element.style, "font-size") {
        inherited.size = Some(parse_pt(Some(size), 11.0));
    }
    paragraph_with(collect_runs(node, &inherited))
}

fn alignment(element: &Element) -> Option<&str> {
    value(&element.style, "text-align")
        .or_else(|| value(&element.attrs, "align"))
        .or_else(|| (element.tag == "center").then_some("center"))
}

fn aligned(paragraph: Paragraph, align: Option<&str>) -> Paragraph {
    match align {
        Some("center") => paragraph.align(AlignmentType::Center),
        Some("right") => paragraph.align(AlignmentType::End),
        Some("justify") => paragraph.align(AlignmentType::Both),
        _ => paragraph,
    }
}

/// A `p` or `div` that holds text: its alignment, shading, left border and the runs it contains.
fn text_paragraph(node: &Node, element: &Element, around: &RunStyle) -> Paragraph {
    let style = &element.style;
    let mut paragraph = paragraph_with(collect_runs(node, around));
    paragraph = aligned(paragraph, alignment(element));
    let background = value(style, "background-color")
        .or_else(|| value(style, "background"))
        .and_then(|raw| parse_color(Some(raw)));
    if let Some(fill) = background {
        paragraph.property = paragraph.property.shading(solid_shading(&fill));
    }
    if let Some((color, size)) =
        parse_border(value(style, "border-left").or_else(|| value(style, "border")))
    {
        let left = ParagraphBorder::new(ParagraphBorderPosition::Left)
            .val(BorderType::Single)
            .size(size)
            .color(color);
        paragraph = paragraph.set_borders(ParagraphBorders::with_empty().set(left));
    }
    paragraph
}

/// A paragraph holding the runs, with an empty run when there are none.
fn paragraph_with(runs: Vec<Run>) -> Paragraph {
    let runs = if runs.is_empty() {
        vec![Run::new().add_text("")]
    } else {
        runs
    };
    runs.into_iter()
        .fold(Paragraph::new(), |paragraph, run| paragraph.add_run(run))
}

/// The text runs of a node and everything under it, each carrying the formatting its tags and CSS give it.
fn collect_runs(node: &Node, inherited: &RunStyle) -> Vec<Run> {
    let mut runs = Vec::new();
    push_runs(node, inherited, &mut runs);
    runs
}

fn push_runs(node: &Node, inherited: &RunStyle, runs: &mut Vec<Run>) {
    match node {
        Node::Text { text } => {
            if !text.is_empty() {
                push_text_runs(text, inherited, runs);
            }
        }
        Node::Element(element) => {
            if element.tag == "br" {
                runs.push(Run::new().add_break(BreakType::TextWrapping));
                return;
            }
            let current = element_style(element, inherited);
            for child in &element.children {
                push_runs(child, &current, runs);
            }
        }
        Node::Root { .. } => {}
    }
}

/// The formatting an element adds to what it inherits: its tag, its CSS and its colour attribute.
fn element_style(element: &Element, inherited: &RunStyle) -> RunStyle {
    let mut current = inherited.clone();
    match element.tag.as_str() {
        "strong" | "b" => current.bold = true,
        "em" | "i" => current.italics = true,
        "u" => current.underline = true,
        "s" | "del" | "strike" => current.strike = true,
        _ => {}
    }
    let style = &element.style;
    if value(style, "font-weight") == Some("bold")
        || parse_int(value(style, "font-weight")).is_some_and(|weight| weight >= 600)
    {
        current.bold = true;
    }
    if value(style, "font-style") == Some("italic") {
        current.italics = true;
    }
    if value(style, "text-decoration").is_some_and(|decoration| decoration.contains("underline")) {
        current.underline = true;
    }
    if value(style, "text-decoration").is_some_and(|decoration| decoration.contains("line-through"))
    {
        current.strike = true;
    }
    if let Some(color) =
        parse_color(value(style, "color").or_else(|| value(&element.attrs, "color")))
    {
        current.color = Some(color);
    }
    // Only when the HTML asks for a size, so a heading keeps its own.
    if let Some(size) = value(style, "font-size") {
        current.size = Some(parse_pt(Some(size), 11.0));
    }
    if let Some(family) = value(style, "font-family") {
        current.font = Some(first_font(family));
    }
    current
}

/// Text as runs, with each emoji in its own run in the emoji font. An emoji run keeps only the size.
fn push_text_runs(text: &str, style: &RunStyle, runs: &mut Vec<Run>) {
    let mut last = 0;
    if let Some(regex) = EMOJI.as_ref() {
        for found in regex.find_iter(text) {
            if found.start() > last {
                runs.push(styled_run(&text[last..found.start()], style));
            }
            let mut run = Run::new().add_text(found.as_str()).fonts(fonts(EMOJI_FONT));
            if let Some(size) = style.size {
                run = run.size(half_points(size));
            }
            runs.push(run);
            last = found.end();
        }
    }
    if last < text.len() {
        runs.push(styled_run(&text[last..], style));
    }
}

fn styled_run(text: &str, style: &RunStyle) -> Run {
    let mut run = Run::new().add_text(text);
    if style.bold {
        run = run.bold();
    }
    if style.italics {
        run = run.italic();
    }
    if style.underline {
        run = run.underline("single");
    }
    if style.strike {
        run = run.strike();
    }
    if let Some(color) = &style.color {
        run = run.color(color);
    }
    if let Some(size) = style.size {
        run = run.size(half_points(size));
    }
    if let Some(font) = &style.font {
        run = run.fonts(fonts(font));
    }
    run
}

/// Points as the half-points a run is measured in.
fn half_points(points: f64) -> usize {
    (points * 2.0).round() as usize
}

/// Every `tr` under a node, in document order, without looking inside a row.
fn find_rows(node: &Node) -> Vec<&Node> {
    match node {
        Node::Element(element) if element.tag == "tr" => vec![node],
        Node::Element(element) => element.children.iter().flat_map(find_rows).collect(),
        _ => Vec::new(),
    }
}

/// Thin grey lines on every edge of a table.
fn grid_borders() -> TableBorders {
    let line = |position| {
        TableBorder::new(position)
            .size(4)
            .color(GRID_LINE)
            .border_type(BorderType::Single)
    };
    TableBorders::new()
        .set(line(TableBorderPosition::Top))
        .set(line(TableBorderPosition::Bottom))
        .set(line(TableBorderPosition::Left))
        .set(line(TableBorderPosition::Right))
        .set(line(TableBorderPosition::InsideH))
        .set(line(TableBorderPosition::InsideV))
}

fn solid_shading(fill: &str) -> Shading {
    Shading::new().shd_type(ShdType::Clear).fill(fill)
}

/// CSS pixels as the twentieths of a point a Word cell is measured in.
fn twips(pixels: f64) -> usize {
    (pixels * 15.0).round() as usize
}

fn heading_level(tag: &str) -> Option<usize> {
    let captures = HEADING.as_ref()?.captures(tag)?;
    captures.get(1)?.as_str().parse().ok()
}

/// A non-empty CSS or attribute value, which is how JavaScript's `||` treats it.
fn value<'a>(map: &'a BTreeMap<String, String>, key: &str) -> Option<&'a str> {
    map.get(key)
        .map(String::as_str)
        .filter(|raw| !raw.is_empty())
}

/// The first font of a font list, without its quotes.
fn first_font(list: &str) -> String {
    list.split(',')
        .next()
        .unwrap_or("")
        .replace(['\'', '"'], "")
        .trim()
        .to_owned()
}

/// The integer at the start of a value, as `parseInt(value, 10)` reads it.
fn parse_int(raw: Option<&str>) -> Option<i64> {
    let trimmed = raw?.trim_start();
    let (sign, digits) = match trimmed.strip_prefix('-') {
        Some(rest) => (-1, rest),
        None => (1, trimmed.strip_prefix('+').unwrap_or(trimmed)),
    };
    let end = digits
        .find(|ch: char| !ch.is_ascii_digit())
        .unwrap_or(digits.len());
    digits[..end]
        .parse::<i64>()
        .ok()
        .map(|number| sign * number)
}

/// A border's colour and width in eighths of a point. Its style names a width in pixels or points.
fn parse_border(raw: Option<&str>) -> Option<(String, usize)> {
    let trimmed = raw?.trim();
    if trimmed.is_empty() {
        return None;
    }
    let mut color = None;
    let mut size = 4;
    for part in trimmed.split_whitespace() {
        if let Some(found) = parse_color(Some(part)) {
            color = Some(found);
        }
        if let Some(width) = parse_int(Some(part)).filter(|width| *width > 0) {
            size = width.saturating_mul(8).clamp(1, 4096) as usize;
        }
    }
    Some((color.unwrap_or_else(|| DEFAULT_BORDER.to_owned()), size))
}

/// The package bytes for an HTML document as a workbook, one sheet per table, and how many sheets it has.
pub fn xlsx_from_html(html: &str) -> Result<(Vec<u8>, usize), OfficeError> {
    let root = parse_html(html);
    let mut tables = Vec::new();
    find_tables(&root, &mut tables);
    if tables.is_empty() && !flow_text(&root).is_empty() {
        return Err(OfficeError::NoTable);
    }
    // A page without any text still gives a workbook, which needs one sheet.
    let sheets: Vec<Option<&Node>> = if tables.is_empty() {
        vec![None]
    } else {
        tables.into_iter().map(Some).collect()
    };
    let count = sheets.len();

    let mut workbook = Workbook::new();
    let mut names = SheetNames::default();
    for table in sheets {
        let named = table.and_then(|node| match node {
            Node::Element(element) => value(&element.attrs, "data-sheet")
                .or_else(|| value(&element.attrs, "id"))
                .map(str::to_owned),
            _ => None,
        });
        let worksheet = workbook.add_worksheet();
        worksheet
            .set_name(names.next(named.as_deref().unwrap_or_default()))
            .map_err(xlsx_error)?;
        write_table_sheet(worksheet, table.map_or_else(Vec::new, find_rows)).map_err(xlsx_error)?;
    }
    let bytes = workbook.save_to_buffer().map_err(xlsx_error)?;
    Ok((bytes, count))
}

/// The sheet names given out so far.
#[derive(Default)]
struct SheetNames {
    /// In lower case, as Excel takes two names that differ only in case for the same.
    taken: BTreeSet<String>,
    /// How many sheets had no name of their own.
    unnamed: usize,
}

impl SheetNames {
    /// The most characters a sheet name may have.
    const LONGEST: usize = 31;

    /// A name Excel accepts, close to `wanted` and different from the ones before it.
    fn next(&mut self, wanted: &str) -> String {
        let clean = wanted.replace(['*', '?', ':', '[', ']', '\\', '/'], " ");
        let clean = clean.replace(char::is_control, " ");
        let clean = clean.split_whitespace().collect::<Vec<_>>().join(" ");
        let clean = clean.trim_matches(['\'', ' ']);
        // Excel keeps this name for itself.
        if clean.is_empty() || clean.eq_ignore_ascii_case("history") {
            loop {
                self.unnamed += 1;
                let name = format!("Sheet{}", self.unnamed);
                if self.taken.insert(name.to_lowercase()) {
                    return name;
                }
            }
        }
        let mut name = cut_name(clean, Self::LONGEST);
        let mut number = 2;
        while !self.taken.insert(name.to_lowercase()) {
            let ending = format!(" ({number})");
            name = cut_name(clean, Self::LONGEST - ending.len()) + &ending;
            number += 1;
        }
        name
    }
}

/// The start of a name, up to `most` UTF-16 units.
fn cut_name(name: &str, most: usize) -> String {
    let mut length = 0;
    let kept = name.chars().take_while(|ch| {
        length += ch.len_utf16();
        length <= most
    });
    let kept: String = kept.collect();
    kept.trim_end_matches(['\'', ' ']).to_owned()
}

fn xlsx_error(error: rust_xlsxwriter::XlsxError) -> OfficeError {
    OfficeError::Build {
        format: "xlsx",
        message: error.to_string(),
    }
}

/// Every table under a node, in document order.
fn find_tables<'a>(node: &'a Node, out: &mut Vec<&'a Node>) {
    match node {
        Node::Element(element) if element.tag == "table" => out.push(node),
        Node::Element(element) => {
            for child in &element.children {
                find_tables(child, out);
            }
        }
        Node::Root { children } => {
            for child in children {
                find_tables(child, out);
            }
        }
        Node::Text { .. } => {}
    }
}

/// Writes the rows of one table onto a sheet: values, fonts, fills, borders, merged spans and column widths.
fn write_table_sheet(
    worksheet: &mut rust_xlsxwriter::Worksheet,
    rows: Vec<&Node>,
) -> Result<(), rust_xlsxwriter::XlsxError> {
    let mut occupied: BTreeSet<(usize, usize)> = BTreeSet::new();
    let mut max_lengths: BTreeMap<usize, usize> = BTreeMap::new();
    let mut explicit_widths: BTreeMap<usize, usize> = BTreeMap::new();

    let row_count = rows.len();
    for (row_index, tr) in rows.into_iter().enumerate() {
        let row = row_index + 1;
        let Node::Element(row_element) = tr else {
            continue;
        };
        let mut column = 1;
        for cell_node in &row_element.children {
            let Node::Element(cell) = cell_node else {
                continue;
            };
            if cell.tag != "th" && cell.tag != "td" {
                continue;
            }
            while occupied.contains(&(row, column)) {
                column += 1;
            }
            let is_header = cell.tag == "th";
            // A cell ends where the table does, or at a cell that reaches down from a row above.
            let colspan = span(cell.attrs.get("colspan")).min(MAX_COLSPAN);
            let colspan = (1..colspan)
                .find(|offset| occupied.contains(&(row, column + offset)))
                .unwrap_or(colspan);
            let rowspan = span(cell.attrs.get("rowspan")).min(row_count - row_index);
            let cell_style = &cell.style;

            let raw_text = flow_text(cell_node);
            let numeric = cell_number(&raw_text);

            let mut font_format = Format::new()
                .set_font_name(
                    value(cell_style, "font-family")
                        .map(first_font)
                        .filter(|name| !name.is_empty())
                        .unwrap_or_else(|| SHEET_FONT.to_owned()),
                )
                .set_font_size(parse_pt(
                    value(cell_style, "font-size"),
                    if is_header { 11.0 } else { 10.0 },
                ))
                .set_text_wrap()
                .set_border(FormatBorder::Thin)
                .set_border_color(Color::RGB(hex(GRID_LINE)));
            let weight = parse_int(value(cell_style, "font-weight"));
            if is_header
                || value(cell_style, "font-weight") == Some("bold")
                || weight.is_some_and(|w| w >= 600)
            {
                font_format = font_format.set_bold();
            }
            if value(cell_style, "font-style") == Some("italic") {
                font_format = font_format.set_italic();
            }
            if let Some(color) =
                parse_color(value(cell_style, "color").or_else(|| value(&cell.attrs, "color")))
            {
                font_format = font_format.set_font_color(Color::RGB(hex(&color)));
            }
            let background = value(cell_style, "background-color")
                .or_else(|| value(cell_style, "background"))
                .or_else(|| value(&cell.attrs, "bgcolor"))
                .and_then(|raw| parse_color(Some(raw)));
            if let Some(fill) = background {
                font_format = font_format.set_background_color(Color::RGB(hex(&fill)));
            } else if is_header {
                font_format = font_format.set_background_color(Color::RGB(hex(HEADER_FILL)));
            }
            let align = value(cell_style, "text-align").or_else(|| value(&cell.attrs, "align"));
            font_format = match align {
                Some("center") => font_format.set_align(FormatAlign::Center),
                Some("right") => font_format.set_align(FormatAlign::Right),
                _ if numeric.is_some() => font_format.set_align(FormatAlign::Right),
                _ => font_format.set_align(FormatAlign::Left),
            };
            font_format = font_format.set_align(FormatAlign::VerticalCenter);

            let (row0, column0) = ((row - 1) as u32, (column - 1) as u16);
            let text_length = match numeric {
                Some(number) => js_number_text(number).encode_utf16().count(),
                None => raw_text.encode_utf16().count(),
            };
            let entry = max_lengths.entry(column).or_insert(0);
            *entry = (*entry).max(text_length);
            if let Some(Width::Px { value: width }) =
                parse_width(value(cell_style, "width").or_else(|| value(&cell.attrs, "width")))
            {
                let entry = explicit_widths.entry(column).or_insert(0);
                *entry = (*entry).max((width / 7.0 + 0.5).floor() as usize);
            }

            if colspan > 1 || rowspan > 1 {
                for row_offset in 0..rowspan {
                    for column_offset in 0..colspan {
                        occupied.insert((row + row_offset, column + column_offset));
                    }
                }
                worksheet.merge_range(
                    row0,
                    column0,
                    row0 + (rowspan - 1) as u32,
                    column0 + (colspan - 1) as u16,
                    "",
                    &font_format,
                )?;
            }
            match numeric {
                Some(number) => {
                    worksheet.write_number_with_format(row0, column0, number, &font_format)?;
                }
                None => {
                    worksheet.write_string_with_format(row0, column0, &raw_text, &font_format)?;
                }
            }
            column += colspan;
        }
    }

    let max_column = max_lengths.keys().copied().max().unwrap_or(0).max(1);
    for column in 1..=max_column {
        let auto = 12.max(50.min(max_lengths.get(&column).copied().unwrap_or(0) + 3));
        let width = explicit_widths
            .get(&column)
            .copied()
            .filter(|width| *width > 0)
            .unwrap_or(auto);
        worksheet.set_column_width((column - 1) as u16, width as f64)?;
    }
    Ok(())
}

/// The most columns a cell may take up, as browsers have it.
const MAX_COLSPAN: usize = 1000;

/// A span attribute as the reference reads it: a number, or one when it is missing or not a number.
fn span(raw: Option<&String>) -> usize {
    match parse_int(raw.map(String::as_str)) {
        Some(number) if number > 0 => number as usize,
        _ => 1,
    }
}

/// A hex colour such as `D0D0D8` as the number the writer takes.
fn hex(colour: &str) -> u32 {
    u32::from_str_radix(colour, 16).unwrap_or(0)
}

/// The package bytes for an HTML document as a deck, one slide per section, and how many slides it has.
pub fn pptx_from_html(html: &str) -> Result<(Vec<u8>, usize), OfficeError> {
    let root = parse_html(html);
    let blocks = slide_blocks(&root);
    let slides: Vec<String> = blocks.iter().map(slide_xml).collect();
    let count = slides.len();
    let bytes = office_pptx::package(&slides)?;
    Ok((bytes, count))
}

/// The slide sections of a document: elements marked as slides, else groups of the top level split at each `h1` or
/// rule, else the whole document.
fn slide_blocks(root: &Node) -> Vec<Node> {
    let mut marked = Vec::new();
    find_slide_blocks(root, &mut marked);
    if !marked.is_empty() {
        return marked;
    }
    let Node::Root { children } = root else {
        return vec![root.clone()];
    };
    let mut groups: Vec<Vec<Node>> = Vec::new();
    let mut current: Vec<Node> = Vec::new();
    for child in children {
        match child {
            Node::Element(element) if element.tag == "h1" || element.tag == "hr" => {
                if !current.is_empty() {
                    groups.push(std::mem::take(&mut current));
                }
                if element.tag == "h1" {
                    current.push(child.clone());
                }
            }
            other => current.push(other.clone()),
        }
    }
    if !current.is_empty() {
        groups.push(current);
    }
    if groups.is_empty() {
        return vec![root.clone()];
    }
    groups
        .into_iter()
        .map(|children| {
            Node::Element(Element {
                tag: "section".to_owned(),
                attrs: BTreeMap::new(),
                style: BTreeMap::new(),
                children,
            })
        })
        .collect()
}

/// Every element marked as a slide, without looking inside one. The text beside them becomes slides too.
fn find_slide_blocks(node: &Node, out: &mut Vec<Node>) {
    let children = match node {
        Node::Root { children } => children,
        Node::Element(element) => &element.children,
        Node::Text { .. } => return,
    };
    let mut beside = Vec::new();
    for child in children {
        let inside = match child {
            Node::Element(element) if element.children.iter().any(has_slide) => true,
            child if is_slide(child) => false,
            child => {
                beside.push(child.clone());
                continue;
            }
        };
        push_slide(&mut beside, out);
        if inside {
            find_slide_blocks(child, out);
        } else {
            out.push(child.clone());
        }
    }
    // Without a marked slide the document is split at its headings instead.
    if !out.is_empty() {
        push_slide(&mut beside, out);
    }
}

/// Makes a slide of these nodes, unless they show no text.
fn push_slide(nodes: &mut Vec<Node>, out: &mut Vec<Node>) {
    let slide = Node::Element(Element {
        tag: "section".to_owned(),
        attrs: BTreeMap::new(),
        style: BTreeMap::new(),
        children: std::mem::take(nodes),
    });
    if !flow_text(&slide).is_empty() {
        out.push(slide);
    }
}

fn is_slide(node: &Node) -> bool {
    let Node::Element(element) = node else {
        return false;
    };
    element.tag == "section"
        || value(&element.attrs, "class").is_some_and(|class| class.contains("slide"))
        || value(&element.attrs, "data-slide").is_some()
}

fn has_slide(node: &Node) -> bool {
    match node {
        Node::Element(element) => is_slide(node) || element.children.iter().any(has_slide),
        _ => false,
    }
}

/// The formatting of one piece of slide text.
#[derive(Debug, Clone)]
struct TextStyle {
    color: String,
    font: String,
    size: f64,
    bold: bool,
    italic: bool,
}

/// One paragraph of a text box: the style it starts with, and its runs.
struct TextParagraph {
    style: TextStyle,
    runs: Vec<(String, TextStyle)>,
}

/// A table on a slide, as its rows of cells.
struct TableSpec {
    rows: Vec<Vec<CellSpec>>,
}

struct CellSpec {
    text: String,
    bold: bool,
    color: String,
    fill: Option<String>,
    size: f64,
}

/// What a slide holds while its body is walked.
struct SlideBuilder {
    y: f64,
    shapes: Vec<String>,
    body: Vec<(String, TextStyle)>,
}

const SLIDE_HEADING: &str = "111111";
const SLIDE_TEXT: &str = "333333";
const SLIDE_TABLE_TEXT: &str = "222222";
const SLIDE_TABLE_HEADER: &str = "F2F2F4";

/// The XML of one slide: its background, its title, the tables in document order, and the body text last.
fn slide_xml(block: &Node) -> String {
    let empty = BTreeMap::new();
    let (style, attrs) = match block {
        Node::Element(element) => (&element.style, &element.attrs),
        _ => (&empty, &empty),
    };
    let background = value(style, "background-color")
        .or_else(|| value(style, "background"))
        .or_else(|| value(attrs, "data-background"))
        .and_then(|raw| parse_color(Some(raw)));

    let mut slide = SlideBuilder {
        y: 0.5,
        shapes: Vec::new(),
        body: Vec::new(),
    };
    let title = find_title(block);
    if let Some(title_node) = title {
        let (title_style, title_attrs) = match title_node {
            Node::Element(element) => (&element.style, &element.attrs),
            _ => (&empty, &empty),
        };
        let text = flow_text(title_node).replace('\n', " ");
        let color =
            parse_color(value(title_style, "color").or_else(|| value(title_attrs, "color")))
                .unwrap_or_else(|| SLIDE_HEADING.to_owned());
        let title_text = TextStyle {
            color,
            font: HEADING_FONT.to_owned(),
            size: parse_pt(value(title_style, "font-size"), 26.0),
            bold: true,
            italic: false,
        };
        slide.text_box(
            0.6,
            0.5,
            8.8,
            0.8,
            &title_text,
            &[(text, title_text.clone())],
        );
        slide.y += 1.0;
    }
    slide.flow(std::slice::from_ref(block), title, None, &empty);
    if !slide.body.is_empty() {
        let height = (6.5 - slide.y).max(1.5);
        let body = std::mem::take(&mut slide.body);
        let y = slide.y;
        let first = body[0].1.clone();
        slide.text_box(0.6, y, 8.8, height, &first, &body);
    }

    let background_xml = background
        .map(|fill| {
            format!(
                r#"<p:bg><p:bgPr><a:solidFill><a:srgbClr val="{fill}"/></a:solidFill><a:effectLst/></p:bgPr></p:bg>"#
            )
        })
        .unwrap_or_default();
    let shapes: String = slide.shapes.concat();
    format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<p:sld {NS}><p:cSld>{background_xml}<p:spTree><p:nvGrpSpPr><p:cNvPr id="1" name=""/><p:cNvGrpSpPr/><p:nvPr/></p:nvGrpSpPr><p:grpSpPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="0" cy="0"/><a:chOff x="0" y="0"/><a:chExt cx="0" cy="0"/></a:xfrm></p:grpSpPr>{shapes}</p:spTree></p:cSld><p:clrMapOvr><a:masterClrMapping/></p:clrMapOvr></p:sld>"#,
        NS = office_pptx::NS,
    )
}

/// The first heading of level one or two in a block, searching the block itself first.
fn find_title(node: &Node) -> Option<&Node> {
    let Node::Element(element) = node else {
        return None;
    };
    if element.tag == "h1" || element.tag == "h2" {
        return Some(node);
    }
    element.children.iter().find_map(find_title)
}

/// How a paragraph on a slide is set apart from plain text.
#[derive(Clone, Copy, PartialEq)]
enum Line {
    Text,
    Subheading,
    Code,
    /// An item of a list, at this level.
    Item(usize),
}

impl SlideBuilder {
    /// Collects the body of a slide in document order: paragraphs, list items and the text beside them, and tables as
    /// their own frames. `level` is that of the list around the nodes, and `style` the CSS of the element around them.
    fn flow(
        &mut self,
        nodes: &[Node],
        title: Option<&Node>,
        level: Option<usize>,
        style: &BTreeMap<String, String>,
    ) {
        let mut inline: Vec<&Node> = Vec::new();
        for node in nodes {
            if is_hidden(node) || title.is_some_and(|title| std::ptr::eq(title, node)) {
                continue;
            }
            if !has_block(node) {
                inline.push(node);
                continue;
            }
            self.loose_text(&mut inline, level, style);
            match node {
                Node::Root { children } => self.flow(children, title, level, style),
                Node::Element(element) => self.block(node, element, title, level),
                Node::Text { .. } => {}
            }
        }
        self.loose_text(&mut inline, level, style);
    }

    fn loose_text(
        &mut self,
        inline: &mut Vec<&Node>,
        level: Option<usize>,
        style: &BTreeMap<String, String>,
    ) {
        let children = tidy_spaces(&std::mem::take(inline));
        let text = flow_text(&Node::Root { children });
        self.line(&text, level.map_or(Line::Text, Line::Item), style);
    }

    fn block(
        &mut self,
        node: &Node,
        element: &Element,
        title: Option<&Node>,
        level: Option<usize>,
    ) {
        let style = &element.style;
        if heading_level(&element.tag).is_some() {
            self.line(&flow_text(node), Line::Subheading, style);
            return;
        }
        match element.tag.as_str() {
            "pre" => self.line(node_text(node).trim_matches('\n'), Line::Code, style),
            "ul" | "ol" | "menu" => {
                let inside = level.map_or(0, |level| level + 1);
                self.flow(&element.children, title, Some(inside), style);
            }
            "table" => {
                for child in &element.children {
                    if let Node::Element(caption) = child
                        && caption.tag == "caption"
                    {
                        self.line(&flow_text(child), Line::Text, &caption.style);
                    }
                }
                let table = table_spec(element);
                if !table.rows.is_empty() {
                    let rows = table.rows.len();
                    self.table(0.6, self.y, 8.8, &table);
                    self.y += rows as f64 * 0.4 + 0.5;
                }
            }
            _ => self.flow(&element.children, title, level, style),
        }
    }

    fn line(&mut self, text: &str, line: Line, style: &BTreeMap<String, String>) {
        if text.trim().is_empty() {
            return;
        }
        let subheading = line == Line::Subheading;
        let formatted = TextStyle {
            color: parse_color(value(style, "color")).unwrap_or_else(|| {
                if subheading {
                    SLIDE_HEADING
                } else {
                    SLIDE_TEXT
                }
                .to_owned()
            }),
            font: value(style, "font-family")
                .map(first_font)
                .filter(|family| !family.is_empty())
                .unwrap_or_else(|| {
                    if line == Line::Code {
                        MONO_FONT
                    } else {
                        BODY_FONT
                    }
                    .to_owned()
                }),
            size: parse_pt(
                value(style, "font-size"),
                if subheading { 18.0 } else { 16.0 },
            ),
            bold: subheading || value(style, "font-weight") == Some("bold"),
            italic: value(style, "font-style") == Some("italic"),
        };
        let text = match line {
            Line::Item(level) => format!("{}• {text}\n", "    ".repeat(level)),
            _ => format!("{text}\n\n"),
        };
        self.body.push((text, formatted));
    }
}

/// The rows of a table as slide cells. Rows may sit directly under the table or one level down, as in `thead`.
fn table_spec(table: &Element) -> TableSpec {
    let mut rows = Vec::new();
    for child in &table.children {
        let Node::Element(child_element) = child else {
            continue;
        };
        let row_nodes: Vec<&Node> = if child_element.tag == "tr" {
            vec![child]
        } else {
            child_element
                .children
                .iter()
                .filter(|grand| matches!(grand, Node::Element(row) if row.tag == "tr"))
                .collect()
        };
        for row_node in row_nodes {
            let Node::Element(row) = row_node else {
                continue;
            };
            let mut cells = Vec::new();
            for cell_node in &row.children {
                let Node::Element(cell) = cell_node else {
                    continue;
                };
                if cell.tag != "th" && cell.tag != "td" {
                    continue;
                }
                let is_header = cell.tag == "th";
                let style = &cell.style;
                cells.push(CellSpec {
                    text: flow_text(cell_node),
                    bold: is_header || value(style, "font-weight") == Some("bold"),
                    color: parse_color(value(style, "color"))
                        .unwrap_or_else(|| SLIDE_TABLE_TEXT.to_owned()),
                    fill: parse_color(
                        value(style, "background-color").or_else(|| value(style, "background")),
                    )
                    .or_else(|| is_header.then(|| SLIDE_TABLE_HEADER.to_owned())),
                    size: parse_pt(
                        value(style, "font-size"),
                        if is_header { 12.0 } else { 11.0 },
                    ),
                });
            }
            if !cells.is_empty() {
                rows.push(cells);
            }
        }
    }
    TableSpec { rows }
}

impl SlideBuilder {
    /// A text box with the given paragraphs. Each piece of text keeps its own formatting.
    fn text_box(
        &mut self,
        x: f64,
        y: f64,
        width: f64,
        height: f64,
        fallback: &TextStyle,
        pieces: &[(String, TextStyle)],
    ) {
        let paragraphs = split_paragraphs(fallback, pieces);
        let body: String = paragraphs.iter().map(paragraph_xml).collect();
        let id = self.shapes.len() + 2;
        self.shapes.push(format!(
            r#"<p:sp><p:nvSpPr><p:cNvPr id="{id}" name="Text {id}"/><p:cNvSpPr txBox="1"/><p:nvPr/></p:nvSpPr><p:spPr><a:xfrm><a:off x="{x}" y="{y}"/><a:ext cx="{cx}" cy="{cy}"/></a:xfrm><a:prstGeom prst="rect"><a:avLst/></a:prstGeom><a:noFill/></p:spPr><p:txBody><a:bodyPr wrap="square" rtlCol="0" anchor="t"/><a:lstStyle/>{body}</p:txBody></p:sp>"#,
            x = office_pptx::emu(x),
            y = office_pptx::emu(y),
            cx = office_pptx::emu(width),
            cy = office_pptx::emu(height),
        ));
    }

    /// A table frame at the given place, with its columns sharing the width and rows of 0.4 inch.
    fn table(&mut self, x: f64, y: f64, width: f64, table: &TableSpec) {
        let columns = table.rows.iter().map(Vec::len).max().unwrap_or(1).max(1);
        let column_width = width / columns as f64;
        let grid: String = (0..columns)
            .map(|_| format!(r#"<a:gridCol w="{}"/>"#, office_pptx::emu(column_width)))
            .collect();
        let rows: String = table
            .rows
            .iter()
            .map(|row| {
                let cells: String = row
                    .iter()
                    .map(|cell| {
                        let style = TextStyle {
                            color: cell.color.clone(),
                            font: BODY_FONT.to_owned(),
                            size: cell.size,
                            bold: cell.bold,
                            italic: false,
                        };
                        let paragraph = if cell.text.is_empty() {
                            TextParagraph { style: style.clone(), runs: Vec::new() }
                        } else {
                            TextParagraph { style: style.clone(), runs: vec![(cell.text.clone(), style)] }
                        };
                        let fill = cell
                            .fill
                            .as_ref()
                            .map(|fill| format!(r#"<a:solidFill><a:srgbClr val="{fill}"/></a:solidFill>"#))
                            .unwrap_or_default();
                        format!(
                            r#"<a:tc><a:txBody><a:bodyPr/><a:lstStyle/>{paragraph}</a:txBody><a:tcPr>{fill}</a:tcPr></a:tc>"#,
                            paragraph = paragraph_xml(&paragraph),
                        )
                    })
                    .collect();
                format!(r#"<a:tr h="{}">{cells}</a:tr>"#, office_pptx::emu(0.4))
            })
            .collect();
        let id = self.shapes.len() + 2;
        let height = table.rows.len() as f64 * 0.4;
        self.shapes.push(format!(
            r#"<p:graphicFrame><p:nvGraphicFramePr><p:cNvPr id="{id}" name="Table {id}"/><p:cNvGraphicFramePr><a:graphicFrameLocks noGrp="1"/></p:cNvGraphicFramePr><p:nvPr/></p:nvGraphicFramePr><p:xfrm><a:off x="{x}" y="{y}"/><a:ext cx="{cx}" cy="{cy}"/></p:xfrm><a:graphic><a:graphicData uri="http://schemas.openxmlformats.org/drawingml/2006/table"><a:tbl><a:tblPr firstRow="1" bandRow="1"/><a:tblGrid>{grid}</a:tblGrid>{rows}</a:tbl></a:graphicData></a:graphic></p:graphicFrame>"#,
            x = office_pptx::emu(x),
            y = office_pptx::emu(y),
            cx = office_pptx::emu(width),
            cy = office_pptx::emu(height),
        ));
    }
}

/// The paragraph of a text box. The reference keeps every run in one paragraph and writes each line break inside a
/// run as CRLF, so a break does not start a new paragraph.
fn split_paragraphs(fallback: &TextStyle, pieces: &[(String, TextStyle)]) -> Vec<TextParagraph> {
    let style = pieces
        .first()
        .map_or_else(|| fallback.clone(), |(_, style)| style.clone());
    let runs = pieces
        .iter()
        .filter(|(text, _)| !text.is_empty())
        .map(|(text, style)| (text.replace('\n', "\r\n"), style.clone()))
        .collect();
    vec![TextParagraph { style, runs }]
}

/// A paragraph as DrawingML: its runs, or only its end mark when it is empty.
fn paragraph_xml(paragraph: &TextParagraph) -> String {
    if paragraph.runs.is_empty() {
        return format!(
            r#"<a:p><a:endParaRPr lang="en-US" sz="{}"/></a:p>"#,
            (paragraph.style.size * 100.0).round() as i64
        );
    }
    let runs: String = paragraph
        .runs
        .iter()
        .map(|(text, style)| {
            let bold = if style.bold { r#" b="1""# } else { "" };
            let italic = if style.italic { r#" i="1""# } else { "" };
            format!(
                r#"<a:r><a:rPr lang="en-US" sz="{size}"{bold}{italic}><a:solidFill><a:srgbClr val="{color}"/></a:solidFill><a:latin typeface="{font}"/></a:rPr><a:t>{text}</a:t></a:r>"#,
                size = (style.size * 100.0).round() as i64,
                color = style.color,
                font = escape_xml(&style.font),
                text = escape_xml(text),
            )
        })
        .collect();
    format!("<a:p>{runs}</a:p>")
}

#[cfg(test)]
mod tests;
