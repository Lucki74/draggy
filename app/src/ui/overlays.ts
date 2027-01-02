/** Floating layers that are open right now. The Browser pane's page is a native view drawn above all
 * HTML, so it reads this list and steps aside whenever one of them would land on top of it. */

type Area = () => DOMRect | null;

interface Layer {
    area: Area;
    /** The element drawn in this layer, when what it holds may still answer keys. */
    content?: () => Element | null;
}

/** In the order they opened, so the last one is on top. */
const layers = new Set<Layer>();
/** Open notices. They take no keys, so only the browser page looks at them. */
const notices = new Set<Area>();
const listeners = new Set<() => void>();
let queued = false;

/** Tells listeners after the next frame, once the layer has been laid out and has a size. */
function notify() {
    if (queued) return;
    queued = true;
    const run = () => {
        queued = false;
        for (const listener of [...listeners]) listener();
    };
    if (typeof requestAnimationFrame === "function") requestAnimationFrame(run);
    else setTimeout(run, 0);
}

/** Registers an open layer by the area it covers. Returns the call that unregisters it. */
export function registerOverlay(area: Area, content?: Layer["content"]): () => void {
    // Its own entry per call: two layers can pass the same function, and closing one must keep the other.
    const entry: Layer = { area, content };
    layers.add(entry);
    notify();
    return () => {
        layers.delete(entry);
        notify();
    };
}

/** Registers the area of an open notice, which the browser page would cover. Returns the call that unregisters it. */
export function registerNotice(area: Area): () => void {
    notices.add(area);
    notify();
    return () => {
        notices.delete(area);
        notify();
    };
}

/** Whether Escape is still free to stop the agent: nothing took it and no layer is open to take it. */
export function escapeIsFree(event: KeyboardEvent): boolean {
    return !event.defaultPrevented && layers.size === 0;
}

/** Whether a press lands in a field that takes text, where a letter or a digit is only ever typed. */
export const isTyping = (target: EventTarget | null): boolean =>
    target instanceof HTMLElement &&
    (target.isContentEditable || ["INPUT", "TEXTAREA", "SELECT"].includes(target.tagName));

/** Whether a press is typed text. A listener ahead may have moved the focus to a field, which then gets the character. */
export const typesInto = (event: KeyboardEvent): boolean => isTyping(event.target) || isTyping(document.activeElement);

/** Whether a layer is open on top of this element, rather than around it as the subagent view is. */
export function underLayer(element: Element | null): boolean {
    const top = [...layers].at(-1);
    return top !== undefined && !top.content?.()?.contains(element);
}

/** Whether the user can see every one of these elements: no layer is open on top, and nothing covers or
 * clips their middle. A card reads this before a key answers it. */
export function inPlainView(...elements: (Element | null)[]): boolean {
    return elements.every((element) => {
        if (!element || underLayer(element) || element.closest("[inert]")) return false;
        // jsdom lays nothing out and has no hit test, so there only the open layers count.
        if (typeof document.elementFromPoint !== "function") return true;
        const box = element.getBoundingClientRect();
        const hit = document.elementFromPoint((box.left + box.right) / 2, (box.top + box.bottom) / 2);
        return hit !== null && element.contains(hit);
    });
}

/** What the topmost dialog holds, or null with none open. Settings and menus name no content, so they don't count. */
export const topModal = (): Element | null => [...layers].filter((layer) => layer.content).at(-1)?.content?.() ?? null;

export function subscribeOverlays(listener: () => void): () => void {
    listeners.add(listener);
    return () => {
        listeners.delete(listener);
    };
}

/** The whole window, for modal layers whose scrim covers everything. */
export const wholeWindow = () => new DOMRect(0, 0, window.innerWidth, window.innerHeight);

export function overlapsOverlay(rect: { left: number; top: number; right: number; bottom: number }): boolean {
    for (const area of [...[...layers].map((layer) => layer.area), ...notices]) {
        const box = area();
        if (!box || box.width === 0 || box.height === 0) continue;
        if (box.left < rect.right && box.right > rect.left && box.top < rect.bottom && box.bottom > rect.top) return true;
    }
    return false;
}
