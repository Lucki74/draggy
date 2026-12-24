import { registerTools } from "./registry";
import type { SubagentTier, ToolDefinition, ToolEnvironment, ToolGroup, ToolParameter, ToolSpec } from "./registry";
import type { AppSettings, SearchStep } from "../types";
import { isAux, isRemote } from "../ai/providers";
import { auxModelFor } from "../ai/auxEngine";

/** The tool that runs a child agent with a fresh context and a restricted tool set. The child's
 * own reads stay out of this turn: only its final summary comes back. */

const MAX_SUMMARY_CHARS = 4000;

/** Groups a child may be given. Never agent (no nesting), plan, ask, browser or image. */
export const SUBAGENT_GROUPS: ToolGroup[] = ["files", "git", "shell", "library", "skill", "web", "external"];

const DEFAULT_GROUPS: ToolGroup[] = ["files"];

const available = (environment: ToolEnvironment) =>
  !environment.readOnlyTools && (environment.subagentDepth ?? 0) < 1;

/** Reads the group list the model sent. Null when a name is not a group a child may have. */
export function parseSubagentGroups(raw: unknown): ToolGroup[] | null {
  if (typeof raw !== "string" || raw.trim() === "") return DEFAULT_GROUPS;
  const names = raw.split(",").map((name) => name.trim().toLowerCase()).filter(Boolean);
  const groups: ToolGroup[] = [];
  for (const name of names) {
    // Models often ask for "code", which no tool is in: reading and searching code is what files does.
    const group = name === "code" ? "files" : SUBAGENT_GROUPS.find((entry) => entry === name);
    if (!group) return null;
    if (!groups.includes(group)) groups.push(group);
  }
  return groups;
}

export const SUBAGENT_TIERS: SubagentTier[] = ["weak", "medium", "strong"];

export const TIER_SETTING = {
  weak: "subagentModelWeak",
  medium: "subagentModelMedium",
  strong: "subagentModelStrong",
} as const satisfies Record<SubagentTier, keyof AppSettings>;

/** Reads the tier the model sent: undefined when none was given, null when it names no tier. */
export function parseSubagentTier(raw: unknown): SubagentTier | undefined | null {
  if (raw === undefined || raw === null || raw === "") return undefined;
  const name = String(raw).trim().toLowerCase();
  return SUBAGENT_TIERS.find((tier) => tier === name) ?? null;
}

/** The model a child runs. A local model other than the parent's would swap the one engine
 * out under the parent turn, so it falls back. A blank weak tier runs on the auxiliary engine when one is routed. */
export function subagentModel(settings: Partial<Pick<AppSettings, (typeof TIER_SETTING)[SubagentTier] | "auxModel">>, tier: SubagentTier | undefined, parent: string): string {
  const set = tier ? (settings[TIER_SETTING[tier]] ?? "").trim() : "";
  const chosen = set || (tier === "weak" ? (auxModelFor(settings, parent) ?? "") : "");
  if (!chosen || (!isRemote(chosen) && !isAux(chosen) && chosen !== parent)) return parent;
  return chosen;
}

/** The most child runs at once, kept between 1 and 4. Unset means 2. */
export function subagentLimit(raw: unknown): number {
  const value = typeof raw === "number" && Number.isFinite(raw) ? Math.round(raw) : 2;
  return Math.min(4, Math.max(1, value));
}

/** The most child runs one parent turn may start, kept between 4 and 32. Unset or null means no limit. */
export function subagentTurnCap(raw: unknown): number {
  if (typeof raw !== "number" || !Number.isFinite(raw)) return Infinity;
  return Math.min(32, Math.max(4, Math.round(raw)));
}

/** Same cut as the live shell output display, so a finished child keeps no more than a live one showed. */
const NESTED_OUTPUT_CHARS = 20000;

/** Keeps the tail of each long output a child step carries, so a saved chat does not hold a whole large read. */
export function capNestedSteps(steps: SearchStep[]): SearchStep[] {
  const cut = <T extends string | undefined>(value: T): T =>
    (value && value.length > NESTED_OUTPUT_CHARS ? value.slice(-NESTED_OUTPUT_CHARS) : value) as T;
  return steps.map((step) => ({
    ...step,
    stdout: cut(step.stdout),
    stderr: cut(step.stderr),
    fileContent: cut(step.fileContent),
    content: cut(step.content),
  }));
}

/** A local model has one llama-server slot, so its children run one at a time whatever the setting says. */
export function subagentSlots(remote: boolean, raw: unknown): number {
  return remote ? subagentLimit(raw) : 1;
}

/** The one-line title for a run: the label, or the start of the task when there is none. */
export function runLabel(label: unknown, task: string): string {
  const flat = (text: string) => text.replace(/\s+/g, " ").trim();
  return flat(String(label ?? "")) || flat(task).slice(0, 60);
}

/** The child's first message: its task, then what it cannot know about its own place. */
export function childTask(task: string, readOnlyTools: boolean): string {
  const readOnly = readOnlyTools ? " You cannot change files or run commands." : "";
  return `${task}\n\n(You are a subagent and cannot ask questions.${readOnly} The agent that started you reads only your last message, up to ${MAX_SUMMARY_CHARS} characters, so put your whole answer there.)`;
}

