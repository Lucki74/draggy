import { flushSync } from "react-dom";

/** Applies `change`, then scrolls the transcript so that `after` sits where `before` was. */
export function keepPlace(before: Element, change: () => void, after: () => Element) {
  const scroller = before.closest("[data-scroller]");
  const top = before.getBoundingClientRect().top;
  flushSync(change);
  if (scroller) scroller.scrollTop += after().getBoundingClientRect().top - top;
}
