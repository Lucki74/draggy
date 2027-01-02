import type { KeyboardEvent } from "react";

/** The arrow keys, Home and End on a row of tabs: picks the tab they lead to and moves the focus there. */
export function moveAlongTabs(event: KeyboardEvent, index: number, count: number, pick: (index: number) => void): void {
  const next =
    event.key === "ArrowRight" ? (index + 1) % count
    : event.key === "ArrowLeft" ? (index - 1 + count) % count
    : event.key === "Home" ? 0
    : event.key === "End" ? count - 1
    : -1;
  if (next === -1) return;
  event.preventDefault();
  const row = event.currentTarget.parentElement;
  pick(next);
  row?.querySelectorAll<HTMLElement>('[role="tab"]')[next]?.focus();
}
