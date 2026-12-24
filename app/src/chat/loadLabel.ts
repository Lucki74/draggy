import type { SearchStep } from "../types";
import type { ModelLoad } from "./modelLoad";

const CAUSE_KEYS: Record<NonNullable<ModelLoad["cause"]>, string> = {
  replaces: "loadReplacing",
  "larger-context": "loadLargerContext",
  "smaller-context": "loadSmallerContext",
  "engine-stopped": "loadEngineStopped",
  "without-projector": "loadWithoutProjector",
  "without-draft": "loadWithoutDraft",
};

const STAGE_KEYS: Partial<Record<ModelLoad["stage"], string>> = {
  preparing: "enginePreparing",
  downloading: "engineDownloading",
  verifying: "engineVerifying",
  extracting: "engineUnpacking",
  starting: "engineStarting",
  readying: "loadReadying",
};

const stageKey = ({ stage, cause }: ModelLoad): string =>
  STAGE_KEYS[stage] ?? (cause ? CAUSE_KEYS[cause] : "loadingModel");

export interface WaitPhase {
  name: string;
  /** Left out when nothing measured it. */
  percent?: number;
}

/** The phase a loading step is in. Tokens the engine still had cached were not read, so they count for nothing. */
export function waitPhase(
  step: SearchStep,
  load: ModelLoad | null,
  options: { t: (key: string) => string; displayName: (model: string) => string },
): WaitPhase {
  const { t, displayName } = options;
  if (step.prompt) {
    const { total, cache, processed } = step.prompt;
    const toRead = total - cache;
    return { name: t("readingPrompt"), percent: toRead > 0 ? Math.floor((100 * (processed - cache)) / toRead) : undefined };
  }
  if (!step.model) return { name: step.content };
  if (step.loaded) return { name: t("engineWaiting") };
  const model = displayName(step.model);
  const previous = displayName(load?.previous ?? "");
  // Two files of one model share a name, and "X in place of X" says nothing.
  const key = !load || (load.stage === "loading" && previous === model) ? "loadingModel" : stageKey(load);
  return { name: t(key).replace("{model}", model).replace("{previous}", previous), percent: load?.percent };
}
