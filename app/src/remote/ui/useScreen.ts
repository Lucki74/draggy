import { useEffect, useSyncExternalStore } from "react";

export function useMedia(query: string): boolean {
  return useSyncExternalStore(
    (changed) => {
      const list = window.matchMedia(query);
      list.addEventListener("change", changed);
      return () => list.removeEventListener("change", changed);
    },
    () => window.matchMedia(query).matches,
  );
}

/** Room for the sidebar beside the session. */
export const WIDE = "(min-width: 900px)";
/** Room for the project's column too. */
export const WIDEST = "(min-width: 1180px)";
export const DARK = "(prefers-color-scheme: dark)";
/** A mouse, which comes with a keyboard whose Enter key can send. */
export const MOUSE = "(hover: hover)";

const KEYBOARD_HEIGHT = 120;

/** Keeps the page inside what the keyboard leaves visible. iOS lays pages out behind the keyboard. */
export function useVisibleHeight() {
  useEffect(() => {
    const view = window.visualViewport;
    if (!view) return;
    const root = document.documentElement;
    const fit = () => {
      // A pinch zoom shrinks the same numbers, and the page must not reflow for it.
      if (view.scale > 1.01) return;
      root.style.setProperty("--remote-height", `${view.height}px`);
      root.style.setProperty("--remote-top", `${view.offsetTop}px`);
      root.toggleAttribute("data-keyboard", root.clientHeight - view.height > KEYBOARD_HEIGHT);
    };
    fit();
    view.addEventListener("resize", fit);
    view.addEventListener("scroll", fit);
    return () => {
      view.removeEventListener("resize", fit);
      view.removeEventListener("scroll", fit);
    };
  }, []);
}
