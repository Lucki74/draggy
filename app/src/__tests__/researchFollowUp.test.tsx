// @vitest-environment jsdom
import { afterEach, describe, expect, it, vi } from "vitest";
import { cleanup } from "@testing-library/react";
import { followUpInstruction, holdsFinishedRun } from "../research/command";
import { cancelRun, completeRun, detachRun, liveRun, prepareWire, priorRun, resumeRunSession } from "../research/session";
import { RESEARCH_TOOLS } from "../tools/research";
import type { ToolContext } from "../tools/registry";
import type { SearchStep } from "../types";
import { gatheringRun, installResearch } from "./helpers/researchSession";

const page = (id: string) => `TOOL RESULT (read_url):\nSource id: ${id}. Record what it says.\nTitle: T\nContent:\n${"word ".repeat(500)}`;

/** A turn's tool context holding run r1, with the steps it shows. */
async function holding() {
  const research = installResearch();
  await gatheringRun(research, { question: "Q", subQuestions: ["A", "B"] }, "r1");
  const steps = new Map<string, SearchStep>();
  let next = 0;
  const ctx = {
    memo: new Map<string, unknown>(),
    chatId: "c1",
    newId: () => `id${(next += 1)}`,
    t: (key: string) => key,
    pushStep: (step: SearchStep) => steps.set(step.id, step),
    patchStep: (id: string, patch: Partial<SearchStep>) => steps.set(id, { ...steps.get(id)!, ...patch }),
    syncSteps: () => {},
  } as unknown as ToolContext;
  await resumeRunSession(ctx, "r1");
  const block = () => [...steps.values()].find((step) => step.type === "research_run")!;
  return { research, ctx, block };
}

afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
});

describe("prepareWire", () => {
  it("sends only tool results to the session and takes its receipts in place", async () => {
    const { research, ctx } = await holding();
    const sent: { role: string; content: string }[][] = [];
    research.session.prepareWire = vi.fn(async (_runId: string, wire: { role: string; content: string }[]) => {
      sent.push(wire.map((entry) => ({ ...entry })));
      return { success: true, wire: wire.map((entry, index) => (index === 0 ? { ...entry, content: "receipt" } : entry)) };
    });
    const wire = [
      { role: "system", content: "rules" },
      { role: "tool", content: page("s1"), tool_call_id: "call1" },
      { role: "user", content: "hello" },
      { role: "user", content: page("s2") },
    ];
    await prepareWire(ctx, wire);
    expect(sent).toEqual([[{ role: "tool", content: page("s1") }, { role: "user", content: page("s2") }]]);
    expect(wire[1]).toEqual({ role: "tool", content: "receipt", tool_call_id: "call1" });
    expect(wire[3].content).toBe(page("s2"));
  });

  it("leaves the wire alone outside a run", async () => {
    const wire = [{ role: "tool", content: page("s1") }];
    await prepareWire({ memo: new Map() } as unknown as ToolContext, wire);
    expect(wire[0].content).toBe(page("s1"));
  });
});

describe("follow-ups", () => {
  it("spots a finished run in the chat", () => {
    const done = { type: "research_run", researchRun: { endedAt: 5 } };
    expect(holdsFinishedRun([{ steps: [done] }])).toBe(true);
    expect(holdsFinishedRun([{ steps: [{ type: "research_run", researchRun: {} }] }, {}])).toBe(false);
    expect(followUpInstruction()).toMatch(/search_notes/);
  });

  it("searches the saved run once the turn is gone", async () => {
    const saved = {
      id: "r1",
      notes: [{ id: "n1", sourceId: "s1", claim: "Alpha is fast", quote: "Alpha is fast today", subQuestion: 1, confidence: "confirmed" }],
    };
    vi.stubGlobal("window", {
      draggy: {
        research: {
          list: vi.fn(async () => ({ success: true, runs: [{ id: "r1", chatId: "c1", status: "done", endedAt: 9 }] })),
          get: vi.fn(async () => ({ success: true, run: saved })),
          search: vi.fn(async () => ({ success: true, hits: [{ runId: "r1", kind: "source", ref: "s1", snippet: "fast page" }] })),
        },
      },
    });
    const ctx = { memo: new Map(), chatId: "c1" } as unknown as ToolContext;
    expect((await priorRun(ctx))?.id).toBe("r1");
    const found = await RESEARCH_TOOLS.find((spec) => spec.name === "search_notes")!.run({ query: "alpha" }, ctx);
    expect(found).toContain("n1 (s1): Alpha is fast");
    expect(found).toContain("page s1: fast page");
  });
});

describe("the end of a turn", () => {
  it("completes a run the model never finished with the reply as its report", async () => {
    const { research, ctx, block } = await holding();
    await completeRun(ctx, "The answer.");
    expect(research.runs.get("r1")?.status).toBe("done");
    expect(block().isComplete).toBe(true);
    expect(block().researchRun?.endedAt).toBeDefined();
  });

  it("cancels on a stop, once", async () => {
    const { research, ctx } = await holding();
    await cancelRun(ctx);
    expect(research.runs.get("r1")?.status).toBe("cancelled");
    const cancels = research.updates.filter((update) => update.status === "cancelled").length;
    await cancelRun(ctx);
    expect(research.updates.filter((update) => update.status === "cancelled")).toHaveLength(cancels);
  });

  it("lets a failed turn's run go so it can be resumed", async () => {
    const { research, ctx, block } = await holding();
    await detachRun(ctx);
    expect(research.runs.get("r1")?.status).toBe("gathering");
    expect(liveRun(ctx)).toBeNull();
    expect(block().isComplete).toBe(true);
    expect((await research.resumable()).runs.map((run) => run.id)).toEqual(["r1"]);
  });

  it("stops following the run's pushes once it ends", async () => {
    const { research, ctx, block } = await holding();
    await detachRun(ctx);
    await research.session.stop("r1");
    expect(block().researchRun?.gathering).toBe(true);
  });
});
