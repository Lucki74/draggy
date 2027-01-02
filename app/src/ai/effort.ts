import type { AppMode } from "../app/modes";
import type { EffortLevel } from "../types";

// The effort levels: Auto, which asks nothing and leaves the model to its own default, then from no
// reasoning up to the most a model is asked for. The Rust core mirrors these rules in
// core/crates/agent/src/effort.rs; shared/fixtures/agent/effort.json holds the cases both sides must agree on.

/** A level the user picked, which is sent to the model. Auto is not one: it sends nothing. */
export type PickedEffort = Exclude<EffortLevel, "auto">;

/** The picked levels, least first. Auto has no place among them. */
export const EFFORT_ORDER: readonly PickedEffort[] = ["off", "low", "medium", "high", "max"];
export const EFFORT_DEFAULT: EffortLevel = "auto";

/** Reasoning tokens a local model may spend per level, before the context-size cap. */
export const LOCAL_BUDGET: Record<Exclude<PickedEffort, "off">, number> = {
  low: 1024,
  medium: 4096,
  high: 8192,
  max: 32768,
};

/** Chat stops at High unless the user allows Max there: Max is the slowest and costliest level. */
export const CHAT_MAX_LEVEL: PickedEffort = "high";

export type EffortReason = "unsupported" | "chatCap" | "noThinking" | "slow";

export interface EffectiveEffort {
  asked: EffortLevel;
  sent: EffortLevel;
  reason?: EffortReason;
}

export function isEffortLevel(value: unknown): value is EffortLevel {
  return value === "auto" || (EFFORT_ORDER as readonly unknown[]).includes(value);
}

/** Anything unknown reads as the default, so a damaged setting never leaves the model without a level. */
export function normalizeEffort(value: unknown): EffortLevel {
  return isEffortLevel(value) ? value : EFFORT_DEFAULT;
}

/** False only when thinking is asked to stop. Under Auto the model may think. */
export function isThinking(level: EffortLevel): boolean {
  return level !== "off";
}

/** The levels a mode may use, Auto first. Chat drops Max unless the user allowed it. */
export function allowedEfforts(mode: AppMode, allowMaxInChat: boolean): EffortLevel[] {
  const picked = EFFORT_ORDER.filter((level) => mode === "code" || allowMaxInChat || level !== "max");
  return ["auto", ...picked];
}

/** The next level in the cycle, wrapping back to Auto. A level the mode does not allow is skipped. */
export function nextEffort(level: EffortLevel, options: { mode: AppMode; allowMaxInChat: boolean }): EffortLevel {
  const allowed = allowedEfforts(options.mode, options.allowMaxInChat);
  const at = allowed.indexOf(level);
  if (at < 0) return CHAT_MAX_LEVEL;
  return allowed[(at + 1) % allowed.length];
}

/** The highest supported level that is not above `level`, else the lowest supported one. A level that asks for
 * thinking becomes Off only when the model has no other. */
export function clampEffort(level: PickedEffort, supported: readonly PickedEffort[]): PickedEffort {
  if (supported.length === 0) return level;
  if (supported.includes(level)) return level;
  const thinking = supported.filter((candidate) => candidate !== "off");
  const candidates = level !== "off" && thinking.length > 0 ? thinking : supported;
  return highestAtOrBelow(level, candidates) ?? lowestOf(candidates);
}

function lowestOf(levels: readonly PickedEffort[]): PickedEffort {
  return EFFORT_ORDER.find((level) => levels.includes(level)) ?? levels[0];
}

function highestAtOrBelow(level: PickedEffort, levels: readonly PickedEffort[]): PickedEffort | undefined {
  const ceiling = EFFORT_ORDER.indexOf(level);
  let best: PickedEffort | undefined;
  for (const candidate of levels) {
    const rank = EFFORT_ORDER.indexOf(candidate);
    if (rank <= ceiling && (best === undefined || rank > EFFORT_ORDER.indexOf(best))) best = candidate;
  }
  return best;
}

/** The reasoning token budget for a local model: the level's budget, never more than a quarter of the context.
 * Off is a budget of nothing, which also stops a model whose template has no switch. Auto sets none. */
export function localBudget(level: EffortLevel, numCtx: number): number | null {
  if (level === "auto") return null;
  if (level === "off") return 0;
  return Math.min(LOCAL_BUDGET[level], Math.floor(numCtx / 4));
}

/** The levels a model's own list allows, or null when there is no list. An endpoint's `xhigh` stands in for Max. */
export function supportedEfforts(listed: readonly string[] | null | undefined): PickedEffort[] | null {
  if (!listed || listed.length === 0) return null;
  const names: Record<PickedEffort, string[]> = { off: ["none"], low: ["low"], medium: ["medium"], high: ["high"], max: ["max", "xhigh"] };
  const known = EFFORT_ORDER.filter((level) => names[level].some((name) => listed.includes(name)));
  return known.length > 0 ? known : null;
}

/** The name a level goes to a provider under: its own, or `xhigh` for Max where that is the most the model lists. */
export function effortOnWire(level: PickedEffort, listed: readonly string[] | null | undefined): string {
  return level === "max" && listed?.includes("xhigh") && !listed.includes("max") ? "xhigh" : level;
}

export interface EffortInput {
  asked: EffortLevel;
  mode: AppMode;
  allowMaxInChat: boolean;
  /** Null when it is not known whether the model thinks: the asked level is kept. */
  canThink: boolean | null;
  /** Null when the model's levels are not known: nothing is clamped. */
  supported: readonly PickedEffort[] | null;
  /** True when a slow model run on this computer may not think until the user turns it on. */
  slowBlocksThinking: boolean;
}

/**
 * The level a turn actually runs at, and why it differs from the one asked. Rules run in this
 * order: a model that cannot think gets none; Chat caps Max; a slow model gets none; then a picked
 * level clamps to what the model supports. The first rule that changes the level gives the reason.
 */
export function effectiveEffort(input: EffortInput): EffectiveEffort {
  const { asked, mode, allowMaxInChat, canThink, supported, slowBlocksThinking } = input;

  if (canThink === false) {
    return isThinking(asked) && asked !== "auto"
      ? { asked, sent: "off", reason: "noThinking" }
      : { asked, sent: "off" };
  }

  let sent = asked;
  let reason: EffortReason | undefined;

  if (mode === "chat" && !allowMaxInChat && sent === "max") {
    sent = CHAT_MAX_LEVEL;
    reason = "chatCap";
  }

  if (slowBlocksThinking && isThinking(sent)) {
    sent = "off";
    reason ??= "slow";
  }

  if (supported && sent !== "auto" && !supported.includes(sent)) {
    const clamped = clampEffort(sent, supported);
    if (clamped !== sent) {
      sent = clamped;
      reason ??= "unsupported";
    }
  }

  return reason ? { asked, sent, reason } : { asked, sent };
}

/**
 * Reads a level from settings saved before the five levels. Old "low" meant thinking off, so it
 * maps to off; the other old names keep their meaning.
 */
export function effortFromLegacy(value: unknown): EffortLevel | undefined {
  if (value === "low") return "off";
  if (value === "medium" || value === "high") return value;
  return undefined;
}

/** The colour a level is drawn in: white auto and off, green low, blue medium, yellow high, orange max. */
export function effortColor(level: EffortLevel): string {
  if (level === "auto" || level === "off") return "var(--text-primary)";
  if (level === "low") return "var(--effort-low)";
  if (level === "medium") return "var(--effort-mid)";
  if (level === "high") return "var(--effort-high)";
  return "var(--effort-max)";
}
