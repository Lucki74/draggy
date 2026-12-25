//! Prints through WKWebView, which has no DevTools Protocol. Its own print call draws inside the app, and a page it
//! cannot draw ends the app. So the page is set in columns as large as a sheet, and WebKit's process captures each.

use std::cell::Cell;
use std::time::{Duration, Instant};

use block2::RcBlock;
use draggy_documents::pdf_pages::{Paper, bind_pages};
use objc2::MainThreadOnly;
use objc2::runtime::AnyObject;
use objc2_foundation::{NSData, NSError, NSPoint, NSRect, NSSize, NSString, ns_string};
use objc2_web_kit::{WKPDFConfiguration, WKWebView};
use tauri::Webview;
use tokio::sync::oneshot;

use super::{MARGIN_ENDS, MARGIN_SIDES, PAPER_HEIGHT, PAPER_WIDTH, PRINT_TIMEOUT};

const LAYOUT: &str = "The document took too long to lay out.";
const PRINTING: &str = "The document took too long to print.";
const CLOSED: &str = "the print window closed";
const NO_LAYOUT: &str = "WebKit could not lay out the document.";
const OUT_OF_REACH: &str = "Part of the document lies outside the pages it would be printed on.";

/// For the whole export, however many sheets it has. Two thousand take about a minute.
const EXPORT_TIMEOUT: Duration = Duration::from_secs(300);

const POINTS_PER_INCH: f64 = 72.0;
const PIXELS_PER_INCH: f64 = 96.0;

/// What fits between the margins, in CSS pixels. The window has this size and no title bar, so a page made to fill the
/// screen fills the sheet.
pub const WIDTH: f64 = ((PAPER_WIDTH - 2.0 * MARGIN_SIDES) * PIXELS_PER_INCH).floor();
pub const HEIGHT: f64 = ((PAPER_HEIGHT - 2.0 * MARGIN_ENDS) * PIXELS_PER_INCH).floor();

/// Between columns, so that nothing drawn just outside one shows up in the next.
const GAP: f64 = 100.0;

/// A page can ask for any height, and each sheet takes a moment and some memory.
const MAX_SHEETS: f64 = 2000.0;

