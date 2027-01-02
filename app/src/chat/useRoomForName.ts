import { useLayoutEffect, useRef, useState } from "react";

/** About three letters and the ellipsis, in the size of the text. */
const LEAST = 3.5;

/** Whether the model button in the message box's row has room for some letters of the name, and not only for a sliver
 * of the first one. Goes on the row; the button is found in it by `selector`, its text being the part that shrinks. */
export function useRoomForName(selector: string, name: string) {
  const row = useRef<HTMLDivElement>(null);
  const [hasRoom, setHasRoom] = useState(true);

  useLayoutEffect(() => {
    const box = row.current;
    const button = box?.querySelector<HTMLElement>(selector);
    const text = button?.querySelector<HTMLElement>(".truncate");
    if (!box || !button || !text) return;
    const measure = () => {
      const least = LEAST * parseFloat(getComputedStyle(button).fontSize);
      if (hasRoom) {
        if (text.scrollWidth > text.clientWidth && text.clientWidth < least) setHasRoom(false);
        return;
      }
      // Without the name the row's free space stands before the button. It is back once the name fits in there.
      const tools = box.firstElementChild!.getBoundingClientRect();
      const own = button.getBoundingClientRect();
      const free = Math.max(own.left - tools.right, tools.left - own.right);
      if (free > least + 2 * parseFloat(getComputedStyle(button).columnGap || "0")) setHasRoom(true);
    };
    measure();
    if (typeof ResizeObserver === "undefined") return;
    const observer = new ResizeObserver(measure);
    for (const part of [box, button, ...box.children]) observer.observe(part);
    return () => observer.disconnect();
  }, [hasRoom, name, selector]);

  return { row, hasRoom };
}
