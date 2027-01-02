import type { Routine } from "./store";
import { nextRun } from "./schedule";

/** The most missed runs "run all" makes up, newest kept. */
export const MAX_CATCH_UP = 10;
/** A slot this recent is on time: the timer can fire late in a window nobody is looking at. */
const ON_TIME_MS = 2 * 60_000;

/** The slot to run at `now`, or null when none is due. One from before the last change does not count. By default,
 * and with "once", several missed slots count as one run. "skip" runs only a slot that is on time. "all" gives the
 * oldest slot not yet run, one at a time, among the last `MAX_CATCH_UP`. */
export function dueSlot(routine: Routine, now: number): number | null {
  const all = routine.catchUp === "all";
  const since = Math.max(routine.lastRunAt ?? routine.createdAt, routine.activeSince ?? 0);
  // With "all", `caughtUpTo` moves on its own, so a new prompt keeps the runs still to be made up.
  let after = (all ? routine.caughtUpTo : undefined) ?? since;
  if (routine.catchUp === "skip") after = Math.max(after, now - ON_TIME_MS);
  const missed: number[] = [];
  for (let slot = nextRun(routine.cron, after); slot !== null && slot <= now; slot = nextRun(routine.cron, slot)) {
    if (!all) return slot;
    missed.push(slot);
    if (missed.length > MAX_CATCH_UP) missed.shift();
  }
  return missed[0] ?? null;
}

/** The routines to start at `now`. `running` holds the ids already going, which are never started twice. */
export function dueRoutines(routines: Routine[], now: number, running: ReadonlySet<string> = new Set()): Routine[] {
  return routines.filter((routine) => {
    if (!routine.enabled || !routine.cron || running.has(routine.id)) return false;
    if (!routine.prompt.trim() || !routine.workspaceId) return false;
    return dueSlot(routine, now) !== null;
  });
}

/** Milliseconds to the start of the next minute, so one timer ticks on the minute. */
export function msToNextMinute(now: number): number {
  return 60_000 - (now % 60_000) + 50;
}

/** Title of the chat a run creates. */
export function runTitle(name: string, now: Date): string {
  const day = `${now.getFullYear()}-${String(now.getMonth() + 1).padStart(2, "0")}-${String(now.getDate()).padStart(2, "0")}`;
  return `${name} · ${day}`;
}
