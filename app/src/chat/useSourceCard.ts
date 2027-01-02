import { useId, useRef, useState, type FocusEvent } from "react";
import { usePlaceInWindow } from "../ui/float";

/** The end of the text column: a wider card would reach under the Browser pane, which is drawn above the page. */
const columnEdge = (anchor: HTMLElement) => anchor.closest(".markdown-body")?.getBoundingClientRect().right ?? window.innerWidth;

/** The card a source mark opens on hover and for the keyboard. Spread `anchor` on the mark and `card` on a SourceCard. */
export function useSourceCard<Mark extends HTMLElement>() {
  const [open, setOpen] = useState(false);
  const id = useId();
  const markRef = useRef<Mark>(null);
  const cardRef = useRef<HTMLSpanElement>(null);
  const place = usePlaceInWindow(open, markRef, cardRef, "start", columnEdge);
  return {
    anchor: {
      ref: markRef,
      onMouseEnter: () => setOpen(true),
      onMouseLeave: () => setOpen(false),
      // Only for the keyboard: coming back from the browser focuses the clicked mark again.
      onFocus: (event: FocusEvent<Mark>) => setOpen(event.currentTarget.matches(":focus-visible")),
      onBlur: () => setOpen(false),
      "aria-describedby": open ? id : undefined,
    },
    card: { id, open, place, cardRef },
  };
}
