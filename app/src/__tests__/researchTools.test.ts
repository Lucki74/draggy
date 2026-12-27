import fs from "node:fs";
import path from "node:path";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { RESEARCH_TOOLS } from "../tools/research";
import { liveRun, recordRead, spendCall, startRunSession } from "../research/session";
import { toolDefinitions, registerTools, resetRegistry } from "../tools/registry";
import type { ToolContext } from "../tools/registry";
import { installResearch, type MemoryResearch } from "./helpers/researchSession";

const tool = (name: string) => RESEARCH_TOOLS.find((spec) => spec.name === name)!;

function context(overrides: Partial<ToolContext> = {}): ToolContext {
  let next = 0;
  return {
    t: (key: string) => key,
    newId: () => `id${(next += 1)}`,
    pushStep: vi.fn(),
    patchStep: vi.fn(),
    syncSteps: vi.fn(),
    memo: new Map(),
    chatId: "c1",
    signal: new AbortController().signal,
    ...overrides,
  } as unknown as ToolContext;
}

const PLAN = { question: "How fast is X?", sub_questions: "Speed\nCost", depth: "quick", sources: "web" };
const PAGE = "X runs at nine hundred frames per second on a laptop. It costs nothing to use. Some say it is slow.";

let research: MemoryResearch;
beforeEach(() => {
  research = installResearch();
});
afterEach(() => vi.unstubAllGlobals());

const runOf = (ctx: ToolContext) => research.runs.get(liveRun(ctx)!.runId)!;

describe("start_research", () => {
  it("starts a run in the session once the user approves", async () => {
    const ctx = context({ askUser: vi.fn(async () => ({ choices: ["approve"], text: "" })) });
    const result = await tool("start_research").run(PLAN, ctx);
    expect(result).toMatch(/plan is approved/);
    expect(result).toContain("RESEARCH: How fast is X?");
    expect(runOf(ctx).status).toBe("gathering");
    expect(runOf(ctx).plan.subQuestions).toEqual(["Speed", "Cost"]);
    expect(ctx.pushStep).toHaveBeenCalledWith(expect.objectContaining({ type: "research_run" }));
  });

  it("sends the plan the user edited on the card", async () => {
    const edited = { subQuestions: ["Speed only"], depth: "deep", sources: ["web", "papers"] };
    const ctx = context({ askUser: vi.fn(async () => ({ choices: ["approve"], text: JSON.stringify(edited) })) });
    await tool("start_research").run(PLAN, ctx);
    expect(runOf(ctx).plan).toMatchObject({ question: "How fast is X?", subQuestions: ["Speed only"], depth: "deep" });
    expect(ctx.pushStep).toHaveBeenCalledWith(expect.objectContaining({ type: "research_plan" }));
  });

  it("writes no run when the user does not approve, so another plan may follow", async () => {
    const ctx = context({ askUser: vi.fn(async () => ({ choices: ["Cancel"], text: "" })) });
    expect(await tool("start_research").run(PLAN, ctx)).toMatch(/did not approve/);
    expect(research.runs.size).toBe(0);
    expect(liveRun(ctx)).toBeNull();
  });

  it("says what the Rust runtime says when the card's Cancel turns the plan down", async () => {
    // The card's Cancel answers null; the Rust research group reads the same sentence from this file.
    const refused = JSON.parse(fs.readFileSync(path.resolve(import.meta.dirname, "../../../shared/fixtures/research/planRefused.json"), "utf8"));
    const ctx = context({ askUser: vi.fn(async () => null) });
    expect(await tool("start_research").run(PLAN, ctx)).toBe(refused.cases[0].expected);
    expect(research.runs.size).toBe(0);
    expect(liveRun(ctx)).toBeNull();
  });

  it("tells the card the deepest research the settings allow", async () => {
    const ctx = context({
      askUser: vi.fn(async () => ({ choices: ["approve"], text: "" })),
      environment: { webMode: "on", researchMaxDepth: "standard" } as ToolContext["environment"],
    });
    await tool("start_research").run(PLAN, ctx);
    expect(ctx.pushStep).toHaveBeenCalledWith(expect.objectContaining({ type: "research_plan", researchMaxDepth: "standard" }));
  });

  it("writes no run when the user cancels the plan", async () => {
    const ctx = context({ approveResearch: vi.fn(async () => null) });
    expect(await tool("start_research").run(PLAN, ctx)).toMatch(/cancelled the research/);
    expect(research.runs.size).toBe(0);
  });

  it("uses the plan from the approval card and holds it to the depth allowed", async () => {
    const ctx = context({
      approveResearch: vi.fn(async (plan) => ({ ...plan, subQuestions: ["Only this"], depth: "deep" as const })),
      environment: { webMode: "on", researchMaxDepth: "standard" } as ToolContext["environment"],
    });
    await tool("start_research").run(PLAN, ctx);
    expect(runOf(ctx).plan).toMatchObject({ subQuestions: ["Only this"], depth: "standard" });
  });

  it("shows no plan card when the store cannot take a run", async () => {
    research.session.ready = async () => ({ success: false, error: "The research library is not open." });
    const approveResearch = vi.fn(async (plan) => plan);
    const ctx = context({ approveResearch });
    expect(await startRunSession(ctx, { question: "Q?", subQuestions: ["Q?"], depth: "quick", sources: ["web"] })).toBe("unavailable");
    expect(approveResearch).not.toHaveBeenCalled();
    expect(research.runs.size).toBe(0);
  });

  it("says so when the session is not there", async () => {
    vi.stubGlobal("window", { draggy: {} });
    const ctx = context({ approveResearch: async (plan) => plan });
    expect(await tool("start_research").run(PLAN, ctx)).toMatch(/could not be started/);
  });
});

