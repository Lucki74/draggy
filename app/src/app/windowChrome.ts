import { useEffect, useState } from "react";
import { getCurrentWindow, type Window } from "@tauri-apps/api/window";
import { logSwallow, swallowed } from "../logger";

/** On macOS the system draws the traffic lights over the title bar's left end, so the page draws no caption buttons. */
export const NATIVE_CONTROLS = typeof navigator !== "undefined" && /Macintosh|Mac OS X/i.test(navigator.userAgent);
/** On macOS an empty toolbar centers the window buttons in 52px at any text size, so the page's top row is as high.
 * No line runs below it there: the sidebar goes up to the window's edge. */
export const TITLE_BAR_HEIGHT = NATIVE_CONTROLS ? "h-[52px]" : "h-10 border-b border-rule";
/** The top edge of overlays that leave the title bar free. */
export const BELOW_TITLE_BAR = NATIVE_CONTROLS ? "top-[52px]" : "top-10";
/** The sidebar's color and edge. On macOS the color alone sets it apart, in the top row as well. */
export const SIDEBAR_SURFACE = NATIVE_CONTROLS ? "bg-surface-base" : "bg-surface-canvas";
export const SIDEBAR_EDGE = NATIVE_CONTROLS ? "" : "border-e";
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
  return NATIVE_CONTROLS && !fullscreen ? "ps-[88px]" : "ps-3";
}
