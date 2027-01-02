import { useId } from "react";
import { createPortal } from "react-dom";
import { Icon } from "../ui/icons/Icon";
import { fill } from "../onboarding/text";
import { windowLabel } from "./accountSubtitle";
import type { AccountLimit } from "../types";
import { type Translate } from "./providerFacts";

function Dot({ on }: { on: boolean }) {
  return (
    <span
      aria-hidden
      className={`w-2 h-2 rounded-full flex-shrink-0 ${on ? "bg-text-primary" : "border border-text-tertiary"}`}
    />
  );
}

export function RowHead({
  on,
  icon,
  name,
  subtitle,
  children,
}: {
  on: boolean;
  icon: React.ReactNode;
  name: string;
  subtitle: React.ReactNode;
  children?: React.ReactNode;
}) {
  return (
    <div className="flex items-center gap-3 px-4 py-3">
      <Dot on={on} />
      {icon}
      <div className="min-w-0 flex-1">
        <p className="text-sm font-medium truncate">{name}</p>
        <p className="mt-0.5 flex flex-wrap items-center gap-1.5 text-[0.6875rem] font-medium text-text-secondary">{subtitle}</p>
      </div>
      {children}
    </div>
  );
}

/** Where a row stands in the two-pane page: picked or not, and the pane its details go to when picked. */
export type Pane = { selected: boolean; select: () => void; target: HTMLElement | null };

/** How a provider is doing: the dot on its logo, the colour of its note and of its state. */
export type Tone = "on" | "off" | "warn" | "found";

const DOTS: Record<Tone, string> = {
  on: "bg-ok",
  off: "bg-surface-base shadow-[inset_0_0_0_1.5px_var(--text-tertiary)]",
  warn: "bg-warn",
  found: "bg-surface-base shadow-[inset_0_0_0_1.5px_var(--warn)]",
};

const NOTES: Record<Tone, string> = { on: "text-text-tertiary", off: "text-text-tertiary", warn: "text-warn", found: "text-warn" };

const STATES: Record<Tone, string> = { on: "text-ok", off: "text-text-secondary", warn: "text-warn", found: "text-warn" };

/** One provider in the list: its logo with a status dot, its name and a short note at the end. */
export function ListItem({ pane, icon, name, note, tone }: { pane: Pane; icon: React.ReactNode; name: string; note?: React.ReactNode; tone: Tone }) {
  const id = useId();
  return (
    <button
      type="button"
      onClick={pane.select}
      aria-label={name}
      aria-describedby={note ? id : undefined}
      aria-current={pane.selected || undefined}
      className={`flex w-full items-center gap-2.5 rounded-[10px] p-2 text-start outline-none transition-colors focus-visible:ring-2 focus-visible:ring-focus ${
        pane.selected ? "bg-surface-raised" : "hover:bg-surface-raised/60"
      }`}
    >
      <span className="relative flex h-7 w-7 flex-shrink-0 items-center justify-center rounded-[8px] bg-surface-raised">
        {icon}
        <span aria-hidden className={`absolute -bottom-[3px] -end-[3px] h-2.5 w-2.5 rounded-full ring-2 ring-surface-base ${DOTS[tone]}`} />
      </span>
      <span className={`min-w-0 flex-1 truncate text-[0.8125rem] text-text-primary ${pane.selected ? "font-semibold" : "font-normal"}`}>{name}</span>
      {note && (
        <span id={id} className={`flex flex-shrink-0 items-center gap-1 text-[0.6875rem] ${NOTES[tone]}`}>
          {note}
        </span>
      )}
    </button>
  );
}

/** A picked provider's details, drawn in the page's right pane: its header, what needs doing, its settings, and its actions. */
export function Detail({
  pane,
  icon,
  name,
  about,
  state,
  tone,
  head,
  alert,
  footer,
  children,
}: {
  pane: Pane;
  icon: React.ReactNode;
  name: string;
  about: React.ReactNode;
  state?: string;
  tone: Tone;
  head?: React.ReactNode;
  alert?: React.ReactNode;
  footer?: React.ReactNode;
  children?: React.ReactNode;
}) {
  if (!pane.selected || !pane.target) return null;
  return createPortal(
    <section aria-label={name} className="flex flex-col gap-[22px]">
      <div className="flex flex-wrap items-center gap-3.5">
        <span className="flex h-12 w-12 flex-shrink-0 items-center justify-center rounded-[12px] bg-surface-raised">{icon}</span>
        <div className="min-w-[9rem] flex-1">
          <h3 className="truncate text-lg font-semibold leading-6 text-text-primary">{name}</h3>
          <p className="mt-1 flex flex-wrap items-center gap-1.5 text-[0.8125rem] text-text-secondary">{about}</p>
        </div>
        {state && <span className={`flex-shrink-0 rounded-full bg-surface-raised px-2.5 py-[3px] text-xs ${STATES[tone]}`}>{state}</span>}
        {head}
      </div>
      {alert}
      {children}
      {footer && <div className="flex flex-wrap items-center gap-2 border-t border-rule pt-4">{footer}</div>}
    </section>,
    pane.target,
  );
}

