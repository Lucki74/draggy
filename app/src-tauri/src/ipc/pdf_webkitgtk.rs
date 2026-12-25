//! Prints a page to PDF with WebKitGTK, through the "Print to File" printer that comes with GTK. No dialog opens.

use std::cell::Cell;
use std::os::unix::fs::DirBuilderExt as _;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{Duration, Instant};

use gtk::glib;
use gtk::prelude::*;
use tauri::Webview;
use tokio::sync::oneshot;
use webkit2gtk::{PrintOperation, PrintOperationExt, SettingsExt, WebView, WebViewExt};

use super::pdf_writer::PRINT_TIMEOUT;

/// Millimetres: top, right, bottom, left. The same as the page margins in the document's styles.
const MARGINS: [f64; 4] = [18.0, 16.0, 16.0, 16.0];

/// Runs `job` on the main thread against the window's page and waits for its answer.
async fn on_view<T: Send + 'static>(
    webview: &Webview,
    job: impl FnOnce(&WebView) -> T + Send + 'static,
) -> Result<T, String> {
    let (tx, rx) = oneshot::channel();
    webview
        .with_webview(move |platform| {
            let _ = tx.send(job(&platform.inner()));
        })
        .map_err(|error| error.to_string())?;
    rx.await.map_err(|_| "the print window closed".to_owned())
}

pub async fn print(webview: &Webview, html: &str) -> Result<Vec<u8>, String> {
    let html = html.to_owned();
    on_view(webview, move |view| {
        if let Some(settings) = WebViewExt::settings(view) {
            settings.set_enable_javascript(false);
        }
        view.load_html(&html, None);
    })
    .await?;

    let deadline = Instant::now() + PRINT_TIMEOUT;
    loop {
        tokio::time::sleep(Duration::from_millis(100)).await;
        if !on_view(webview, |view| view.is_loading()).await? {
            break;
        }
        if Instant::now() > deadline {
            return Err("The document took too long to lay out.".to_owned());
        }
    }

    let folder = PrintFolder::new()?;
    let file = folder.0.join("document.pdf");
    let (tx, rx) = oneshot::channel();
    let target = file.clone();
    on_view(webview, move |view| {
        print_to_file(view, &target, move |result| {
            let _ = tx.send(result);
        });
    })
    .await?;
    match tokio::time::timeout(PRINT_TIMEOUT, rx).await {
        Ok(Ok(result)) => result?,
        Ok(Err(_)) => return Err("the print window closed".to_owned()),
        Err(_) => return Err("The document took too long to print.".to_owned()),
    }
    std::fs::read(&file).map_err(|error| error.to_string())
}

/// Starts printing and calls `done` once the file is written or printing has failed.
fn print_to_file(view: &WebView, target: &Path, done: impl FnOnce(Result<(), String>) + 'static) {
    let uri = match glib::filename_to_uri(target, None) {
        Ok(uri) => uri,
        Err(error) => return done(Err(error.to_string())),
    };

    // GTK finds a printer by the name it shows, which is translated.
    let printer = glib::dgettext(Some("gtk30"), "Print to File");
    let settings = gtk::PrintSettings::new();
    settings.set_printer(&printer);
    settings.set("output-uri", Some(&uri));
    settings.set("output-file-format", Some("pdf"));

    let [top, right, bottom, left] = MARGINS;
    let page = gtk::PageSetup::new();
    page.set_paper_size(&gtk::PaperSize::new(Some("iso_a4")));
    page.set_top_margin(top, gtk::Unit::Mm);
    page.set_right_margin(right, gtk::Unit::Mm);
    page.set_bottom_margin(bottom, gtk::Unit::Mm);
    page.set_left_margin(left, gtk::Unit::Mm);

    // Only GTK's own file printer, or it first searches the network for printers.
    let backends = gtk::Settings::default().map(|gtk| {
        let before = gtk.gtk_print_backends();
        gtk.set_gtk_print_backends(Some("file"));
        (gtk, before)
    });

    let operation = PrintOperation::new(view);
    operation.set_print_settings(&settings);
    operation.set_page_setup(&page);

    let failure = Rc::new(Cell::new(None));
    let failed = Rc::clone(&failure);
    operation.connect_failed(move |_, error| failed.set(Some(error.to_string())));

    // `finished` also follows a failure. The closure keeps the operation alive until then.
    let last = Cell::new(Some((done, backends, operation.clone())));
    operation.connect_finished(move |_| {
        let Some((done, backends, _operation)) = last.take() else {
            return;
        };
        if let Some((gtk, before)) = backends {
            gtk.set_gtk_print_backends(before.as_deref());
        }
        done(failure.take().map_or(Ok(()), Err));
    });
    operation.print();
}

/// A folder only this user can open, removed when dropped.
struct PrintFolder(PathBuf);

impl PrintFolder {
    fn new() -> Result<Self, String> {
        let mut token = [0u8; 8];
        getrandom::fill(&mut token).map_err(|error| error.to_string())?;
        let path =
            std::env::temp_dir().join(format!("draggy-print-{:016x}", u64::from_ne_bytes(token)));
        std::fs::DirBuilder::new()
            .mode(0o700)
            .create(&path)
            .map_err(|error| error.to_string())?;
        Ok(Self(path))
    }
}

impl Drop for PrintFolder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}
