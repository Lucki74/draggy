import { useLayoutEffect, useRef, useState } from "react";
import { Icon } from "../ui";
import { keepPlace } from "./keepPlace";
import type { RowState } from "./transcriptView";

interface StepBoxProps {
  id: string;
  row: RowState;
  /** Skips the limited box, for a row that holds rows of its own. */
  whole?: boolean;
  /** The content is still growing, so the box keeps its newest line in view. */
  live: boolean;
  /** The line the box belongs to. */
  line: React.RefObject<HTMLButtonElement | null>;
  children: React.ReactNode;
  t: (key: string) => string;
}

/** What a row opens to: a box of limited height that scrolls inside, then all of it. */
export function StepBox({ id, row, whole = false, live, line, children, t }: StepBoxProps) {
  const box = useRef<HTMLDivElement>(null);
  const content = useRef<HTMLDivElement>(null);
  const control = useRef<HTMLButtonElement>(null);
  const follows = useRef(live);
  const lastTop = useRef(0);
  const [hidden, setHidden] = useState({ above: false, below: false });
  const limited = row.depth === "box" && !whole;
  // Kept once the box is full, so only a row that was cut off offers to close at its end.
  const [tall, setTall] = useState(false);

  const measure = () => {
    const scroller = box.current;
    if (!scroller) return;
    const above = scroller.scrollTop > 1;
    const below = scroller.scrollHeight - scroller.scrollTop - scroller.clientHeight > 1;
    setHidden((before) => (before.above === above && before.below === below ? before : { above, below }));
    setTall(scroller.scrollHeight - scroller.clientHeight > 1);
  };

  useLayoutEffect(() => {
    const scroller = box.current;
    if (!limited || !scroller || !content.current) return;
    const settle = () => {
      if (follows.current) scroller.scrollTop = scroller.scrollHeight;
      measure();
    };
    settle();
    if (typeof ResizeObserver === "undefined") return;
    const observer = new ResizeObserver(settle);
    observer.observe(content.current);
    observer.observe(scroller);
    return () => observer.disconnect();
  }, [limited]);

  const onScroll = () => {
    const scroller = box.current;
    if (!scroller) return;
    const atEnd = scroller.scrollHeight - scroller.scrollTop - scroller.clientHeight <= 1;
    if (atEnd) follows.current = live;
    else if (scroller.scrollTop < lastTop.current) follows.current = false;
    lastTop.current = scroller.scrollTop;
    measure();
  };

  const showAll = () => {
    const text = content.current;
    if (text) keepPlace(text, () => row.setDepth("full"), () => text);
    control.current?.focus({ preventScroll: true });
  };

  const close = () => {
    const button = line.current;
    if (!button || !control.current) return;
    const top = control.current.closest("[data-scroller]")?.getBoundingClientRect().top ?? 0;
    // A line that has scrolled out of view comes to where the reader clicked.
    const inView = button.getBoundingClientRect().top >= top;
    keepPlace(inView ? button : control.current, () => row.setDepth("line"), () => button);
    button.focus({ preventScroll: true });
  };

  return (
    <div id={id} className="step-fade pt-1 pb-1">
      <div className="step-ring">
        <div
          ref={box}
          data-testid="step-box"
          onScroll={limited ? onScroll : undefined}
          role={limited && tall ? "region" : undefined}
          aria-labelledby={limited && tall ? `${id}-line` : undefined}
          tabIndex={limited && tall ? 0 : undefined}
          className={`step-box${limited ? " is-limited" : whole ? "" : " is-full"}${limited && hidden.above ? " more-above" : ""}${limited && hidden.below ? " more-below" : ""}`}
        >
          <div ref={content}>{children}</div>
        </div>
      </div>
      {tall && !whole && (
        <button
          ref={control}
          type="button"
          aria-expanded={!limited}
          aria-controls={id}
          onClick={limited ? showAll : close}
          className="mt-1 flex min-h-6 items-center gap-1.5 rounded-xs text-[0.75rem] text-text-secondary hover:text-text-primary focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-focus"
        >
          <Icon name={limited ? "caret-down" : "caret-up"} size={11} />
          {t(limited ? "stepShowAll" : "stepClose")}
        </button>
      )}
    </div>
  );
}
export default StepBox;