/** Something to fix before the provider works, with the one action that fixes it. */
export function Alert({ children, action }: { children: React.ReactNode; action?: React.ReactNode }) {
  return (
    <div className="flex flex-wrap items-center gap-3 rounded-[10px] px-3.5 py-3 text-[0.8125rem] text-text-primary shadow-[inset_0_0_0_1px_var(--warn)]">
      <span className="min-w-0 flex-1 break-words">{children}</span>
      {action}
    </div>
  );
}

/** How many cells a usage meter is split into. */
const SEGMENTS = 24;

/** The plan's usage windows as segmented meters, with when each one resets. */
export function UsageBars({ limits, t }: { limits: AccountLimit[]; t: Translate }) {
  const shown = limits.filter((limit) => limit.windowMins && !limit.spend);
  if (shown.length === 0) return null;
  return (
    <div className="grid grid-cols-[repeat(auto-fit,minmax(14rem,1fr))] gap-3">
      {shown.map((limit) => {
        const used = Math.min(100, Math.max(0, Math.round(limit.usedPercent)));
        const title = limit.model ? `${windowLabel(limit.windowMins, t)} · ${limit.model}` : (windowLabel(limit.windowMins, t) ?? "");
        const resets = limit.resetsAt ? new Date(limit.resetsAt).toLocaleString(document.documentElement.lang || undefined, { weekday: "short", hour: "numeric", minute: "2-digit" }) : null;
        // Calm while there is room, amber near the cap, red at it.
        const tone = used >= 90 ? "bg-danger" : used >= 70 ? "bg-warn" : "bg-action-bg";
        const text = used >= 90 ? "text-danger" : used >= 70 ? "text-warn" : "text-text-primary";
        const lit = Math.round((used / 100) * SEGMENTS);
        return (
          <div key={limit.id} className="flex flex-col gap-3 rounded-[12px] bg-surface-base/60 p-4 shadow-[inset_0_0_0_1px_var(--rule)]">
            <div className="flex items-baseline justify-between gap-2">
              <span className="text-[0.6875rem] font-semibold uppercase tracking-[0.08em] text-text-tertiary">{title}</span>
              <span className={`text-2xl font-semibold tabular-nums leading-none ${text}`}>
                {used}
                <span className="ms-0.5 text-sm font-medium text-text-tertiary">%</span>
              </span>
            </div>
            <div role="progressbar" aria-label={title} aria-valuenow={used} aria-valuemin={0} aria-valuemax={100} className="flex h-2.5 gap-[3px]">
              {Array.from({ length: SEGMENTS }, (_, index) => (
                <span
                  key={index}
                  className={`flex-1 rounded-[2px] transition-colors duration-500 ${index < lit ? tone : "bg-surface-raised"}`}
                  style={index < lit ? { opacity: 0.55 + (0.45 * (index + 1)) / Math.max(lit, 1) } : undefined}
                />
              ))}
            </div>
            <span className="text-xs text-text-tertiary">{resets ? fill(t("planResets"), { when: resets }) : fill(t("usageUsed"), { percent: String(used) })}</span>
          </div>
        );
      })}
    </div>
  );
}

/** A label on the left and its control on the right, as the settings rows read. */
export function FieldRow({ label, children }: { label: string; children: React.ReactNode }) {
  return (
    <div className="flex flex-wrap items-center gap-3">
      <span className="min-w-[6rem] flex-1 text-[0.8125rem] font-medium text-text-primary">{label}</span>
      {children}
    </div>
  );
}

export function Expander({ open, onToggle, label }: { open: boolean; onToggle: () => void; label: string }) {
  return (
    <button
      type="button"
      onClick={onToggle}
      aria-expanded={open}
      aria-label={label}
      className="p-2 rounded-lg text-text-secondary hover:bg-surface-raised transition-colors"
    >
      <Icon name="caret-down" size={16} className={`transition-transform ${open ? "rotate-180" : ""}`} />
    </button>
  );
}
