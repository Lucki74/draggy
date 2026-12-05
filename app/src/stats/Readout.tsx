import { useLayoutEffect, useRef, useState } from "react";
import type React from "react";

/** Labelled values in two columns, the values at the end. */
export function Pairs({ rows }: { rows: [string, string][] }) {
  return (
    <div className="grid grid-cols-[auto_auto] gap-x-5">
      {rows.map(([label, value]) => (
        <span key={label} className="contents">
          <span className="text-text-secondary">{label}</span>
          <span className="text-end font-medium tabular-nums">{value}</span>
        </span>
      ))}
    </div>
  );
}

export function ReadoutTitle({ children }: { children: React.ReactNode }) {
  return <div className="pb-0.5 text-text-secondary">{children}</div>;
}

/** The readout box, placed beside the pointer and kept inside the window. */
export function Floating({ x, y, children }: { x: number; y: number; children: React.ReactNode }) {
  const ref = useRef<HTMLDivElement>(null);
  const [place, setPlace] = useState({ left: x + 14, top: y + 18 });
  useLayoutEffect(() => {
    const box = ref.current?.getBoundingClientRect();
    if (!box) return;
    const left = Math.max(8, Math.min(x + 14, window.innerWidth - box.width - 8));
    const above = y - box.height - 12;
    const top = above < 48 ? Math.min(y + 18, window.innerHeight - box.height - 8) : above;
    setPlace({ left, top });
  }, [x, y, children]);
  return (
    <div
      ref={ref}
      role="tooltip"
      className="pointer-events-none fixed z-50 min-w-[168px] rounded-sm bg-surface-base px-2.5 py-2 text-[0.75rem] leading-[1.125rem] text-text-primary shadow-[0_4px_16px_rgba(0,0,0,0.16),0_0_0_1px_var(--rule-strong)]"
      style={{ left: place.left, top: place.top }}
    >
      {children}
    </div>
  );
}

