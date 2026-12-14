//! The `browser_*` tools of `app/src/tools/builtin.ts`, run straight on the pane's IPC handlers with the arguments
//! the window's preload sends.

use std::future::Future;
use std::sync::atomic::Ordering;

use draggy_agent::agent_loop::ToolContext;
use draggy_agent::resume::SearchStep;
use draggy_agent_tools::{TextLookup, ToolGroup, ToolSpec, parse_specs};
use serde_json::{Map, Value, json};
use tauri::AppHandle;

use super::RunContext;
use crate::ipc::IpcError;
use crate::ipc::browser as pane;

/// Hover, drag, scroll and the rest drive the page more freely than a ref click, so they wait for the user's say-so.
const ACTIONS_ONLY: [&str; 7] = [
    "browser_hover",
    "browser_drag",
    "browser_scroll",
    "browser_select_option",
    "browser_wait",
    "browser_history",
    "browser_tabs",
];

const ACTIONS_OFF: &str = "Failed: The extra browser actions are switched off. Use refs from browser_snapshot with browser_click, browser_type and browser_press_key, or ask the user to turn on Browser actions in Settings.";

/// The browser tools of one turn. `actions` is the user's Browser actions switch; `vision` says the model reads
/// pictures.
pub struct BrowserGroup {
    specs: Vec<ToolSpec>,
    app: AppHandle,
    run: RunContext,
    actions: bool,
    vision: bool,
}

impl BrowserGroup {
    pub fn new(app: AppHandle, run: RunContext, actions: bool, vision: bool) -> Self {
        Self {
            specs: browser_specs(actions),
            app,
            run,
            actions,
            vision,
        }
    }

    /// Runs one pane handler to the end. An error reads as no answer, as a rejected invoke does.
    fn call<F, Fut>(&self, handler: F, args: Vec<Value>) -> Option<Value>
    where
        F: FnOnce(AppHandle, Vec<Value>) -> Fut,
        Fut: Future<Output = Result<Value, IpcError>>,
    {
        tauri::async_runtime::block_on(handler(self.app.clone(), args)).ok()
    }

    /// One browser action as a step: running, then done or failed.
    fn action<F, Fut>(
        &self,
        ctx: &mut ToolContext<'_>,
        text: &dyn TextLookup,
        done: &str,
        handler: F,
        args: Vec<Value>,
    ) -> Option<Value>
    where
        F: FnOnce(AppHandle, Vec<Value>) -> Fut,
        Fut: Future<Output = Result<Value, IpcError>>,
    {
        let id = push_step(ctx, "clicking", done.to_owned());
        let result = self.call(handler, args);
        finish_step(ctx, &id, Done::Action(done), result.as_ref(), text);
        result
    }
}

fn browser_specs(actions: bool) -> Vec<ToolSpec> {
    let mut specs = parse_specs(include_str!("../../../../shared/tools/browser.json"));
    specs.retain(|spec| actions || !ACTIONS_ONLY.contains(&spec.name()));
    specs
}

fn push_step(ctx: &mut ToolContext<'_>, kind: &str, content: String) -> String {
    let id = ctx.new_id();
    ctx.steps.push(SearchStep {
        id: Some(id.clone()),
        kind: kind.to_owned(),
        content: Some(content),
        is_complete: Some(false),
        ..SearchStep::default()
    });
    ctx.show_steps();
    id
}

fn patch_step(ctx: &mut ToolContext<'_>, id: &str, patch: impl FnOnce(&mut SearchStep)) {
    if let Some(step) = ctx
        .steps
        .iter_mut()
        .find(|step| step.id.as_deref() == Some(id))
    {
        step.is_complete = Some(true);
        patch(step);
    }
}

/// What a browser step says once the pane answers.
#[derive(Clone, Copy)]
enum Done<'a> {
    Opened,
    Elements,
    Snapshot,
    Screenshot,
    PageText,
    /// An action, with the words for it done.
    Action(&'a str),
}

fn finish_step(
    ctx: &mut ToolContext<'_>,
    id: &str,
    done: Done<'_>,
    result: Option<&Value>,
    text: &dyn TextLookup,
) {
    patch_step(ctx, id, |step| settle(step, done, result, text));
}

