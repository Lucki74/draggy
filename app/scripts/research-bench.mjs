#!/usr/bin/env node
/**
 * Research bench: runs the 40 multi-hop questions against a model whose search_web and read_url come
 * from the fixed corpus in shared/fixtures/research-bench/corpus. Run it by hand only.
 * Replay mode gives the model the two web tools alone. Pipeline mode runs Draggy's own research tools
 * (start_research, add_note, finish_research), loaded from src through Vite, against an in-memory stand-in
 * for the Rust research session (research-bench/session.mjs) whose quote check is stricter than the app's.
 *
 *   node scripts/research-bench.mjs --endpoint http://127.0.0.1:8080/v1 --model name [--api-key KEY]
 *        [--mode replay|pipeline] [--depth quick|standard|deep] [--grader-model name] [--ids m01,m02]
 *        [--limit 5] [--max-steps 12 (30 in pipeline)] [--out scratch/research-bench/<name>[-pipeline]]
 *
 * The endpoint is any OpenAI-compatible chat API with tool calling, local llama-server or cloud.
 * Replies stay under scratch/ and are never committed; summary.md holds only numbers.
 * Offline metrics: accuracy (model grader), citation precision (quote found in the cited page),
 * citation recall (sentences with a marker), sources per report, tool calls, wall time.
 */
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { loadCorpus, replayApi } from "./research-bench/replay.mjs";
import {
  citationPrecision,
  citationRecall,
  fillTemplate,
  mean,
  parseAnswer,
  parseVerdict,
  pipelineCitationPrecision,
} from "./research-bench/metrics.mjs";
import { runPipelineQuestion } from "./research-bench/pipeline.mjs";

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
const fixtures = path.resolve(root, "../shared/fixtures/research-bench");

const SYSTEM = [
  "You are a research assistant. Answer the question using only the tools search_web and read_url.",
  "Search, read the pages you need, and prefer the newest source when pages disagree.",
  "When you have the answer, reply with a short answer in which every fact carries a marker like [1].",
  'Then add a line "Sources:" and one line per marker: [1] URL "an exact quote copied from that page".',
].join(" ");

const TOOLS = [
  {
    type: "function",
    function: {
      name: "search_web",
      description: "Search and return a list of results with titles, URLs and snippets.",
      parameters: { type: "object", properties: { query: { type: "string" } }, required: ["query"] },
    },
  },
  {
    type: "function",
    function: {
      name: "read_url",
      description: "Read a web page as Markdown.",
      parameters: { type: "object", properties: { url: { type: "string" }, page: { type: "integer" } }, required: ["url"] },
    },
  },
];

function parseArgs(argv) {
  const options = { mode: "replay", limit: Infinity, ids: null, apiKey: process.env.DRAGGY_BENCH_API_KEY ?? "" };
  for (let i = 0; i < argv.length; i++) {
    const next = () => argv[++i];
    switch (argv[i]) {
      case "--endpoint": options.endpoint = next().replace(/\/$/, ""); break;
      case "--model": options.model = next(); break;
      case "--grader-model": options.graderModel = next(); break;
      case "--api-key": options.apiKey = next(); break;
      case "--ids": options.ids = next().split(","); break;
      case "--limit": options.limit = Number(next()); break;
      case "--max-steps": options.maxSteps = Number(next()); break;
      case "--mode": options.mode = next(); break;
      case "--depth": options.depth = next(); break;
      case "--out": options.out = path.resolve(next()); break;
      default: throw new Error(`unknown argument ${argv[i]}`);
    }
  }
  if (!options.endpoint || !options.model) throw new Error("--endpoint and --model are required");
  if (!["replay", "pipeline"].includes(options.mode)) throw new Error("--mode is replay or pipeline");
  if (options.depth && (options.mode !== "pipeline" || !["quick", "standard", "deep"].includes(options.depth))) {
    throw new Error("--depth is quick, standard or deep, in pipeline mode only");
  }
  const pipeline = options.mode === "pipeline";
  options.graderModel ??= options.model;
  options.maxSteps ??= pipeline ? 30 : 12;
  options.out ??= path.join(root, "scratch", "research-bench", options.model.replace(/[^\w.-]+/g, "_") + (pipeline ? "-pipeline" : ""));
  return options;
}

