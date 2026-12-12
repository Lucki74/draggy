import { Icon } from "../ui";
import { linkClass } from "./StepLine";
import type { RunSummary } from "../research/library";

/** A line above the composer when this chat holds a research run the app was closed or failed during. */
export function ResearchResumeBanner({
  run,
  onResume,
  onDiscard,
  t,
}: {
  run: RunSummary;
  onResume: () => void;
  onDiscard: () => void;
  t: (key: string) => string;
}) {
  return (
    <div
      role="status"
      aria-label={t("researchInterruptedTitle")}
      className="mx-auto mb-2 flex w-full max-w-[var(--chat-column)] items-center gap-3 rounded-md bg-surface-raised/60 px-3 py-2 text-[0.8125rem] text-text-secondary"
    >
      <Icon name="warning" size={14} className="flex-none text-text-tertiary" />
      <span className="min-w-0 flex-1 truncate" title={run.question}>
        {t("researchInterruptedBanner").replace("{question}", run.question)}
      </span>
      <button type="button" onClick={onResume} className={`${linkClass} flex-none`}>
        {t("researchResumeChat")}
      </button>
      <button type="button" onClick={onDiscard} className={`${linkClass} flex-none`}>
        {t("researchDiscard")}
      </button>
    </div>
  );
}
export default ResearchResumeBanner;
