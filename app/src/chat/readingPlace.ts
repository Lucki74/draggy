/** Keeps the line being read still while something above it changes height: a turn built late, a picture, a closed
 * thought. Chromium does this by itself (`overflow-anchor`), WebKit on macOS and Linux does not. */
export interface ReadingPlace {
  /** Remembers what is at the top of the view, or the `node` that was just brought there. */
  take: (node?: Element) => void;
  /** Moves the content back by as much as that has moved since. Call it when the content changed height. */
  hold: () => void;
  /** The box was scrolled, by the user or by a jump. */
  scrolled: () => void;
  /** Forgets it, for a view that follows the end. */
  drop: () => void;
}

/** How long after a scroll event an animated one may still be going on, also on a slow computer. */
const REST_MS = 300;

const browserHolds = () => typeof CSS !== "undefined" && Boolean(CSS.supports?.("overflow-anchor", "auto"));

/** Whether a turn has its real height: one that is not built, or that the browser still skips, is about to get it. */
const isDrawn = ({ firstElementChild: inner }: Element) => inner !== null && inner.checkVisibility?.({ contentVisibilityAuto: true }) !== false;

/** The first of `nodes`, which lie below each other, that is in view between `line` and `end` and drawn, below any
 * that are not. */
function firstInView(nodes: HTMLCollection, line: number, end: number): Element | undefined {
  let low = 0;
  let high = nodes.length;
  while (low < high) {
    const middle = (low + high) >> 1;
    if (nodes[middle].getBoundingClientRect().bottom > line) high = middle;
    else low = middle + 1;
  }
  let found: Element | undefined;
  let afterGap = true;
  for (; nodes[low] && nodes[low].getBoundingClientRect().top < end; low++) {
    const drawn = isDrawn(nodes[low]);
    if (drawn && afterGap) found = nodes[low];
    afterGap = !drawn;
  }
  return found;
}

/** `onScroll` hears by how much this scrolled the box itself. While `isDragged`, the scrollbar decides where the box is. */
export function createReadingPlace(
  box: HTMLElement,
  content: HTMLElement,
  { onScroll, isDragged }: { onScroll: (by: number) => void; isDragged: () => boolean },
): ReadingPlace {
  /** The first thing in view, after everything it sits in: a rendered answer may replace the inner ones. */
  let held: { node: Element; at: number }[] = [];
  /** How far the content is moved. Scrolling from here would end a wheel's animation and be undone by a dragged
   * scrollbar, so the box is scrolled by it once it rests. */
  let offset = 0;
  let movedAt = -Infinity;
  let timer: ReturnType<typeof setTimeout> | undefined;
  /** Where a node lies in the content, which neither scrolling nor the offset changes. */
  const placeOf = (node: Element) => node.getBoundingClientRect().top - box.getBoundingClientRect().top + box.scrollTop - offset;

  const settle = () => {
    clearTimeout(timer);
    if (!offset) return;
    const from = box.scrollTop;
    content.style.marginTop = "";
    box.scrollTop = from - offset;
    offset = 0;
    onScroll(box.scrollTop - from);
  };
  const settleAtRest = () => {
    clearTimeout(timer);
    timer = setTimeout(() => {
      // In a frame, so that after a slow one its scroll events have been heard.
      requestAnimationFrame(() => (isDragged() || performance.now() - movedAt < REST_MS ? settleAtRest() : settle()));
    }, REST_MS);
  };

  const take = (brought?: Element) => {
    held = [];
    if (browserHolds()) return;
    const { top: line, bottom } = box.getBoundingClientRect();
    let node = brought ?? firstInView(content.children, line, bottom);
    while (node) {
      held.push({ node, at: placeOf(node) });
      if (node.getBoundingClientRect().top >= line) break;
      node = [...node.children].find((child) => child.getBoundingClientRect().bottom > line);
    }
  };

  const hold = () => {
    const last = held.findLast(({ node }) => node.isConnected && node.getClientRects().length > 0);
    const moved = last ? placeOf(last.node) - last.at : 0;
    if (Math.abs(moved) >= 1) {
      offset -= moved;
      content.style.marginTop = `${offset}px`;
    }
    // At the top the offset hides the start of the chat, or shows a blank above it.
    if (offset && box.scrollTop < Math.max(box.clientHeight, offset)) settle();
    else if (offset) settleAtRest();
    take();
  };

  return {
    take,
    hold,
    scrolled: () => {
      movedAt = performance.now();
      hold();
    },
    drop: () => {
      held = [];
      settle();
    },
  };
}