async function chat(o, body) {
  const headers = { "Content-Type": "application/json", ...(o.apiKey ? { Authorization: `Bearer ${o.apiKey}` } : {}) };
  const response = await fetch(`${o.endpoint}/chat/completions`, { method: "POST", headers, body: JSON.stringify({ temperature: 0, ...body }) });
  if (!response.ok) throw new Error(`HTTP ${response.status} ${(await response.text()).slice(0, 300)}`);
  return response.json();
}

const hits = (results) =>
  results.map((r, i) => `[Result #${i + 1}] ${r.title}\nURL: ${r.url}\nSnippet: ${r.snippet}`).join("\n\n") || "No results.";

async function callTool(api, name, args) {
  if (name === "search_web") return hits((await api.searchWebDetailed(String(args.query ?? ""))).results);
  if (name === "read_url") {
    const page = await api.readUrl(String(args.url ?? ""), Number(args.page) || 1);
    if (page.blocked) return page.reason;
    return `Title: ${page.title}\nPublished: ${page.published}\nContent:\n${page.text}${page.pageNote ? `\n${page.pageNote}` : ""}`;
  }
  return `Unknown tool ${name}.`;
}

async function runQuestion(o, corpus, q) {
  const log = [];
  const api = replayApi(corpus, log);
  const messages = [{ role: "system", content: SYSTEM }, { role: "user", content: q.question }];
  const started = Date.now();
  let answer = "";
  for (let step = 0; step < o.maxSteps; step++) {
    const reply = (await chat(o, { model: o.model, messages, tools: TOOLS })).choices[0].message;
    messages.push(reply);
    if (!reply.tool_calls?.length) { answer = reply.content ?? ""; break; }
    for (const call of reply.tool_calls) {
      let args = {};
      try { args = JSON.parse(call.function.arguments || "{}"); } catch { /* an unreadable call gets an empty argument set */ }
      messages.push({ role: "tool", tool_call_id: call.id, content: await callTool(api, call.function.name, args) });
    }
  }
  return { answer, log, wallMs: Date.now() - started };
}

async function grade(o, template, q, body) {
  const prompt = fillTemplate(template, { question: q.question, gold: [q.gold, ...(q.acceptable ?? [])].join(" | "), answer: body });
  const reply = await chat(o, { model: o.graderModel, messages: [{ role: "user", content: prompt }] });
  return parseVerdict(reply.choices[0].message.content ?? "");
}

const pct = (n, d) => (d === 0 ? "n/a" : `${Math.round((100 * n) / d)}% (${n}/${d})`);

/** Loads the Draggy modules the pipeline drives, through Vite so the TypeScript sources run as they are. */
async function loadPipelineTools() {
  const { createServer } = await import("vite");
  const server = await createServer({ root, configFile: false, logLevel: "error", appType: "custom", server: { middlewareMode: true } });
  const load = (file) => server.ssrLoadModule(file);
  const [builtin, research, registry, session, logger] = await Promise.all(
    ["/src/tools/builtin.ts", "/src/tools/research.ts", "/src/tools/registry.ts", "/src/research/session.ts", "/src/logger.ts"].map(load),
  );
  const tools = {
    registerBuiltinTools: builtin.registerBuiltinTools,
    registerResearchTools: research.registerResearchTools,
    resetRegistry: registry.resetRegistry,
    toolDefinitions: registry.toolDefinitions,
    runTool: registry.runTool,
    liveRun: session.liveRun,
    gatherNudge: session.gatherNudge,
    completeRun: session.completeRun,
  };
  return { server, tools, flushLogs: logger.flushLogs };
}

async function benchQuestion(options, corpus, question, tools) {
  if (options.mode !== "pipeline") {
    const run = await runQuestion(options, corpus, question);
    const { body, citations } = parseAnswer(run.answer);
    return { run, body, precision: citationPrecision(citations, corpus), sources: new Set(citations.map((citation) => citation.url)).size };
  }
  const run = await runPipelineQuestion({
    chat: (body) => chat(options, body),
    model: options.model,
    maxSteps: options.maxSteps,
    depth: options.depth,
    corpus,
    question: question.question,
    tools,
  });
  const { supported, total, sources } = pipelineCitationPrecision(run.answer, run.run, corpus);
  return {
    run,
    body: parseAnswer(run.answer).body,
    precision: { supported, total },
    sources,
    pipeline: {
      started: run.run !== null,
      finished: run.run?.endedAt !== undefined,
      notesKept: run.run?.notes.length ?? 0,
      notesRejected: run.notesRejected,
      repeatedQueries: run.repeatedQueries,
      nudges: run.nudges,
    },
  };
}