/** Trims a child's answer to the summary cap, keeping the start. */
export function capSummary(text: string): string {
  const trimmed = text.trim();
  if (trimmed.length <= MAX_SUMMARY_CHARS) return trimmed;
  return `${trimmed.slice(0, MAX_SUMMARY_CHARS)}\n[summary cut]`;
}

const runSubagent: ToolSpec = {
  name: "run_subagent",
  group: "agent",
  description:
    "Hand a self-contained task to a child agent with a fresh context and only the tool groups you name. It runs read-only unless allow_edits is true. You get back its final summary, not its steps. Use it for a broad search or a check that would flood this conversation.",
  parameters: {
    task: {
      type: "string",
      description: "The full task for the child, with everything it needs to know. It cannot ask you.",
    },
    label: {
      type: "string",
      description: "A short title for the run, shown to the user.",
    },
    tools: {
      type: "string",
      description: "Comma list of tool groups the child may use: files, git, shell, library, skill, web, external. Default files.",
    },
    allow_edits: {
      type: "boolean",
      description: "Set true only when the child must change files or use shell. Default false.",
    },
  },
  required: ["task"],
  usage:
    '{"task": "Find every place that reads the config file and list them with line numbers", "label": "Find config readers", "tools": "files,git"} → runs a read-only child and returns its summary',
  annotations: { readOnly: false, destructive: false, idempotent: false },
  available,
  run: async (args, context) => {
    const task = String(args.task ?? "").trim();
    const label = runLabel(args.label, task);
    const groups = parseSubagentGroups(args.tools);
    if (!groups) {
      return `TOOL ERROR (run_subagent): tools must be a comma list of ${SUBAGENT_GROUPS.join(", ")}.`;
    }
    if ((context.environment?.subagentDepth ?? 0) >= 1) {
      return "TOOL ERROR (run_subagent): a subagent cannot start another subagent.";
    }
    if (!context.spawnSubagent) {
      return "TOOL RESULT (run_subagent): Subagents are not available in this turn.";
    }
    if (context.settings.subagents === false) {
      return "TOOL RESULT (run_subagent): Subagents are turned off in settings.";
    }
    const tier = parseSubagentTier(args.tier);
    if (tier === null) {
      return `TOOL ERROR (run_subagent): tier must be one of ${SUBAGENT_TIERS.join(", ")}.`;
    }
    const allowEdits = flagOn(args.allow_edits);
    const worktree = wantsWorktree(args, context.settings.subagentWorktrees === true);
    const outcome = await context.spawnSubagent({ task, label, groups, allowEdits, ...(tier ? { tier } : {}), ...(worktree ? { worktree } : {}) });
    const header = `Subagent ${outcome.status} after ${outcome.toolCount} tool call${outcome.toolCount === 1 ? "" : "s"}.`;
    return `TOOL RESULT (run_subagent): ${header}\n${outcome.summary}`;
  },
};

const WORKTREE_PARAMETER: ToolParameter = {
  type: "boolean",
  description: "With allow_edits, run the child in a git worktree of its own on a new branch, which the user merges back. Default false.",
};

const flagOn = (value: unknown): boolean => value === true || value === "true";

/** The line a child's summary ends with when it worked in a worktree of its own. */
export function worktreeNote(branch: string): string {
  return `Its changes are on branch ${branch} in a worktree of their own. The user reviews them and merges them back.`;
}

/** Whether a child runs in its own worktree: it asked, it may edit and the setting is on. */
export function wantsWorktree(args: Record<string, unknown>, enabled: boolean): boolean {
  return enabled && flagOn(args.allow_edits) && flagOn(args.worktree);
}

/** Offers `worktree` only when the setting is on, so the call's grammar stays as it was otherwise. */
export function offerWorktree(definition: ToolDefinition, enabled: boolean): ToolDefinition {
  if (definition.function.name !== runSubagent.name || !enabled) return definition;
  const parameters = definition.function.parameters;
  return { ...definition, function: { ...definition.function, parameters: { ...parameters, properties: { ...parameters.properties, worktree: WORKTREE_PARAMETER } } } };
}

const TIER_PARAMETER: ToolParameter = {
  type: "string",
  enum: SUBAGENT_TIERS,
  description: "Which model runs the child: weak for simple lookups, medium, or strong for hard reasoning. Default: your own model.",
};

/** Offers `tier` only when some tier runs another model: a fifth key loosens the call's grammar for nothing. */
export function offerTier(definition: ToolDefinition, settings: AppSettings, parent: string): ToolDefinition {
  if (definition.function.name !== runSubagent.name || SUBAGENT_TIERS.every((tier) => subagentModel(settings, tier, parent) === parent)) return definition;
  const parameters = definition.function.parameters;
  return { ...definition, function: { ...definition.function, parameters: { ...parameters, properties: { ...parameters.properties, tier: TIER_PARAMETER } } } };
}

export function registerSubagentTools(): void {
  registerTools([runSubagent]);
}
