//! What the agent sees of a page: an accessibility snapshot with refs (e1, e2, ...), text read from a
//! ref, and screenshots whose points map back onto the page.

use std::collections::{HashMap, HashSet};
use std::sync::{Mutex, MutexGuard, PoisonError};

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use serde_json::{Value, json};

use super::cdp::{Cdp, CdpError};
use super::pages;

const INTERACTIVE: &[&str] = &[
    "button",
    "link",
    "textbox",
    "searchbox",
    "combobox",
    "checkbox",
    "radio",
    "switch",
    "menuitem",
    "tab",
    "option",
    "slider",
    "spinbutton",
    "listbox",
    "heading",
];
const DIALOGS: &[&str] = &["dialog", "alertdialog"];
/// The parts of a page that get a ref when the page is too long to list whole, so `scope` can name one.
const PARTS: &[&str] = &[
    "dialog",
    "alertdialog",
    "main",
    "navigation",
    "search",
    "form",
    "region",
    "complementary",
    "banner",
    "contentinfo",
];
const MAX_REFS: usize = 200;
const MAX_PARTS: usize = 12;
const MAX_NAME: usize = 80;
/// Deeper than any real page nests, so a tree that loops cannot hold up a snapshot.
const MAX_DEPTH: usize = 2000;
const NO_BOX: &str = "That element has no box on the screen.";
/// Chrome refuses taller captures, so a full-page shot stops here.
const MAX_FULL_HEIGHT: f64 = 16_384.0;
const CLEAR_MARKS: &str =
    "document.querySelectorAll('[data-draggy-marks=\"1\"]').forEach((node) => node.remove())";

/// A failure the pane reports as `{ ok: false, error }`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Fail {
    pub code: &'static str,
    pub message: String,
}

impl Fail {
    pub fn new(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }

    pub fn reply(&self) -> Value {
        // An empty message takes the table's text for the code.
        if self.message.is_empty() {
            return pages::failure(self.code, None);
        }
        pages::failure(self.code, Some(&self.message))
    }
}

impl From<CdpError> for Fail {
    fn from(error: CdpError) -> Self {
        Fail::new("script_failed", error.0)
    }
}

/// One element of the last snapshot: its DOM node and what the page calls it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub backend_id: i64,
    pub role: String,
    pub name: String,
}

/// The refs given out for one page since its last whole snapshot.
#[derive(Debug, Clone, Default)]
struct RefTable {
    /// The loader id of the page, which changes with every navigation to another document.
    page: String,
    entries: HashMap<String, Entry>,
    refs: HashMap<i64, String>,
}

impl RefTable {
    /// The ref of an element. One that has a ref keeps it, so refs the model already knows stay right.
    fn give(&mut self, node: &AxNode) -> String {
        let next = format!("e{}", self.entries.len() + 1);
        let reference = self.refs.entry(node.backend_id).or_insert(next).clone();
        self.entries.insert(
            reference.clone(),
            Entry {
                backend_id: node.backend_id,
                role: node.role.to_owned(),
                name: node.name.clone(),
            },
        );
        reference
    }
}

/// The arguments of browser_snapshot. Without any, the whole page is listed and numbered anew.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SnapshotOptions {
    /// The ref of the element to look inside.
    pub scope: Option<String>,
    /// List only what has no ref yet.
    pub more: bool,
}

impl SnapshotOptions {
    pub fn from_value(raw: Option<&Value>) -> Self {
        let field = |name: &str| raw.and_then(|raw| raw.get(name));
        Self {
            scope: field("scope")
                .and_then(Value::as_str)
                .filter(|text| !text.is_empty())
                .map(str::to_owned),
            more: field("more").and_then(Value::as_bool).unwrap_or(false),
        }
    }
}

/// One element of the accessibility tree that a snapshot can give a ref.
struct AxNode<'a> {
    id: &'a str,
    backend_id: i64,
    role: &'a str,
    name: String,
}

/// The accessibility tree as the page reports it: a flat list whose nodes name their children.
struct AxTree<'a> {
    nodes: &'a [Value],
    parents: HashMap<&'a str, &'a str>,
}

impl<'a> AxTree<'a> {
    fn of(reply: &'a Value) -> Self {
        let nodes = reply
            .get("nodes")
            .and_then(Value::as_array)
            .map_or(&[][..], Vec::as_slice);
        let mut parents = HashMap::new();
        for node in nodes {
            let children = node.get("childIds").and_then(Value::as_array);
            for child in children.into_iter().flatten().filter_map(Value::as_str) {
                parents.insert(child, node_id(node));
            }
        }
        Self { nodes, parents }
    }

    /// The elements with one of `roles` that the page does not hide, in the order of the tree.
    fn with_role(&self, roles: &[&str]) -> impl Iterator<Item = AxNode<'a>> {
        self.nodes.iter().filter_map(move |node| {
            let role = node.pointer("/role/value").and_then(Value::as_str)?;
            let hidden = node.get("ignored").and_then(Value::as_bool);
            if hidden == Some(true) || !roles.contains(&role) {
                return None;
            }
            Some(AxNode {
                id: node_id(node),
                backend_id: node.get("backendDOMNodeId").and_then(Value::as_i64)?,
                role,
                name: ax_text(node, "name").chars().take(MAX_NAME).collect(),
            })
        })
    }

    fn id_of(&self, backend_id: i64) -> Option<&'a str> {
        self.nodes
            .iter()
            .find(|node| node.get("backendDOMNodeId").and_then(Value::as_i64) == Some(backend_id))
            .map(node_id)
    }

    /// What an element lies in, from its parent up.
    fn above(&self, id: &str) -> impl Iterator<Item = &'a str> {
        std::iter::successors(self.parents.get(id).copied(), |id| {
            self.parents.get(id).copied()
        })
        .take(MAX_DEPTH)
    }

    fn is_inside(&self, id: &str, root: &str) -> bool {
        self.above(id).any(|above| above == root)
    }
}

