import type { ReactNode, RefObject } from "react";
import { createPortal } from "react-dom";
import type { usePlaceInWindow } from "../ui/float";

interface SourceCardProps {
  id: string;
  open: boolean;
  place: ReturnType<typeof usePlaceInWindow>;
  cardRef: RefObject<HTMLSpanElement | null>;
  className: string;
  children: ReactNode;
}

export function SourceCard({ id, open, place, cardRef, className, children }: SourceCardProps) {
  if (!open) return null;
  // A message row clips what it holds, and so does a table, so the card is drawn over the page.
  return createPortal(
    <span
      ref={cardRef}
      id={id}
      role="tooltip"
      style={place ?? { top: 0, left: 0 }}
      className={`pointer-events-none fixed z-[110] flex max-w-[80vw] flex-col overflow-hidden rounded-md border border-rule-strong bg-surface-base p-3 text-start text-[0.75rem] leading-5 text-text-secondary shadow-lg ${className}`}
    >
      {children}
    </span>,
    document.body,
  );
}
