import type { SearchStep } from "../types";

/** The steps of a reply with each child run's own steps placed right after it, for lookups such as pending approvals. */
export function allSteps(steps: SearchStep[] | undefined): SearchStep[] {
  if (!steps) return [];
  return steps.flatMap((step) => (step.type === "subagent" && step.subagent ? [step, ...allSteps(step.subagent.steps)] : [step]));
}

const waiting = new WeakMap<SearchStep[], boolean>();

/** Whether a reply waits for an approval. Remembered per list of steps, which a change replaces, because the sidebar
 * asks for every reply of every open chat each time it renders. */
export function awaitsApproval(steps: SearchStep[] | undefined): boolean {
  if (!steps) return false;
  let known = waiting.get(steps);
  if (known === undefined) {
    known = allSteps(steps).some((step) => step.type === "approval" && !step.isComplete);
    waiting.set(steps, known);
  }
  return known;
}
