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
const OUT_OF_REACH: &str = "Part of the document would be missing from the pages. Something in it is more than three times as wide as the paper, or placed outside the page.";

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
    const started = performance.now();
    // An element can hide a property of the document or of a form behind its own name, so these are read from where
    // they are defined.
    const own = (type, name) => {
        const { get, value } = Object.getOwnPropertyDescriptor(type.prototype, name);
        return (target, ...rest) => (get ?? value).call(target, ...rest);
    };
    const parentOf = own(Node, 'parentNode');
    const boxOf = own(Element, 'getBoundingClientRect');
    const boxesOf = own(Element, 'getClientRects');
    const matches = own(Element, 'matches');
    const childrenOf = own(Element, 'children');
    const nextOf = own(Element, 'nextElementSibling');
    const contains = own(Node, 'contains');
    const pictures = 'img, svg, canvas, video, hr, input, textarea, select';
    const formStyle = own(HTMLElement, 'style');
    const page = own(Document, 'querySelector')(document, ':root');
    const body = page.querySelector('body') ?? page;
    // Without a modern doctype, the body is what tells the size of the whole page.
    const sized = own(Document, 'compatMode')(document) === 'BackCompat' ? body : page;

    // On the element itself these win over any rule of the page, also over its important ones.
    const set = (element, styles) => {
        const style = element instanceof HTMLFormElement ? formStyle(element) : element.style;
        for (const [name, value] of Object.entries(styles)) style.setProperty(name, value, 'important');
    };
    const setAll = (styles) => {
        const sheet = own(Document, 'createElement')(document, 'style');
        sheet.textContent = `* { ${styles} }`;
        page.append(sheet);
    };

    // Only a plain block at the top left fills columns from there.
    const { direction, position } = getComputedStyle(body);
    const cutsOff = [page, body].some((element) => ['hidden', 'clip'].includes(getComputedStyle(element).overflowX));
    const plain = { contain: 'none', 'content-visibility': 'visible', 'writing-mode': 'horizontal-tb' };
    set(body, plain);
    if (position === 'absolute' || position === 'fixed') set(body, { position: 'relative', inset: 'auto' });
    set(page, {
        ...plain, display: 'block', position: 'static', float: 'none', margin: '0', padding: '0',
        zoom: '1', transform: 'none', rotate: 'none', scale: 'none', translate: 'none',
    });

    if (sized.scrollWidth > width) {
        const wide = [...page.querySelectorAll('img')]
            .map((picture) => [picture, boxOf(picture).width])
            .filter(([, before]) => before > width);
        for (const [picture] of wide) set(picture, { 'max-width': '100%' });
        for (const [picture, before] of wide) {
            const keepsShape = getComputedStyle(picture).objectFit !== 'fill';
            if (boxOf(picture).width < before && !keepsShape) set(picture, { height: 'auto' });
        }
    }

    const widest = 3 * width;
    const forced = ['page', 'always', 'left', 'right', 'recto', 'verso'];
    // Boxes that the page itself sets in columns, and headings that span those.
    const columned = new Set();
    const spanning = [];
    const isInColumns = (element) => {
        for (let box = parentOf(element); box !== page; box = parentOf(box)) if (columned.has(box)) return true;
        return false;
    };
    const isPlaced = (style) => style.position === 'absolute' || style.position === 'fixed';
    // All is looked at before anything changes, because each change lays the page out again.
    const changes = [];
    const breaks = [];
    for (const element of [body, ...body.querySelectorAll('*')]) {
        const style = getComputedStyle(element);
        const change = {};
        if (style.columnCount !== 'auto' || style.columnWidth !== 'auto') columned.add(element);
        if (isPlaced(style)) {
            // Text put far to the left of the screen, for screen readers, would shrink the whole page.
            if (boxOf(element).right <= width - widest) change.display = 'none';
        }
        if (style.contentVisibility === 'auto') change['content-visibility'] = 'visible';
        // Outside such a box it would span the columns made here, and WebKit then draws some of the page twice.
        if (style.columnSpan === 'all') {
            if (isInColumns(element)) spanning.push(element);
            else change['column-span'] = 'none';
        }
        if (Object.keys(change).length > 0) changes.push([element, change]);
        const { breakBefore, breakAfter } = style;
        if (forced.includes(breakBefore)) breaks.push([element, 'break-before', own(Node, 'previousSibling')]);
        if (forced.includes(breakAfter)) breaks.push([element, 'break-after', own(Node, 'nextSibling')]);
    }
    for (const [element, change] of changes) set(element, change);

    const hasMore = (node, sibling) => {
        for (let other = sibling(node); other; other = sibling(other)) {
            if (other instanceof Element || (other instanceof Text && other.data.trim())) return true;
        }
        return false;
    };
    // WebKit ignores a break at the very start or end of a box, so the outermost box it ends gets it. Before or after
    // everything on the page it would only add an empty sheet.
    const broken = { 'break-before': new Set(), 'break-after': new Set() };
    for (const [element, side, sibling] of breaks) {
        const { display } = getComputedStyle(element);
        if (display === 'none' || display === 'contents' || display.startsWith('inline')) continue;
        let box = element;
        while (box !== body && !isPlaced(getComputedStyle(box)) && !hasMore(box, sibling)) box = parentOf(box);
        if (box === body || isPlaced(getComputedStyle(box))) continue;
        // It also breaks only between plain blocks, so boxes stacked in another way become those, just as far apart.
        const parent = parentOf(box);
        const { display: layout, flexDirection, gridTemplateColumns, rowGap, alignItems } = getComputedStyle(parent);
        const isStack = layout.endsWith('flex')
            ? flexDirection === 'column'
            : layout.endsWith('grid') && !gridTemplateColumns.includes(' ');
        if (isStack) {
            set(parent, { display: 'block' });
            const between = parseFloat(rowGap) || 0;
            const rows = [...childrenOf(parent)]
                .map((child) => [child, getComputedStyle(child)])
                .filter(([, style]) => style.display !== 'none' && !isPlaced(style))
                .map(([child, style]) => [child, parseFloat(style.marginTop) || 0]);
            rows.forEach(([child, above], index) => {
                if (index > 0 && between > 0) set(child, { 'margin-top': `${above + between}px` });
                if (alignItems === 'center') set(child, { 'margin-inline': 'auto' });
            });
        }
        set(box, { [side]: 'column' });
        broken[side].add(box);
    }

    const range = new Range();
    const content = (root) =>
        own(Document, 'createTreeWalker')(document, root, NodeFilter.SHOW_ELEMENT | NodeFilter.SHOW_TEXT, (node) => {
            const isContent = node instanceof Text ? node.data.trim() : matches(node, pictures);
            return isContent ? NodeFilter.FILTER_ACCEPT : NodeFilter.FILTER_SKIP;
        });
    const isDrawn = (box) => box.width > 0 && box.height > 0;
    const boxesAround = (node) => {
        range.selectNode(node);
        return [...range.getClientRects()].filter(isDrawn);
    };
    // How wide the page is. Of one that cuts off its own sides, only text and pictures count.
    const across = () => {
        if (!cutsOff || sized.scrollWidth <= width) return sized.scrollWidth;
        let reach = width;
        const walker = content(body);
        while (walker.nextNode()) {
            for (const box of boxesAround(walker.currentNode)) {
                const [near, far] = direction === 'rtl' ? [width - box.right, width - box.left] : [box.left, box.right];
                if (near < widest) reach = Math.max(reach, Math.ceil(far));
            }
        }
        return Math.min(reach, sized.scrollWidth);
    };
    if (across() > width) {
        setAll('overflow-wrap: break-word !important;');
        // An address or a key can be cut anywhere, also where it decides how wide a table is.
        const walker = content(body);
        const long = [];
        while (walker.nextNode()) {
            const node = walker.currentNode;
            if (node instanceof Text && /\S{40}/.test(node.data)) long.push(parentOf(node));
        }
        for (const element of long) set(element, { 'overflow-wrap': 'anywhere' });
    }
    if (across() > widest) setAll('text-wrap-mode: wrap !important;');
    // Any other word cut anywhere is hard to read, so that comes last, and with all the room there is.
    const isCut = across() > widest;
    if (isCut) setAll('overflow-wrap: anywhere !important;');
    const needed = across();
    if (needed > widest) return JSON.stringify([width, height, 0]);
    const wide = isCut ? widest : Math.max(width, needed);
    const tall = Math.floor((height * wide) / width);
    const isClipped = sized.scrollWidth > wide;
    const sides = isClipped ? { 'overflow-x': 'clip' } : {};

    const open = { 'min-height': '0', 'max-height': 'none', overflow: 'visible' };
    set(body, { ...open, ...sides, height: 'auto', direction });
    set(page, {
        ...open, ...sides, 'box-sizing': 'border-box', 'min-width': '0', 'max-width': 'none', direction: 'ltr',
        width: `${wide}px`, height: `${tall}px`,
        columns: `${wide}px auto`, 'column-gap': `${gap}px`, 'column-fill': 'auto',
    });
    // What is placed from the top of the page misses the columns and the clipping, unless the body carries it along.
    if (sized.scrollHeight > tall || isClipped) set(body, { position: 'relative' });

    // Half a gap, because a box may start a little to the left of its column.
    const column = (box) => Math.floor((box.left + gap / 2) / (wide + gap));
    // Each heading that moves, or box that changes, lays the page out again. A very long page has no time for that.
    const isLate = () => performance.now() - started > 15000;
    // WebKit takes a box's first column across all its sheets before the second, and cuts lines at their edges. One
    // that needs more than a sheet is easier to read in one column.
    for (const element of columned) {
        if (isLate()) break;
        if (new Set([...boxesOf(element)].map(column)).size < 2) continue;
        set(element, { columns: 'auto' });
        for (const heading of spanning) if (contains(element, heading)) set(heading, { 'column-span': 'none' });
    }

    // Where the first text or picture is. A table that moved on leaves an empty strip of its frame behind.
    const firstBoxIn = (element) => {
        const walker = content(element);
        for (let node = walker.nextNode(); node; node = walker.nextNode()) {
            const [box] = boxesAround(node);
            if (box) return box;
        }
        return [...boxesOf(element)].find(isDrawn);
    };
    // WebKit leaves a heading at the foot of a column even when its style forbids that.
    const headings = 'h1, h2, h3, h4, h5, h6';
    for (const heading of page.querySelectorAll(headings)) {
        if (isLate()) break;
        let next = nextOf(heading);
        let below = next && firstBoxIn(next);
        while (next && !below && !broken['break-before'].has(next)) {
            next = nextOf(next);
            below = next && firstBoxIn(next);
        }
        const place = column(boxOf(heading));
        if (!below || broken['break-after'].has(heading) || broken['break-before'].has(next)) continue;
        if (place >= column(below)) continue;
        // With text below, the headings right above it come along, at most one of each other level.
        let first = heading;
        for (let level = 1; level < 6 && !matches(next, headings); level++) {
            const above = first.previousElementSibling;
            if (!above || !matches(above, headings) || column(boxOf(above)) !== place) break;
            first = above;
        }
        set(first, { 'break-before': 'column' });
    }

    // A little may stick out at the foot of a column. A whole sheet more was never laid out in one.
    if (sized.scrollHeight > 2 * tall) return JSON.stringify([wide, tall, 0]);
    return JSON.stringify([wide, tall, Math.round((sized.scrollWidth + gap) / (wide + gap))]);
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
    // A long document takes a moment, which must not hold up the app's other work.
    tauri::async_runtime::spawn_blocking(move || bind_pages(&sheets, &paper))
        .await
        .map_err(|error| error.to_string())?
        .map_err(|error| error.to_string())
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
