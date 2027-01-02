import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { registerBuiltinTools } from "../tools/builtin";
import { resetRegistry, runTool } from "../tools/registry";
import type { ToolContext, ToolEnvironment } from "../tools/registry";
import { WebMarks } from "../research/webMarks";
import { liveRun, resumeRunSession } from "../research/session";
import { gatheringRun, installResearch, type MemoryResearch } from "./helpers/researchSession";

const WEB: ToolEnvironment = {
  webMode: "on",
  codeExecution: false,
  libraryReady: false,
  hasFolder: false,
  hasSkills: false,
  projectRoot: "",
};

function context(): ToolContext {
  let next = 0;
  return {
    t: (key: string) => key,
    settings: {} as never,
    pushStep: () => {},
    patchStep: () => {},
    syncSteps: () => {},
    newId: () => `id${(next += 1)}`,
    signal: new AbortController().signal,
    memo: new Map<string, unknown>(),
  } as unknown as ToolContext;
}

let research: MemoryResearch;

/** A tool context holding a gathering run, as start_research leaves one. */
async function researching(depth: "quick" | "standard" = "standard", runId = "r1") {
  const ctx = context();
  if (!research.runs.has(runId)) await gatheringRun(research, { question: "Q?", subQuestions: ["One"], depth }, runId);
  await resumeRunSession(ctx, runId);
  return ctx;
}

const hit = { title: "A", url: "https://a.example/page", snippet: "a" };

beforeEach(() => {
  resetRegistry();
  registerBuiltinTools();
  vi.stubGlobal("window", {
    draggy: {
      searchWebDetailed: vi.fn(async () => ({ results: [hit], status: "ok", tried: ["duckduckgo"], provider: "duckduckgo" })),
      readUrl: vi.fn(async (): Promise<Record<string, unknown>> => ({ title: "Page A", text: "The answer is forty two." })),
    },
  });
  research = installResearch();
});

afterEach(() => vi.unstubAllGlobals());

describe("read_url in an ordinary turn", () => {
  it("asks for marks and names the page on its step where the reader draws them", async () => {
    const patchStep = vi.fn();
    const ctx = { ...context(), patchStep, webMarks: new WebMarks(2) } as ToolContext;
    const read = await runTool("read_url", { url: hit.url }, ctx, WEB);
    expect(read).toContain("TOOL RESULT (read_url):\nSource id: s3. In your answer, put [s3] after each fact from this page, also in lists and tables.\n");
    expect(patchStep).toHaveBeenCalledWith(expect.anything(), { cited: { id: "s3", title: "Page A", url: hit.url, passages: [] } });
    expect(ctx.webMarks!.settle("The answer is forty two [s3].", false).text).toBe("The answer is forty two. [s3.1]");
  });

  it("asks for nothing where they aren't drawn", async () => {
    expect(await runTool("read_url", { url: hit.url }, context(), WEB)).not.toContain("Source id");
  });

  it("leaves a research run to its own notes", async () => {
    const ctx = Object.assign(await researching(), { webMarks: new WebMarks(0) });
    const read = await runTool("read_url", { url: hit.url }, ctx, WEB);
    expect(read).toContain("call add_note");
    expect(read).not.toContain("end every sentence");
  });
});

describe("web tools during a research run", () => {
  it("log searches, give read pages a source id and hand their text to the session", async () => {
    const ctx = await researching();
    const searched = await runTool("search_web", { query: "speed of X" }, ctx, WEB);
    expect(searched).toContain("RESEARCH: Q?");
    const read = await runTool("read_url", { url: hit.url }, ctx, WEB);
    expect(read).toMatch(/Source id: s1/);
    const run = research.runs.get("r1")!;
    expect(run.sources[0]).toMatchObject({ id: "s1", status: "read", text: "The answer is forty two." });
    expect(liveRun(ctx)?.view.sources[0]).toMatchObject({ id: "s1", title: "Page A" });
  });

  it("turn away a search the run already made, also from a later turn", async () => {
    await researching();
    const first = await researching();
    await runTool("search_web", { query: "speed of X" }, first, WEB);
    const later = await researching();
    const again = await runTool("search_web", { query: "speed of X" }, later, WEB);
    expect(again).toMatch(/already ran a search like/);
    expect(window.draggy!.searchWebDetailed).toHaveBeenCalledTimes(1);
  });

  it("stop gathering once the session says the budget is spent", async () => {
    await researching("quick");
    (research.runs.get("r1") as unknown as { calls: number }).calls = 1_000;
    const result = await runTool("read_url", { url: hit.url }, await researching("quick"), WEB);
    expect(result).toMatch(/Gathering has ended/);
    expect(window.draggy!.readUrl).not.toHaveBeenCalled();
  });

  it("pass an open-access rescue to the session and name it to the model", async () => {
    const ctx = await researching();
    vi.mocked(window.draggy!.readUrl).mockResolvedValueOnce({
      title: "Paper",
      text: "The answer is forty two.",
      canonicalUrl: "https://europepmc.org/article/PMC/PMC1",
      oaRescue: { provider: "europepmc", originalUrl: hit.url, rescuedUrl: "https://europepmc.org/article/PMC/PMC1", doi: null },
    });
    const read = await runTool("read_url", { url: hit.url }, ctx, WEB);
    expect(read).toContain("\nOpen-Access Rescue: europepmc (https://europepmc.org/article/PMC/PMC1)\n");
    expect(read).not.toContain("Canonical:");
    expect(liveRun(ctx)?.view.sources[0]).toMatchObject({ oaProvider: "europepmc", rescuedUrl: "https://europepmc.org/article/PMC/PMC1" });
  });

  it("mark a page that failed as a failed source", async () => {
    const ctx = await researching();
    vi.mocked(window.draggy!.readUrl).mockRejectedValueOnce(new Error("boom"));
    await runTool("read_url", { url: hit.url }, ctx, WEB);
    expect(research.runs.get("r1")!.sources[0].status).toBe("failed");
  });

  it("say nothing about research outside a run", async () => {
    const ctx = context();
    const read = await runTool("read_url", { url: hit.url }, ctx, WEB);
    expect(read).not.toMatch(/Source id/);
    expect(liveRun(ctx)).toBeNull();
    expect(research.runs.size).toBe(0);
  });
});