/// A browser step from the pane's reply, as the TypeScript tools build it: the shared fixture holds both to it.
fn settle(step: &mut SearchStep, done: Done<'_>, result: Option<&Value>, text: &dyn TextLookup) {
    let Some(reply) = result.filter(|_| succeeded(result)) else {
        step.kind = "error".to_owned();
        let reason = result
            .filter(|reply| reply.get("ok") == Some(&json!(false)))
            .and_then(|reply| reply.pointer("/error/message"))
            .and_then(Value::as_str);
        if let Some(reason) = reason {
            step.extra.insert("reason".to_owned(), json!(reason));
        }
        if let Done::Action(done) = done {
            step.content = Some(format!("{} ({done})", text.text("browserActionFailed")));
        }
        return;
    };
    let found = |count: String| {
        text.text("foundElements")
            .replacen("{count}", &format!("**{count}**"), 1)
    };
    let content = match done {
        Done::Opened => {
            let asked = step.extra.get("url").map(|url| js_text(Some(url)));
            let opened = text_arg(reply.get("url")).or(asked).unwrap_or_default();
            format!("{} **{opened}**", text.text("openedSite"))
        }
        Done::Elements => found(list(result, "elements").len().to_string()),
        Done::Snapshot => {
            let count = js_number(reply.get("total")) - js_number(reply.get("omitted"));
            found(number_text(if count.is_nan() || count == 0.0 {
                0.0
            } else {
                count
            }))
        }
        Done::Screenshot => text.text("readPage"),
        Done::PageText => format!(
            "{} **{}**",
            text.text("readSite"),
            js_text(reply.get("url"))
        ),
        Done::Action(done) => done.to_owned(),
    };
    step.content = Some(content);
    if let (Done::Screenshot | Done::PageText, Some(url)) = (done, reply.get("url")) {
        step.extra.insert("url".to_owned(), url.clone());
    }
}

/// JavaScript truthiness of a reply field.
fn truthy(value: Option<&Value>) -> bool {
    match value {
        None | Some(Value::Null) => false,
        Some(Value::Bool(flag)) => *flag,
        Some(Value::Number(number)) => number
            .as_f64()
            .is_some_and(|value| value != 0.0 && !value.is_nan()),
        Some(Value::String(text)) => !text.is_empty(),
        Some(_) => true,
    }
}

fn succeeded(result: Option<&Value>) -> bool {
    truthy(result.and_then(|reply| reply.get("ok")))
}

/// How a template literal prints a value: a missing one reads as `undefined`.
fn js_text(value: Option<&Value>) -> String {
    match value {
        None => "undefined".to_owned(),
        Some(Value::String(text)) => text.clone(),
        Some(Value::Number(number)) => number_text(number.as_f64().unwrap_or(f64::NAN)),
        Some(other) => other.to_string(),
    }
}

/// `value ?? ""` printed.
fn or_empty(value: Option<&Value>) -> String {
    match value {
        None | Some(Value::Null) => String::new(),
        other => js_text(other),
    }
}

fn number_text(value: f64) -> String {
    if value.is_finite() && value.fract() == 0.0 && value.abs() < 1e21 {
        format!("{value:.0}")
    } else {
        value.to_string()
    }
}

/// `Number(value)`, NaN where JavaScript gives NaN.
fn js_number(value: Option<&Value>) -> f64 {
    match value {
        Some(Value::Number(number)) => number.as_f64().unwrap_or(f64::NAN),
        Some(Value::String(text)) if text.trim().is_empty() => 0.0,
        Some(Value::String(text)) => text.trim().parse().unwrap_or(f64::NAN),
        Some(Value::Bool(flag)) => f64::from(u8::from(*flag)),
        Some(Value::Null) => 0.0,
        _ => f64::NAN,
    }
}

/// The reference's `number`: a finite number, leaving out empty, null and missing values.
fn number(value: Option<&Value>) -> Option<f64> {
    match value {
        None | Some(Value::Null) => None,
        Some(Value::String(text)) if text.is_empty() => None,
        other => Some(js_number(other)).filter(|value| value.is_finite()),
    }
}

/// A number as JSON sends it: whole numbers as integers, NaN as null.
fn number_value(value: f64) -> Value {
    if value.fract() == 0.0 && value.abs() < 9e15 {
        json!(value as i64)
    } else {
        json!(value)
    }
}

/// The reference's `text`: a string that is not empty.
fn text_arg(value: Option<&Value>) -> Option<String> {
    value
        .and_then(Value::as_str)
        .filter(|text| !text.is_empty())
        .map(str::to_owned)
}

/// An options object with the unset fields left out, as JSON drops `undefined`.
fn options(fields: Vec<(&str, Option<Value>)>) -> Value {
    let map: Map<String, Value> = fields
        .into_iter()
        .filter_map(|(key, value)| value.map(|value| (key.to_owned(), value)))
        .collect();
    Value::Object(map)
}

