import { useEffect, useState } from "react";
import { getCurrentWindow, type Window } from "@tauri-apps/api/window";
import { logSwallow, swallowed } from "../logger";

/** On macOS the system draws the traffic lights over the title bar's left end, so the page draws no caption buttons. */
export const NATIVE_CONTROLS = typeof navigator !== "undefined" && /Macintosh|Mac OS X/i.test(navigator.userAgent);
/** On macOS the page's top row is as high as the toolbar that holds the window buttons, at any text size and zoom.
 * No line runs below it there: the sidebar goes up to the window's edge. */
export const TITLE_BAR_HEIGHT = NATIVE_CONTROLS ? "h-[var(--top-row-height)]" : "h-10 border-b border-rule";
/** The top edge of overlays that leave the title bar free. */
export const BELOW_TITLE_BAR = NATIVE_CONTROLS ? "top-[var(--top-row-height)]" : "top-10";
/** The sidebar's color and edge. On macOS the color alone sets it apart, in the top row as well. */
export const SIDEBAR_SURFACE = NATIVE_CONTROLS ? "bg-surface-base" : "bg-surface-canvas";
export const SIDEBAR_EDGE = NATIVE_CONTROLS ? "" : "border-e";
/** Whether the top row names the open chat. */
export const TITLE_IN_TOP_ROW = NATIVE_CONTROLS;
/** The title bar's end padding: room for the caption buttons where the page draws them. */
export const TITLE_BAR_END = NATIVE_CONTROLS ? "pe-3" : "pe-[140px]";

/** The current window, or null outside Tauri (tests, plain browser preview). */
export function currentWindow(): Window | null {
  try {
    return getCurrentWindow();
  } catch (error) {
    logSwallow("window-controls", error, "not running in Tauri");
    return null;
  }
}

/** The macOS toolbar's height and the room its window buttons take, in points on the screen. */
const TOOLBAR = { height: 52, buttons: 88 };

/** The same sizes in the page's pixels, which grow with its zoom while the system's buttons stay as they are. */
export function topRowSizes(zoom: number): Record<string, string> {
  return {
    "--top-row-height": `${TOOLBAR.height / zoom}px`,
    "--top-row-buttons": `${TOOLBAR.buttons / zoom}px`,
  };
}

/** Keeps the top row level with the macOS window buttons. WebKit does not tell a page its zoom, so the app is asked,
 * and a change of the zoom reaches the page as a resize. */
export function followPageZoom(): void {
  if (!NATIVE_CONTROLS) return;
  const apply = (zoom: number) => {
    for (const [name, size] of Object.entries(topRowSizes(zoom))) document.documentElement.style.setProperty(name, size);
  };
  // Reads can answer out of order, so only the latest one counts.
  let latest = 0;
  const sync = () => {
    const read = ++latest;
    void window.draggy
      ?.pageZoom?.()
      .then((zoom) => {
        if (read === latest) apply(zoom);
      })
      .catch(swallowed("window-controls", "page zoom read failed"));
  };
  apply(1);
  sync();
  window.addEventListener("resize", sync);
}

/** The title bar's start padding: room for the traffic lights on macOS, which full screen hides. */
export function useTitleBarStart(): string {
  const [fullscreen, setFullscreen] = useState(false);
  useEffect(() => {
    const win = NATIVE_CONTROLS ? currentWindow() : null;
    if (!win) return;
    let active = true;
    // Reads can answer out of order, so only the latest one sets the state.
    let latest = 0;
    const sync = () => {
      const read = ++latest;
      void win
        .isFullscreen()
        .then((value) => {
          if (active && read === latest) setFullscreen(value);
        })
        .catch(swallowed("window-controls", "full screen state read failed"));
    };
    sync();
    const unlisten = win.onResized(sync);
    unlisten.catch(swallowed("window-controls", "resize listen failed"));
    return () => {
      active = false;
      void unlisten.then((stop) => stop()).catch(swallowed("window-controls", "unlisten failed"));
    };
  }, []);
  return NATIVE_CONTROLS && !fullscreen ? "ps-[var(--top-row-buttons)]" : "ps-3";
}
