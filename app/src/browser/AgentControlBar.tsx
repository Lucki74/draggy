import { Icon } from "../ui/icons/Icon";
import type { BrowserAgentState, BrowserHandoffKind } from "../types";
import { AGENT_STEP_KEYS } from "./browserAgent";

const HANDOFF_KEYS: Record<BrowserHandoffKind, string> = {
  login: "browserHandoffLogin",
  captcha: "browserHandoffCaptcha",
  sensitive_field: "browserHandoffSensitive",
};

const PILL = "inline-flex h-6 flex-shrink-0 items-center gap-1 rounded-pill px-2.5 text-[0.75rem] font-medium transition-colors focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-focus";
const PRIMARY = `${PILL} bg-accent text-[var(--accent-text)] hover:bg-[var(--accent-hover)]`;
const SECONDARY = `${PILL} bg-surface-raised text-text-primary shadow-[inset_0_0_0_1px_var(--rule-control)] hover:bg-surface-base`;

/** The controls over the agent's page: Pause or Resume, Take over and Stop, or the "Needs you" hand-off. */
export default function AgentControlBar({ t, agent }: { t: (key: string) => string; agent: BrowserAgentState }) {
  const api = window.draggy?.browserAgent;
  const stop = (
    <button
      type="button"
      aria-label={t("browserAgentStop")}
      title={t("browserAgentStop")}
      onClick={() => void api?.stop()}
      className="inline-flex h-6 w-6 flex-shrink-0 items-center justify-center rounded-pill text-danger shadow-[inset_0_0_0_1px_var(--rule-control)] hover:bg-danger/10 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-focus"
    >
      <Icon name="stop" size={12} filled />
    </button>
  );

  if (agent.mode === "needs_user") {
    const kind = agent.handoff?.kind;
    const reason = kind ? t(HANDOFF_KEYS[kind]).replace("{host}", agent.handoff?.host ?? "") : "";
    return (
      <div role="status" className="flex h-9 w-full flex-shrink-0 items-center gap-2 border-b border-rule bg-warn/10 px-2.5">
        <span aria-hidden className="h-1.5 w-1.5 flex-shrink-0 rounded-full bg-warn" />
        <span className="min-w-0 flex-1 truncate text-[0.75rem] text-text-primary">
          <strong className="font-semibold">{t("browserNeedsYou")}</strong>
          {reason && <span className="text-text-secondary"> · {reason}</span>}
        </span>
        <button type="button" onClick={() => void api?.takeOver()} className={PRIMARY}>
          {t("browserAgentTakeOver")}
        </button>
        <button type="button" onClick={() => void api?.resume()} className={SECONDARY}>
          {t("browserAgentResume")}
        </button>
        {stop}
      </div>
    );
  }

  const running = agent.mode !== "paused" && agent.mode !== "takeover";
  const status =
    agent.mode === "paused"
      ? t("browserAgentPaused")
      : agent.mode === "takeover"
        ? t("browserAgentInControl")
        : t(AGENT_STEP_KEYS[agent.step ?? ""] ?? "browserAgentWorking");

  return (
    <div className="flex-shrink-0">
      <div aria-hidden className={`h-0.5 w-full ${running ? "bg-accent motion-safe:animate-pulse" : "bg-transparent"}`} />
      <div className="flex h-9 w-full items-center gap-2 border-b border-rule bg-accent-soft/40 px-2.5">
        <span aria-hidden className={`h-1.5 w-1.5 flex-shrink-0 rounded-full ${running ? "bg-accent" : "bg-text-tertiary"}`} />
        <span role="status" className="flex min-w-0 flex-1 items-center gap-1.5 truncate text-[0.75rem] text-text-primary">
          <span className="truncate">{status}</span>
          {running && agent.targetRef && (
            <span className="flex-shrink-0 rounded-sm bg-accent-soft px-1 font-mono text-[0.6875rem] text-accent-ink">{agent.targetRef}</span>
          )}
          {running && agent.targetLabel && <span className="truncate text-text-secondary">{agent.targetLabel}</span>}
        </span>
        {running ? (
          <button type="button" onClick={() => void api?.pause()} className={SECONDARY}>
            <Icon name="pause" size={12} filled />
            {t("browserAgentPause")}
          </button>
        ) : (
          <button type="button" onClick={() => void api?.resume()} className={SECONDARY}>
            <Icon name="play" size={12} filled />
            {t("browserAgentResume")}
          </button>
        )}
        {agent.mode !== "takeover" && (
          <button type="button" onClick={() => void api?.takeOver()} className={PRIMARY}>
            {t("browserAgentTakeOver")}
          </button>
        )}
        {stop}
      </div>
    </div>
  );
}
