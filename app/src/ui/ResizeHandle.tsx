import type React from "react";

const KEY_STEP = 16;

export interface ResizeHandleProps {
  label: string;
  width: number;
  min: number;
  max: number;
  /** Which side of its pane the handle is on, so an arrow moves the edge the way it points. */
  side: "start" | "end";
  onResize: (width: number) => void;
  onMouseDown?: (event: React.MouseEvent) => void;
  onPointerDown?: (event: React.PointerEvent) => void;
  className?: string;
}

/** The edge of a pane: dragged with the mouse, or moved with the arrow keys, Home and End. */
export function ResizeHandle({ label, width, min, max, side, onResize, onMouseDown, onPointerDown, className = "" }: ResizeHandleProps) {
  const wider = side === "end" ? "ArrowRight" : "ArrowLeft";
  const narrower = side === "end" ? "ArrowLeft" : "ArrowRight";
  const onKeyDown = (event: React.KeyboardEvent) => {
    const next: Record<string, number> = { [wider]: width + KEY_STEP, [narrower]: width - KEY_STEP, Home: min, End: max };
    if (!(event.key in next)) return;
    event.preventDefault();
    onResize(Math.min(max, Math.max(min, next[event.key])));
  };

  return (
    <div
      role="separator"
      aria-orientation="vertical"
      aria-label={label}
      aria-valuenow={Math.round(width)}
      aria-valuemin={min}
      aria-valuemax={Math.round(max)}
      title={label}
      tabIndex={0}
      onKeyDown={onKeyDown}
      onMouseDown={onMouseDown}
      onPointerDown={onPointerDown}
      className={`cursor-col-resize outline-none transition-colors hover:bg-rule-strong focus-visible:bg-focus ${className}`}
    />
  );
}