fn node_id(node: &Value) -> &str {
    node.get("nodeId")
        .and_then(Value::as_str)
        .unwrap_or_default()
}

/// Identifies the document on screen. Element ids can repeat after a navigation, so refs count for one document.
async fn loader_id(cdp: &impl Cdp) -> String {
    cdp.call("Page.getFrameTree", json!({}))
        .await
        .ok()
        .and_then(|tree| {
            tree.pointer("/frameTree/frame/loaderId")
                .and_then(Value::as_str)
                .map(str::to_owned)
        })
        .unwrap_or_default()
}

/// What to tell the model about a listing that is not complete or came out empty. It holds no text of the page.
fn note(
    options: &SnapshotOptions,
    listed: usize,
    left_out: usize,
    has_parts: bool,
) -> Option<String> {
    if left_out > 0 {
        let by_part = if has_parts {
            ", or with scope set to the ref of a part at the end of the list for what is inside it"
        } else {
            ""
        };
        return Some(format!(
            "Elements left out: {left_out}. Call browser_snapshot with more set to true for the next ones{by_part}."
        ));
    }
    match (&options.scope, options.more) {
        _ if listed > 0 => None,
        (Some(scope), false) => Some(format!("There is nothing to list inside {scope}.")),
        (_, true) => Some("There is nothing left to list.".to_owned()),
        (None, false) => None,
    }
}

fn stale(reference: &str) -> Fail {
    Fail::new(
        "stale_ref",
        format!("{reference} is not on the page any more. Call browser_snapshot again."),
    )
}

/// Holds the refs given out for the page and the size of the last viewport screenshot.
#[derive(Default)]
pub struct Observer {
    table: Mutex<RefTable>,
    shot: Mutex<Option<ShotMetrics>>,
}

/// The last viewport screenshot: its size in image pixels and its CSS-to-image scale.
#[derive(Debug, Clone, Copy, PartialEq)]
struct ShotMetrics {
    img_width: f64,
    img_height: f64,
    scale: f64,
}

/// What a screenshot covers.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum ScreenshotMode {
    #[default]
    Viewport,
    Full,
    Element,
}

/// The arguments of browser_screenshot.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ScreenshotOptions {
    pub mode: ScreenshotMode,
    pub reference: Option<String>,
    pub marks: bool,
}

impl ScreenshotOptions {
    pub fn from_value(raw: Option<&Value>) -> Result<Self, Fail> {
        let Some(raw) = raw.filter(|raw| !raw.is_null()) else {
            return Ok(Self::default());
        };
        let mode = match raw.get("mode").and_then(Value::as_str) {
            None | Some("") | Some("viewport") => ScreenshotMode::Viewport,
            Some("full") => ScreenshotMode::Full,
            Some("element") => ScreenshotMode::Element,
            Some(other) => {
                return Err(Fail::new(
                    "invalid_input",
                    format!("mode must be viewport, full or element, not {other}."),
                ));
            }
        };
        let reference = raw
            .get("ref")
            .and_then(Value::as_str)
            .filter(|text| !text.is_empty())
            .map(str::to_owned);
        if mode == ScreenshotMode::Element && !reference.as_deref().is_some_and(is_ref) {
            return Err(Fail::new(
                "invalid_input",
                "mode element needs a ref from browser_snapshot, such as e3.",
            ));
        }
        Ok(Self {
            mode,
            reference,
            marks: raw.get("marks").and_then(Value::as_bool).unwrap_or(false),
        })
    }
}

/// Width and height from the IHDR chunk at the start of a base64 PNG.
fn png_dimensions(base64_data: &str) -> Option<(u32, u32)> {
    let head: String = base64_data
        .chars()
        .filter(|character| !character.is_whitespace())
        .take(32)
        .collect();
    let bytes = STANDARD.decode(head).ok()?;
    if bytes.len() < 24 || &bytes[..8] != b"\x89PNG\r\n\x1a\n" || &bytes[12..16] != b"IHDR" {
        return None;
    }
    let width = u32::from_be_bytes(bytes[16..20].try_into().ok()?);
    let height = u32::from_be_bytes(bytes[20..24].try_into().ok()?);
    (width > 0 && height > 0).then_some((width, height))
}

/// The left, top, width and height of a box model's border quad, or its content quad.
fn box_bounds(model: &Value) -> Option<(f64, f64, f64, f64)> {
    let quad: Vec<f64> = ["/model/border", "/model/content"]
        .iter()
        .find_map(|path| model.pointer(path).and_then(Value::as_array))?
        .iter()
        .filter_map(Value::as_f64)
        .collect();
    if quad.len() != 8 {
        return None;
    }
    let xs = [quad[0], quad[2], quad[4], quad[6]];
    let ys = [quad[1], quad[3], quad[5], quad[7]];
    let left = xs.iter().copied().fold(f64::INFINITY, f64::min);
    let top = ys.iter().copied().fold(f64::INFINITY, f64::min);
    let right = xs.iter().copied().fold(f64::NEG_INFINITY, f64::max);
    let bottom = ys.iter().copied().fold(f64::NEG_INFINITY, f64::max);
    Some((left, top, right - left, bottom - top))
}

fn metric(metrics: &Value, path: &str) -> f64 {
    metrics.pointer(path).and_then(Value::as_f64).unwrap_or(0.0)
}

