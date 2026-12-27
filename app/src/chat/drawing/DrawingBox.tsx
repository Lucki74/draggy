import type { ReactNode, Ref } from "react";
import { HEADER_BUTTON } from "../CodeBlock";

interface DrawingBoxProps {
  /** What the page asks for. */
  height: number;
  /** Taller than this, the drawing scrolls in its box until the user asks for all of it. */
  limit: number;
  /** All of it is shown, however tall. */
  isWhole: boolean;
  onWhole: (isWhole: boolean) => void;
  /** The drawing is still arriving, and whoever holds `box` sets its height. */
  isArriving: boolean;
  box: Ref<HTMLDivElement>;
  /** A line below the drawing. */
  note?: ReactNode;
  t: (key: string) => string;
  children: ReactNode;
}

/** The place of a drawing in the chat. The frame is as tall as its page and the box around it scrolls: a page centred
 * in a frame too short for it would lose its top. */
export function DrawingBox({ height, limit, isWhole, onWhole, isArriving, box, note, t, children }: DrawingBoxProps) {
  const isLong = height > limit;
  const isCut = isLong && !isWhole;
  return (
    <>
      {/* The frame is measured without a height of its own, and the text below must not move with it. A drawing that
          grows is cut at the line around it, not at the text below. */}
      <div
        ref={box}
        className={`relative ${isArriving ? "[clip-path:inset(0_0_-18px)]" : isCut ? "overflow-y-scroll" : ""}`}
        style={isArriving ? undefined : { height: isCut ? limit : height }}
      >
        {children}
      </div>
      {!isArriving && (note || isLong) ? (
        <div data-copy-skip className="flex items-center justify-between min-h-9 font-sans text-[0.75rem] text-text-secondary">
          <span className="flex items-center gap-1">{note}</span>
          {isLong ? (
            <button type="button" aria-expanded={isWhole} onClick={() => onWhole(!isWhole)} className={HEADER_BUTTON}>
              {t(isWhole ? "htmlShowLess" : "htmlShowAll")}
            </button>
          ) : null}
        </div>
      ) : null}
    </>
  );
}
