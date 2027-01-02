import { useId, useLayoutEffect, useRef, useState } from "react";
import { Icon } from "../ui";
import StepBox from "./StepBox";
import type { RowState } from "./transcriptView";

/** A target longer than this opens its row even when there is nothing else inside. */
const LONG_TARGET = 80;

interface StepLineProps {
  row: RowState;
  verb: React.ReactNode;
  target?: React.ReactNode;
  mono?: boolean;
  /** Opens with the whole target when the line cuts it off, for a row whose details don't say it. */
  repeatTarget?: boolean;
  /** One quiet note on how it went, shown once the step is done. */
  meta?: string;
  /** A quiet line of its own under the step, from its start. */
  note?: React.ReactNode;
  /** Why the step failed, in red on a line of its own under the step. */
  reason?: string;
  failed?: boolean;
  active: boolean;
  time?: React.ReactNode;
  /** Quiet links after the line, such as Open or Undo. */
  actions?: React.ReactNode;
  /** What the line opens to, drawn only while it is open. Absent for a step with nothing more to show. */
  details?: React.ReactNode;
  /** Opens in full at once, for a row that holds rows of its own. */
  whole?: boolean;
  /** The caret shows only while the row is hovered or focused. */
  hoverCaret?: boolean;
  t: (key: string) => string;
}

/** A thought or a step as one line: what it did, how it went, and a caret that opens a box with the rest. */
export function StepLine({ row, verb, target, mono, repeatTarget, meta, note, reason, failed, active, time, actions, details, whole, hoverCaret, t }: StepLineProps) {
  const id = useId();
  const line = useRef<HTMLButtonElement>(null);
  const shown = useRef<HTMLSpanElement>(null);
  const wholeTarget = repeatTarget && typeof target === "string" ? target : "";
  const lines = wholeTarget.includes("\n");
  const canOpen = Boolean(details) || lines || wholeTarget.length > LONG_TARGET;
  const open = canOpen && row.depth !== "line";
  const [cut, setCut] = useState(false);
  useLayoutEffect(() => {
    const text = shown.current;
    if (!open || !wholeTarget || !text) return;
    const measure = () => setCut(text.scrollWidth > text.clientWidth);
    measure();
    if (typeof ResizeObserver === "undefined") return;
    const observer = new ResizeObserver(measure);
    observer.observe(text);
    return () => observer.disconnect();
  }, [open, wholeTarget]);
  const showReason = reason && !active;
  return (
    <div className={`step-rise${hoverCaret ? " caret-on-hover" : ""}`}>
      <div className="rail-row flex min-h-6 items-center gap-[7px] text-[0.8125rem] text-text-secondary">
        <button
          ref={line}
          id={`${id}-line`}
          type="button"
          data-testid={canOpen ? "step-details-toggle" : undefined}
          aria-expanded={canOpen ? open : undefined}
          aria-controls={open ? id : undefined}
          aria-describedby={showReason ? `${id}-reason` : undefined}
          title={canOpen ? (open ? t("hideStepDetails") : t("showStepDetails")) : undefined}
          disabled={!canOpen}
          onClick={() => row.setDepth(open ? "line" : "box")}
          className={`step-line flex min-h-6 min-w-0 flex-1 items-center gap-[7px] rounded-xs text-start focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-focus ${canOpen ? "cursor-pointer hover:text-text-primary" : "cursor-default"}`}
        >
          {/* A verb with no target carries the whole line, a long URL included, so it is the part that shrinks. */}
          <span className={`${target ? "flex-none" : "min-w-0 truncate"}${active ? " live-sweep" : ""}`}>{verb}</span>
          {target && <span ref={shown} className={`min-w-0 truncate text-text-tertiary${mono ? " font-mono text-[0.75rem]" : ""}`}>{target}</span>}
          {meta && !active && <span className={`flex-none text-[0.75rem] ${failed ? "text-danger" : "text-text-tertiary"}`}>{meta}</span>}
          {canOpen && (
            <span className="step-caret flex flex-none items-center text-text-tertiary">
              <Icon name="caret-right" size={11} mirrored className={`transition-transform duration-[250ms] ${open ? "rotate-90" : ""}`} />
            </span>
          )}
          {time}
        </button>
        {actions && <span className="flex flex-none items-center gap-3 ps-1">{actions}</span>}
      </div>
      {note && <p className="m-0 break-words text-[0.75rem] text-text-tertiary">{note}</p>}
      {showReason && (
        <p id={`${id}-reason`} className="m-0 break-words text-[0.75rem] text-danger">
          {reason}
        </p>
      )}
      {open && (
        <StepBox id={id} row={row} whole={whole} live={active} line={line} t={t}>
          {wholeTarget && (cut || lines || !details) && (
            <div data-testid="step-target" className={`whitespace-pre-wrap wrap-anywhere text-text-secondary ${details ? "mb-2 " : ""}${mono ? "font-mono text-[0.75rem] leading-[1.1875rem]" : "text-[0.8125rem]"}`}>
              {target}
            </div>
          )}
          {details}
        </StepBox>
      )}
    </div>
  );
}

export const linkClass = "text-[0.75rem] text-text-secondary hover:text-text-primary underline-offset-2 hover:underline";
export const timeClass = "ms-auto flex-none ps-2 text-[0.75rem] tabular-nums text-text-tertiary";
