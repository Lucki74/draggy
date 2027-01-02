import { useEffect, useRef, type RefObject } from "react";
import { topModal } from "../ui/overlays";

/** Settings lies over the app. Opening it moves the focus in, and closing it puts the focus back on
 * the last thing used outside it, which a command palette in between doesn't change. */
export function useSettingsFocus(open: boolean, panelRef: RefObject<HTMLElement | null>) {
  const usedBefore = useRef<HTMLElement | null>(null);

  useEffect(() => {
    const remember = ({ target }: FocusEvent) => {
      if (!(target instanceof HTMLElement) || panelRef.current?.contains(target) || target.closest("[role='dialog']")) return;
      usedBefore.current = target;
    };
    document.addEventListener("focusin", remember);
    return () => document.removeEventListener("focusin", remember);
  }, [panelRef]);

  useEffect(() => {
    if (topModal()) return;
    const panel = panelRef.current;
    if (open) {
      // Settings opened at one section has put the focus there already.
      if (panel?.contains(document.activeElement)) return;
      panel?.querySelector<HTMLElement>("nav [aria-current='page']")?.focus();
      return;
    }
    // Whatever closed Settings may have moved the focus already, as opening a new chat does.
    const now = document.activeElement;
    if (!now || now === document.body || panel?.contains(now)) usedBefore.current?.focus();
  }, [open, panelRef]);
}
