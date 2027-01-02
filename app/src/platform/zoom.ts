import { getCurrentWebview } from "@tauri-apps/api/webview";
import { swallowed } from "../logger";
import { composing, modHeld, onMac } from "../ui/shortcuts";

/** Rust reads the same key to open the window at this zoom (`theme.rs`). */
export const ZOOM_KEY = "draggy_zoom";
const MIN = 0.5;
const MAX = 3;
const STEP = 0.1;

export type ZoomAction = "in" | "out" | "reset";

// Rounded, so repeated steps do not drift.
const within = (factor: number) => Math.round(Math.min(MAX, Math.max(MIN, factor)) * 100) / 100;

/** A saved zoom, or 1 when the saved value is not a usable factor. */
export function parseZoom(raw: string | null | undefined): number {
  const factor = Number(raw);
  return Number.isFinite(factor) && factor > 0 ? within(factor) : 1;
}

export function stepZoom(current: number, action: ZoomAction): number {
  return action === "reset" ? 1 : within(current + (action === "in" ? STEP : -STEP));
}

export function zoomAction(
  event: Pick<KeyboardEvent, "key" | "code" | "ctrlKey" | "metaKey" | "altKey" | "shiftKey">,
  mac = onMac(),
): ZoomAction | null {
  if (!modHeld(event, mac) || event.altKey) return null;
  // By the place of the key as well, for layouts where it types something else.
  const pressed = (code: string, ...keys: string[]) => keys.includes(event.key) || (!event.shiftKey && event.code === code);
  if (pressed("Equal", "=", "+")) return "in";
  if (pressed("Minus", "-")) return "out";
  if (pressed("Digit0", "0")) return "reset";
  return null;
}

/** How far a wheel turns for one step: one notch of a mouse. A touchpad's pinch arrives as many small turns. */
const WHEEL_STEP = 100;
const LINE_PX = 40;

function applyToWebview(factor: number): void {
  if ("__TAURI_INTERNALS__" in window) void getCurrentWebview().setZoom(factor).catch(swallowed("zoom", "webview zoom failed"));
}

/** Zooms the app with Ctrl or Command and +, - or 0, and with Ctrl and the wheel, and keeps the level over a restart,
 * which the webview's own keys do not do. */
export function installZoom(target: Window = window, apply: (factor: number) => void = applyToWebview): () => void {
  let current = 1;
  // The webview cannot say its zoom, so a key pressed before the saved one is read waits for it.
  const ready = Promise.resolve(window.draggy?.db?.get(ZOOM_KEY))
    .then((saved) => {
      current = parseZoom(saved?.value);
      if (current !== 1) apply(current);
    })
    .catch(swallowed("zoom", "saved zoom read failed"));
  const zoom = (action: ZoomAction) =>
    void ready.then(() => {
      current = stepZoom(current, action);
      apply(current);
      void window.draggy?.db?.set(ZOOM_KEY, String(current)).catch(swallowed("zoom", "saved zoom write failed"));
    });
  const onKeyDown = (event: KeyboardEvent) => {
    const action = composing(event) ? null : zoomAction(event);
    if (!action) return;
    event.preventDefault();
    // A 3D scene in focus takes + and - for itself.
    event.stopPropagation();
    zoom(action);
  };
  let turned = 0;
  const onWheel = (event: WheelEvent) => {
    // A picture or a 3D scene under the pointer zooms itself.
    if (!event.ctrlKey || event.defaultPrevented) return;
    event.preventDefault();
    const turn = event.deltaMode === WheelEvent.DOM_DELTA_LINE ? event.deltaY * LINE_PX : event.deltaY;
    turned = Math.sign(turn) === Math.sign(turned) ? turned + turn : turn;
    if (Math.abs(turned) < WHEEL_STEP) return;
    zoom(turned < 0 ? "in" : "out");
    turned = 0;
  };
  // A terminal scrolls by every turn of the wheel, so there the zoom comes first.
  const beforeTerminal = (event: WheelEvent) => {
    if (!event.ctrlKey || !(event.target instanceof Element && event.target.closest(".xterm"))) return;
    onWheel(event);
    event.stopPropagation();
  };
  target.addEventListener("keydown", onKeyDown, true);
  target.addEventListener("wheel", beforeTerminal, { capture: true, passive: false });
  target.addEventListener("wheel", onWheel, { passive: false });
  return () => {
    target.removeEventListener("keydown", onKeyDown, true);
    target.removeEventListener("wheel", beforeTerminal, true);
    target.removeEventListener("wheel", onWheel);
  };
}
