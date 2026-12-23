import { Button } from "../../ui/Button";
import { Icon, type IconName } from "../../ui/icons/Icon";
import StepHeader from "./StepHeader";

export type PartState = "working" | "ready" | "failed" | "skipped";

/** One thing the setup installs and checks, from the engine to the sandbox. */
export interface Part {
  id: string;
  label: string;
  icon: IconName;
  state: PartState;
  percent?: number;
  /** Shown under a failed part; a few words at most. */
  error?: string;
  onRetry?: () => void;
}

/** The last step: every part with its state, and Open Draggy once each one passed or was skipped. */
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
  const done = parts.every((part) => part.state === "ready" || part.state === "skipped");
  return (
    <div className="space-y-6">
      <StepHeader title={t("onbReadyTitle")} body={done ? t("onbInstallDone") : t("onbInstallBody")} />
      <ul aria-live="polite" className="divide-y divide-rule overflow-hidden rounded-md bg-surface-base">
        {parts.map((part) => (
          <li key={part.id} className="flex items-center gap-3 px-4 py-3">
            <Icon name={part.icon} size={18} className="flex-shrink-0 text-text-secondary" />
            <div className="min-w-0 flex-1">
              <p className="truncate text-[0.875rem] leading-5 text-text-primary">{part.label}</p>
              {part.state === "failed" && part.error && (
                <p className="truncate text-[0.8125rem] leading-5 text-danger">{part.error}</p>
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
  if (part.state === "failed") {
    return (
      <div className="flex flex-shrink-0 items-center gap-2">
        <Icon name="warning-circle" size={18} label={t("onbPartFailed")} className="text-danger" />
        {part.onRetry && (
          <Button variant="secondary" size="dense" onClick={part.onRetry} icon={<Icon name="arrow-clockwise" size={14} />}>
            {t("retry")}
          </Button>
        )}
        <Button variant="ghost" size="dense" onClick={onSkip}>
          {t("onbSkipPart")}
        </Button>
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
