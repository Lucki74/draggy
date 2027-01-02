import type { PermissionMode, Recipe, TurnCost } from "../types";
import { parseSchedule } from "./schedule";

export type RoutineStatus = "running" | "done" | "failed";

/** What to do about runs that fell while the app was closed or the computer slept. */
export type CatchUp = "skip" | "once" | "all";

/** One past run. Its output is its chat; the excerpt is removed when that chat is deleted. */
export interface RoutineRun {
  /** Null for a run that failed before it had a chat. */
  chatId: string | null;
  startedAt: number;
  status: RoutineStatus;
  excerpt?: string;
  cost?: TurnCost;
}

export interface Routine {
  id: string;
  name: string;
  prompt: string;
  /** What the user typed: plain words or cron. */
  schedule: string;
  /** The cron the schedule parsed to. Empty when the text does not parse, and then the routine never runs. */
  cron: string;
  workspaceId: string;
  /** The most the run may do. Never raised by the scheduler. */
  permissionMode: PermissionMode;
  enabled: boolean;
  createdAt: number;
  /** When it was last switched on or changed, so a slot from before then is not caught up. */
  activeSince?: number;
  /** When the last run started. The next run is the first slot after it. */
  lastRunAt: number | null;
  lastStatus: RoutineStatus | null;
  lastChatId: string | null;
  /** Absent means "once". */
  catchUp?: CatchUp;
  /** With "all", the last slot that had its run. Kept apart from `lastRunAt`, which is when a run started. */
  caughtUpTo?: number;
  /** Newest first. */
  history?: RoutineRun[];
  /** The recipe the routine was made from, kept so it exports with its parameters, skills and servers. */
  recipe?: Recipe;
}

/** A routine without a chosen mode runs with Accept edits at most. */
export const DEFAULT_ROUTINE_MODE: PermissionMode = "acceptEdits";

const MODES: readonly PermissionMode[] = ["plan", "ask", "acceptEdits", "turbo", "auto"];
const STATUSES: readonly RoutineStatus[] = ["running", "done", "failed"];

const text = (value: unknown, fallback = "") => (typeof value === "string" ? value : fallback);
const time = (value: unknown): number | null => (typeof value === "number" && Number.isFinite(value) ? value : null);

/** Only the shape is checked here; the Rust side checks every field again before a recipe is written. */
function isRecipe(value: unknown): value is Recipe {
  if (!value || typeof value !== "object") return false;
  const recipe = value as Record<string, unknown>;
  return recipe.draggyRecipe === 1 && typeof recipe.name === "string" && typeof recipe.prompt === "string";
}

/** Saved runs as they should be after loading; one still going when the app closed reads as failed. */
function sanitizeRuns(value: unknown): RoutineRun[] {
  if (!Array.isArray(value)) return [];
  return value.flatMap((raw): RoutineRun[] => {
    if (!raw || typeof raw !== "object") return [];
    const run = raw as Record<string, unknown>;
    const startedAt = time(run.startedAt);
    if (startedAt === null) return [];
    const cost = run.cost as TurnCost | undefined;
    return [
      {
        chatId: typeof run.chatId === "string" ? run.chatId : null,
        startedAt,
        status: run.status === "done" ? "done" : "failed",
        ...(typeof run.excerpt === "string" ? { excerpt: run.excerpt } : {}),
        ...(typeof cost?.costMicros === "number" ? { cost } : {}),
      },
    ];
  });
}

/** What decides when a routine runs and what it does. Its name, its mode and its last run do not count as a change. */
const RUN_FIELDS = ["cron", "prompt", "workspaceId"] as const;

/** `after` with the routines that were switched on or changed since `before` marked as active from `now`. */
export function markChangedRoutines(before: Routine[], after: Routine[], now: number): Routine[] {
  const earlier = new Map(before.map((routine) => [routine.id, routine]));
  return after.map((routine) => {
    const was = earlier.get(routine.id);
    if (!was || !routine.enabled) return routine;
    const changed = !was.enabled || RUN_FIELDS.some((field) => was[field] !== routine[field]);
    return changed ? { ...routine, activeSince: now } : routine;
  });
}

/** Saved routines as they should be after loading: missing fields filled, a mode that is not one of the
 * five reset to the default, and a schedule that no longer parses switched off instead of lost. A run
 * that was still going when the app closed reads as failed. */
export function sanitizeRoutines(value: unknown): Routine[] {
  if (!Array.isArray(value)) return [];
  const seen = new Set<string>();
  const out: Routine[] = [];
  for (const raw of value) {
    if (!raw || typeof raw !== "object") continue;
    const entry = raw as Record<string, unknown>;
    const id = text(entry.id);
    if (!id || seen.has(id)) continue;
    seen.add(id);
    const schedule = text(entry.schedule, text(entry.cron));
    const parsed = parseSchedule(schedule);
    const mode = MODES.find((candidate) => candidate === entry.permissionMode) ?? DEFAULT_ROUTINE_MODE;
    const status = STATUSES.find((candidate) => candidate === entry.lastStatus) ?? null;
    const caughtUpTo = time(entry.caughtUpTo);
    const history = sanitizeRuns(entry.history);
    out.push({
      id,
      name: text(entry.name, "Routine").trim() || "Routine",
      prompt: text(entry.prompt),
      schedule,
      cron: parsed.ok ? parsed.cron : "",
      workspaceId: text(entry.workspaceId),
      permissionMode: mode,
      enabled: parsed.ok && entry.enabled !== false,
      createdAt: time(entry.createdAt) ?? 0,
      ...(time(entry.activeSince) === null ? {} : { activeSince: entry.activeSince as number }),
      lastRunAt: time(entry.lastRunAt),
      lastStatus: status === "running" ? "failed" : status,
      lastChatId: typeof entry.lastChatId === "string" ? entry.lastChatId : null,
      ...(entry.catchUp === "skip" || entry.catchUp === "all" ? { catchUp: entry.catchUp } : {}),
      ...(caughtUpTo === null ? {} : { caughtUpTo }),
      ...(history.length ? { history } : {}),
      ...(isRecipe(entry.recipe) ? { recipe: entry.recipe } : {}),
    });
  }
  return out;
}