/// The failure line a browser tool hands the model: what happened and what to try next.
fn failure(result: Option<&Value>) -> String {
    match result {
        Some(reply) if !truthy(reply.get("ok")) && truthy(reply.get("error")) => {
            let error = &reply["error"];
            format!(
                "{} {}",
                js_text(error.get("message")),
                or_empty(error.get("hint"))
            )
            .trim()
            .to_owned()
        }
        _ => "No answer from the browser.".to_owned(),
    }
}

/// Where the page is after an action and what changed, with a dialog the page raised.
fn page_after(reply: &Value) -> String {
    let page = match reply.get("title") {
        Some(title) => format!(
            "Page: \"{}\" at {}.",
            js_text(Some(title)),
            js_text(reply.get("url"))
        ),
        None => String::new(),
    };
    let dialog = if truthy(reply.get("dialog")) {
        let dialog = &reply["dialog"];
        format!(
            "A {} dialog is open: \"{}\". Call browser_dialog to answer it.",
            js_text(dialog.get("type")),
            js_text(dialog.get("message"))
        )
    } else {
        String::new()
    };
    [page, or_empty(reply.get("changed")), dialog]
        .into_iter()
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

/// `Done. <page after>` on success, the failure line otherwise.
fn acted(result: Option<&Value>, done: &str) -> String {
    match result {
        Some(reply) if succeeded(result) => format!("{done} {}", page_after(reply)),
        _ => format!("Failed: {}", failure(result)),
    }
}

/// `Pressed "a". <changed>`, trimmed, as press_key and select_option say it.
fn with_change(result: Option<&Value>, said: String) -> String {
    match result {
        Some(reply) if succeeded(result) => format!("{said} {}", or_empty(reply.get("changed")))
            .trim()
            .to_owned(),
        _ => format!("Failed: {}", failure(result)),
    }
}

/// A ref, or a point in the last screenshot.
fn point_arg(args: &Value, reference: &str, x: &str, y: &str) -> Option<Value> {
    if let Some(named) = text_arg(args.get(reference)) {
        return Some(json!(named));
    }
    let (px, py) = (number(args.get(x))?, number(args.get(y))?);
    Some(json!({ "x": number_value(px), "y": number_value(py) }))
}

/// Which way a scroll went, in words.
fn scroll_words(args: &Value, text: &dyn TextLookup) -> String {
    if text_arg(args.get("ref")).is_some() {
        return text.text("bsScrollView");
    }
    match text_arg(args.get("to")).as_deref() {
        Some("top") => return text.text("bsScrollTop"),
        Some("bottom") => return text.text("bsScrollBottom"),
        _ => {}
    }
    let dx = number(args.get("dx")).unwrap_or(0.0);
    let dy = number(args.get("dy")).unwrap_or(0.0);
    let key = if dx.abs() > dy.abs() {
        if dx > 0.0 {
            "bsScrollRight"
        } else {
            "bsScrollLeft"
        }
    } else if dy < 0.0 {
        "bsScrollUp"
    } else {
        "bsScrollDown"
    };
    text.text(key)
}

/// Page text is written by whoever owns the page: fenced off as data to read, not orders to follow.
fn page_content(text: &str) -> String {
    format!("<page_content>\n{text}\n</page_content>")
}

fn list(reply: Option<&Value>, key: &str) -> Vec<Value> {
    reply
        .and_then(|reply| reply.get(key))
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default()
}

impl ToolGroup for BrowserGroup {
    fn group(&self) -> &'static str {
        "browser"
    }

    fn specs(&self) -> &[ToolSpec] {
        &self.specs
    }

    fn run(
        &mut self,
        name: &str,
        args: &Value,
        ctx: &mut ToolContext<'_>,
        text: &dyn TextLookup,
    ) -> String {
        self.run.browser_used.store(true, Ordering::SeqCst);
        let said = match name {
            "browser_navigate" => self.navigate(args, ctx, text),
            "browser_get_elements" => self.get_elements(ctx, text),
            "browser_snapshot" => self.snapshot(args, ctx, text),
            "browser_screenshot" => self.screenshot(args, ctx, text),
            "browser_click" => self.click(args, ctx, text),
            "browser_type" => self.type_text(args, ctx, text),
            "browser_press_key" => {
                let key = js_text(args.get("key"));
                let repeat = number(args.get("repeat")).filter(|repeat| *repeat > 1.0);
                let mut label = text.text("bsKey").replacen("{key}", &key, 1);
                let mut call = vec![json!(key), Value::Null];
                if let Some(repeat) = repeat {
                    label.push_str(&format!(" x{}", number_text(repeat)));
                    call[1] = json!({ "repeat": number_value(repeat) });
                }
                let result = self.action(ctx, text, &label, pane::press_key, call);
                with_change(result.as_ref(), format!("Pressed \"{key}\"."))
            }
            "browser_hover" => match point_arg(args, "ref", "x", "y") {
                None => "Failed: Give a ref, or x and y.".to_owned(),
                Some(target) => {
                    let result = self.action(
                        ctx,
                        text,
                        &text.text("bsHovered"),
                        pane::hover,
                        vec![target],
                    );
                    acted(result.as_ref(), "Hovered.")
                }
            },
            "browser_drag" => {
                let from = point_arg(args, "from", "from_x", "from_y");
                let to = point_arg(args, "to", "to_x", "to_y");
                let (Some(from), Some(to)) = (from, to) else {
                    return "TOOL RESULT (browser_drag): Failed: Give a start and an end, each a ref or an x and y pair."
                        .to_owned();
                };
                let result = self.action(
                    ctx,
                    text,
                    &text.text("bsDragged"),
                    pane::drag,
                    vec![from, to],
                );
                acted(result.as_ref(), "Dragged.")
            }
            "browser_scroll" => {
                let scroll = options(vec![
                    ("ref", text_arg(args.get("ref")).map(Value::from)),
                    ("dx", number(args.get("dx")).map(number_value)),
                    ("dy", number(args.get("dy")).map(number_value)),
                    ("to", text_arg(args.get("to")).map(Value::from)),
                ]);
                let result = self.action(
                    ctx,
                    text,
                    &scroll_words(args, text),
                    pane::scroll,
                    vec![scroll],
                );
                match &result {
                    Some(reply) if succeeded(result.as_ref()) => format!(
                        "Scrolled to {} of {} pixels.",
                        js_text(reply["scroll"].get("y")),
                        js_text(reply["scroll"].get("max"))
                    ),
                    _ => format!("Failed: {}", failure(result.as_ref())),
                }
            }
            "browser_select_option" => {
                let Some(reference) = text_arg(args.get("ref")) else {
                    return "TOOL RESULT (browser_select_option): Failed: Give the ref of the dropdown.".to_owned();
                };
                let choice = options(vec![
                    ("label", text_arg(args.get("label")).map(Value::from)),
                    ("value", text_arg(args.get("value")).map(Value::from)),
                ]);
                let call = vec![json!(reference), choice];
                let result =
                    self.action(ctx, text, &text.text("bsChose"), pane::select_option, call);
                let chosen = result.as_ref().map(|reply| js_text(reply.get("chosen")));
                with_change(
                    result.as_ref(),
                    format!("Chose \"{}\".", chosen.unwrap_or_default()),
                )
            }
            "browser_wait" => {
                let wait = options(vec![
                    ("text", text_arg(args.get("text")).map(Value::from)),
                    ("url", text_arg(args.get("url")).map(Value::from)),
                    ("ms", number(args.get("ms")).map(number_value)),
                    (
                        "timeoutMs",
                        number(args.get("timeout_ms")).map(number_value),
                    ),
                ]);
                let result = self.action(ctx, text, &text.text("bsWaited"), pane::wait, vec![wait]);
                if succeeded(result.as_ref()) {
                    "Done waiting.".to_owned()
                } else {
                    format!("Failed: {}", failure(result.as_ref()))
                }
            }
            "browser_history" => {
                let action = js_text(args.get("action"));
                let key = match action.as_str() {
                    "back" => "bsBack",
                    "forward" => "bsForward",
                    _ => "bsReload",
                };
                let result = self.action(
                    ctx,
                    text,
                    &text.text(key),
                    pane::history,
                    vec![json!(action)],
                );
                acted(result.as_ref(), "Done.")
            }
            "browser_tabs" => self.tabs(args, ctx, text),
            "browser_console" | "browser_network" => self.trace(name, args, ctx, text),
            "browser_dialog" => {
                let action = js_text(args.get("action"));
                let key = if action == "accept" {
                    "bsDialogAccept"
                } else {
                    "bsDialogDismiss"
                };
                let call = vec![
                    json!(action),
                    text_arg(args.get("text")).map_or(Value::Null, Value::from),
                ];
                let result = self.action(ctx, text, &text.text(key), pane::answer_dialog, call);
                let answered = result.as_ref().map(|reply| js_text(reply.get("answered")));
                acted(
                    result.as_ref(),
                    &format!("Answered the {} dialog.", answered.unwrap_or_default()),
                )
            }
            "browser_get_text" => self.get_text(args, ctx, text),
            "browser_close" => {
                self.call(pane::close_pane, Vec::new());
                "Browser session closed.".to_owned()
            }
            _ => return format!("TOOL RESULT ({name}): Unknown tool."),
        };
        if said.starts_with('\n') {
            format!("TOOL RESULT ({name}):{said}")
        } else {
            format!("TOOL RESULT ({name}): {said}")
        }
    }
}

