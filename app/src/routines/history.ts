import type { Message, TurnCost } from "../types";
import type { Routine, RoutineRun } from "./store";

/** Past runs kept per routine, newest first. The chat of an older run stays; only its line goes. */
export const MAX_RUNS = 20;
const EXCERPT_LIMIT = 300;

export const addRun = (history: RoutineRun[] | undefined, run: RoutineRun): RoutineRun[] => [run, ...(history ?? [])].slice(0, MAX_RUNS);

/** What a run left in its chat: the start of the last reply, and what its replies cost together.
 * A run with no priced reply, as on a local model, has no cost. */
export function runResult(messages: Message[]): { excerpt?: string; cost?: TurnCost } {
  const replies = messages.filter((message) => message.role === "assistant");
  const said = replies.at(-1)?.content.trim().slice(0, EXCERPT_LIMIT);
  const priced = replies
    .map((message) => message.metrics?.cost)
    .filter((cost): cost is TurnCost => typeof cost?.costMicros === "number" && (cost.kind === "billed" || cost.kind === "account"));
  const cost = priced.length
    ? {
        ...priced[priced.length - 1],
        // Only the money is summed; the token split of one reply would mislead.
        inputTokens: null,
        cacheReadTokens: null,
        cacheWriteTokens: null,
        outputTokens: null,
        reasoningTokens: null,
        costMicros: priced.reduce((sum, one) => sum + (one.costMicros ?? 0), 0),
        kind: priced.some((one) => one.kind === "billed") ? ("billed" as const) : ("account" as const),
        costSource: priced.some((one) => one.costSource === "estimated") ? ("estimated" as const) : priced[0].costSource,
      }
    : undefined;
  return { ...(said ? { excerpt: said } : {}), ...(cost ? { cost } : {}) };
}

const listeners = new Set<(chatIds: string[]) => void>();

export function onChatsDeleted(listener: (chatIds: string[]) => void): () => void {
  listeners.add(listener);
  return () => void listeners.delete(listener);
}

export function chatsDeleted(chatIds: string[]): void {
  for (const listener of listeners) listener(chatIds);
}

/** A deleted chat's words must not live on in a history; the run stays. Null when nothing changed. */
export function dropExcerpts(routines: Routine[], chatIds: readonly string[]): Routine[] | null {
  const deleted = new Set(chatIds);
  let changed = false;
  const next = routines.map((routine) => {
    if (!routine.history?.some((run) => run.excerpt && run.chatId && deleted.has(run.chatId))) return routine;
    changed = true;
    const history = routine.history.map((run) => (run.chatId && deleted.has(run.chatId) ? { ...run, excerpt: undefined } : run));
    return { ...routine, history };
  });
  return changed ? next : null;
}
