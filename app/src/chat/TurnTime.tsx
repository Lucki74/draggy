import { useState } from "react";
import { useNow } from "../clock";
import { formatSpan } from "./workSummary";

interface TurnTimeProps {
  /** The message id, to keep the running clock across remounts. */
  turnId: string;
  running: boolean;
  /** How long the finished turn took. Unknown for one that was stopped early. */
  durationMs?: number;
  t: (key: string) => string;
}

/** When each turn first showed as running, so the clock survives the row remounting on a chat switch. */
const startedAt = new Map<string, number>();

/** Milliseconds since the turn started, ticking once a second while `running`. */
function useRunningFor(running: boolean, turnId: string) {
  const [from] = useState(() => {
    const known = startedAt.get(turnId);
    if (known !== undefined) return known;
    const now = Date.now();
    if (running) startedAt.set(turnId, now);
    return now;
  });
  return useNow(running, from) - from;
}

/** How long the reply has been at work, on a line above its first step. */
export function TurnTime({ turnId, running, durationMs, t }: TurnTimeProps) {
  const runningFor = useRunningFor(running, turnId);
  const span = running ? runningFor : (durationMs ?? 0);
  const time = span >= 1000 ? formatSpan(span) : "";
  if (!running && !time) return null;
  return (
    <div dir="auto" data-testid="process-time" className="mb-2 border-b border-rule pb-2 text-[0.8125rem] leading-5 tabular-nums text-text-secondary">
      {time ? t(running ? "workingFor" : "workedFor").replace("{time}", time) : t("working")}
    </div>
  );
}
export default TurnTime;
