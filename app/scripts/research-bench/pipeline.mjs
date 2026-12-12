// Research bench, pipeline mode: one question through Draggy's own research tools (start_research,
// search_web, read_url, add_note, finish_research) with the web served from the corpus.
// The tool modules are passed in, so the bench loads them through Vite and the tests import them directly.
// The run is kept by the in-memory stand-in for the Rust research session (session.mjs), so its note checks
// are simpler than the app's: quotes must appear on the page as written.
import { replayApi } from "./replay.mjs";

export const PIPELINE_SYSTEM = [
  "You are a research assistant. Start with start_research, giving the sub-questions that together answer the question.",
  "Then search with search_web, read the best pages with read_url, and after each useful page call add_note with a sentence copied exactly from it.",
  "Prefer the newest source when pages disagree. Call finish_research when every sub-question has notes,",
  "then write a short answer in which every fact cites its note id like [n1].",
].join(" ");

/** Runs one question and returns the answer, the run and counts of what the tools turned back. */
export async function runPipelineQuestion({ chat, model, maxSteps, depth, corpus, question, tools }) {
  const { registerBuiltinTools, registerResearchTools, resetRegistry, toolDefinitions, runTool, liveRun, gatherNudge, completeRun } = tools;
  const environment = {
    webMode: "on",
    browserAvailable: false,
    researchModelStart: true,
    ...(depth ? { researchMaxDepth: depth } : {}),
    codeExecution: false,
    libraryReady: false,
    allowedGroups: ["web"],
  };
  let ids = 0;
  const ctx = {
    t: (key) => key,
    pushStep: () => {},
    patchStep: () => {},
    syncSteps: () => {},
    newId: () => `id${++ids}`,
    signal: new AbortController().signal,
    memo: new Map(),
    environment,
    approveResearch: async (plan) => plan,
  };
  const log = [];
  const toolLog = [];
  const hadWindow = "window" in globalThis;
  const previousWindow = globalThis.window;
  globalThis.window = { draggy: replayApi(corpus, log) };
  resetRegistry();
  registerBuiltinTools();
  registerResearchTools();
  const definitions = toolDefinitions(environment);
  const messages = [
    { role: "system", content: PIPELINE_SYSTEM },
    { role: "user", content: question },
  ];
  const started = Date.now();
  let answer = "";
  let nudges = 0;
  try {
    for (let step = 0; step < maxSteps; step++) {
      const reply = (await chat({ model, messages, tools: definitions })).choices[0].message;
      messages.push(reply);
      if (!reply.tool_calls?.length) {
        // The app sends a model that answers mid-run back to gather; the bench does the same.
        const nudge = await gatherNudge(ctx);
        if (nudge) {
          nudges += 1;
          messages.push({ role: "user", content: nudge });
          continue;
        }
        answer = reply.content ?? "";
        // The app checks the reply's citations and saves the run once the turn ends; so does the bench.
        await completeRun(ctx, answer);
        break;
      }
      for (const call of reply.tool_calls) {
        let args = {};
        try {
          args = JSON.parse(call.function.arguments || "{}");
        } catch {
          // an unreadable call gets an empty argument set
        }
        const result = await runTool(call.function.name, args, ctx, environment);
        toolLog.push({ tool: call.function.name, args, result });
        messages.push({ role: "tool", tool_call_id: call.id, content: result });
      }
    }
  } finally {
    if (hadWindow) globalThis.window = previousWindow;
    else delete globalThis.window;
  }
  const handle = liveRun(ctx);
  const run = handle ? { ...handle.view, status: handle.status } : null;
  const queries = toolLog.filter((entry) => entry.tool === "search_web").map((entry) => String(entry.args.query ?? "").trim().toLowerCase());
  return {
    answer,
    run,
    log,
    toolLog,
    notesRejected: toolLog.filter((entry) => entry.tool === "add_note" && entry.result.includes("Not saved.")).length,
    repeatedQueries: queries.length - new Set(queries).size,
    nudges,
    wallMs: Date.now() - started,
  };
}