function summarize(records, meta) {
  const ok = records.filter((r) => !r.error);
  const sum = (f) => ok.reduce((a, r) => a + f(r), 0);
  const perQuestion = (count) => mean(ok.map(count))?.toFixed(2) ?? "n/a";
  const pipelineRows =
    meta.mode === "pipeline"
      ? [
          `| runs started | ${pct(ok.filter((record) => record.pipeline.started).length, ok.length)} |`,
          `| runs finished | ${pct(ok.filter((record) => record.pipeline.finished).length, ok.length)} |`,
          `| notes kept per question | ${perQuestion((record) => record.pipeline.notesKept)} |`,
          `| notes rejected per question | ${perQuestion((record) => record.pipeline.notesRejected)} |`,
          `| repeated queries per question | ${perQuestion((record) => record.pipeline.repeatedQueries)} |`,
        ]
      : [];
  return [
    `# Research bench (${meta.mode}): ${meta.model}`, "", `${ok.length} of ${records.length} questions finished; ${meta.at}.`, "",
    "| metric | value |", "|---|---|",
    `| accuracy (correct) | ${pct(ok.filter((r) => r.verdict === "correct").length, ok.length)} |`,
    `| accuracy (correct or partial) | ${pct(ok.filter((r) => r.verdict !== "incorrect").length, ok.length)} |`,
    `| citation precision | ${pct(sum((r) => r.precision.supported), sum((r) => r.precision.total))} |`,
    `| citation recall | ${pct(sum((r) => r.recall.cited), sum((r) => r.recall.total))} |`,
    `| sources per report | ${mean(ok.map((r) => r.sources))?.toFixed(2) ?? "n/a"} |`,
    `| gold pages read | ${pct(sum((r) => r.goldRead), sum((r) => r.goldTotal))} |`,
    `| tool calls per question | ${mean(ok.map((r) => r.toolCalls))?.toFixed(1) ?? "n/a"} |`,
    `| wall time per question (s) | ${mean(ok.map((r) => r.wallMs / 1000))?.toFixed(1) ?? "n/a"} |`,
    `| request errors | ${records.length - ok.length} |`,
    ...pipelineRows,
    "",
  ].join("\n");
}

async function main() {
  const o = parseArgs(process.argv.slice(2));
  const corpus = loadCorpus();
  const graders = JSON.parse(fs.readFileSync(path.join(fixtures, "graders.json"), "utf8"));
  const all = JSON.parse(fs.readFileSync(path.join(fixtures, "questions.json"), "utf8")).filter((q) => q.kind === "multihop");
  const questions = all.filter((q) => !o.ids || o.ids.includes(q.id)).slice(0, o.limit);
  fs.mkdirSync(o.out, { recursive: true });
  const loaded = o.mode === "pipeline" ? await loadPipelineTools() : null;
  const records = [];
  try {
    for (const question of questions) {
      try {
        const { run, body, precision, sources, pipeline } = await benchQuestion(o, corpus, question, loaded?.tools);
        const read = new Set(run.log.filter((entry) => entry.tool === "read_url").map((entry) => entry.url));
        records.push({
          id: question.id,
          verdict: await grade(o, graders.accuracy, question, body),
          precision,
          recall: citationRecall(body),
          sources,
          goldRead: question.goldPages.filter((url) => read.has(url)).length,
          goldTotal: question.goldPages.length,
          toolCalls: run.toolLog?.length ?? run.log.length,
          wallMs: run.wallMs,
          ...(pipeline ? { pipeline } : {}),
          answer: run.answer,
        });
      } catch (error) {
        records.push({ id: question.id, error: String(error.message ?? error) });
      }
      console.log(question.id, records.at(-1).verdict ?? records.at(-1).error);
    }
  } finally {
    loaded?.flushLogs();
    await loaded?.server.close();
  }
  const meta = { model: o.model, mode: o.mode, at: new Date().toISOString() };
  fs.writeFileSync(path.join(o.out, "results.json"), JSON.stringify({ ...meta, records }, null, 2));
  fs.writeFileSync(path.join(o.out, "summary.md"), summarize(records, meta));
  console.log(`\nWrote ${path.join(o.out, "summary.md")}`);
}

main().catch((error) => {
  console.error(error.message ?? error);
  process.exit(1);
});
