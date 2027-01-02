import { isTyping } from "../ui/overlays";
import { onWebKitGtk } from "./webKitGtk";

/** Lets go of the cursor when its text field leaves the page, such as the one a chat is renamed in. WebKitGTK moves it
 * to where the field was, even when the focus goes on, and ends the page process when it tells a screen reader of that. */
export function dropRemovedCursor(): void {
  if (!onWebKitGtk()) return;
  let field: Element | null = null;
  const removal = new MutationObserver(() => {
    if (!field || field.isConnected) return;
    field = null;
    removal.disconnect();
    const selection = document.getSelection();
    // Selected text is the user's own, and in another field the cursor is where it should be.
    if (selection?.isCollapsed && !isTyping(document.activeElement)) selection.removeAllRanges();
  });
  document.addEventListener("focusin", ({ target }) => {
    if (!isTyping(target)) return;
    field = target as Element;
    removal.observe(document.documentElement, { childList: true, subtree: true });
  });
}