/// Sets the page in columns and answers their width, their height and how many there are, or none if part of it stays
/// out of reach. A page wider than the sheet is scaled down, to a third at most, which fits one made for a full screen.
const COLUMNS: &str = r"(width, height, gap) => {
    // Not document.documentElement, because a form with that name would take its place.
    const page = document.querySelector(':root');
    const body = page.querySelector('body') ?? page;
    // Without a modern doctype, the body is what tells the size of the whole page.
    const sized = document.compatMode === 'BackCompat' ? body : page;
    const add = (css) => {
        const style = document.createElement('style');
        style.textContent = css;
        page.append(style);
    };
    const { direction, position } = getComputedStyle(body);
    // Only a plain block at the top left fills columns from there.
    add(`html {
        display: block !important; position: static !important; float: none !important; zoom: 1 !important;
        transform: none !important; rotate: none !important; scale: none !important; translate: none !important;
        margin: 0 !important; padding: 0 !important;
    }
    html, body { writing-mode: horizontal-tb !important; }`);
    if (position === 'absolute' || position === 'fixed') {
        add('body { position: relative !important; inset: auto !important; }');
    }

    const widest = 3 * width;
    const forced = ['page', 'always', 'left', 'right', 'recto', 'verso'];
    const hasMore = (node, sibling) => {
        for (let other = node[sibling]; other; other = other[sibling]) {
            if (other.nodeType === 1 || (other.nodeType === 3 && other.data.trim())) return true;
        }
        return false;
    };
    // WebKit ignores a break at the very start or end of a box, so the outermost box it ends gets it. Before or after
    // everything on the page it would only add an empty sheet.
    const breakAt = (element, side, sibling) => {
        let box = element;
        while (box !== body && !hasMore(box, sibling)) box = box.parentNode;
        element.style.setProperty(side, 'auto', 'important');
        if (box !== body) box.style.setProperty(side, 'column', 'important');
    };
    for (const element of body.querySelectorAll('*')) {
        const style = getComputedStyle(element);
        if (style.position === 'absolute' || style.position === 'fixed') {
            // Text put far off the screen, for screen readers, would shrink the whole page.
            const box = element.getBoundingClientRect();
            if (box.left >= widest || box.right <= width - widest) {
                element.style.setProperty('display', 'none', 'important');
            }
        }
        const { breakBefore, breakAfter } = style;
        if (forced.includes(breakBefore)) breakAt(element, 'break-before', 'previousSibling');
        if (forced.includes(breakAfter)) breakAt(element, 'break-after', 'nextSibling');
    }

    if (sized.scrollWidth > width) {
        add('* { overflow-wrap: break-word !important; }');
        for (const image of page.querySelectorAll('img')) {
            if (image.getBoundingClientRect().width > width) {
                image.style.setProperty('max-width', '100%', 'important');
                image.style.setProperty('height', 'auto', 'important');
            }
        }
    }
    // Words cut anywhere are hard to read, but what goes over the edge is lost.
    if (sized.scrollWidth > widest) {
        add('* { overflow-wrap: anywhere !important; text-wrap-mode: wrap !important; }');
    }
    const wide = Math.min(Math.max(width, sized.scrollWidth), widest);
    const tall = Math.floor((height * wide) / width);
    add(`html {
        box-sizing: border-box !important; width: ${wide}px !important; height: ${tall}px !important;
        min-height: 0 !important; max-height: none !important; overflow: visible !important;
        columns: ${wide}px auto !important; column-gap: ${gap}px !important; column-fill: auto !important;
        direction: ltr !important;
    }
    body {
        direction: ${direction} !important; height: auto !important; min-height: 0 !important;
        max-height: none !important; overflow: visible !important;
    }`);
    // What is placed from the top of the page misses the columns, unless the body carries it along.
    if (sized.scrollHeight > tall) add('body { position: relative !important; }');

    // WebKit leaves a heading at the foot of a column even when its style forbids that.
    const column = (box) => Math.floor(box.left / (wide + gap));
    const headings = 'h1, h2, h3, h4, h5, h6';
    for (const heading of page.querySelectorAll(headings)) {
        const next = heading.nextElementSibling;
        const [below] = next?.getClientRects() ?? [];
        const own = column(heading.getBoundingClientRect());
        if (!below || own >= column(below)) continue;
        // With text below, the headings right above it come along, at most one of each other level.
        let first = heading;
        for (let level = 1; level < 6 && !next.matches(headings); level++) {
            const above = first.previousElementSibling;
            if (!above?.matches(headings) || column(above.getBoundingClientRect()) !== own) break;
            first = above;
        }
        first.style.setProperty('break-before', 'column', 'important');
    }
    const count = Math.round((sized.scrollWidth + gap) / (wide + gap));
    // A little may stick out at the foot of a column. A whole sheet more was never laid out in one.
    return JSON.stringify([wide, tall, sized.scrollHeight > 2 * tall ? 0 : count]);
}";

/// Runs `job` on the main thread against the window's WKWebView and waits for its answer.
async fn on_view<T: Send + 'static>(
    webview: &Webview,
    job: impl FnOnce(&WKWebView) -> T + Send + 'static,
) -> Result<T, String> {
    let (sender, receiver) = oneshot::channel();
    webview
        .with_webview(move |platform| {
            // SAFETY: on macOS the platform webview is a live WKWebView, used on the main thread.
            let view = unsafe { &*(platform.inner() as *const WKWebView) };
            let _ = sender.send(job(view));
        })
        .map_err(|error| error.to_string())?;
    receiver.await.map_err(|_| CLOSED.to_owned())
}

/// Waits for an answer that WebKit sends later, failing with `message` if it takes too long.
async fn answer<T>(
    receiver: oneshot::Receiver<Result<T, String>>,
    message: &str,
) -> Result<T, String> {
    match tokio::time::timeout(PRINT_TIMEOUT, receiver).await {
        Ok(Ok(result)) => result,
        Ok(Err(_)) => Err(CLOSED.to_owned()),
        Err(_) => Err(message.to_owned()),
    }
}

pub async fn print(webview: &Webview, html: &str) -> Result<Vec<u8>, String> {
    tokio::time::timeout(EXPORT_TIMEOUT, export(webview, html))
        .await
        .unwrap_or_else(|_| Err(PRINTING.to_owned()))
}

