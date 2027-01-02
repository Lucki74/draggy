//! Prints a page to PDF with WebKitGTK, through the "Print to File" printer that comes with GTK. No dialog opens.

use std::cell::{Cell, RefCell};
use std::os::unix::fs::DirBuilderExt as _;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{Duration, Instant};

use draggy_documents::pdf_pages::number_pages;
use gtk::glib;
use gtk::prelude::*;
use tauri::{AppHandle, Theme, Webview};
use tokio::sync::{Mutex, mpsc, oneshot, watch};
use webkit2gtk::{
    PrintOperation, PrintOperationExt, SettingsExt, UserContentInjectedFrames,
    UserContentManagerExt, UserStyleLevel, UserStyleSheet, WebView, WebViewExt,
};

use super::{MARGIN_ENDS, MARGIN_SIDES, PRINT_TIMEOUT};

/// Without these, joined letters such as "fi" are missing from copied text, parts that are laid out only when seen stay
/// empty, a long word is cut off at the side, and a document with nothing in it has no page to print.
const STYLES: &str = "
    * { font-variant-ligatures: no-common-ligatures !important; content-visibility: visible !important; }
    html { display: block !important; contain: none !important; min-height: 1px; overflow-wrap: break-word; }";

/// The room between the margins as WebKitGTK lays it out, in its pixels. A hidden window has no size of its own, and a
/// box as high as the window would then have no height.
const WIDTH: i32 = 630;
const HEIGHT: i32 = 930;

/// Gets the page ready for paper and answers its width. Animations stand still in a hidden window, so text that fades
/// in would be missing. One that follows scrolling may also hide its text in the end, and is left out then.
const PREPARE: &str = "(() => {
    // An element can hide a property of the document behind its name, so these are read from where they are defined.
    const page = Document.prototype.querySelector.call(document, ':root');
    const timeline = Object.getOwnPropertyDescriptor(Document.prototype, 'timeline').get.call(document);
    for (const animation of Document.prototype.getAnimations.call(document)) {
        if (animation.playState === 'paused') continue;
        const scrolls = animation.timeline !== timeline;
        try {
            if (scrolls) animation.timeline = timeline;
            animation.finish();
            if (scrolls && getComputedStyle(animation.effect.target).opacity === '0') animation.cancel();
            else animation.commitStyles();
        } catch {
            // It has no end, or belongs to a part without styles of its own.
        }
    }
    const room = page.clientWidth;
    const set = (element, name, value) => element.style.setProperty(name, value, 'important');
    for (const picture of page.querySelectorAll('img')) {
        if (picture.width <= room) continue;
        set(picture, 'max-width', '100%');
        set(picture, 'height', 'auto');
    }
    // A long address in a table breaks, and a table that scrolls sideways shows all its columns.
    for (const cell of page.querySelectorAll('td, th')) {
        if (cell.offsetWidth > room / 2) set(cell, 'overflow-wrap', 'anywhere');
    }
    for (const box of page.querySelectorAll('div, figure, section, main, article')) {
        const style = getComputedStyle(box);
        const scrolls = (way) => ['auto', 'scroll'].includes(way);
        if (scrolls(style.overflowX) && box.scrollWidth > box.clientWidth && box.scrollWidth <= 2 * room) {
            set(box, 'overflow', 'visible');
        }
        // One that scrolls most of the window holds the page's own text, which goes on over the next sheets.
        if (!scrolls(style.overflowY) || box.scrollHeight <= box.clientHeight) continue;
        if (box.clientHeight < page.clientHeight / 2) continue;
        for (let part = box; part; part = part.parentElement) {
            set(part, 'height', 'auto');
            set(part, 'max-height', 'none');
            set(part, 'overflow', 'visible');
            if (getComputedStyle(part).position === 'fixed') set(part, 'position', 'static');
        }
    }
    const body = page.querySelector('body') ?? page;
    const cutsOff = [page, body].some((part) => getComputedStyle(part).overflowX !== 'visible');
    return cutsOff ? room : page.scrollWidth;
})()";

const ENDED: &str = "WebKit stopped while it laid out the document.";

/// A page wider than the paper is scaled down, but not below this. What makes it even wider, such as a link for screen
/// readers, was put out of sight on purpose.
const SMALLEST: f64 = 0.25;

/// Printing changes GTK's settings for the whole app, so one document prints at a time.
static ONE_AT_A_TIME: Mutex<()> = Mutex::const_new(());

thread_local! {
    /// The print under way. It lives on the main thread, and dropping it gives GTK its settings back.
    static UNDER_WAY: RefCell<Option<Rc<Print>>> = const { RefCell::new(None) };
}

struct Print {
    _operation: PrintOperation,
    _settings: PrintingSettings,
    failure: RefCell<Option<String>>,
    done: Cell<Option<oneshot::Sender<Result<(), String>>>>,
}

/// GTK's own file printer and no other, or GTK first searches the network for printers. And no fitting of letters to
/// the screen's pixels, which would space them unevenly on paper.
struct PrintingSettings(Option<(gtk::Settings, Option<glib::GString>)>);

impl PrintingSettings {
    fn new() -> Self {
        Self(gtk::Settings::default().map(|settings| {
            let before = settings.gtk_print_backends();
            settings.set_gtk_print_backends(Some("file"));
            settings.set_gtk_xft_hinting(0);
            (settings, before)
        }))
    }
}

