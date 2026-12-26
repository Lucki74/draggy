//! Prints a page to PDF with WebKitGTK, through the "Print to File" printer that comes with GTK. No dialog opens.

use std::cell::{Cell, RefCell};
use std::os::unix::fs::DirBuilderExt as _;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{Duration, Instant};

use draggy_documents::pdf_numbers::number_pages;
use gtk::glib;
use gtk::prelude::*;
use tauri::{AppHandle, Theme, Webview};
use tokio::sync::{Mutex, oneshot};
use webkit2gtk::{PrintOperation, PrintOperationExt, WebView, WebViewExt};

use super::pdf_writer::PRINT_TIMEOUT;

/// Millimetres: top, right, bottom, left. The same as the page margins in the document's styles.
const MARGINS: [f64; 4] = [18.0, 16.0, 16.0, 16.0];

/// GTK's list of print backends is one setting for the whole app, so one document prints at a time.
static ONE_AT_A_TIME: Mutex<()> = Mutex::const_new(());

thread_local! {
    /// The print under way. It lives on the main thread, and dropping it gives GTK its print backends back.
    static UNDER_WAY: RefCell<Option<Rc<Print>>> = const { RefCell::new(None) };
}

struct Print {
    _operation: PrintOperation,
    _backends: FileBackendOnly,
    failure: RefCell<Option<String>>,
    done: Cell<Option<oneshot::Sender<Result<(), String>>>>,
}

/// GTK's own file printer and no other, or GTK first searches the network for printers.
struct FileBackendOnly(Option<(gtk::Settings, Option<glib::GString>)>);

impl FileBackendOnly {
    fn new() -> Self {
        Self(gtk::Settings::default().map(|settings| {
            let before = settings.gtk_print_backends();
            settings.set_gtk_print_backends(Some("file"));
            (settings, before)
        }))
    }
}

impl Drop for FileBackendOnly {
    fn drop(&mut self) {
        if let Some((settings, before)) = &self.0 {
            settings.set_gtk_print_backends(before.as_deref());
        }
    }
}

/// Ends the print under way when dropped, so a timeout or a cancelled export leaves nothing behind either.
struct EndPrint(AppHandle);

impl Drop for EndPrint {
    fn drop(&mut self) {
        let _ = self.0.run_on_main_thread(|| drop(UNDER_WAY.take()));
    }
}

/// The theme the app shows now, for the print window. A window without one asks the desktop, which can hold up the
/// whole app for five seconds, and then gives the answer to every other window too.
pub async fn shown_theme(app: &AppHandle) -> Option<Theme> {
    let (tx, rx) = oneshot::channel();
    app.run_on_main_thread(move || {
        let dark = gtk::Settings::default()
            .is_some_and(|settings| settings.is_gtk_application_prefer_dark_theme());
        let _ = tx.send(if dark { Theme::Dark } else { Theme::Light });
    })
    .ok()?;
    rx.await.ok()
}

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

pub async fn print(app: &AppHandle, webview: &Webview, html: &str) -> Result<Vec<u8>, String> {
    let html = html.to_owned();
    on_view(webview, move |view| view.load_html(&html, None)).await?;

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
    let target = file.clone();
    let _turn = ONE_AT_A_TIME.lock().await;
    let _end = EndPrint(app.clone());
    let (tx, rx) = oneshot::channel();
    on_view(webview, move |view| print_to_file(view, &target, tx)).await??;
    match tokio::time::timeout(PRINT_TIMEOUT, rx).await {
        Ok(Ok(result)) => result?,
        Ok(Err(_)) => return Err("the print window closed".to_owned()),
        Err(_) => return Err("The document took too long to print.".to_owned()),
    }
    let printed = std::fs::read(&file).map_err(|error| error.to_string())?;
    number_pages(&printed).map_err(|error| error.to_string())
}

/// Starts printing. `done` hears once the file is written or printing has failed.
fn print_to_file(
    view: &WebView,
    target: &Path,
    done: oneshot::Sender<Result<(), String>>,
) -> Result<(), String> {
    let uri = glib::filename_to_uri(target, None).map_err(|error| error.to_string())?;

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

    let operation = PrintOperation::new(view);
    operation.set_print_settings(&settings);
    operation.set_page_setup(&page);

    let print = Rc::new(Print {
        _operation: operation.clone(),
        _backends: FileBackendOnly::new(),
        failure: RefCell::new(None),
        done: Cell::new(Some(done)),
    });
    let failed = Rc::downgrade(&print);
    operation.connect_failed(move |_, error| {
        if let Some(print) = failed.upgrade() {
            print.failure.replace(Some(error.to_string()));
        }
    });
    // It also follows a failure. A print that has already been ended is gone and says nothing.
    let finished = Rc::downgrade(&print);
    operation.connect_finished(move |_| {
        let Some(print) = finished.upgrade() else {
            return;
        };
        if let Some(done) = print.done.take() {
            let _ = done.send(print.failure.take().map_or(Ok(()), Err));
        }
    });
    UNDER_WAY.replace(Some(print));
    operation.print();
    Ok(())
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
