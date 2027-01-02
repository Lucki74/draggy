import { Button } from "../../ui/Button";
import { Icon, type IconName } from "../../ui/icons/Icon";
import StepHeader from "./StepHeader";

/** `later`: it failed, but the model the app opens on works without it, so it holds nothing up. */
export type PartState = "working" | "ready" | "failed" | "skipped" | "later";

/** One thing the setup installs and checks, from the engine to the sandbox. */
export interface Part {
  id: string;
  label: string;
  icon: IconName;
  state: PartState;
  percent?: number;
  /** What a working part does now, where a percentage would not say. */
  note?: string;
  /** Why a failed part failed, and what helps. For a `later` one, why nobody has to wait for it. */
  error?: string;
  onRetry?: () => void;
  /** Another way to get a failed part, such as a smaller download. */
  instead?: { label: string; onSelect: () => void };
}

/** The last step: every part with its state, and Open Draggy once each one passed, was skipped or can follow later. */
export default function Install({
  parts,
  onSkip,
  onOpen,
  t,
}: {
  parts: Part[];
  onSkip: (id: string) => void;
  onOpen: () => void;
  t: (key: string) => string;
}) {
  const later = parts.some((part) => part.state === "later");
  const done = parts.every((part) => part.state === "ready" || part.state === "skipped" || part.state === "later");
  return (
    <div className="space-y-6">
      <StepHeader title={t("onbReadyTitle")} body={t(!done ? "onbInstallBody" : later ? "onbInstallDoneLater" : "onbInstallDone")} />
      <ul aria-live="polite" className="divide-y divide-rule overflow-hidden rounded-md bg-surface-base">
        {parts.map((part) => (
          <li key={part.id} className="flex items-center gap-3 px-4 py-3">
            <Icon name={part.icon} size={18} className="flex-shrink-0 text-text-secondary" />
            <div className="min-w-0 flex-1">
              <p className="truncate text-[0.875rem] leading-5 text-text-primary">{part.label}</p>
              {part.state === "working" && part.note && (
                <p className="text-[0.8125rem] leading-5 text-text-secondary">{part.note}</p>
              )}
              {part.state === "failed" && part.error && (
                <p className="text-[0.8125rem] leading-5 text-danger">{part.error}</p>
              )}
              {part.state === "later" && part.error && (
                <p className="text-[0.8125rem] leading-5 text-text-secondary">{part.error}</p>
              )}
              {part.state === "failed" && part.instead && (
                <Button size="dense" className="mt-2" onClick={part.instead.onSelect}>
                  {part.instead.label}
                </Button>
              )}
            </div>
            <PartStatus part={part} onSkip={() => onSkip(part.id)} t={t} />
          </li>
        ))}
      </ul>
      <Button onClick={onOpen} disabled={!done} iconEnd={<Icon name="arrow-right" size={14} />}>
        {t("onbStart")}
      </Button>
    </div>
  );
}

function PartStatus({ part, onSkip, t }: { part: Part; onSkip: () => void; t: (key: string) => string }) {
  if (part.state === "ready") return <Icon name="check-circle" size={18} filled label={t("onbPartReady")} className="text-ok" />;
  if (part.state === "skipped") return <span className="text-[0.8125rem] text-text-tertiary">{t("onbPartSkipped")}</span>;
  if (part.state === "failed" || part.state === "later") {
    const later = part.state === "later";
    return (
      <div className="flex flex-shrink-0 items-center gap-2">
        <Icon
          name={later ? "clock" : "warning-circle"}
          size={18}
          label={t(later ? "onbPartLater" : "onbPartFailed")}
          className={later ? "text-text-tertiary" : "text-danger"}
        />
        {part.onRetry && (
          <Button variant="secondary" size="dense" onClick={part.onRetry} icon={<Icon name="arrow-clockwise" size={14} />}>
            {t("retry")}
          </Button>
        )}
        {!later && (
          <Button variant="ghost" size="dense" onClick={onSkip}>
            {t("onbSkipPart")}
          </Button>
        )}
      </div>
    );
  }
  return (
    <span className="flex flex-shrink-0 items-center gap-2 text-[0.8125rem] tabular-nums text-text-tertiary">
      {part.percent !== undefined && part.percent > 0 && `${Math.round(part.percent)}%`}
      <Icon name="circle-notch" size={18} label={t("onbPartWorking")} className="animate-spin text-text-secondary" />
    </span>
  );
}