describe("notes, contradictions and finish", () => {
  async function started() {
    const ctx = context({ approveResearch: async (plan) => plan });
    await tool("start_research").run(PLAN, ctx);
    return ctx;
  }

  it("hands back the session's answer for a note it turns down", async () => {
    const ctx = await started();
    expect(await tool("add_note").run({ claim: "c", quote: "q", source_id: "s1" }, ctx)).toMatch(/not one you have read/);
  });

  it("forwards supersedes, so a better page can replace a note", async () => {
    const ctx = await started();
    const source = await recordRead(ctx, { url: "https://example.com/x", title: "X", text: PAGE, ok: true });
    expect(source?.id).toBe("s1");
    expect(await tool("add_note").run({ sub_question: 1, claim: "X is slow", quote: "Some say it is slow", source_id: "s1" }, ctx)).toContain("Saved as n1");
    const replaced = await tool("add_note").run(
      { sub_question: 1, claim: "X is fast", quote: "X runs at nine hundred frames per second", source_id: "s1", supersedes: "n1" },
      ctx,
    );
    expect(replaced).toContain("Saved as n2");
    expect(runOf(ctx).notes[1].supersedes).toBe("n1");
    expect(await tool("add_note").run({ claim: "X is free", quote: "X is totally free forever", source_id: "s1" }, ctx)).toMatch(/Not saved.*does not appear/);
  });

  it("records a contradiction between two notes and shows it on the run", async () => {
    const ctx = await started();
    await recordRead(ctx, { url: "https://example.com/x", text: PAGE, ok: true });
    await tool("add_note").run({ sub_question: 1, claim: "Fast", quote: "X runs at nine hundred frames per second", source_id: "s1" }, ctx);
    await tool("add_note").run({ sub_question: 1, claim: "Slow", quote: "Some say it is slow", source_id: "s1" }, ctx);
    const recorded = await tool("record_contradiction").run({ first_note: "n1", second_note: "n2", summary: "Speed" }, ctx);
    expect(recorded).toContain("Recorded as c1");
    expect(liveRun(ctx)?.view.contradictions).toEqual([{ id: "c1", noteIds: ["n1", "n2"], summary: "Speed" }]);
    expect(await tool("record_contradiction").run({ first_note: "n1", second_note: "n9", summary: "x" }, ctx)).toMatch(/Not recorded/);
  });

  it("is offered to the model while the web is on", () => {
    resetRegistry();
    registerTools(RESEARCH_TOOLS);
    const names = toolDefinitions({ webMode: "on", researchModelStart: true } as never).map(
      (entry) => (entry as { function: { name: string } }).function.name,
    );
    expect(names).toContain("record_contradiction");
    resetRegistry();
  });

  it("finds notes of the live run by keyword", async () => {
    const ctx = await started();
    await recordRead(ctx, { url: "https://example.com/x", text: PAGE, ok: true });
    await tool("add_note").run({ claim: "Latency is low", quote: "X runs at nine hundred frames per second", source_id: "s1" }, ctx);
    expect(await tool("search_notes").run({ query: "latency" }, ctx)).toContain("n1 (s1): Latency is low");
    expect(await tool("search_notes").run({ query: "price" }, ctx)).toMatch(/No notes match/);
  });

  it("returns the session's finish answer as it is", async () => {
    const ctx = await started();
    await research.session.recordSearch(liveRun(ctx)!.runId, "speed", "web", ["https://example.com/a"]);
    expect(await tool("finish_research").run({}, ctx)).toBe(
      "TOOL RESULT (finish_research): Not finished. No notes are kept, so the report would have no sources.",
    );
    expect(await tool("finish_research").run({}, ctx)).toMatch(/^TOOL RESULT \(finish_research\): Write the report now/);
    expect(runOf(ctx).status).toBe("writing");
  });

  it("reports stop once the call budget is spent", async () => {
    const ctx = await started();
    let stopped = false;
    for (let i = 0; i < 20 && !stopped; i += 1) stopped = await spendCall(ctx);
    expect(stopped).toBe(true);
    expect(liveRun(ctx)?.view.gathering).toBe(false);
  });

  it("asks a finished run of the chat when no run is live", async () => {
    const ctx = await started();
    await recordRead(ctx, { url: "https://example.com/x", text: PAGE, ok: true });
    await tool("add_note").run({ claim: "Latency is low", quote: "X runs at nine hundred frames per second", source_id: "s1" }, ctx);
    await research.session.finish(liveRun(ctx)!.runId);
    await research.session.complete(liveRun(ctx)!.runId, "Low [n1].");
    expect(await tool("search_notes").run({ query: "latency" }, context())).toContain("n1 (s1): Latency is low");
  });
});
