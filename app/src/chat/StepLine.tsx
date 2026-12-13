import { useId } from "react";
import { Icon } from "../ui";

interface StepLineProps {
  verb: React.ReactNode;
  target?: string;
  mono?: boolean;
  /** One quiet note on how it went, shown once the step is done. */
  meta?: string;
  /** Why the step failed, in red on a line of its own under the step. */
  reason?: string;
  failed?: boolean;
  active: boolean;
  open: boolean;
  /** Absent for a step with nothing more to show. */
  onToggle?: () => void;
  time?: React.ReactNode;
  /** Quiet links after the line, such as Open or Undo. */
  actions?: React.ReactNode;
  details?: React.ReactNode;
  /** The caret shows only while the row is hovered or focused. */
  hoverCaret?: boolean;
  t: (key: string) => string;
}

/** One step as one line: the verb, what it acted on, how it went, and a caret that opens the rest. */
export function StepLine({ verb, target, mono, meta, reason, failed, active, open, onToggle, time, actions, details, hoverCaret, t }: StepLineProps) {
  const reasonId = useId();
  const showReason = reason && !active;
  return (
    <div className={`step-rise${open ? " step-open" : ""}${hoverCaret ? " caret-on-hover" : ""}`}>
      <div className="rail-row flex min-h-6 items-center gap-[7px] text-[0.8125rem] text-text-secondary">
        <button
          type="button"
          data-testid={onToggle ? "step-details-toggle" : undefined}
          aria-expanded={onToggle ? open : undefined}
          aria-describedby={showReason ? reasonId : undefined}
          title={onToggle ? (open ? t("hideStepDetails") : t("showStepDetails")) : undefined}
          disabled={!onToggle}
          onClick={onToggle}
          className={`step-line flex min-h-6 min-w-0 flex-1 gap-[7px] text-start ${open ? "items-start [&>*]:pt-[3px]" : "items-center"} ${onToggle ? "cursor-pointer hover:text-text-primary" : "cursor-default"}`}
        >
          {/* A verb with no target carries the whole line, a long URL included, so it is the part that shrinks. */}
          <span className={`${target ? "flex-none" : "min-w-0 truncate"}${active ? " live-sweep" : ""}`}>{verb}</span>
          {target && (
            <span className={`min-w-0 text-text-tertiary ${open ? "whitespace-pre-wrap wrap-anywhere" : "truncate"}${mono ? " font-mono text-[0.75rem]" : ""}`}>
              {target}
            </span>
          )}
          {meta && !active && <span className={`flex-none text-[0.75rem] ${failed ? "text-danger" : "text-text-tertiary"}`}>{meta}</span>}
          {onToggle && (
            // One line tall and centred in it, so the caret sits on the text whether the row is open or wrapped.
            <span className="step-caret box-content flex h-[1lh] flex-none items-center text-text-tertiary">
              <Icon name="caret-right" size={11} mirrored className={`transition-transform duration-[250ms] ${open ? "rotate-90" : ""}`} />
            </span>
          )}
          {time}
        </button>
        {actions && <span className="flex flex-none items-center gap-3 ps-1">{actions}</span>}
      </div>
      {showReason && (
        <p id={reasonId} className="m-0 break-words text-[0.75rem] text-danger">
          {reason}
        </p>
      )}
      {details && (
        <div className={`step-more grid transition-[grid-template-rows] duration-[350ms] ${open ? "grid-rows-[1fr]" : "grid-rows-[0fr]"}`}>
          {/* No min-h-0: WebKit bug 326939 keeps a stale row height after a rewrap. Drop this note once that fix ships. */}
          <div className="overflow-hidden" inert={!open}>
            <div className="pt-1.5 pb-1">{details}</div>
          </div>
        </div>
      )}
    </div>
  );
}

export const linkClass = "text-[0.75rem] text-text-secondary hover:text-text-primary underline-offset-2 hover:underline";
