//! Writes a PDF from Markdown or HTML. The webview lays the document out in a hidden window with no capabilities and
//! scripts switched off: WebView2 prints it, WKWebView captures it page by page.
// Off Windows only the tests reach the CDP printing code.
#![cfg_attr(not(windows), allow(dead_code))]

use std::path::Path;
#[cfg(target_os = "macos")]
use std::sync::Arc;
#[cfg(any(windows, target_os = "macos"))]
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use draggy_documents::print_page::build_document;
use serde_json::{Value, json};
use tauri::AppHandle;
#[cfg(target_os = "macos")]
use tauri::WindowEvent;
#[cfg(any(windows, target_os = "macos"))]
use tauri::{Manager, Url, WebviewUrl, WebviewWindowBuilder};
#[cfg(target_os = "macos")]
use tokio::sync::Notify;

use crate::browser::cdp::Cdp;
#[cfg(windows)]
use crate::browser::cdp_webview2::WebView2Cdp;

#[cfg(target_os = "macos")]
mod webkit;

/// How long Chromium is given to lay out and to print one document.
const PRINT_TIMEOUT: Duration = Duration::from_secs(30);

/// Inches. A4 is 8.27 by 11.69 in.
const PAPER_WIDTH: f64 = 8.27;
const PAPER_HEIGHT: f64 = 11.69;
const MARGIN_ENDS: f64 = 0.7;
const MARGIN_SIDES: f64 = 0.65;

const FOOTER_TEMPLATE: &str = r##"<div style="width:100%; font-family:sans-serif; font-size:8px; color:#888; text-align:center; margin:0 12mm;"><span class="pageNumber"></span> / <span class="totalPages"></span></div>"##;

#[cfg(any(windows, target_os = "macos"))]
static WINDOWS: AtomicU64 = AtomicU64::new(0);

/// Tauri tells macOS windows apart by address. A window opened before the last one is fully gone can get its address,
/// and then be closed in its place, so no print window opens while another closes.
#[cfg(target_os = "macos")]
static OPEN_OR_CLOSE: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// How long a closing print window may take before the next one opens anyway.
#[cfg(target_os = "macos")]
const CLOSE_TIMEOUT: Duration = Duration::from_secs(5);

/// Writes `content` as a PDF at `path`.
pub async fn write_pdf(app: &AppHandle, path: &Path, content: &str) -> Result<(), String> {
    let title = path
        .file_stem()
        .and_then(|stem| stem.to_str())
        .unwrap_or("Document");
    let html = build_document(Some(content), Some(title));
    let bytes = print_in_window(app, &html).await?;
    super::documents::replace_file(path, |file| {
        std::io::Write::write_all(file, &bytes).map_err(|error| error.to_string())
    })
}

/// Prints `html` in a hidden window. The window is destroyed whether or not printing works.
#[cfg(any(windows, target_os = "macos"))]
async fn print_in_window(app: &AppHandle, html: &str) -> Result<Vec<u8>, String> {
    let label = format!("pdf-writer-{}", WINDOWS.fetch_add(1, Ordering::Relaxed));
    let blank = Url::parse("about:blank").map_err(|error| error.to_string())?;
    // No capability names this label, so the page has no IPC, events or plugins.
    let builder = WebviewWindowBuilder::new(app, &label, WebviewUrl::External(blank))
        .visible(false)
        .focused(false)
        .inner_size(794.0, 1123.0)
        // A second lock: `disarm` leaves the page no way to send itself elsewhere, which the policy would allow.
        .on_navigation(|url| url.scheme() == "about");
    // On Windows the printing code switches scripts off itself, through the DevTools Protocol.
    #[cfg(target_os = "macos")]
    let builder = builder
        .inner_size(webkit::WIDTH, webkit::HEIGHT)
        .decorations(false)
        .disable_javascript();
    #[cfg(target_os = "macos")]
    let turn = OPEN_OR_CLOSE.lock().await;
    let window = builder.build().map_err(|error| error.to_string())?;
    #[cfg(target_os = "macos")]
    drop(turn);
    #[cfg(target_os = "macos")]
    let gone = {
        let gone = Arc::new(Notify::new());
        let told = gone.clone();
        window.on_window_event(move |event| {
            if matches!(event, WindowEvent::Destroyed) {
                told.notify_one();
            }
        });
        gone
    };

    let printed = match app.get_webview(&label) {
        #[cfg(windows)]
        Some(webview) => print(&WebView2Cdp::new(webview), html).await,
        #[cfg(target_os = "macos")]
        Some(webview) => webkit::print(&webview, html).await,
        None => Err("the print window is not available".to_owned()),
    };
    #[cfg(target_os = "macos")]
    let _turn = OPEN_OR_CLOSE.lock().await;
    let _ = window.destroy();
    #[cfg(target_os = "macos")]
    let _ = tokio::time::timeout(CLOSE_TIMEOUT, gone.notified()).await;
    printed
}

/// WebKitGTK has no PDF capture the app can reach yet.
#[cfg(not(any(windows, target_os = "macos")))]
async fn print_in_window(_app: &AppHandle, _html: &str) -> Result<Vec<u8>, String> {
    Err("Exporting a PDF is not available on Linux yet.".to_owned())
}

/// Sends one command, failing with `message` if the page does not answer in time.
async fn send(cdp: &impl Cdp, method: &str, params: Value, message: &str) -> Result<Value, String> {
    match tokio::time::timeout(PRINT_TIMEOUT, cdp.call(method, params)).await {
        Ok(Ok(value)) => Ok(value),
        Ok(Err(error)) => Err(error.0),
        Err(_) => Err(message.to_owned()),
    }
}

async fn print(cdp: &impl Cdp, html: &str) -> Result<Vec<u8>, String> {
    const LAYOUT: &str = "The document took too long to lay out.";
    const PRINTING: &str = "The document took too long to print.";

    send(
        cdp,
        "Emulation.setScriptExecutionDisabled",
        json!({ "value": true }),
        LAYOUT,
    )
    .await?;
    let tree = send(cdp, "Page.getFrameTree", json!({}), LAYOUT).await?;
    let frame_id = tree["frameTree"]["frame"]["id"]
        .as_str()
        .ok_or("the print window has no page")?
        .to_owned();
    send(
        cdp,
        "Page.setDocumentContent",
        json!({ "frameId": frame_id, "html": html }),
        LAYOUT,
    )
    .await?;

    let pdf = send(
        cdp,
        "Page.printToPDF",
        json!({
            "printBackground": true,
            "paperWidth": PAPER_WIDTH,
            "paperHeight": PAPER_HEIGHT,
            "marginTop": MARGIN_ENDS,
            "marginBottom": MARGIN_ENDS,
            "marginLeft": MARGIN_SIDES,
            "marginRight": MARGIN_SIDES,
            "displayHeaderFooter": true,
            "headerTemplate": "<div></div>",
            "footerTemplate": FOOTER_TEMPLATE,
            "generateTaggedPDF": true,
            "generateDocumentOutline": true,
        }),
        PRINTING,
    )
    .await?;
    let data = pdf["data"]
        .as_str()
        .ok_or("the printer returned no document")?;
    STANDARD
        .decode(data)
        .map_err(|_| "the printer returned an unreadable document".to_owned())
}
