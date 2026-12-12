//! What the agent sees of a page: an accessibility snapshot with refs (e1, e2, ...), text read from a
//! ref, and screenshots whose points map back onto the page.

use std::collections::HashMap;
use std::sync::Mutex;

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
const MAX_REFS: usize = 200;
const MAX_NAME: usize = 80;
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

/// Holds the ref table of the last snapshot and the size of the last viewport screenshot.
#[derive(Default)]
pub struct Observer {
    table: Mutex<HashMap<String, Entry>>,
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
    /// Reads the accessibility tree and numbers its interactive elements e1, e2, ...
    pub async fn snapshot(&self, cdp: &impl Cdp) -> Result<Value, Fail> {
        let tree = cdp.call("Accessibility.getFullAXTree", json!({})).await?;
        let nodes = tree
            .get("nodes")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        let mut table = HashMap::new();
        let mut lines = Vec::new();
        let mut total = 0usize;
        for node in &nodes {
            if node
                .get("ignored")
                .and_then(Value::as_bool)
                .unwrap_or(false)
            {
                continue;
            }
            let role = ax_text(node, "role");
            let Some(backend_id) = node.get("backendDOMNodeId").and_then(Value::as_i64) else {
                continue;
            };
            if !INTERACTIVE.contains(&role.as_str()) {
                continue;
            }
            total += 1;
            if table.len() >= MAX_REFS {
                continue;
            }
            let name: String = ax_text(node, "name").chars().take(MAX_NAME).collect();
            let reference = format!("e{}", table.len() + 1);
            lines.push(format!("{reference} {role} \"{name}\""));
            table.insert(
                reference,
                Entry {
                    backend_id,
                    role,
                    name,
                },
            );
        }
        *self.table.lock().unwrap_or_else(|e| e.into_inner()) = table;
        Ok(json!({
            "ok": true,
            "title": pages::title(cdp).await,
            "url": page_url(pages::evaluate(cdp, "location.href").await),
            "text": lines.join("\n"),
            "total": total,
            "omitted": total.saturating_sub(MAX_REFS),
        }))
    }

    /// The entry behind a ref, after checking the element is still in the page.
    pub async fn resolve(&self, cdp: &impl Cdp, reference: &str) -> Result<Entry, Fail> {
        let stale = || {
            Fail::new(
                "stale_ref",
                format!("{reference} is not on the page any more. Call browser_snapshot again."),
            )
        };
        let entry = self
            .table
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(reference)
            .cloned()
            .ok_or_else(stale)?;
        let described = cdp
            .call(
                "DOM.describeNode",
                json!({ "backendNodeId": entry.backend_id }),
            )
            .await
            .map_err(|_| stale())?;
        if described.get("node").is_none() {
            return Err(stale());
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

    /// Draws each ref of the last snapshot that is on screen over the viewport. True when it drew any.
    async fn draw_marks(&self, cdp: &impl Cdp, width: f64, height: f64) -> bool {
        let mut entries: Vec<(String, i64)> = self
            .table
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .iter()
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
        let out = Observer::default().snapshot(&cdp).await.unwrap();
        assert_eq!(out["text"], "e1 button \"Buy now\"\ne2 link \"Help\"");
        assert_eq!(out["total"], 2);
        assert_eq!(out["omitted"], 0);
    }

    #[tokio::test]
    async fn a_ref_missing_from_the_page_is_stale() {
        let cdp = FakeCdp::default();
        cdp.answer("Accessibility.getFullAXTree", tree());
        let observer = Observer::default();
        observer.snapshot(&cdp).await.unwrap();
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
        observer.snapshot(&cdp).await.unwrap();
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
        observer.snapshot(&cdp).await.unwrap();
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
        observer.snapshot(&cdp).await.unwrap();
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