/// A script that draws a numbered badge over each `(ref, left, top, width, height)` box.
fn marks_script(boxes: &[(String, f64, f64, f64, f64)]) -> String {
    let marks: Vec<Value> = boxes
        .iter()
        .map(|(reference, left, top, width, height)| {
            json!({ "r": reference, "x": left, "y": top, "w": width, "h": height })
        })
        .collect();
    format!(
        "(() => {{ const root = document.createElement('div'); root.setAttribute('data-draggy-marks', '1'); \
         root.style.cssText = 'position:fixed;inset:0;pointer-events:none;z-index:2147483647'; \
         for (const mark of {marks}) {{ const frame = document.createElement('div'); \
         frame.style.cssText = `position:absolute;left:${{mark.x}}px;top:${{mark.y}}px;width:${{mark.w}}px;height:${{mark.h}}px;outline:2px solid #e11d48`; \
         const badge = document.createElement('span'); badge.textContent = mark.r; \
         badge.style.cssText = 'position:absolute;left:0;top:0;background:#e11d48;color:#fff;font:bold 11px/14px sans-serif;padding:0 3px'; \
         frame.appendChild(badge); root.appendChild(frame); }} \
         (document.documentElement || document.body).appendChild(root); return true; }})()",
        marks = Value::Array(marks)
    )
}

/// The JS object behind a DOM node, for the scripts that need the element itself.
pub async fn object_of(cdp: &impl Cdp, backend_id: i64) -> Result<String, Fail> {
    let resolved = cdp
        .call("DOM.resolveNode", json!({ "backendNodeId": backend_id }))
        .await?;
    resolved
        .pointer("/object/objectId")
        .and_then(Value::as_str)
        .map(str::to_owned)
        .ok_or_else(|| {
            Fail::new(
                "element_not_found",
                "That element is no longer on the page.",
            )
        })
}

/// True for a ref such as `e12`.
pub fn is_ref(text: &str) -> bool {
    text.len() > 1 && text.starts_with('e') && text[1..].bytes().all(|b| b.is_ascii_digit())
}

/// An integer from a JSON number or a numeric string, or None.
pub fn parse_int(value: &Value) -> Option<i64> {
    match value {
        Value::Number(n) => n.as_i64().or_else(|| n.as_f64().map(|f| f.trunc() as i64)),
        Value::String(s) => s.trim().parse().ok(),
        _ => None,
    }
}

fn ax_text(node: &Value, key: &str) -> String {
    node.get(key)
        .and_then(|v| v.get("value"))
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned()
}

fn page_url(value: Result<Value, CdpError>) -> String {
    value
        .ok()
        .and_then(|v| v.as_str().map(str::to_owned))
        .unwrap_or_default()
}

impl Observer {
    fn refs(&self) -> MutexGuard<'_, RefTable> {
        self.table.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Reads the accessibility tree and numbers its interactive elements e1, e2, ... A long page is listed up to
    /// `MAX_REFS`, what is in an open dialog first, and `note` tells the model how to get the rest.
    pub async fn snapshot(&self, cdp: &impl Cdp, options: SnapshotOptions) -> Result<Value, Fail> {
        let page = loader_id(cdp).await;
        let mut table = if options == SnapshotOptions::default() {
            RefTable::default()
        } else {
            Some(self.refs().clone())
                .filter(|known| known.page == page)
                .unwrap_or_default()
        };
        table.page = page;

        let reply = cdp.call("Accessibility.getFullAXTree", json!({})).await?;
        let tree = AxTree::of(&reply);
        let scope = match &options.scope {
            Some(reference) => {
                let root = table
                    .entries
                    .get(reference)
                    .and_then(|entry| tree.id_of(entry.backend_id));
                Some(root.ok_or_else(|| stale(reference))?)
            }
            None => None,
        };
        let dialogs: HashSet<&str> = tree.with_role(DIALOGS).map(|node| node.id).collect();
        let is_wanted = |node: &AxNode| scope.is_none_or(|root| tree.is_inside(node.id, root));

        let mut wanted: Vec<AxNode> = tree
            .with_role(INTERACTIVE)
            .filter(is_wanted)
            .filter(|node| !(options.more && table.refs.contains_key(&node.backend_id)))
            .collect();
        if wanted.len() > MAX_REFS {
            wanted.sort_by_key(|node| !tree.above(node.id).any(|id| dialogs.contains(id)));
        }
        let rest = wanted.split_off(wanted.len().min(MAX_REFS));
        let mut lines: Vec<String> = wanted
            .iter()
            .map(|node| format!("{} {} \"{}\"", table.give(node), node.role, node.name))
            .collect();
        let listed = lines.len();
        let left_out: Vec<AxNode> = rest
            .into_iter()
            .filter(|node| !table.refs.contains_key(&node.backend_id))
            .collect();

        let mut has_parts = false;
        if !left_out.is_empty() {
            let mut inside: HashMap<&str, usize> = HashMap::new();
            for id in left_out.iter().flat_map(|node| tree.above(node.id)) {
                *inside.entry(id).or_default() += 1;
            }
            let mut parts: Vec<AxNode> = tree
                .with_role(PARTS)
                .filter(|node| scope != Some(node.id) && is_wanted(node))
                .filter(|node| dialogs.contains(node.id) || inside.contains_key(node.id))
                .collect();
            parts.sort_by_key(|node| !dialogs.contains(node.id));
            parts.truncate(MAX_PARTS);
            has_parts = !parts.is_empty();
            for part in &parts {
                let hidden = match inside.get(part.id) {
                    Some(count) => format!(" ({count} not listed)"),
                    None => String::new(),
                };
                let reference = table.give(part);
                lines.push(format!(
                    "{reference} {} \"{}\"{hidden}",
                    part.role, part.name
                ));
            }
        }
        *self.refs() = table;

        let mut out = json!({
            "ok": true,
            "title": pages::title(cdp).await,
            "url": page_url(pages::evaluate(cdp, "location.href").await),
            "text": lines.join("\n"),
            "total": listed + left_out.len(),
            "omitted": left_out.len(),
        });
        if let Some(note) = note(&options, listed, left_out.len(), has_parts) {
            out["note"] = json!(note);
        }
        Ok(out)
    }