async fn export(webview: &Webview, html: &str) -> Result<Vec<u8>, String> {
    load(webview, html).await?;
    let (size, count) = set_columns(webview).await?;
    let mut sheets = Vec::new();
    for index in 0..count {
        let left = f64::from(index) * (size.width + GAP);
        sheets.push(capture(webview, NSRect::new(NSPoint::new(left, 0.0), size)).await?);
    }
    let paper = Paper {
        width: PAPER_WIDTH * POINTS_PER_INCH,
        height: PAPER_HEIGHT * POINTS_PER_INCH,
        margin_ends: MARGIN_ENDS * POINTS_PER_INCH,
        margin_sides: MARGIN_SIDES * POINTS_PER_INCH,
    };
    bind_pages(&sheets, &paper).map_err(|error| error.to_string())
}

async fn load(webview: &Webview, html: &str) -> Result<(), String> {
    let html = html.to_owned();
    on_view(webview, move |view| {
        // SAFETY: plain WebKit calls with owned arguments.
        unsafe {
            // The page's own print styles count, and a Mac in dark mode does not make a dark page.
            view.setMediaType(Some(ns_string!("print")));
            view.loadHTMLString_baseURL(&NSString::from_str(&html), None);
        }
    })
    .await?;

    let deadline = Instant::now() + PRINT_TIMEOUT;
    loop {
        tokio::time::sleep(Duration::from_millis(100)).await;
        // SAFETY: a read-only property.
        if !on_view(webview, |view| unsafe { view.isLoading() }).await? {
            return Ok(());
        }
        if Instant::now() > deadline {
            return Err(LAYOUT.to_owned());
        }
    }
}

async fn set_columns(webview: &Webview) -> Result<(NSSize, u32), String> {
    let script = format!("({COLUMNS})({WIDTH}, {HEIGHT}, {GAP})");
    let (sender, receiver) = oneshot::channel();
    on_view(webview, move |view| {
        let sender = Cell::new(Some(sender));
        let done = RcBlock::new(move |value: *mut AnyObject, _: *mut NSError| {
            let Some(sender) = sender.take() else { return };
            // SAFETY: WebKit hands over a valid object or null.
            let text = unsafe { value.as_ref() }.and_then(|value| value.downcast_ref::<NSString>());
            let text = text.map(NSString::to_string);
            let _ = sender.send(text.ok_or_else(|| NO_LAYOUT.to_owned()));
        });
        // SAFETY: WebKit keeps the block until it runs. The app's script runs although the page's own may not.
        unsafe {
            view.evaluateJavaScript_completionHandler(&NSString::from_str(&script), Some(&done));
        }
    })
    .await?;
    let text = answer(receiver, LAYOUT).await?;
    let [width, height, count] =
        serde_json::from_str::<[f64; 3]>(&text).map_err(|_| NO_LAYOUT.to_owned())?;
    if count < 1.0 {
        return Err(OUT_OF_REACH.to_owned());
    }
    if count > MAX_SHEETS {
        return Err(format!(
            "The document would fill {count} pages. At most {MAX_SHEETS} can be exported."
        ));
    }
    Ok((NSSize::new(width, height), count as u32))
}

/// One column as a PDF of a single page.
async fn capture(webview: &Webview, column: NSRect) -> Result<Vec<u8>, String> {
    let (sender, receiver) = oneshot::channel();
    on_view(webview, move |view| {
        let sender = Cell::new(Some(sender));
        let done = RcBlock::new(move |data: *mut NSData, error: *mut NSError| {
            let Some(sender) = sender.take() else { return };
            // SAFETY: WebKit hands over valid data and a valid error, or null.
            let (page, error) = unsafe { (data.as_ref(), error.as_ref()) };
            let _ = sender.send(page.map(NSData::to_vec).ok_or_else(|| {
                error.map_or_else(
                    || "WebKit made no PDF.".to_owned(),
                    |error| error.localizedDescription().to_string(),
                )
            }));
        });
        // SAFETY: this runs on the main thread, and WebKit keeps the block until it runs.
        unsafe {
            let configuration = WKPDFConfiguration::new(view.mtm());
            configuration.setRect(column);
            view.createPDFWithConfiguration_completionHandler(Some(&configuration), &done);
        }
    })
    .await?;
    answer(receiver, PRINTING).await
}
