import { useState, type ReactNode } from "react";
import { HEADER_BUTTON } from "../CodeBlock";

/** The most a drawing may take, however much it asks for. */
const MAX_FULL_HEIGHT = 6000;

interface DrawingBoxProps {
  /** What the page asks for. */
  height: number;
  /** Taller than this, the drawing scrolls in its box until the user asks for all of it. */
  limit: number;
  /** A line below the drawing. */
  note?: ReactNode;
  t: (key: string) => string;
  /** The frame, which gets the height of its page. */
  children: (height: number) => ReactNode;
}

/** The place of a drawing in the chat. The frame is as tall as its page and the box around it scrolls: a page centred
 * in a frame too short for it would lose its top. */
export function DrawingBox({ height, limit, note, t, children }: DrawingBoxProps) {
  const [isWhole, setIsWhole] = useState(false);
  const full = Math.min(height, MAX_FULL_HEIGHT);
  const isLong = height > limit;
  const isCut = isLong && !isWhole;
  return (
    <>
      {/* The frame is measured without a height of its own, and the text below must not move with it. */}
      <div className={`relative ${isCut ? "overflow-y-scroll" : ""}`} style={{ height: isCut ? limit : full }}>
        {children(full)}
      </div>
      {note || isLong ? (
        <div data-copy-skip className="flex items-center justify-between min-h-9 font-sans text-[0.75rem] text-text-secondary">
          <span className="flex items-center gap-1">{note}</span>
          {isLong ? (
            <button type="button" aria-expanded={isWhole} onClick={() => setIsWhole(!isWhole)} className={HEADER_BUTTON}>
              {t(isWhole ? "htmlShowLess" : "htmlShowAll")}
            </button>
          ) : null}
        </div>
      ) : null}
    </>
  );
}
