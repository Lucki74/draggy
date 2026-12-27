import { startTransition, useContext, useEffect, useRef, useState, type ReactNode } from "react";
import { createViewWatcher, ViewWatcherContext } from "./viewWatcher";

interface InViewProps {
  children: ReactNode;
  estimatedHeight?: number;
  className?: string;
  forceRender?: boolean;
  /** Drawn at once, for a row known to open in view, instead of a frame later when the observer has seen it. */
  startsInView?: boolean;
  /** Marks the box so a jump can find it while its contents are not mounted. */
  anchor?: string;
}

/** Skips mounting children until in or near the viewport, holding space with measured height. */
export default function InView({
  children,
  estimatedHeight = 70,
  className = "",
  forceRender = false,
  startsInView = false,
  anchor,
}: InViewProps) {
  const ref = useRef<HTMLDivElement>(null);
  const shared = useContext(ViewWatcherContext);
  // Default to true when IntersectionObserver is not available (Node / jsdom / unit tests).
  const [isInView, setIsInView] = useState(() => startsInView || typeof IntersectionObserver === "undefined");
  const [height, setHeight] = useState<number | undefined>(undefined);

  useEffect(() => {
    if (typeof IntersectionObserver === "undefined" || !ref.current) return;
    return (shared ?? createViewWatcher()).watch(ref.current, {
      enter: (onScreen) => {
        if (onScreen) setIsInView(true);
        // Still outside the view, so building it can give way to scrolling.
        else startTransition(() => setIsInView(true));
      },
      leave: (measured) => {
        // The first report on a row that opens out of view is of its estimate.
        if (measured > 0 && ref.current?.firstChild) setHeight(measured);
      },
      unmount: () => setIsInView(false),
    });
  }, [shared]);

  const currentHeight = height ?? estimatedHeight;
  const mounted = isInView || forceRender;

  return (
    <div
      ref={ref}
      data-anchor={anchor}
      className={className}
      // An empty row has nothing to skip, and the browser checks every skippable one on each frame.
      // A new row is laid out while it is still out of view: skipped, it would grow to its height under the reader's eyes.
      style={!mounted ? { minHeight: `${currentHeight}px` } : height === undefined ? undefined : { contentVisibility: "auto", containIntrinsicSize: `auto ${height}px` }}
    >
      {mounted ? children : null}
    </div>
  );
}