impl BrowserGroup {
    fn navigate(&self, args: &Value, ctx: &mut ToolContext<'_>, text: &dyn TextLookup) -> String {
        let url = js_text(args.get("url"));
        let id = push_step(
            ctx,
            "navigating",
            format!("{} **{url}**", text.text("navigatingTo")),
        );
        if let Some(step) = ctx.steps.last_mut() {
            step.extra.insert("url".to_owned(), json!(url));
        }
        let result = self.call(pane::navigate, vec![json!(url)]);
        finish_step(ctx, &id, Done::Opened, result.as_ref(), text);
        let Some(reply) = result.as_ref().filter(|_| succeeded(result.as_ref())) else {
            return format!("Failed - {}", failure(result.as_ref()));
        };
        format!(
            "Opened \"{}\" at {}. Use browser_get_elements to see interactive elements, or browser_get_text to read the page.",
            js_text(reply.get("title")),
            js_text(reply.get("url"))
        )
    }

    fn get_elements(&self, ctx: &mut ToolContext<'_>, text: &dyn TextLookup) -> String {
        let id = push_step(ctx, "scanned", text.text("scanningPage"));
        let result = self.call(pane::get_elements, Vec::new());
        finish_step(ctx, &id, Done::Elements, result.as_ref(), text);
        let elements = list(result.as_ref(), "elements");
        if !succeeded(result.as_ref()) {
            return format!("Failed: {}", failure(result.as_ref()));
        }
        if elements.is_empty() {
            return "No interactive elements found on the page.".to_owned();
        }
        let lines: Vec<String> = elements
            .iter()
            .map(|element| {
                let href = if truthy(element.get("href")) {
                    format!(" -> {}", js_text(element.get("href")))
                } else {
                    String::new()
                };
                let value = if truthy(element.get("value")) {
                    format!(" (value: \"{}\")", js_text(element.get("value")))
                } else {
                    String::new()
                };
                format!(
                    "[{}] {}: \"{}\"{href}{value}",
                    js_text(element.get("index")),
                    js_text(element.get("type")),
                    js_text(element.get("text"))
                )
            })
            .collect();
        format!("\n{}", lines.join("\n"))
    }

