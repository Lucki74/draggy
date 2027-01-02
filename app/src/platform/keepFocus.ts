/** Typing stays where it is while a page in a frame runs. The page's first script (chat/framePageStart.js) says when one
 * of its own scripts took the focus, and lets no key through until the user moves in. All that a page can reach by
 * saying so itself is that it loses the focus. */
export const FOCUS_TAKEN = "focusTaken";

export function keepFocus(): void {
  /** Where the focus was last in the app, or null when it was nowhere. */
  let last: HTMLElement | null = null;
  /** Another window has the focus. Nobody moves it in this one meanwhile, so a page that got it has taken it. */
  let isAway = false;

  const activeFrame = () => (document.activeElement instanceof HTMLIFrameElement ? document.activeElement : null);
  const takeBack = () => {
    if (last?.isConnected) last.focus({ preventScroll: true });
    if (!activeFrame()) return;
    // WebKitGTK leaves the keys with a frame that is only told to let go.
    const { body } = document;
    body.tabIndex = -1;
    body.focus({ preventScroll: true });
    body.removeAttribute("tabindex");
  };

  document.addEventListener("focusin", ({ target }) => {
    if (target instanceof HTMLElement && target !== document.body && !(target instanceof HTMLIFrameElement)) last = target;
  });
  for (const kind of ["focusout", "pointerup"]) {
    document.addEventListener(kind, () => {
      // By then it is known where the focus went.
      setTimeout(() => {
        if (document.activeElement === document.body) last = null;
      });
    });
  }
  window.addEventListener("blur", ({ target }) => {
    if (target !== window) return;
    if (!activeFrame()) isAway = true;
    // The engine is still moving it at this moment, and would go on.
    else if (isAway) setTimeout(takeBack);
  });
  window.addEventListener("focus", ({ target }) => {
    if (target === window) isAway = false;
  });
  window.addEventListener("message", ({ data, source }) => {
    if (data?.type === FOCUS_TAKEN && source && source === activeFrame()?.contentWindow) takeBack();
  });
}
