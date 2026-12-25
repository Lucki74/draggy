//! Prints through WKWebView, which has no DevTools Protocol. Its own print call draws inside the app, and a page it
//! cannot draw ends the app. So the page is set in columns as large as a sheet, and WebKit's process captures each.

use std::cell::Cell;
use std::time::{Duration, Instant};

use block2::RcBlock;
use draggy_documents::pdf_pages::{Paper, bind_pages};
use objc2::MainThreadOnly;
use objc2::runtime::AnyObject;
use objc2_foundation::{NSData, NSError, NSPoint, NSRect, NSSize, NSString};
use objc2_web_kit::{WKPDFConfiguration, WKWebView};
use tauri::Webview;
use tokio::sync::oneshot;

use super::{MARGIN_ENDS, MARGIN_SIDES, PAPER_HEIGHT, PAPER_WIDTH, PRINT_TIMEOUT};

const LAYOUT: &str = "The document took too long to lay out.";
const PRINTING: &str = "The document took too long to print.";
const CLOSED: &str = "the print window closed";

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

/// Sets the page in columns and answers their width, their height and how many there are. A page wider than the sheet
/// may break long words, and what is still too wide gets wider columns, which the binding scales down.
const COLUMNS: &str = r"(width, height, gap) => {
    const page = document.documentElement;
    const direction = getComputedStyle(page).direction;
    const add = (css) => {
        const style = document.createElement('style');
        style.textContent = css;
        page.append(style);
    };
    add('html { margin: 0 !important; padding: 0 !important; }');
    if (page.scrollWidth > width) add('* { overflow-wrap: anywhere !important; }');
    const wide = Math.max(width, page.scrollWidth);
    const tall = Math.floor((height * wide) / width);
    add(`html {
        box-sizing: border-box !important; width: ${wide}px !important; height: ${tall}px !important;
        min-height: 0 !important; max-height: none !important; overflow: visible !important;
        columns: ${wide}px auto !important; column-gap: ${gap}px !important; column-fill: auto !important;
        direction: ltr !important;
    }
    body { direction: ${direction}; height: auto !important; min-height: 0 !important; }`);
    // WebKit leaves a heading at the foot of a column even when its style forbids that.
    const column = (box) => Math.floor(box.left / (wide + gap));
    for (const heading of document.querySelectorAll('h1, h2, h3, h4, h5, h6')) {
        const [below] = heading.nextElementSibling?.getClientRects() ?? [];
        if (below && column(heading.getBoundingClientRect()) < column(below)) {
            heading.style.setProperty('break-before', 'column', 'important');
        }
    }
    return JSON.stringify([wide, tall, Math.round((page.scrollWidth + gap) / (wide + gap))]);
}";

/// Runs `job` on the main thread against the window's WKWebView and waits for its answer.
async fn on_view<T: Send + 'static>(
    webview: &Webview,
    job: impl FnOnce(&WKWebView) -> T + Send + 'static,
) -> Result<T, String> {
    let (tx, rx) = oneshot::channel();
    webview
        .with_webview(move |platform| {
            // SAFETY: on macOS the platform webview is a live WKWebView, used on the main thread.
            let view = unsafe { &*(platform.inner() as *const WKWebView) };
            let _ = tx.send(job(view));
        })
        .map_err(|error| error.to_string())?;
    rx.await.map_err(|_| CLOSED.to_owned())
}

/// Waits for an answer that WebKit sends later, failing with `message` if it takes too long.
async fn answer<T>(rx: oneshot::Receiver<Result<T, String>>, message: &str) -> Result<T, String> {
    match tokio::time::timeout(PRINT_TIMEOUT, rx).await {
        Ok(Ok(result)) => result,
        Ok(Err(_)) => Err(CLOSED.to_owned()),
        Err(_) => Err(message.to_owned()),
    }
}

fn reason(error: *mut NSError, otherwise: &str) -> String {
    // SAFETY: WebKit hands over a valid error or null.
    unsafe { error.as_ref() }.map_or_else(
        || otherwise.to_owned(),
        |error| error.localizedDescription().to_string(),
    )
}

pub async fn print(webview: &Webview, html: &str) -> Result<Vec<u8>, String> {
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
        unsafe { view.loadHTMLString_baseURL(&NSString::from_str(&html), None) };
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
    let (tx, rx) = oneshot::channel();
    on_view(webview, move |view| {
        let tx = Cell::new(Some(tx));
        let done = RcBlock::new(move |value: *mut AnyObject, error: *mut NSError| {
            let Some(tx) = tx.take() else { return };
            // SAFETY: WebKit hands over a valid object or null.
            let text = unsafe { value.as_ref() }.and_then(|value| value.downcast_ref::<NSString>());
            let _ = tx.send(
                text.map(NSString::to_string)
                    .ok_or_else(|| reason(error, "WebKit could not lay out the document.")),
            );
        });
        // SAFETY: WebKit keeps the block until it runs. The app's script runs although the page's own may not.
        unsafe {
            view.evaluateJavaScript_completionHandler(&NSString::from_str(&script), Some(&done));
        }
    })
    .await?;
    let text = answer(rx, LAYOUT).await?;
    let [width, height, count] = serde_json::from_str::<[f64; 3]>(&text)
        .map_err(|_| "WebKit could not lay out the document.".to_owned())?;
    if count > MAX_SHEETS {
        return Err(format!(
            "The document would fill {count} pages. At most {MAX_SHEETS} can be exported."
        ));
    }
    Ok((NSSize::new(width, height), count as u32))
}

/// One column as a PDF of a single page.
async fn capture(webview: &Webview, column: NSRect) -> Result<Vec<u8>, String> {
    let (tx, rx) = oneshot::channel();
    on_view(webview, move |view| {
        let tx = Cell::new(Some(tx));
        let done = RcBlock::new(move |data: *mut NSData, error: *mut NSError| {
            let Some(tx) = tx.take() else { return };
            // SAFETY: WebKit hands over valid data or null.
            let page = unsafe { data.as_ref() }.map(NSData::to_vec);
            let _ = tx.send(page.ok_or_else(|| reason(error, "WebKit made no PDF.")));
        });
        // SAFETY: this runs on the main thread, and WebKit keeps the block until it runs.
        unsafe {
            let configuration = WKPDFConfiguration::new(view.mtm());
            configuration.setRect(column);
            view.createPDFWithConfiguration_completionHandler(Some(&configuration), &done);
        }
    })
    .await?;
    answer(rx, PRINTING).await
}