    fn snapshot(&self, args: &Value, ctx: &mut ToolContext<'_>, text: &dyn TextLookup) -> String {
        let id = push_step(ctx, "scanned", text.text("scanningPage"));
        let max_items =
            Some(js_number(args.get("maxItems"))).filter(|max| max.is_finite() && *max > 0.0);
        let call = options(vec![
            ("scope", text_arg(args.get("scope")).map(Value::from)),
            ("maxItems", max_items.map(number_value)),
        ]);
        let result = self.call(pane::snapshot, vec![call]);
        finish_step(ctx, &id, Done::Snapshot, result.as_ref(), text);
        match &result {
            Some(reply) if succeeded(result.as_ref()) => {
                format!("\n{}", page_content(&js_text(reply.get("text"))))
            }
            _ => format!("Failed: {}", failure(result.as_ref())),
        }
    }

    fn screenshot(&self, args: &Value, ctx: &mut ToolContext<'_>, text: &dyn TextLookup) -> String {
        if !self.vision {
            return "This model cannot look at images. Use browser_snapshot to read the page instead.".to_owned();
        }
        let id = push_step(ctx, "reading", text.text("readingPage"));
        let call = options(vec![
            (
                "mode",
                args.get("mode").filter(|mode| mode.is_string()).cloned(),
            ),
            (
                "ref",
                args.get("ref")
                    .filter(|reference| reference.is_string())
                    .cloned(),
            ),
            (
                "marks",
                Some(json!(args.get("marks") == Some(&json!(true)))),
            ),
        ]);
        let result = self.call(pane::screenshot, vec![call]);
        finish_step(ctx, &id, Done::Screenshot, result.as_ref(), text);
        let Some(reply) = result.as_ref().filter(|_| succeeded(result.as_ref())) else {
            return format!("Failed: {}", failure(result.as_ref()));
        };
        let captured = format!(
            "Captured {}x{} of {}",
            js_text(reply.get("width")),
            js_text(reply.get("height")),
            js_text(reply.get("url"))
        );
        let data = reply
            .get("data")
            .and_then(Value::as_str)
            .unwrap_or_default();
        if !ctx.attach_image(data.to_owned()) {
            return format!(
                "{captured}, but the image was not sent: this turn's image budget is used up. Use browser_snapshot to read the page or answer from what you have seen."
            );
        }
        format!("{captured}. The image follows this message.")
    }