    /// The entry behind a ref, after checking the element is still in the page.
    pub async fn resolve(&self, cdp: &impl Cdp, reference: &str) -> Result<Entry, Fail> {
        let entry = self
            .refs()
            .entries
            .get(reference)
            .cloned()
            .ok_or_else(|| stale(reference))?;
        let described = cdp
            .call(
                "DOM.describeNode",
                json!({ "backendNodeId": entry.backend_id }),
            )
            .await
            .map_err(|_| stale(reference))?;
        if described.get("node").is_none() {
            return Err(stale(reference));
        }
        Ok(entry)
    }

    /// The centre of a ref's box, after scrolling it into view.
    pub async fn point_of(&self, cdp: &impl Cdp, reference: &str) -> Result<(f64, f64), Fail> {
        let entry = self.resolve(cdp, reference).await?;
        let id = json!({ "backendNodeId": entry.backend_id });
        let _ = cdp.call("DOM.scrollIntoViewIfNeeded", id.clone()).await;
        let model = cdp
            .call("DOM.getBoxModel", id)
            .await
            .map_err(|_| Fail::new("element_not_found", NO_BOX))?;
        let quad: Vec<f64> = model
            .pointer("/model/content")
            .and_then(Value::as_array)
            .map(|a| a.iter().filter_map(Value::as_f64).collect())
            .unwrap_or_default();
        if quad.len() != 8 {
            return Err(Fail::new("element_not_found", NO_BOX));
        }
        Ok((
            (quad[0] + quad[2] + quad[4] + quad[6]) / 4.0,
            (quad[1] + quad[3] + quad[5] + quad[7]) / 4.0,
        ))
    }

    /// The text a ref shows, as the page reports it.
    pub async fn text_of(&self, cdp: &impl Cdp, reference: &str) -> Result<String, Fail> {
        let entry = self.resolve(cdp, reference).await?;
        let resolved = cdp
            .call(
                "DOM.resolveNode",
                json!({ "backendNodeId": entry.backend_id }),
            )
            .await?;
        let object = resolved
            .pointer("/object/objectId")
            .and_then(Value::as_str)
            .ok_or_else(|| {
                Fail::new(
                    "element_not_found",
                    "That element is no longer on the page.",
                )
            })?;
        let reply = cdp
            .call(
                "Runtime.callFunctionOn",
                json!({
                    "objectId": object,
                    "functionDeclaration": "function() { return this.innerText || this.value || this.textContent || ''; }",
                    "returnByValue": true,
                }),
            )
            .await?;
        Ok(reply
            .pointer("/result/value")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned())
    }

    /// Draws each ref that is on screen over the viewport, but not those of whole parts. True when it drew any.
    async fn draw_marks(&self, cdp: &impl Cdp, width: f64, height: f64) -> bool {
        let mut entries: Vec<(String, i64)> = self
            .refs()
            .entries
            .iter()
            .filter(|(_, entry)| INTERACTIVE.contains(&entry.role.as_str()))
            .map(|(reference, entry)| (reference.clone(), entry.backend_id))
            .collect();
        entries.sort_by_key(|(reference, _)| reference[1..].parse::<u32>().unwrap_or(u32::MAX));
        let mut boxes = Vec::new();
        for (reference, backend_id) in entries {
            let Ok(model) = cdp
                .call("DOM.getBoxModel", json!({ "backendNodeId": backend_id }))
                .await
            else {
                continue;
            };
            let Some((left, top, box_width, box_height)) = box_bounds(&model) else {
                continue;
            };
            let on_screen = box_width > 0.0
                && box_height > 0.0
                && left < width
                && top < height
                && left + box_width > 0.0
                && top + box_height > 0.0;
            if on_screen {
                boxes.push((reference, left, top, box_width, box_height));
            }
        }
        if boxes.is_empty() {
            return false;
        }
        let _ = pages::evaluate(cdp, &marks_script(&boxes)).await;
        true
    }

