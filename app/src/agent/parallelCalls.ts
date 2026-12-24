import type { ToolAnnotations } from "./permissions";

/** Most calls of one reply that run at the same moment. A model that asks for more is queued behind
 * these, not refused. */
export const MAX_PARALLEL_TOOLS = 16;

/** Read-only tools that still share state or the screen, so two of them in one reply keep the order
 * the model wrote them in. */
const ORDERED_TOOLS = new Set(["update_plan", "ask_user", "use_skill", "view_image"]);

/** Whether a call may run beside its neighbours. Only tools that change nothing qualify, and an
 * annotation that is missing reads as "not safe". The embedded browser is one page with one cursor,
 * so its tools never overlap. */
export function runsInParallel(name: string, annotations: ToolAnnotations, group?: string): boolean {
  if (ORDERED_TOOLS.has(name) || group === "browser") return false;
  if (annotations.executes) return false;

  return Boolean(annotations.readOnlyHint ?? annotations.readOnly);
}

/** What a call may overlap: only neighbours in the same lane go out together. */
export type Lane = "read" | "subagent";

/** The lane a call runs in, or null for one that runs on its own. A child that may edit is a write: with a lane,
 * one written after it could overtake it while its hook or approval is pending. */
export function callLane(name: string, annotations: ToolAnnotations, group?: string, args?: unknown): Lane | null {
  if (name === "run_subagent") {
    const flag = (args as { allow_edits?: unknown } | null | undefined)?.allow_edits;
    return flag === true || flag === "true" ? null : "subagent";
  }
  return runsInParallel(name, annotations, group) ? "read" : null;
}

export interface CallBatch<C, R> {
  /** The lane this call shares with its neighbours, or null when it runs on its own. */
  laneOf: (call: C) => Lane | null;
  run: (call: C) => Promise<R>;
  /** True once the turn was stopped: no further call starts. */
  stopped: () => boolean;
  limit?: number;
}

/** Runs a reply's tool calls. A run of calls in one lane goes out together, up to `limit` at once; any
 * other call waits for everything before it and holds back everything after it, so a write is never
 * reordered past a read. Results come back in the order the calls were written, and a call that never
 * started (the turn was stopped) is `undefined`. If calls throw, the rest of their run still settles
 * before the first error is rethrown. */
export async function runCalls<C, R>(
  calls: readonly C[],
  { laneOf, run, stopped, limit = MAX_PARALLEL_TOOLS }: CallBatch<C, R>,
): Promise<(R | undefined)[]> {
  const results: (R | undefined)[] = calls.map(() => undefined);
  const width = Math.max(1, Math.floor(limit));
  let at = 0;

  while (at < calls.length && !stopped()) {
    const lane = laneOf(calls[at]);
    if (!lane) {
      results[at] = await run(calls[at]);
      at++;
      continue;
    }

    const start = at;
    let end = at;
    while (end < calls.length && laneOf(calls[end]) === lane) end++;

    let next = start;
    let failure: { error: unknown } | undefined;
    const worker = async () => {
      while (next < end && !stopped()) {
        const index = next++;
        try {
          results[index] = await run(calls[index]);
        } catch (error) {
          failure ??= { error };
        }
      }
    };
    await Promise.all(Array.from({ length: Math.min(width, end - start) }, worker));
    if (failure) throw failure.error;

    at = end;
  }

  return results;
}