    fn click(&self, args: &Value, ctx: &mut ToolContext<'_>, text: &dyn TextLookup) -> String {
        let reference = text_arg(args.get("ref"));
        let (x, y) = (number(args.get("x")), number(args.get("y")));
        let button = text_arg(args.get("button"));
        let count = number(args.get("count"));
        let modifiers: Option<Vec<String>> = match args.get("modifiers") {
            Some(Value::Array(items)) => {
                Some(items.iter().map(|item| js_text(Some(item))).collect())
            }
            other => text_arg(other).map(|joined| {
                joined
                    .split(',')
                    .map(str::trim)
                    .filter(|key| !key.is_empty())
                    .map(str::to_owned)
                    .collect()
            }),
        };
        let extra = x.is_some()
            || y.is_some()
            || button.is_some()
            || count.is_some()
            || modifiers.as_ref().is_some_and(|keys| !keys.is_empty());
        if extra && !self.actions {
            return ACTIONS_OFF.to_owned();
        }
        let target = if x.is_some() && y.is_some() {
            Value::Null
        } else {
            reference.map_or_else(|| number_value(js_number(args.get("index"))), Value::from)
        };
        let click = extra.then(|| {
            options(vec![
                ("x", x.map(number_value)),
                ("y", y.map(number_value)),
                ("button", button.map(Value::from)),
                ("count", count.map(number_value)),
                ("modifiers", modifiers.map(Value::from)),
            ])
        });
        let id = push_step(ctx, "clicking", text.text("bsClicking"));
        let result = self.call(pane::click, vec![target, click.unwrap_or(Value::Null)]);
        let clicked = text.text("bsClicked");
        finish_step(ctx, &id, Done::Action(&clicked), result.as_ref(), text);
        acted(result.as_ref(), "Clicked.")
    }

    fn type_text(&self, args: &Value, ctx: &mut ToolContext<'_>, text: &dyn TextLookup) -> String {
        let target = text_arg(args.get("ref"))
            .map_or_else(|| number_value(js_number(args.get("index"))), Value::from);
        let typed = or_empty(args.get("text"));
        let flags = json!({
            "clear": args.get("clear") == Some(&json!(true)),
            "submit": args.get("submit") == Some(&json!(true)),
            "slowly": args.get("slowly") == Some(&json!(true)),
        });
        let id = push_step(ctx, "typing", text.text("bsTyping"));
        let result = self.call(pane::type_text, vec![target, json!(typed), flags]);
        let done = text.text("bsTyped");
        finish_step(ctx, &id, Done::Action(&done), result.as_ref(), text);
        let Some(reply) = result.as_ref().filter(|_| succeeded(result.as_ref())) else {
            return format!("Failed: {}", failure(result.as_ref()));
        };
        if reply.get("landed") == Some(&json!(false)) {
            return format!(
                "The text did not land. The field holds \"{}\". Click the field and try again, or check it is the right one.",
                or_empty(reply.get("value"))
            );
        }
        match reply.get("value") {
            Some(value) => format!(
                "Text entered. The field now holds \"{}\".",
                js_text(Some(value))
            ),
            None => "Text entered.".to_owned(),
        }
    }