    /// A PNG of the viewport, the whole page or one element. A viewport shot is remembered so a point
    /// in it maps back onto the page.
    pub async fn screenshot(
        &self,
        cdp: &impl Cdp,
        options: ScreenshotOptions,
    ) -> Result<Value, Fail> {
        let dpr = device_pixel_ratio(cdp).await;
        let mut marked = false;
        let (css_width, css_height, params) = match options.mode {
            ScreenshotMode::Viewport => {
                let metrics = cdp.call("Page.getLayoutMetrics", json!({})).await?;
                let width = metric(&metrics, "/cssVisualViewport/clientWidth");
                let height = metric(&metrics, "/cssVisualViewport/clientHeight");
                let page_x = metric(&metrics, "/cssVisualViewport/pageX");
                let page_y = metric(&metrics, "/cssVisualViewport/pageY");
                if options.marks {
                    marked = self.draw_marks(cdp, width, height).await;
                }
                let mut params = json!({ "format": "png" });
                // Clip to the visual viewport so a classic scrollbar never skews the image size.
                if width > 0.0 && height > 0.0 {
                    params["clip"] = json!({
                        "x": page_x, "y": page_y, "width": width, "height": height, "scale": 1,
                    });
                }
                (width, height, params)
            }
            ScreenshotMode::Full => {
                let metrics = cdp.call("Page.getLayoutMetrics", json!({})).await?;
                let width = metric(&metrics, "/cssContentSize/width");
                let max_css_height = (MAX_FULL_HEIGHT / dpr).floor().max(1.0);
                let height = metric(&metrics, "/cssContentSize/height").min(max_css_height);
                let mut params = json!({ "format": "png", "captureBeyondViewport": true });
                if width > 0.0 && height > 0.0 {
                    params["clip"] =
                        json!({ "x": 0.0, "y": 0.0, "width": width, "height": height, "scale": 1 });
                }
                (width, height, params)
            }
            ScreenshotMode::Element => {
                let reference = options.reference.as_deref().unwrap_or_default();
                let entry = self.resolve(cdp, reference).await?;
                let id = json!({ "backendNodeId": entry.backend_id });
                let _ = cdp.call("DOM.scrollIntoViewIfNeeded", id.clone()).await;
                let model = cdp
                    .call("DOM.getBoxModel", id)
                    .await
                    .map_err(|_| Fail::new("element_not_found", NO_BOX))?;
                let Some((left, top, width, height)) = box_bounds(&model)
                    .filter(|(_, _, width, height)| *width > 0.0 && *height > 0.0)
                else {
                    return Err(Fail::new("element_not_found", NO_BOX));
                };
                // The scroll moved the page, so its offset is read after scrolling.
                let scrolled = cdp.call("Page.getLayoutMetrics", json!({})).await?;
                let page_x = metric(&scrolled, "/cssVisualViewport/pageX");
                let page_y = metric(&scrolled, "/cssVisualViewport/pageY");
                let clip = json!({
                    "x": page_x + left, "y": page_y + top, "width": width, "height": height, "scale": 1,
                });
                (
                    width,
                    height,
                    json!({ "format": "png", "captureBeyondViewport": true, "clip": clip }),
                )
            }
        };
        let shot = cdp.call("Page.captureScreenshot", params).await;
        if marked {
            let _ = pages::evaluate(cdp, CLEAR_MARKS).await;
        }
        let shot = shot?;
        let Some(data) = shot.get("data").and_then(Value::as_str) else {
            return Err(Fail::new(
                "screenshot_failed",
                "The page would not take a screenshot.",
            ));
        };
        let parsed = png_dimensions(data);
        let (img_width, img_height) = parsed.map_or(
            ((css_width * dpr).round(), (css_height * dpr).round()),
            |(png_width, png_height)| (f64::from(png_width), f64::from(png_height)),
        );
        *self
            .shot
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) =
            (options.mode == ScreenshotMode::Viewport).then_some(ShotMetrics {
                img_width,
                img_height,
                scale: dpr,
            });
        Ok(json!({
            "ok": true,
            "data": data,
            "width": img_width,
            "height": img_height,
            "cssWidth": css_width,
            "cssHeight": css_height,
            "scale": dpr,
            "url": page_url(pages::evaluate(cdp, "location.href").await),
        }))
    }

    /// Maps a point in the last viewport screenshot, in image pixels, onto the page in CSS pixels.
    pub fn shot_point(&self, x: f64, y: f64) -> Result<(f64, f64), Fail> {
        let shot = *self
            .shot
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let Some(shot) = shot else {
            return Err(Fail::new(
                "invalid_input",
                "Take a viewport screenshot first, then click at its x and y.",
            ));
        };
        if !(0.0..=shot.img_width).contains(&x) || !(0.0..=shot.img_height).contains(&y) {
            return Err(Fail::new(
                "invalid_input",
                "That point is outside the last screenshot.",
            ));
        }
        let scale = if shot.scale > 0.0 { shot.scale } else { 1.0 };
        Ok((x / scale, y / scale))
    }
}

