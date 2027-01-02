import { Fragment } from "react";
import { useLiveTurn } from "../agent/liveTurn";
import { IconButton } from "../ui";
import { VersionSwitch } from "./VersionSwitch";
import { SpeechActions, type SpeechSettings } from "./SpeechActions";
import { useDisplayMoney } from "../stats/displayMoney";
import { turnCostLabel } from "../stats/turnCostLabel";
import type { TurnMetrics } from "../types";

const formatTokens = (value: number) =>
  value >= 1000 ? `${(value / 1000).toFixed(1)}k` : String(value);

const METRICS_ROW = "flex flex-wrap items-center gap-x-1.5 gap-y-1 text-[0.75rem] text-text-secondary tabular-nums";

type Cell = string | { text: string; title: string };

function Cells({ cells }: { cells: Cell[] }) {
  return cells.map((cell, index) => {
    const text = typeof cell === "string" ? cell : cell.text;
    return (
      <Fragment key={`${index}-${text}`}>
        {index > 0 && (
          <span aria-hidden="true" className="text-text-tertiary">
            ·
          </span>
        )}
        {typeof cell === "string" ? (
          <span className="whitespace-nowrap">{text}</span>
        ) : (
          <span className="whitespace-nowrap cursor-help" title={cell.title}>
            {text}
          </span>
        )}
      </Fragment>
    );
  });
}

export function MetricsFooter({
  metrics,
  t,
  locale,
}: {
  metrics: TurnMetrics;
  t: (key: string) => string;
  /** Formats the cost; the system locale when omitted. */
  locale?: string;
}) {
  const contextUsed = metrics.promptTokens + metrics.responseTokens;
  const contextPercent =
    metrics.contextWindow > 0
      ? Math.min(100, Math.round((contextUsed / metrics.contextWindow) * 100))
      : 0;

  // No rate is known for a reply of one token, and "0.0 tok/s" would read as a stall.
  const cells: Cell[] = [
    ...(metrics.tokensPerSecond > 0 ? [`${metrics.tokensPerSecond.toFixed(1)} ${t("tokensPerSecond")}`] : []),
    `${formatTokens(metrics.responseTokens)} ${t("tokensOut")}`,
  ];

  const display = useDisplayMoney();
  const cost = turnCostLabel(metrics.cost, t, locale, display);
  if (cost) cells.push(cost);

  if (metrics.timeToFirstTokenMs !== null) {
    cells.push(`${(metrics.timeToFirstTokenMs / 1000).toFixed(2)}s ${t("toFirstToken")}`);
  }

  cells.push(
    `${formatTokens(contextUsed)} / ${formatTokens(metrics.contextWindow)} ${t("context")} (${contextPercent}%)`,
  );

  if (metrics.gpuPercent !== null) {
    cells.push(
      metrics.gpuPercent >= 100
        ? `100% ${t("onGpu")}`
        : `${metrics.gpuPercent}% ${t("onGpu")} / ${100 - metrics.gpuPercent}% ${t("onCpu")}`,
    );
  }

  if (metrics.loadMs > 250) {
    cells.push(`${(metrics.loadMs / 1000).toFixed(1)}s ${t("modelLoad")}`);
  }

  return (
    <div className={METRICS_ROW} title={`${metrics.model} · ${t("promptTokens")} ${metrics.promptTokens}`}>
      <Cells cells={cells} />
    </div>
  );
}

// Measured token rate while streaming, superseded by the engine's exact tally on completion.
export function LiveSpeed({ chatId, t }: { chatId: string; t: (key: string) => string }) {
  const live = useLiveTurn(chatId);
  if (!live || live.responseTokens === 0) return null;

  return (
    <div role="status" className={METRICS_ROW}>
      <Cells
        cells={[
          `${live.tokensPerSecond.toFixed(1)} ${t("tokensPerSecond")}`,
          `${formatTokens(live.responseTokens)} ${t("tokensOut")}`,
        ]}
      />
    </div>
  );
}

export interface TurnActionsProps {
  idx: number;
  text: string;
  /** The reply as a voice reads it, without the marks of its sources. `text` when absent. */
  spoken?: string;
  /** Offers to read the reply aloud or save it as audio. */
  speech?: SpeechSettings;
  isGenerating: boolean;
  isLast: boolean;
  copiedIndex: number | null;
  copyToClipboard: (text: string, idx: number, isReply?: boolean) => void;
  onRegenerate: (index: number) => void;
  onSwitchVersion: (messageIndex: number, versionIndex: number) => void;
  totalVersions: number;
  currentVersionIndex: number;
  onFork?: (index: number) => void;
  forkDisabled?: boolean;
  metrics?: TurnMetrics | null;
  showMetrics: boolean;
  chatId?: string;
  isFailed?: boolean;
  /** Set after a long task: drafts a reusable skill from it. */
  onDraftSkill?: () => void;
  t: (key: string) => string;
}

// One row under a finished reply: version switch, copy, retry, then the metrics. Quiet until hovered,
// except on the latest turn, where the actions are the next thing anyone reaches for.
export function TurnActions({
  idx,
  text,
  spoken = text,
  speech,
  isGenerating,
  isLast,
  copiedIndex,
  copyToClipboard,
  onRegenerate,
  onSwitchVersion,
  totalVersions,
  currentVersionIndex,
  onFork,
  forkDisabled,
  metrics,
  showMetrics,
  chatId,
  isFailed,
  onDraftSkill,
  t,
}: TurnActionsProps) {
  if (isGenerating) {
    return isLast && showMetrics && chatId ? (
      <div className="mt-2">
        <LiveSpeed chatId={chatId} t={t} />
      </div>
    ) : null;
  }

  return (
    <div
      className={`mt-1.5 -ms-1.5 flex flex-wrap items-center gap-x-1 gap-y-1 transition-opacity ${
        isLast || onDraftSkill
          ? "opacity-50 hover:opacity-100 focus-within:opacity-100 group-hover/msg:opacity-100"
          : "opacity-0 group-hover/msg:opacity-100 group-focus-within/msg:opacity-100"
      }`}
    >
      <VersionSwitch idx={idx} slot={currentVersionIndex} total={totalVersions} onSwitchVersion={onSwitchVersion} t={t} />
      <IconButton
        name={copiedIndex === idx ? "check" : "copy"}
        size="sm"
        label={t("copyMessage")}
        onClick={() => copyToClipboard(text, idx, true)}
      />
      {speech && spoken && <SpeechActions text={spoken} settings={speech} t={t} />}
      {isLast && !isFailed && (
        <IconButton name="arrow-clockwise" size="sm" label={t("regenerateFromScratch")} onClick={() => onRegenerate(idx)} />
      )}
      {onFork && (
        <IconButton name="git-branch" size="sm" label={forkDisabled ? t("forkBusy") : t("forkChat")} disabled={forkDisabled} onClick={() => onFork(idx)} />
      )}
      {onDraftSkill && <IconButton name="lightbulb" size="sm" label={t("skillOfferDraft")} onClick={onDraftSkill} />}
      {showMetrics && metrics && (
        <div className="ms-2">
          <MetricsFooter metrics={metrics} t={t} />
        </div>
      )}
    </div>
  );
}
export default TurnActions;
