import { useLayoutEffect, useRef, useState } from "react";

/** About three letters and the ellipsis, in the size of the text. */
const LEAST = 3.5;

/** Whether the model button in the message box's row has room for some letters of the name, and not only for a sliver
 * of the first one. Goes on the row; the button is found in it by `selector`, its text being the part that shrinks.
 * `folded` says that other parts of the row went into a menu. */
export function useRoomForName(selector: string, name: string, folded: boolean) {
  const row = useRef<HTMLDivElement>(null);
  const [hasRoom, setHasRoom] = useState(true);
  // What the name was left when it went, and the space that stood free in the row right after.
  const atHiding = useRef<{ name: number; free: number | null; fontSize: string; folded: boolean } | null>(null);

  useLayoutEffect(() => {
    const box = row.current;
    const button = box?.querySelector<HTMLElement>(selector);
    const text = button?.querySelector<HTMLElement>(".truncate");
    if (!box || !button || !text) return;
    const width = (element: Element) => element.getBoundingClientRect().width;
    const measure = () => {
      const { fontSize } = getComputedStyle(button);
      const least = Math.min(LEAST * parseFloat(fontSize), text.scrollWidth);
      if (hasRoom) {
        if (text.clientWidth >= least) return;
        atHiding.current = { name: text.clientWidth, free: null, fontSize, folded };
        return setHasRoom(false);
      }
      const before = atHiding.current;
      // With other parts, or the same ones in another size, only the name itself can tell.
      if (!before || before.fontSize !== fontSize || before.folded !== folded) return setHasRoom(true);
      const free = width(box) - [...box.children].reduce((sum, part) => sum + width(part), 0);
      before.free ??= free;
      // Counted from the hiding on, so the same row never finds room for what it just had none for.
      if (before.name + free - before.free >= least + 1) setHasRoom(true);
    };
    measure();
    if (typeof ResizeObserver === "undefined") return;
    const observer = new ResizeObserver(measure);
    for (const part of [box, button, ...box.children]) observer.observe(part);
    return () => observer.disconnect();
  }, [folded, hasRoom, name, selector]);

  return { row, hasRoom };
}
