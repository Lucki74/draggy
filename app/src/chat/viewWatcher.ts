import { createContext } from "react";

export interface WatchedRow {
  /** `onScreen` is false while the row is only close to the view. */
  enter: (onScreen: boolean) => void;
  leave: (height: number) => void;
  unmount: () => void;
}

export interface ViewWatcher {
  watch: (node: Element, row: WatchedRow) => () => void;
}

/** The watcher the rows of one scrolling list share. Without one, a row watches the window on its own. */
export const ViewWatcherContext = createContext<ViewWatcher | null>(null);

interface WatcherOptions {
  /** Selector of the box that scrolls. The margin only counts against this box, so a list inside one has to name it. */
  root?: string;
  /** How far outside the view a row mounts, in pixels. */
  margin?: number;
  /** How many rows stay mounted after they leave, so scrolling back does not build them again. */
  keep?: number;
}

/** One observer for every row of a list. */
export function createViewWatcher({ root, margin = 300, keep = 0 }: WatcherOptions = {}): ViewWatcher {
  const rows = new Map<Element, WatchedRow>();
  /** Rows that left the view and are still mounted, the oldest first. */
  const parked = new Set<Element>();
  let observer: IntersectionObserver | null = null;

  const receive = (entries: IntersectionObserverEntry[]) => {
    for (const { target, isIntersecting, boundingClientRect: box, rootBounds } of entries) {
      const row = rows.get(target);
      if (!row) continue;
      parked.delete(target);
      if (isIntersecting) {
        row.enter(!rootBounds || (box.bottom > rootBounds.top + margin && box.top < rootBounds.bottom - margin));
        continue;
      }
      row.leave(box.height);
      parked.add(target);
      if (parked.size <= keep) continue;
      const [oldest] = parked;
      parked.delete(oldest);
      rows.get(oldest)?.unmount();
    }
  };

  return {
    watch(node, row) {
      observer ??= new IntersectionObserver(receive, { root: root ? node.closest(root) : null, rootMargin: `${margin}px` });
      rows.set(node, row);
      observer.observe(node);
      return () => {
        rows.delete(node);
        parked.delete(node);
        observer?.unobserve(node);
        if (rows.size > 0) return;
        observer?.disconnect();
        observer = null;
      };
    },
  };
}