impl Drop for PrintingSettings {
    fn drop(&mut self) {
        if let Some((settings, before)) = &self.0 {
            settings.set_gtk_print_backends(before.as_deref());
            settings.reset_property("gtk-xft-hinting");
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
    // WebKit draws the page in a process of its own, which a huge document can bring down.
    let (ended, mut has_ended) = watch::channel(false);
    on_view(webview, move |view| {
        view.connect_web_process_terminated(move |_, _| {
            ended.send_replace(true);
        });
    })
    .await?;
    let alive = has_ended.clone();
    tokio::select! {
        printed = print_page(app, webview, html, alive) => printed,
        Ok(_) = has_ended.wait_for(|ended| *ended) => Err(ENDED.to_owned()),
    }
}

async fn print_page(
    app: &AppHandle,
    webview: &Webview,
    html: &str,
    has_ended: watch::Receiver<bool>,
) -> Result<Vec<u8>, String> {
    let html = html.to_owned();
    on_view(webview, move |view| {
        // The page's own scripts stay off, also while `prepare` runs the app's.
        if let Some(settings) = WebViewExt::settings(view) {
            settings.set_enable_javascript_markup(false);
        }
        if let Some(styles) = view.user_content_manager() {
            styles.add_style_sheet(&UserStyleSheet::new(
                STYLES,
                UserContentInjectedFrames::AllFrames,
                UserStyleLevel::User,
                &[],
                &[],
            ));
        }
        view.size_allocate(&gtk::Allocation::new(0, 0, WIDTH, HEIGHT));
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

    let fitting = f64::from(WIDTH) / prepare(webview).await?;
    let scale = if (SMALLEST..1.0).contains(&fitting) {
        fitting
    } else {
        1.0
    };

    let folder = PrintFolder::new()?;
    let file = folder.0.join("document.pdf");
    let target = file.clone();
    let _turn = ONE_AT_A_TIME.lock().await;
    let _end = EndPrint(app.clone());
    let (tx, rx) = oneshot::channel();
    on_view(webview, move |view| {
        // Without its process the view has no page, and WebKit would crash the whole app on it.
        if *has_ended.borrow() {
            return Err(ENDED.to_owned());
        }
        print_to_file(view, &target, scale, tx)
    })
    .await??;
    match tokio::time::timeout(PRINT_TIMEOUT, rx).await {
        Ok(Ok(result)) => result?,
        Ok(Err(_)) => return Err("the print window closed".to_owned()),
        Err(_) => return Err("The document took too long to print.".to_owned()),
    }
    let printed = std::fs::read(&file).map_err(|error| error.to_string())?;
    number_pages(&printed).map_err(|error| error.to_string())
}

/// Lets scripts run in the window or not. With them on, WebKit leaves out what a page says in `noscript`.
async fn let_scripts_run(webview: &Webview, on: bool) -> Result<(), String> {
    on_view(webview, move |view| {
        if let Some(settings) = WebViewExt::settings(view) {
            settings.set_enable_javascript(on);
        }
    })
    .await
}

/// Runs [`PREPARE`] and answers the page's width, or the paper's if the page does not tell.
async fn prepare(webview: &Webview) -> Result<f64, String> {
    let_scripts_run(webview, true).await?;
    let (tx, mut rx) = mpsc::unbounded_channel();
    webview
        .eval_with_callback(PREPARE, move |width| {
            let _ = tx.send(width);
        })
        .map_err(|error| error.to_string())?;
    let width = tokio::time::timeout(PRINT_TIMEOUT, rx.recv())
        .await
        .map_err(|_| "The document took too long to lay out.".to_owned())?;
    let_scripts_run(webview, false).await?;
    Ok(width
        .and_then(|width| width.parse().ok())
        .unwrap_or(f64::from(WIDTH)))
}

/// Starts printing. `done` hears once the file is written or printing has failed.
fn print_to_file(
    view: &WebView,
    target: &Path,
    scale: f64,
    done: oneshot::Sender<Result<(), String>>,
) -> Result<(), String> {
    let uri = glib::filename_to_uri(target, None).map_err(|error| error.to_string())?;

    // GTK finds a printer by the name it shows, which is translated.
    let printer = glib::dgettext(Some("gtk30"), "Print to File");
    let settings = gtk::PrintSettings::new();
    settings.set_printer(&printer);
    settings.set("output-uri", Some(&uri));
    settings.set("output-file-format", Some("pdf"));
    settings.set_scale(scale * 100.0);

    let page = gtk::PageSetup::new();
    page.set_paper_size(&gtk::PaperSize::new(Some("iso_a4")));
    page.set_top_margin(MARGIN_ENDS, gtk::Unit::Inch);
    page.set_right_margin(MARGIN_SIDES, gtk::Unit::Inch);
    page.set_bottom_margin(MARGIN_ENDS, gtk::Unit::Inch);
    page.set_left_margin(MARGIN_SIDES, gtk::Unit::Inch);

    let operation = PrintOperation::new(view);
    operation.set_print_settings(&settings);
    operation.set_page_setup(&page);

    let print = Rc::new(Print {
        _operation: operation.clone(),
        _settings: PrintingSettings::new(),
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
    keep_out_of_recent_files(uri);
    operation.print();
    Ok(())
}

/// GTK adds every file it prints to the desktop's list of recent files, a moment after it is done. This one is gone by
/// then, so it is taken out again.
fn keep_out_of_recent_files(uri: glib::GString) {
    let Some(recent) = gtk::RecentManager::default() else {
        return;
    };
    let handler = Rc::new(Cell::new(None));
    let own = handler.clone();
    handler.set(Some(recent.connect_changed(move |recent| {
        if recent.remove_item(&uri).is_ok()
            && let Some(handler) = own.take()
        {
            recent.disconnect(handler);
        }
    })));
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
