import { Block, Button } from "./Controls";
import { whenText } from "./updatesState";
import type { Routine } from "../routines/store";
import { useDisplayMoney } from "../stats/displayMoney";
import { turnCostLabel } from "../stats/turnCostLabel";

interface RoutineHistoryProps {
  routine: Routine;
  onRetry: () => void;
  onOpenChat: (chatId: string) => void;
  /** Whether a run's chat is still there to open. */
  hasChat: (chatId: string) => boolean;
  t: (key: string) => string;
}

const STATUS_KEYS = { running: "routineRunning", done: "routineDone", failed: "routineFailed" } as const;

/** A routine's past runs, newest first. */
export function RoutineHistory({ routine, onRetry, onOpenChat, hasChat, t }: RoutineHistoryProps) {
  const display = useDisplayMoney();
  const runs = routine.history ?? [];
  return (
    <Block>
      {runs.length === 0 ? (
        <p className="text-[0.8125rem] leading-5 text-text-tertiary">{t("routineHistoryNone")}</p>
      ) : (
        <ul aria-label={`${t("routineHistory")}: ${routine.name}`} className="flex flex-col gap-3">
          {runs.map((run) => {
            const cost = turnCostLabel(run.cost, t, document.documentElement.lang || "en", display);
            return (
              <li key={`${run.startedAt}-${run.chatId}`} className="flex flex-wrap items-start justify-between gap-3">
                <div className="min-w-0 flex-1 text-[0.8125rem] leading-5">
                  <p className={run.status === "failed" ? "text-danger" : "text-text-secondary"}>
                    {[`${t(STATUS_KEYS[run.status])} ${whenText(run.startedAt, t)}`, cost?.text].filter(Boolean).join(" · ")}
                  </p>
                  {run.excerpt && <p className="line-clamp-3 break-words text-text-tertiary">{run.excerpt}</p>}
                </div>
                <div className="flex gap-2">
                  {run.chatId && hasChat(run.chatId) && <Button onClick={() => onOpenChat(run.chatId as string)}>{t("routineOpenRun")}</Button>}
                  <Button onClick={onRetry} disabled={routine.lastStatus === "running"}>
                    {t("routineRunAgain")}
                  </Button>
                </div>
              </li>
            );
          })}
        </ul>
      )}
    </Block>
  );
}
