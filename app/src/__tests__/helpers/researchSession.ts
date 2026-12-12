import { vi } from "vitest";
import { memoryResearch } from "../../../scripts/research-bench/session.mjs";
import type { ResearchPlan } from "../../research/run";

export type MemoryResearch = ReturnType<typeof memoryResearch>;

/** Puts the in-memory stand-in for the Rust research session on window.draggy.research, beside whatever
 * the test already put on window.draggy. A test without a window gets one; vi.unstubAllGlobals takes it away. */
export function installResearch(): MemoryResearch {
  const research = memoryResearch();
  const host = globalThis as { window?: { draggy?: Record<string, unknown> } };
  if (host.window?.draggy) host.window.draggy.research = research;
  else if (host.window) host.window.draggy = { research };
  else vi.stubGlobal("window", { draggy: { research } });
  return research;
}

/** A run already gathering, as a turn the app was closed during would have left it. */
export async function gatheringRun(research: MemoryResearch, plan: Partial<ResearchPlan> & { question: string }, id = "rx") {
  await research.session.start({ id, plan: { subQuestions: [plan.question], depth: "quick", sources: ["web"], ...plan }, chatId: "c1" });
  await research.session.approve(id);
  await research.session.detach(id);
  return id;
}
