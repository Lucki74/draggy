import { Icon } from "../ui/icons/Icon";
import type { BrowserAgentState } from "../types";

/** Under the agent's page: how far it got, whether its profile is its own, and that no vision model reads it. */
export default function AgentFooter({ t, agent }: { t: (key: string) => string; agent: BrowserAgentState }) {
  const parts = [
    agent.stepCount ? t("browserAgentStep").replace("{count}", String(agent.stepCount)) : "",
    agent.isolated ? t("browserIsolatedProfile") : "",
  ].filter(Boolean);
  return (
    <div className="flex h-[26px] w-full flex-shrink-0 items-center justify-between gap-2 border-t border-rule bg-surface-base px-2.5 text-[0.6875rem] text-text-tertiary">
      <span className="truncate">{parts.join(" · ")}</span>
      {!agent.visionCaptioner && (
        <span className="flex flex-shrink-0 items-center gap-1">
          <Icon name="eye-slash" size={12} />
          {t("browserVisionOff")}
        </span>
      )}
    </div>
  );
}
