/** Which screens the setup shows and when each may be left. Plain data, so the whole flow is a unit
 * test rather than a fresh install. */

import { ggufLadder } from "../modelRecommendations";

export type StepId = "welcome" | "appearance" | "source" | "account" | "local" | "provider" | "preferences" | "browser" | "ready";

/** How the user chose to run the AI, on the where-the-AI-runs step. */
export type SetupPath = "account" | "local" | "provider" | "both";

/** These paths open the app on someone else's model, so none of Draggy's own is downloaded. */
export function withoutOwnModel(path: SetupPath | undefined): path is "account" | "provider" {
  return path === "account" || path === "provider";
}

/** `agentBrowser`: Chrome for Testing has a build for this computer and is not installed, so it gets its own step. */
export function stepsFor(path: SetupPath, agentBrowser = false): StepId[] {
  const brain: StepId[] = path === "both" ? ["local", "provider"] : [path];
  return ["welcome", "appearance", "source", ...brain, "preferences", ...(agentBrowser ? ["browser" as const] : []), "ready"];
}

/** A rung under ~2B parameters: local still works, but a provider deserves a mention. */
export function smallModelsOnly(reference: string): boolean {
  const rung = ggufLadder.find((entry) => entry.model === reference);
  return rung !== undefined && rung.weightsGB < 2;
}

export function nextStep(steps: StepId[], current: StepId): StepId {
  const index = steps.indexOf(current);
  return steps[Math.min(index + 1, steps.length - 1)] ?? steps[0];
}

export function previousStep(steps: StepId[], current: StepId): StepId {
  const index = steps.indexOf(current);
  return steps[Math.max(index - 1, 0)] ?? steps[0];
}

export interface FlowState {
  path?: SetupPath;
  /** Null while the connectivity check has not answered. */
  online: boolean | null;
  /** The model picked on the Local model step. An installed one needs no download and no network. */
  choice: { reference: string; fitsOnDisk: boolean; installed?: string } | null;
  modelOnDisk: boolean;
  /** Downloading, with its file known, so the app can open on it and wait. */
  modelUnderWay?: boolean;
  engineReady: boolean;
  engineUnderWay?: boolean;
  /** The provider's `@instance/model`, set only once that provider answered with its models. */
  providerModel?: string | null;
}

/** The model the provider step shows: the user's pick stays while the list reloads, else the first one listed. */
export function startModel(options: string[], current: string | null, picked: boolean): string | null {
  if (current && (picked || options.includes(current))) return current;
  return options[0] ?? null;
}

export function canContinue(step: StepId, state: FlowState): boolean {
  switch (step) {
    case "welcome":
    case "appearance":
    case "source":
    case "preferences":
    case "browser":
      return true;
    case "local":
      if (!state.choice) return false;
      return Boolean(state.choice.installed) || (state.choice.fitsOnDisk && state.online === true);
    case "account":
    case "provider":
      return Boolean(state.providerModel);
    case "ready":
      // A provider's model answers at once; the engine it still sets up only serves the Library.
      if (withoutOwnModel(state.path)) return Boolean(state.providerModel);
      // The app can be entered while both are still arriving; it waits for them itself.
      return (state.modelOnDisk || state.modelUnderWay === true) && (state.engineReady || state.engineUnderWay === true);
  }
}
