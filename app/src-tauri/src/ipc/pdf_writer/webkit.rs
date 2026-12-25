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

/// At least this between columns, so that nothing drawn just outside one shows up in the next.
const GAP: f64 = 100.0;

/// A page can ask for any height, and each sheet takes a moment and some memory.
const MAX_SHEETS: f64 = 2000.0;

/// Sets the page in columns and answers their width, height, number and distance. No column means that part of the page
/// stays out of reach. A wider page is scaled down, to a third at most, enough for one that fills a screen.
const COLUMNS: &str = r"(width, height, distance) => {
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
    const [scrollWidthOf, scrollHeightOf] = [own(Element, 'scrollWidth'), own(Element, 'scrollHeight')];
    const [clientWidthOf, clientHeightOf] = [own(Element, 'clientWidth'), own(Element, 'clientHeight')];
    // What shows something without any text in it.
    const objects = 'img, svg, canvas, video, hr, input, textarea, select';
    const formStyle = own(HTMLElement, 'style');
    const page = own(Document, 'querySelector')(document, ':root');
    const body = page.querySelector('body') ?? page;
    // Without a modern doctype, the body is what tells the size of the whole page.
    const sized = own(Document, 'compatMode')(document) === 'BackCompat' ? body : page;

    // On the element itself these win over any rule of the page, also over its important ones.
    const styleOf = (element) => (element instanceof HTMLFormElement ? formStyle(element) : element.style);
    const set = (element, styles) => {
        for (const [name, value] of Object.entries(styles)) styleOf(element).setProperty(name, value, 'important');
    };
    const setAll = (styles) => {
        const sheet = own(Document, 'createElement')(document, 'style');
        // Of important rules, those in the first layer win over all others.
        sheet.textContent = `@layer { *, ::before, ::after { ${styles} } }`;
        page.prepend(sheet);
    };

    // Paper shows how an animation ends, or where it was paused. One without an end leaves no trace.
    const clock = own(Document, 'timeline')(document);
    const end = (animation) => {
        try {
            if (animation.playState !== 'paused') animation.finish();
            animation.commitStyles();
        } catch {
            // It has no end, or its target has no styles of its own to keep that in.
        }
        // Only switched off by a style, it may keep its layer.
        animation.effect = null;
    };
    const animations = own(Document, 'getAnimations')(document);
    for (const animation of animations) if (animation.timeline === clock) end(animation);
    // One that follows scrolling may show its element in the end or hide it, and counts only where it shows more.
    const valuesOf = (style) => Object.fromEntries([...style].map((name) => [name, style.getPropertyValue(name)]));
    const ends = new Map();
    for (const animation of animations.filter((other) => other.effect)) {
        const { target } = animation.effect;
        const style = styleOf(target);
        const [before, values] = [style.cssText, valuesOf(style)];
        animation.timeline = clock;
        end(animation);
        const change = Object.entries(valuesOf(style)).filter(([name, value]) => value !== values[name]);
        style.cssText = before;
        ends.set(target, [...(ends.get(target) ?? []), change]);
    }
    const visibilityOf = (element) => {
        const { visibility, opacity } = getComputedStyle(element);
        const box = boxOf(element);
        const isInSight = box.width > 0 && box.height > 0 && box.right > 0 && box.left < width;
        return visibility === 'visible' && isInSight ? Number(opacity) : 0;
    };
    // An element's animations are tried together, and one by one if that does not show more. A look after each change
    // would lay the page out every time, so all elements take a step at once.
    let steps = [...ends].map(([target, changes]) => ({ target, changes: [changes.flat(), ...changes] }));
    for (let step = 0; steps.length > 0; step++) {
        for (const each of steps) {
            const { clipPath } = getComputedStyle(each.target);
            each.isClipped = clipPath !== 'none' && each.changes[step].some(([name]) => name.endsWith('clip-path'));
            Object.assign(each, { before: styleOf(each.target).cssText, shown: visibilityOf(each.target) });
        }
        for (const { target, changes } of steps) {
            for (const [name, value] of changes[step]) styleOf(target).setProperty(name, value);
        }
        for (const each of steps) each.now = visibilityOf(each.target);
        for (const { target, before, shown, now, isClipped } of steps) {
            if (now < shown || (now === shown && !isClipped)) styleOf(target).cssText = before;
            // Even one that cuts off nothing in the end does so where its element goes on to the next sheet.
            else if (isClipped) set(target, { 'clip-path': 'none' });
        }
        steps = steps.filter(({ changes, now, shown }) => changes.length > step + 1 && (step > 0 || now <= shown));
    }
    // WebKit does not divide a layer of its own among columns, and what is on it goes missing after the first sheet.
    // So nothing may keep what gives it one: these styles, a fixed or sticky place, scrolling and depth.
    setAll(`animation: none !important; transition: none !important; will-change: auto !important;
        backdrop-filter: none !important;`);

    const widest = 3 * width;
    const isPlaced = (style) => style.position === 'absolute' || style.position === 'fixed';
    const isTall = (element) => scrollHeightOf(element) > clientHeightOf(element);
    const isMovedUp = ({ transform, translate }) => new DOMMatrix(transform).f !== 0 || translate !== 'none';
    const scrolls = (overflow) => overflow === 'auto' || overflow === 'scroll';
    const scrollers = [...body.querySelectorAll('*')].filter((element) => {
        const { overflowX, overflowY } = getComputedStyle(element);
        return scrolls(overflowX) || scrolls(overflowY);
    });
    const forced = ['page', 'always', 'left', 'right', 'recto', 'verso'];
    const isBroken = (element) => {
        const { breakBefore, breakAfter } = getComputedStyle(element);
        return forced.includes(breakBefore) || forced.includes(breakAfter);
    };
    // One seen in most of the window holds the page itself, so all of it goes on paper. The boxes around it are as
    // large as the window and grow with it.
    const main = new Set();
    const growing = new Map();
    // The rows stay, because a sidebar may be placed by counting them from the end.
    const freeRowsOf = (box) => {
        const rows = getComputedStyle(box).gridTemplateRows;
        return { 'grid-template-rows': rows.replace(/[\d.]+px/g, 'auto'), 'grid-auto-rows': 'auto' };
    };
    for (const element of scrollers) {
        let { top, bottom } = boxOf(element);
        const { left, right } = boxOf(element);
        const around = [element];
        for (let box = parentOf(element); box !== body; box = parentOf(box)) {
            around.push(box);
            if (getComputedStyle(box).overflowY === 'visible') continue;
            top = Math.max(top, boxOf(box).top);
            bottom = Math.min(bottom, boxOf(box).bottom);
        }
        if (left >= width || right <= 0 || bottom - top <= height / 2) continue;
        // On paper a page break makes it longer than on a screen.
        if (!isTall(element) && ![...element.querySelectorAll('*')].some(isBroken)) continue;
        // One that is centred by a transform would lose its top.
        if (around.some((box) => isMovedUp(getComputedStyle(box)))) continue;
        main.add(element);
        // The page's own rows may be as high as the window too.
        growing.set(body, freeRowsOf(body));
        for (const box of around) {
            const style = getComputedStyle(box);
            const free = { height: 'auto', 'max-height': 'none', ...freeRowsOf(box) };
            // Fixed to the window, it would end with the first sheet.
            const place = isPlaced(style) ? { position: 'absolute', top: style.top, bottom: 'auto' } : {};
            // From nothing it would only grow into the room that the window gave it.
            const isInColumn = getComputedStyle(parentOf(box)).flexDirection.startsWith('column');
            const basis = isInColumn ? { 'flex-basis': 'auto' } : {};
            growing.set(box, { ...free, ...place, ...basis });
        }
    }
    const shown = scrollers.map((element) => {
        const style = getComputedStyle(element);
        const isWide = scrollWidthOf(element) > clientWidthOf(element);
        const hasTable = scrolls(style.overflowX) && element.querySelector('table');
        // Any other one stays cut off as on a screen, except for a table that some sheet has room for.
        const isWideTable = isWide && hasTable && scrollWidthOf(element) <= widest;
        // One opened for a page break alone still lets nothing out at its sides. All of its text is within it.
        const isShut = main.has(element) ? !isTall(element) && !scrolls(style.overflowX) : !isWideTable;
        if (isShut) return [element, { overflow: 'hidden' }, isWide];
        const change = { overflow: isTall(element) && !main.has(element) ? 'visible clip' : 'visible' };
        // It still keeps its floats inside, and the text beside a float out.
        if (style.display === 'block') change.display = 'flow-root';
        // Only what scrolls may get smaller than its content in a flex layout or a grid.
        for (const least of ['min-width', 'min-height']) if (style[least] === 'auto') change[least] = '0';
        return [element, change, isWide];
    });
    for (const [element, change] of growing) set(element, change);
    for (const [element, change, isWide] of shown) {
        set(element, change);
        if (!isWide) continue;
        for (const code of [element, ...element.querySelectorAll('pre, code')]) {
            if (matches(code, 'pre, code')) set(code, { 'text-wrap-mode': 'wrap' });
        }
    }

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
    const ownWidth = sized.scrollWidth;
    // What is fixed to the window gets no layer if it is fixed to a page that is moved, even by nothing.
    set(page, { transform: 'translate(0)' });
    // On macOS 15 the page then grows by what is fixed beside it, such as a closed menu.
    if (sized.scrollWidth > ownWidth) {
        const beside = [...body.querySelectorAll('*')].filter((element) => {
            const { left, right } = boxOf(element);
            const isBeside = direction === 'rtl' ? right <= width - ownWidth : left >= ownWidth;
            return isBeside && right > left && getComputedStyle(element).position === 'fixed';
        });
        for (const element of beside) set(element, { display: 'none' });
    }
    if (sized.scrollWidth > width) {
        const pictures = [...page.querySelectorAll('img')]
            .map((picture) => [picture, boxOf(picture).width])
            .filter(([, before]) => before > width);
        for (const [picture] of pictures) set(picture, { 'max-width': '100%' });
        for (const [picture, before] of pictures) {
            const keepsShape = getComputedStyle(picture).objectFit !== 'fill';
            if (boxOf(picture).width < before && !keepsShape) set(picture, { height: 'auto' });
        }
    }

    const farthest = 20 * width;
    // Boxes that the page itself sets in columns, and headings that span those. Any other box ignores such a style.
    const holdsColumns = ['block', 'flow-root', 'list-item', 'inline-block', 'table-cell', 'table-caption'];
    const columned = new Set();
    const spanning = [];
    const isInColumns = (element) => {
        for (let box = parentOf(element); box !== page; box = parentOf(box)) if (columned.has(box)) return true;
        return false;
    };
    // All is looked at before anything changes, because each change lays the page out again.
    const changes = [];
    const breaks = [];
    for (const element of [body, ...body.querySelectorAll('*')]) {
        const style = getComputedStyle(element);
        const change = {};
        const isColumned = style.columnCount !== 'auto' || style.columnWidth !== 'auto';
        if (isColumned && holdsColumns.includes(style.display)) columned.add(element);
        if (isPlaced(style)) {
            // Text put far off the screen, for screen readers, would shrink the page or add sheets to it.
            const { left, right } = boxOf(element);
            if (right <= width - widest || (direction === 'rtl' && left >= widest)) change.display = 'none';
        }
        // An indent does the same. On a page from right to left it sticks out at the right, which has a limit.
        if (parseFloat(style.textIndent) < -farthest) change['text-indent'] = `${-farthest}px`;
        if (style.position === 'sticky') Object.assign(change, { position: 'relative', inset: 'auto' });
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
    const isStack = (element) => {
        const { display, flexDirection, gridTemplateColumns } = getComputedStyle(element);
        if (display.endsWith('flex')) return flexDirection === 'column';
        return display.endsWith('grid') && !gridTemplateColumns.includes(' ');
    };
    // What takes its height as a part of the box around it.
    const shares = [...body.querySelectorAll('*')].filter(
        (element) => element.computedStyleMap?.().get('height')?.unit === 'percent',
    );
    const unstack = (parent, keepsPlaces) => {
        const { rowGap, overflowY, height: drawn, borderTopWidth, paddingTop } = getComputedStyle(parent);
        const between = rowGap.endsWith('px') ? parseFloat(rowGap) : 0;
        const frame = boxOf(parent);
        // Boxes are measured as drawn, and styles before any zoom.
        const zoom = frame.width / parent.offsetWidth || 1;
        const start = frame.top + (parseFloat(borderTopWidth) + parseFloat(paddingTop)) * zoom;
        const rows = [];
        for (const child of childrenOf(parent)) {
            const style = getComputedStyle(child);
            if (style.display === 'none' || isPlaced(style)) continue;
            const { left, right, top, bottom } = boxOf(child);
            rows.push({
                child, left, top, bottom,
                display: style.display === 'block' ? 'flow-root' : style.display,
                hasPlace: style.display !== 'contents',
                above: parseFloat(style.marginTop),
                below: parseFloat(style.marginBottom),
                width: style.width,
                height: style.height,
                isCut: style.overflowY !== 'visible',
                shares: shares.filter((share) => child.contains(share)).map((share) => [share, boxOf(share).height]),
                isWider: right - left > frame.right - frame.left + 1,
                isCentred: Math.abs(left - frame.left - (frame.right - right)) < 1,
            });
        }
        set(parent, { display: 'flow-root' });
        // What moves on to the next sheet needs more room, or it would cover what follows.
        if (overflowY === 'visible') {
            const isFixed = parent.computedStyleMap?.().get('height')?.value !== 'auto';
            set(parent, { ...(isFixed ? { 'min-height': drawn } : {}), height: 'auto', 'max-height': 'none' });
        }
        rows.forEach(({ child, display, above, top, hasPlace }, index) => {
            set(child, { display });
            const previous = rows[index - 1];
            // Margins of blocks overlap, so the lower one gets all of the distance.
            let distance = previous ? previous.below + between + above : above;
            if (previous) set(previous.child, { 'margin-bottom': '0' });
            const isBroken = broken['break-before'].has(child) || broken['break-after'].has(previous?.child);
            // The layout may have spread them out, or put them in the middle.
            const isPlaceKnown = hasPlace && (previous?.hasPlace ?? true);
            if (keepsPlaces && isPlaceKnown && !isBroken) distance = Math.max(distance, (top - (previous?.bottom ?? start)) / zoom);
            set(child, { 'margin-top': `${distance}px` });
        });
        // A block fills its parent from side to side. One that did not gets its width back, and then its place.
        const resized = rows.filter(
            ({ child, width: drawn }) => Math.abs(parseFloat(getComputedStyle(child).width) - parseFloat(drawn)) > 0.5,
        );
        for (const { child, width: drawn } of resized) set(child, { width: drawn, 'max-width': '100%' });
        for (const { child, height: drawn, isCut, shares: before } of rows) {
            const [now, then] = [parseFloat(getComputedStyle(child).height), parseFloat(drawn)];
            // One that cuts off what it has no room for still does.
            if (isCut && now > then + 0.5) set(child, { height: drawn });
            // One that was stretched shrinks, and a chart in it too. Kept on one sheet, nothing in it can outgrow it.
            const hasShrunk = before.some(([share, size]) => boxOf(share).height < size - 0.5);
            const hasBreak = breaks.some(([element]) => child.contains(element));
            if (!hasShrunk || hasBreak || now >= Math.min(then, height)) continue;
            set(child, { height: `${Math.min(then, height)}px`, 'break-inside': 'avoid' });
        }
        const moved = rows.map(({ child, left, isWider, isCentred }) => {
            const { marginLeft, marginRight } = getComputedStyle(child);
            const shift = (boxOf(child).left - left) / zoom;
            let place = {
                'margin-left': `${parseFloat(marginLeft) - shift}px`,
                'margin-right': `${parseFloat(marginRight) + shift}px`,
            };
            // Centred this way it stays so if the page gets wider.
            if (isCentred) place = { 'margin-inline': 'auto' };
            // As a block, one wider than its parent would stick out at one side only.
            if (isWider) place = { 'margin-inline': '0', width: 'auto', 'max-width': '100%', 'box-sizing': 'border-box' };
            return [child, shift, place];
        });
        for (const [child, shift, place] of moved) if (Math.abs(shift) > 0.5) set(child, place);
    };
    for (const [element, side, sibling] of breaks) {
        const { display } = getComputedStyle(element);
        if (display === 'none' || display === 'contents' || display.startsWith('inline')) continue;
        let box = element;
        while (box !== body && !isPlaced(getComputedStyle(box)) && !hasMore(box, sibling)) box = parentOf(box);
        if (box === body || isPlaced(getComputedStyle(box))) continue;
        // It also breaks only between plain blocks, so boxes stacked in another way become those, in the same places.
        const parent = parentOf(box);
        if (isStack(parent)) unstack(parent, false);
        set(box, { [side]: 'column' });
        broken[side].add(box);
    }

    const range = new Range();
    const content = (root) =>
        own(Document, 'createTreeWalker')(document, root, NodeFilter.SHOW_ELEMENT | NodeFilter.SHOW_TEXT, (node) => {
            const isContent = node instanceof Text ? node.data.trim() : matches(node, objects);
            return isContent ? NodeFilter.FILTER_ACCEPT : NodeFilter.FILTER_SKIP;
        });
    const isDrawn = (box) => box.width > 0 && box.height > 0;
    const boxesAround = (node) => {
        range.selectNode(node);
        return [...range.getClientRects()].filter(isDrawn);
    };
    const isDecoration = (element) => isPlaced(getComputedStyle(element)) && !content(element).nextNode();
    // How wide the page is. If it cuts off its own sides, a glow or a bar that reaches far over them does not count.
    const across = () => {
        if (!cutsOff || sized.scrollWidth <= width) return sized.scrollWidth;
        const edges = (box) => (direction === 'rtl' ? [width - box.right, width - box.left] : [box.left, box.right]);
        let reach = width;
        for (const element of body.querySelectorAll('*')) {
            const [, far] = edges(boxOf(element));
            if (far > reach && far <= widest && !isDecoration(element)) reach = far;
        }
        const walker = content(body);
        while (walker.nextNode()) {
            for (const [near, far] of boxesAround(walker.currentNode).map(edges)) {
                if (near < widest) reach = Math.max(reach, far);
            }
        }
        return Math.min(Math.ceil(reach), sized.scrollWidth);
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
    if (needed > widest) return JSON.stringify([width, height, 0, 0]);
    const wide = isCut ? widest : Math.max(width, needed);
    const tall = Math.floor((height * wide) / width);

    if (wide > width) {
        // A centred box would move on as the page gets wider, and its table off the page again.
        const around = new Set();
        for (const table of body.querySelectorAll('table')) {
            if (boxOf(table).right <= width) continue;
            for (let box = table; box !== page; box = parentOf(box)) around.add(box);
        }
        const margins = [...around].map((box) => [box, getComputedStyle(box)]).map(([box, style]) => (
            [box, { 'margin-left': style.marginLeft, 'margin-right': style.marginRight }]
        ));
        for (const [box, sides] of margins) set(box, sides);
    }

    const open = { 'min-height': '0', 'max-height': 'none', overflow: 'visible' };
    set(body, { ...open, height: 'auto', direction });
    set(page, {
        ...open, 'box-sizing': 'border-box', 'min-width': '0', 'max-width': 'none', direction: 'ltr',
        width: `${wide}px`,
    });
    // Depth in a transform makes a layer too. Lengths in percent become fixed here, so this waits for the page's width.
    const flat = [];
    for (const element of [body, ...body.querySelectorAll('*')]) {
        const { transform, translate, rotate } = getComputedStyle(element);
        const change = {};
        if (transform !== 'none') {
            const { a, b, c, d, e, f } = new DOMMatrix(transform);
            change.transform = `matrix(${[a, b, c, d, e, f].join()})`;
        }
        // A third length or an axis to turn around gives depth too.
        if (translate.replace(/\(.*\)/g, '').split(' ').length > 2) change.translate = 'none';
        if (rotate.includes(' ')) change.rotate = 'none';
        if (Object.keys(change).length > 0) flat.push([element, change]);
    }
    for (const [element, change] of flat) set(element, change);
    // WebKit gives up the layers it has made only when it next draws, or when the page is laid out from nothing. The
    // same goes for the gaps at the edges of sheets.
    const layOutAgain = () => {
        set(page, { display: 'none' });
        boxOf(page);
        set(page, { display: 'block' });
    };
    layOutAgain();

    // What still sticks out at a side is not for paper. It falls between two sheets if those are far enough apart.
    const over = Math.max(0, sized.scrollWidth - wide);
    set(page, { direction: 'rtl' });
    const before = Math.max(0, sized.scrollWidth - wide);
    set(page, { direction: 'ltr' });
    if (over > farthest) return JSON.stringify([width, height, 0, 0]);
    const gap = distance + Math.max(2 * over, before);
    // Boxes that lie on or beside each other would come apart as blocks.
    const isInOrder = (stack) => {
        const boxes = [...childrenOf(stack)].filter((child) => !isPlaced(getComputedStyle(child))).map(boxOf).filter(isDrawn);
        return boxes.every((box, index) => index === 0 || box.top > boxes[index - 1].bottom - 1);
    };
    const stacks = [body, ...body.querySelectorAll('*')].filter((element) => isStack(element) && isInOrder(element));
    const setColumns = () => {
        set(page, { height: `${tall}px`, columns: `${wide}px auto`, 'column-gap': `${gap}px`, 'column-fill': 'auto' });
    };
    setColumns();
    // What is placed from the top of the page misses the columns, unless the body carries it along.
    if (sized.scrollHeight > tall) set(body, { position: 'relative' });

    // Half a gap, because a box may start a little to the left of its column.
    const column = (box) => Math.floor((box.left + gap / 2) / (wide + gap));
    // Each heading that moves, or box that changes, lays the page out again. A very long page has no time for that.
    const isLate = () => performance.now() - started > 15000;
    const goesOn = (element) => new Set([...boxesOf(element)].map(column)).size > 1;
    // Where a stack goes on to the next sheet, WebKit cuts lines in two or draws one over another.
    const cut = () => stacks.filter((stack) => isStack(stack) && goesOn(stack));
    for (let boxes = cut(); boxes.length > 0 && !isLate(); boxes = cut()) {
        set(page, { height: 'auto', columns: 'auto' });
        layOutAgain();
        for (const stack of boxes) if (!isLate()) unstack(stack, true);
        setColumns();
    }
    // It takes a box's first column across all its sheets before the second, and cuts lines at their edges.
    const torn = () => [...columned].filter(goesOn);
    for (let boxes = torn(); boxes.length > 0 && !isLate(); boxes = torn()) {
        for (const element of boxes) {
            columned.delete(element);
            set(element, { columns: 'auto' });
        }
        for (const heading of spanning) if (!isInColumns(heading)) set(heading, { 'column-span': 'none' });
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
        // Far below, as at the foot of a cover page, it is not the text of this heading.
        if (parseFloat(getComputedStyle(next).marginTop) > tall / 4) continue;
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
    if (sized.scrollHeight > 2 * tall) return JSON.stringify([wide, tall, 0, 0]);
    // Close to the largest length that WebKit knows, places are no longer right.
    if (sized.scrollWidth > 30_000_000) return JSON.stringify([wide, tall, 0, 0]);
    return JSON.stringify([wide, tall, Math.round((sized.scrollWidth + gap) / (wide + gap)), gap]);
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
    let (size, count, gap) = set_columns(webview).await?;
    let mut sheets = Vec::new();
    for index in 0..count {
        let left = f64::from(index) * (size.width + gap);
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

async fn set_columns(webview: &Webview) -> Result<(NSSize, u32, f64), String> {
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
    let [width, height, count, gap] =
        serde_json::from_str::<[f64; 4]>(&text).map_err(|_| NO_LAYOUT.to_owned())?;
    if count < 1.0 {
        return Err(OUT_OF_REACH.to_owned());
    }
    if count > MAX_SHEETS {
        return Err(format!(
            "The document would fill {count} pages. At most {MAX_SHEETS} can be exported."
        ));
    }
    Ok((NSSize::new(width, height), count as u32, gap))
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