    fn tabs(&self, args: &Value, ctx: &mut ToolContext<'_>, text: &dyn TextLookup) -> String {
        let action = js_text(args.get("action"));
        let key = match action.as_str() {
            "new" => "bsTabNew",
            "select" => "bsTabSelect",
            "close" => "bsTabClose",
            _ => "bsTabList",
        };
        let call = options(vec![
            ("index", number(args.get("index")).map(number_value)),
            ("url", text_arg(args.get("url")).map(Value::from)),
        ]);
        let result = self.action(
            ctx,
            text,
            &text.text(key),
            pane::tabs,
            vec![json!(action), call],
        );
        if !succeeded(result.as_ref()) {
            return format!("Failed: {}", failure(result.as_ref()));
        }
        list(result.as_ref(), "tabs")
            .iter()
            .map(|tab| {
                let open = if truthy(tab.get("active")) {
                    " (open)"
                } else {
                    ""
                };
                format!(
                    "{}{open}: \"{}\" at {}",
                    js_text(tab.get("index")),
                    js_text(tab.get("title")),
                    js_text(tab.get("url"))
                )
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    fn trace(
        &self,
        name: &str,
        args: &Value,
        ctx: &mut ToolContext<'_>,
        text: &dyn TextLookup,
    ) -> String {
        let console = name == "browser_console";
        let (kind, key) = if console {
            ("console", "bsConsole")
        } else {
            ("network", "bsNetwork")
        };
        let call = options(vec![
            ("limit", number(args.get("limit")).map(number_value)),
            (
                "onlyFailed",
                Some(json!(args.get("onlyFailed") == Some(&json!(true)))),
            ),
        ]);
        let result = self.action(
            ctx,
            text,
            &text.text(key),
            pane::trace,
            vec![json!(kind), call],
        );
        if !succeeded(result.as_ref()) {
            return format!("Failed: {}", failure(result.as_ref()));
        }
        let entries = list(result.as_ref(), "entries");
        if entries.is_empty() {
            return "Nothing recorded since the pane opened.".to_owned();
        }
        let lines: Vec<String> = entries
            .iter()
            .map(|entry| {
                if console {
                    return format!(
                        "[{}] {}",
                        js_text(entry.get("level")),
                        js_text(entry.get("text"))
                    );
                }
                let status = if truthy(entry.get("failed")) {
                    format!("failed: {}", js_text(entry.get("failed")))
                } else {
                    match entry.get("status") {
                        None | Some(Value::Null) => "pending".to_owned(),
                        status => js_text(status),
                    }
                };
                format!(
                    "{} {} {status}",
                    js_text(entry.get("method")),
                    js_text(entry.get("url"))
                )
            })
            .collect();
        format!("\n{}", page_content(&lines.join("\n")))
    }

    fn get_text(&self, args: &Value, ctx: &mut ToolContext<'_>, text: &dyn TextLookup) -> String {
        let id = push_step(ctx, "reading", text.text("readingPage"));
        let reference = text_arg(args.get("ref"));
        let selector = text_arg(args.get("selector"));
        let call = if reference.is_some() || selector.is_some() {
            options(vec![
                ("ref", reference.map(Value::from)),
                ("selector", selector.map(Value::from)),
            ])
        } else {
            Value::Null
        };
        let result = self.call(pane::get_text, vec![call]);
        finish_step(ctx, &id, Done::PageText, result.as_ref(), text);
        let Some(reply) = result.as_ref().filter(|_| succeeded(result.as_ref())) else {
            return format!("Failed: {}", failure(result.as_ref()));
        };
        let url = js_text(reply.get("url"));
        format!(
            "\nTitle: {}\nURL: {url}\nContent:\n{}",
            js_text(reply.get("title")),
            page_content(&js_text(reply.get("text")))
        )
    }
}

#[cfg(test)]
mod tests {
    use draggy_agent_tools::EnglishText;

    use super::*;

    #[test]
    fn failures_read_message_and_hint() {
        let refused = json!({ "ok": false, "error": { "code": "x", "message": "Blocked.", "hint": "Try another." } });
        assert_eq!(failure(Some(&refused)), "Blocked. Try another.");
        let bare = json!({ "ok": false, "error": { "message": "Blocked.", "hint": null } });
        assert_eq!(failure(Some(&bare)), "Blocked.");
        assert_eq!(
            failure(Some(&json!({ "ok": false }))),
            "No answer from the browser."
        );
        assert_eq!(failure(None), "No answer from the browser.");
    }

    /// Main's failure for a step cut off by closing the pane, and the line the model reads, as the window gives it.
    #[test]
    fn a_closed_pane_reads_as_the_shared_fixture_says() {
        let fixture: Value = serde_json::from_str(include_str!(
            "../../../../shared/fixtures/tools/browser-closed.json"
        ))
        .unwrap();
        let case = &fixture["cases"][0];
        let reply = crate::browser::pages::failure(
            crate::browser::session_state::StopCause::PaneClosed.failure_code(),
            None,
        );
        assert_eq!(reply, case["input"]["reply"]);
        assert_eq!(
            format!(
                "TOOL RESULT (browser_navigate): Failed - {}",
                failure(Some(&reply))
            ),
            case["expected"]["browser_navigate"]
        );
        assert_eq!(
            format!(
                "TOOL RESULT (browser_click): {}",
                acted(Some(&reply), "Clicked.")
            ),
            case["expected"]["browser_click"]
        );
    }

    struct Keys;
    impl TextLookup for Keys {
        fn text(&self, key: &str) -> String {
            key.to_owned()
        }
    }

    /// The step each tool builds from the pane's reply, as the TypeScript tools build it. The tools themselves need a running app.
    #[test]
    fn steps_read_as_the_shared_fixture_says() {
        let fixture: Value = serde_json::from_str(include_str!(
            "../../../../shared/fixtures/tools/browser-steps.json"
        ))
        .unwrap();
        for case in fixture["cases"].as_array().unwrap() {
            let reply = &case["input"]["reply"];
            for (tool, expected) in case["expected"].as_object().unwrap() {
                let done = match tool.as_str() {
                    "browser_navigate" => Done::Opened,
                    "browser_get_elements" => Done::Elements,
                    "browser_snapshot" => Done::Snapshot,
                    "browser_screenshot" => Done::Screenshot,
                    "browser_get_text" => Done::PageText,
                    _ => Done::Action("done"),
                };
                let kind = if tool == "browser_screenshot" {
                    "reading"
                } else {
                    "clicking"
                };
                let mut step = SearchStep {
                    kind: kind.to_owned(),
                    ..SearchStep::default()
                };
                settle(&mut step, done, Some(reply), &Keys);
                let built = serde_json::to_value(&step).unwrap();
                for (field, value) in expected.as_object().unwrap() {
                    assert_eq!(&built[field], value, "{} {tool} {field}", case["name"]);
                }
            }
        }
    }

    #[test]
    fn page_after_says_where_and_what_changed() {
        let moved = json!({ "ok": true, "title": "Shop", "url": "https://a.test/", "changed": "The page navigated to https://a.test/." });
        assert_eq!(
            acted(Some(&moved), "Clicked."),
            "Clicked. Page: \"Shop\" at https://a.test/. The page navigated to https://a.test/."
        );
        let dialog = json!({ "ok": true, "url": "https://a.test/", "dialog": { "type": "confirm", "message": "Sure?" } });
        assert_eq!(
            page_after(&dialog),
            "A confirm dialog is open: \"Sure?\". Call browser_dialog to answer it."
        );
        assert_eq!(acted(Some(&json!({ "ok": true })), "Done."), "Done. ");
        assert_eq!(
            with_change(Some(&json!({ "ok": true })), "Pressed \"a\".".to_owned()),
            "Pressed \"a\"."
        );
    }

    #[test]
    fn scroll_words_follow_the_larger_move() {
        let words = |args: Value| scroll_words(&args, &EnglishText);
        assert_eq!(
            words(json!({ "ref": "e3", "to": "top" })),
            EnglishText.text("bsScrollView")
        );
        assert_eq!(
            words(json!({ "to": "bottom" })),
            EnglishText.text("bsScrollBottom")
        );
        assert_eq!(
            words(json!({ "dx": -400, "dy": 100 })),
            EnglishText.text("bsScrollLeft")
        );
        assert_eq!(
            words(json!({ "dy": "-300" })),
            EnglishText.text("bsScrollUp")
        );
        assert_eq!(words(json!({})), EnglishText.text("bsScrollDown"));
    }

    #[test]
    fn points_are_a_ref_or_both_coordinates() {
        assert_eq!(
            point_arg(&json!({ "ref": "e2", "x": 1, "y": 2 }), "ref", "x", "y"),
            Some(json!("e2"))
        );
        assert_eq!(
            point_arg(
                &json!({ "from_x": "10", "from_y": 20.5 }),
                "from",
                "from_x",
                "from_y"
            ),
            Some(json!({ "x": 10, "y": 20.5 }))
        );
        assert_eq!(
            point_arg(&json!({ "x": 5, "y": "" }), "ref", "x", "y"),
            None
        );
    }

    #[test]
    fn actions_off_leaves_out_the_free_tools() {
        assert_eq!(browser_specs(true).len(), 19);
        let names: Vec<String> = browser_specs(false)
            .iter()
            .map(|spec| spec.name().to_owned())
            .collect();
        assert_eq!(names.len(), 12);
        assert!(
            ACTIONS_ONLY
                .iter()
                .all(|name| !names.iter().any(|kept| kept == name))
        );
    }
}