/// The page's device pixel ratio, or 1 when the page will not say.
async fn device_pixel_ratio(cdp: &impl Cdp) -> f64 {
    pages::evaluate(cdp, "window.devicePixelRatio || 1")
        .await
        .ok()
        .and_then(|ratio| ratio.as_f64())
        .filter(|ratio| ratio.is_finite() && *ratio > 0.0)
        .unwrap_or(1.0)
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::super::cdp::fake::FakeCdp;
    use super::*;

    fn tree() -> Value {
        json!({ "nodes": [
            { "nodeId": "1", "role": { "value": "RootWebArea" }, "name": { "value": "Shop" }, "backendDOMNodeId": 1 },
            { "nodeId": "2", "role": { "value": "button" }, "name": { "value": "Buy now" }, "backendDOMNodeId": 7 },
            { "nodeId": "3", "role": { "value": "generic" }, "name": { "value": "" }, "backendDOMNodeId": 8 },
            { "nodeId": "4", "role": { "value": "link" }, "name": { "value": "Home" }, "backendDOMNodeId": 9, "ignored": true },
            { "nodeId": "5", "role": { "value": "link" }, "name": { "value": "Help" }, "backendDOMNodeId": 10 },
        ]})
    }

    #[tokio::test]
    async fn snapshot_numbers_interactive_elements_only() {
        let cdp = FakeCdp::default();
        cdp.answer("Accessibility.getFullAXTree", tree());
        let out = Observer::default()
            .snapshot(&cdp, SnapshotOptions::default())
            .await
            .unwrap();
        assert_eq!(out["text"], "e1 button \"Buy now\"\ne2 link \"Help\"");
        assert_eq!(out["total"], 2);
        assert_eq!(out["omitted"], 0);
    }

    fn ax(id: usize, role: &str, name: &str, children: &[usize]) -> Value {
        let children: Vec<String> = children.iter().map(usize::to_string).collect();
        json!({ "nodeId": id.to_string(), "role": { "value": role }, "name": { "value": name },
                "backendDOMNodeId": id, "childIds": children })
    }

    /// A page of 450 links in its main part, after a menu of two, with an open dialog of two buttons at its very end.
    fn long_page(loader: &str) -> FakeCdp {
        let links: Vec<usize> = (1000..1450).collect();
        let mut nodes = vec![
            ax(1, "RootWebArea", "News", &[2, 3, 4]),
            ax(2, "navigation", "Menu", &[21, 22]),
            ax(3, "main", "", &links),
            ax(4, "generic", "", &[5]),
            ax(5, "dialog", "Cookies", &[51, 52]),
            ax(21, "link", "Home", &[]),
            ax(22, "link", "Sport", &[]),
        ];
        nodes.extend(
            links
                .iter()
                .map(|id| ax(*id, "link", &format!("Story {id}"), &[])),
        );
        nodes.push(ax(51, "button", "Accept", &[]));
        nodes.push(ax(52, "button", "Refuse", &[]));
        let cdp = FakeCdp::default();
        cdp.answer("Accessibility.getFullAXTree", json!({ "nodes": nodes }));
        cdp.answer(
            "Page.getFrameTree",
            json!({ "frameTree": { "frame": { "loaderId": loader } } }),
        );
        cdp
    }

    async fn look(observer: &Observer, cdp: &FakeCdp, raw: Value) -> (Vec<String>, Value) {
        let out = observer
            .snapshot(cdp, SnapshotOptions::from_value(Some(&raw)))
            .await
            .unwrap();
        let lines = out["text"].as_str().unwrap().lines().map(str::to_owned);
        (lines.collect(), out)
    }

    #[tokio::test]
    async fn an_open_dialog_comes_first_on_a_page_too_long_to_list() {
        let (lines, out) = look(&Observer::default(), &long_page("a"), json!({})).await;
        assert_eq!(lines[0], "e1 button \"Accept\"");
        assert_eq!(lines[1], "e2 button \"Refuse\"");
        assert_eq!(lines[2], "e3 link \"Home\"");
        assert_eq!(
            lines[MAX_REFS..],
            ["e201 dialog \"Cookies\"", "e202 main \"\" (254 not listed)"]
        );
        assert_eq!((&out["total"], &out["omitted"]), (&json!(454), &json!(254)));
        assert_eq!(
            out["note"],
            "Elements left out: 254. Call browser_snapshot with more set to true for the next ones, or with scope set to the ref of a part at the end of the list for what is inside it."
        );
    }

    #[tokio::test]
    async fn more_reaches_every_element_once_and_keeps_the_refs_before_it() {
        let (observer, cdp) = (Observer::default(), long_page("a"));
        let mut names = HashSet::new();
        let mut raw = json!({});
        for left_out in [254, 54, 0] {
            let (lines, out) = look(&observer, &cdp, raw).await;
            assert_eq!(out["omitted"], left_out);
            let elements = lines.iter().take(MAX_REFS);
            for line in elements {
                let (_, name) = line.split_once(' ').unwrap();
                assert!(names.insert(name.to_owned()), "{line} came twice");
            }
            raw = json!({ "more": true });
        }
        assert_eq!(names.len(), 454);
        assert_eq!(observer.refs().entries["e1"].name, "Accept");
        let (lines, out) = look(&observer, &cdp, json!({ "more": true })).await;
        assert!(lines.is_empty());
        assert_eq!(out["note"], "There is nothing left to list.");
    }

    #[tokio::test]
    async fn scope_lists_only_what_is_inside_an_element() {
        let (observer, cdp) = (Observer::default(), long_page("a"));
        look(&observer, &cdp, json!({})).await;
        // What is listed already keeps its ref.
        let (lines, out) = look(&observer, &cdp, json!({ "scope": "e201" })).await;
        assert_eq!(lines, ["e1 button \"Accept\"", "e2 button \"Refuse\""]);
        assert_eq!((&out["total"], out.get("note")), (&json!(2), None));

        let (lines, out) = look(&observer, &cdp, json!({ "scope": "e202", "more": true })).await;
        assert_eq!(lines[0], "e203 link \"Story 1196\"");
        assert_eq!((lines.len(), &out["omitted"]), (200, &json!(54)));

        let (_, out) = look(&observer, &cdp, json!({ "scope": "e1" })).await;
        assert_eq!(out["note"], "There is nothing to list inside e1.");
    }

    #[tokio::test]
    async fn refs_of_another_document_are_never_built_on() {
        let observer = Observer::default();
        look(&observer, &long_page("a"), json!({})).await;
        // The same ids, but another page.
        let next = long_page("b");
        let scoped = SnapshotOptions::from_value(Some(&json!({ "scope": "e201" })));
        let err = observer.snapshot(&next, scoped).await.unwrap_err();
        assert_eq!(err.code, "stale_ref");
        let (lines, _) = look(&observer, &next, json!({ "more": true })).await;
        assert_eq!(lines[0], "e1 button \"Accept\"");
    }

    #[tokio::test]
    async fn a_ref_missing_from_the_page_is_stale() {
        let cdp = FakeCdp::default();
        cdp.answer("Accessibility.getFullAXTree", tree());
        let observer = Observer::default();
        observer
            .snapshot(&cdp, SnapshotOptions::default())
            .await
            .unwrap();
        cdp.fail("DOM.describeNode", "No node with given id");
        let err = observer.resolve(&cdp, "e1").await.unwrap_err();
        assert_eq!(err.code, "stale_ref");
    }

    #[tokio::test]
    async fn an_unknown_ref_is_stale() {
        let err = Observer::default()
            .resolve(&FakeCdp::default(), "e9")
            .await
            .unwrap_err();
        assert_eq!(err.code, "stale_ref");
    }

    #[tokio::test]
    async fn point_is_the_centre_of_the_box() {
        let cdp = FakeCdp::default();
        cdp.answer("Accessibility.getFullAXTree", tree());
        cdp.answer("DOM.describeNode", json!({ "node": {} }));
        cdp.answer(
            "DOM.getBoxModel",
            json!({ "model": { "content": [10.0, 20.0, 30.0, 20.0, 30.0, 40.0, 10.0, 40.0] } }),
        );
        let observer = Observer::default();
        observer
            .snapshot(&cdp, SnapshotOptions::default())
            .await
            .unwrap();
        assert_eq!(observer.point_of(&cdp, "e1").await.unwrap(), (20.0, 30.0));
    }

    #[test]
    fn click_point_needs_a_screenshot_first() {
        assert_eq!(
            Observer::default().shot_point(5.0, 5.0).unwrap_err().code,
            "invalid_input"
        );
    }

    /// A base64 PNG whose header says `width` x `height`.
    fn png(width: u32, height: u32) -> String {
        let mut bytes = b"\x89PNG\r\n\x1a\n\0\0\0\x0dIHDR".to_vec();
        bytes.extend_from_slice(&width.to_be_bytes());
        bytes.extend_from_slice(&height.to_be_bytes());
        bytes.extend_from_slice(&[8, 6, 0, 0, 0]);
        STANDARD.encode(bytes)
    }

    fn viewport(page_x: f64, page_y: f64) -> Value {
        json!({
            "cssVisualViewport": { "clientWidth": 800.0, "clientHeight": 600.0, "pageX": page_x, "pageY": page_y },
            "cssContentSize": { "width": 800.0, "height": 3000.0 },
        })
    }

    fn options(raw: Value) -> ScreenshotOptions {
        ScreenshotOptions::from_value(Some(&raw)).unwrap()
    }

    #[tokio::test]
    async fn screenshot_scale_two_reports_real_size_and_maps_click_to_css() {
        // From the PNG header, clipped to the visual viewport so a scrollbar never shifts clicks.
        let cdp = FakeCdp::default();
        cdp.answer("Runtime.evaluate", json!({ "result": { "value": 2.0 } }));
        cdp.answer("Page.getLayoutMetrics", viewport(12.0, 34.0));
        cdp.answer("Page.captureScreenshot", json!({ "data": png(1600, 1200) }));
        let observer = Observer::default();
        let out = observer
            .screenshot(&cdp, ScreenshotOptions::default())
            .await
            .unwrap();
        assert_eq!(
            cdp.params_of("Page.captureScreenshot")[0]["clip"],
            json!({ "x": 12.0, "y": 34.0, "width": 800.0, "height": 600.0, "scale": 1 })
        );
        assert_eq!(
            (out["width"].as_f64(), out["height"].as_f64()),
            (Some(1600.0), Some(1200.0))
        );
        assert_eq!(
            (out["cssWidth"].as_f64(), out["cssHeight"].as_f64()),
            (Some(800.0), Some(600.0))
        );
        assert_eq!(out["scale"].as_f64(), Some(2.0));
        assert_eq!(observer.shot_point(1000.0, 600.0), Ok((500.0, 300.0)));
        assert_eq!(
            observer.shot_point(1601.0, 600.0).unwrap_err().code,
            "invalid_input"
        );

        // Even if a PNG is wider than clientWidth * DPR (for example a 17px classic scrollbar at 1x),
        // clicks map by devicePixelRatio so they never drift left.
        let cdp = FakeCdp::default();
        cdp.answer("Runtime.evaluate", json!({ "result": { "value": 1.0 } }));
        cdp.answer(
            "Page.getLayoutMetrics",
            json!({ "cssVisualViewport": { "clientWidth": 1263.0, "clientHeight": 720.0, "pageX": 0.0, "pageY": 0.0 },
                    "cssContentSize": { "width": 1263.0, "height": 2000.0 } }),
        );
        cdp.answer("Page.captureScreenshot", json!({ "data": png(1280, 720) }));
        let observer = Observer::default();
        let out = observer
            .screenshot(&cdp, ScreenshotOptions::default())
            .await
            .unwrap();
        assert_eq!(out["scale"].as_f64(), Some(1.0));
        assert_eq!(observer.shot_point(1200.0, 300.0), Ok((1200.0, 300.0)));

        // Not a PNG, so the page's device pixel ratio decides the reported size too.
        let cdp = FakeCdp::default();
        cdp.answer("Runtime.evaluate", json!({ "result": { "value": 2.0 } }));
        cdp.answer("Page.getLayoutMetrics", viewport(0.0, 0.0));
        cdp.answer("Page.captureScreenshot", json!({ "data": "notapng" }));
        let observer = Observer::default();
        let out = observer
            .screenshot(&cdp, ScreenshotOptions::default())
            .await
            .unwrap();
        assert_eq!(
            (out["width"].as_f64(), out["height"].as_f64()),
            (Some(1600.0), Some(1200.0))
        );
        assert_eq!(out["scale"].as_f64(), Some(2.0));
        assert_eq!(observer.shot_point(1000.0, 600.0), Ok((500.0, 300.0)));
        assert_eq!(
            observer.shot_point(1601.0, 600.0).unwrap_err().code,
            "invalid_input"
        );
    }

    #[tokio::test]
    async fn screenshot_element_mode_sends_clip_for_ref_and_clears_shot() {
        let cdp = FakeCdp::default();
        cdp.answer("Accessibility.getFullAXTree", tree());
        cdp.answer("DOM.describeNode", json!({ "node": {} }));
        cdp.answer(
            "DOM.getBoxModel",
            json!({ "model": {
                "content": [12.0, 22.0, 28.0, 22.0, 28.0, 38.0, 12.0, 38.0],
                "border": [10.0, 20.0, 30.0, 20.0, 30.0, 40.0, 10.0, 40.0],
            } }),
        );
        cdp.answer("Runtime.evaluate", json!({ "result": { "value": 2.0 } }));
        cdp.answer("Page.getLayoutMetrics", viewport(0.0, 0.0));
        cdp.answer("Page.getLayoutMetrics", viewport(5.0, 700.0));
        cdp.answer("Page.captureScreenshot", json!({ "data": png(40, 40) }));
        let observer = Observer::default();
        observer
            .snapshot(&cdp, SnapshotOptions::default())
            .await
            .unwrap();
        observer
            .screenshot(&cdp, ScreenshotOptions::default())
            .await
            .unwrap();
        assert!(observer.shot_point(5.0, 5.0).is_ok());

        let out = observer
            .screenshot(&cdp, options(json!({ "mode": "element", "ref": "e1" })))
            .await
            .unwrap();
        assert!(
            cdp.methods()
                .contains(&"DOM.scrollIntoViewIfNeeded".to_owned())
        );
        let shots = cdp.params_of("Page.captureScreenshot");
        assert_eq!(shots.last().unwrap()["captureBeyondViewport"], true);
        assert_eq!(
            shots.last().unwrap()["clip"],
            json!({ "x": 15.0, "y": 720.0, "width": 20.0, "height": 20.0, "scale": 1 })
        );
        assert_eq!(out["scale"].as_f64(), Some(2.0));
        assert_eq!(
            observer.shot_point(5.0, 5.0).unwrap_err().code,
            "invalid_input"
        );
    }

    #[tokio::test]
    async fn screenshot_full_mode_sets_capture_beyond_viewport() {
        let cdp = FakeCdp::default();
        cdp.answer("Page.getLayoutMetrics", viewport(0.0, 0.0));
        cdp.answer("Page.captureScreenshot", json!({ "data": png(800, 3000) }));
        let out = Observer::default()
            .screenshot(&cdp, options(json!({ "mode": "full" })))
            .await
            .unwrap();
        let params = &cdp.params_of("Page.captureScreenshot")[0];
        assert_eq!(params["captureBeyondViewport"], true);
        assert_eq!(
            params["clip"],
            json!({ "x": 0.0, "y": 0.0, "width": 800.0, "height": 3000.0, "scale": 1 })
        );
        assert_eq!(out["cssHeight"].as_f64(), Some(3000.0));

        // At DPR 2, the 16,384 device-pixel ceiling caps CSS height at 8,192.
        let cdp = FakeCdp::default();
        cdp.answer("Runtime.evaluate", json!({ "result": { "value": 2.0 } }));
        cdp.answer(
            "Page.getLayoutMetrics",
            json!({ "cssVisualViewport": { "clientWidth": 800.0, "clientHeight": 600.0 },
                    "cssContentSize": { "width": 800.0, "height": 50_000.0 } }),
        );
        cdp.answer(
            "Page.captureScreenshot",
            json!({ "data": png(1600, 16_384) }),
        );
        let observer = Observer::default();
        observer
            .screenshot(&cdp, options(json!({ "mode": "full" })))
            .await
            .unwrap();
        assert_eq!(
            cdp.params_of("Page.captureScreenshot")[0]["clip"]["height"],
            8_192.0
        );
        assert_eq!(
            observer.shot_point(5.0, 5.0).unwrap_err().code,
            "invalid_input"
        );
    }

    #[tokio::test]
    async fn screenshot_marks_injects_and_removes_overlay_even_on_failure() {
        let cdp = FakeCdp::default();
        cdp.answer("Accessibility.getFullAXTree", tree());
        cdp.answer("Page.getLayoutMetrics", viewport(0.0, 0.0));
        cdp.answer(
            "DOM.getBoxModel",
            json!({ "model": { "border": [10.0, 20.0, 30.0, 20.0, 30.0, 40.0, 10.0, 40.0] } }),
        );
        cdp.fail("Page.captureScreenshot", "capture failed");
        let observer = Observer::default();
        observer
            .snapshot(&cdp, SnapshotOptions::default())
            .await
            .unwrap();
        let err = observer
            .screenshot(&cdp, options(json!({ "marks": true })))
            .await
            .unwrap_err();
        assert_eq!(err.code, "script_failed");
        let scripts: Vec<String> = cdp
            .params_of("Runtime.evaluate")
            .iter()
            .filter_map(|params| params["expression"].as_str().map(str::to_owned))
            .collect();
        let drawn = scripts
            .iter()
            .position(|script| script.contains("setAttribute('data-draggy-marks'"))
            .expect("marks drawn");
        assert!(scripts[drawn].contains("\"r\":\"e1\"") && scripts[drawn].contains("\"r\":\"e2\""));
        let cleared = scripts
            .iter()
            .position(|script| script == CLEAR_MARKS)
            .expect("marks removed");
        assert!(drawn < cleared);
        let methods = cdp.methods();
        let captured = methods
            .iter()
            .position(|method| method == "Page.captureScreenshot")
            .unwrap();
        let removed = methods
            .iter()
            .rposition(|method| method == "Runtime.evaluate")
            .unwrap();
        assert!(captured < removed);
    }

    #[test]
    fn screenshot_options_rejects_bad_mode_or_missing_element_ref() {
        assert_eq!(
            ScreenshotOptions::from_value(None).unwrap(),
            ScreenshotOptions::default()
        );
        assert_eq!(
            ScreenshotOptions::from_value(Some(&Value::Null)).unwrap(),
            ScreenshotOptions::default()
        );
        assert_eq!(
            options(json!({ "mode": "element", "ref": "e3", "marks": true })),
            ScreenshotOptions {
                mode: ScreenshotMode::Element,
                reference: Some("e3".to_owned()),
                marks: true,
            }
        );
        for raw in [
            json!({ "mode": "page" }),
            json!({ "mode": "element" }),
            json!({ "mode": "element", "ref": "button" }),
        ] {
            assert_eq!(
                ScreenshotOptions::from_value(Some(&raw)).unwrap_err().code,
                "invalid_input"
            );
        }
    }

    #[test]
    fn png_dimensions_reads_the_header_only() {
        assert_eq!(png_dimensions(&png(1600, 1200)), Some((1600, 1200)));
        assert_eq!(png_dimensions(&png(0, 1200)), None);
        assert_eq!(png_dimensions("notapng"), None);
    }

    #[test]
    fn refs_and_ints_parse() {
        assert!(is_ref("e12"));
        assert!(!is_ref("e"));
        assert!(!is_ref("button"));
        assert_eq!(parse_int(&json!("42")), Some(42));
        assert_eq!(parse_int(&json!(3.9)), Some(3));
        assert_eq!(parse_int(&json!(true)), None);
    }
}
