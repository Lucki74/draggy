/** The research tools: a plan the user approves, notes tied to read pages, and a checked finish.
 * Gathering itself goes through search_web and read_url. Every call goes to the Rust research session
 * through research/session.ts, which keeps the run and checks quotes against the saved pages. */
import type { ToolSpec } from "./registry";
import { registerTools } from "./registry";
import { swallowed } from "../logger";
import {
  addNote,
  liveRun,
  priorRun,
  recordContradiction,
  requestFinish,
  runFooter,
  searchNotes,
  spendCall,
  startRunSession,
} from "../research/session";
import { DEPTH_IDS, readPlan, clampDepth } from "../research/run";

const webOn = (env: { webMode: string }) => env.webMode !== "off";

/** The model may start research unless the user turned that off. */
export const mayStartResearch = (env: { webMode: string; researchModelStart?: boolean }) =>
  webOn(env) && env.researchModelStart !== false;

const READ_ONLY = {
  readOnly: true,
  readOnlyHint: true,
  destructive: false,
  destructiveHint: false,
  idempotent: false,
  idempotentHint: false,
  openWorld: false,
  openWorldHint: false,
};

const startResearch: ToolSpec = {
  name: "start_research",
  group: "web",
  description:
    "Start a research run for a question that needs several sources. Draft the sub-questions that together answer it; the user approves the plan before any search runs. Then search, read pages and record what you learn with add_note.",
  parameters: {
    question: { type: "string", description: "The question to research, in the user's words." },
    sub_questions: {
      type: "string",
      description: 'The sub-questions, one per line, each as "Topic | question" where the topic is one or two words, like "Pricing | What does it cost per month?".',
    },
    depth: { type: "string", description: `How deep to go: ${DEPTH_IDS.join(", ")}.` },
    sources: { type: "string", description: "Where to look, comma separated: web, papers, wiki, code. Pass the same word as search_web's source parameter to search each one." },
  },
  required: ["question", "sub_questions"],
  usage:
    '{"question": "...", "sub_questions": "Speed | How fast is it?\\nCost | What does it cost?", "depth": "standard", "sources": "web"} → the approved plan',
  annotations: READ_ONLY,
  available: mayStartResearch,
  run: async (args, ctx) => {
    if (liveRun(ctx)) {
      return `TOOL RESULT (start_research): A research run is already going in this reply. Carry on with it.${runFooter(ctx)}`;
    }
    const firstDraft = readPlan({
      question: args.question,
      subQuestions: args.sub_questions,
      depth: args.depth,
      sources: args.sources,
    });
    if (!firstDraft) return "TOOL RESULT (start_research): There was no question. Send the question to research.";

    const drafted = { ...firstDraft, depth: clampDepth(firstDraft.depth, ctx.environment?.researchMaxDepth) };
    switch (await startRunSession(ctx, drafted)) {
      case "cancelled":
        return "TOOL RESULT (start_research): The user cancelled the research. Do not search; ask what they want instead.";
      case "declined":
        return "TOOL RESULT (start_research): The user did not approve the plan. Do not search; ask what they want changed.";
      case "unavailable":
        return "TOOL RESULT (start_research): Research could not be started in this build. Answer with search_web and read_url instead.";
      case "approved":
        return `TOOL RESULT (start_research): The plan is approved. Search for each sub-question, read the best pages with read_url, and after each useful page call add_note with the exact sentence it says.${runFooter(ctx)}`;
    }
  },
};

const addNoteTool: ToolSpec = {
  name: "add_note",
  group: "web",
  description:
    "Record one fact from a page you read during research, with the exact sentence that supports it. Only noted facts can be cited in the report.",
  parameters: {
    sub_question: { type: "number", description: "The number of the sub-question this answers." },
    claim: { type: "string", description: "What you learned, in one sentence of your own." },
    quote: { type: "string", description: "The exact sentence from the page, copied word for word." },
    source_id: { type: "string", description: "The source id read_url gave, such as s1." },
    confidence: { type: "string", description: "confirmed, single_source or disputed." },
    supersedes: {
      type: "string",
      description: "The id of an older note this one replaces, such as n2, when a better page settles a contradiction.",
    },
  },
  required: ["claim", "quote", "source_id"],
  usage: '{"sub_question": 1, "claim": "...", "quote": "...", "source_id": "s1"} → the note id',
  annotations: READ_ONLY,
  available: webOn,
  run: async (args, ctx) => {
    if (!liveRun(ctx)) return "TOOL RESULT (add_note): There is no research run. Call start_research first.";
    // Save the note before spending the call, so reaching the source cap or wall budget on the final page never drops its note.
    const note = await addNote(ctx, args);
    if (!note) return "TOOL RESULT (add_note): The note could not be saved. Try again.";
    if ("rejected" in note) return `TOOL RESULT (add_note): ${note.rejected}`;
    await spendCall(ctx);
    return `TOOL RESULT (add_note): Saved as ${note.kept.id}.${runFooter(ctx)}`;
  },
};

const recordContradictionTool: ToolSpec = {
  name: "record_contradiction",
  group: "web",
  description:
    "Record that two notes of this research disagree, so the report says which claim is disputed. When a page settles it, add a note with supersedes.",
  parameters: {
    first_note: { type: "string", description: "The id of one note, such as n1." },
    second_note: { type: "string", description: "The id of the note that disagrees with it, such as n3." },
    summary: { type: "string", description: "What the two notes disagree about, in one sentence." },
  },
  required: ["first_note", "second_note", "summary"],
  usage: '{"first_note": "n1", "second_note": "n3", "summary": "..."} → the contradiction id',
  annotations: READ_ONLY,
  available: webOn,
  run: async (args, ctx) => {
    if (!liveRun(ctx)) return "TOOL RESULT (record_contradiction): There is no research run. Call start_research first.";
    const recorded = await recordContradiction(ctx, String(args.first_note ?? ""), String(args.second_note ?? ""), String(args.summary ?? ""));
    if (!recorded) return "TOOL RESULT (record_contradiction): The contradiction could not be recorded. Try again.";
    if ("rejected" in recorded) return `TOOL RESULT (record_contradiction): Not recorded. ${recorded.rejected}`;
    return `TOOL RESULT (record_contradiction): Recorded as ${recorded.kept.id}. Look for a page that settles it, then add a note with supersedes.${runFooter(ctx)}`;
  },
};

const searchNotesTool: ToolSpec = {
  name: "search_notes",
  group: "web",
  description: "Look through the notes of this research run by keyword before searching the web again.",
  parameters: { query: { type: "string", description: "Words to look for in the notes." } },
  required: ["query"],
  usage: '{"query": "release date"} → matching notes',
  annotations: { ...READ_ONLY, idempotent: true, idempotentHint: true },
  available: webOn,
  run: async (args, ctx) => {
    const query = String(args.query ?? "");
    if (liveRun(ctx)) {
      const hits = (await searchNotes(ctx, query)) ?? [];
      if (hits.length === 0) return "TOOL RESULT (search_notes): No notes match.";
      return `TOOL RESULT (search_notes):\n${hits.map((note) => `${note.id} (${note.sourceId}): ${note.claim}\n  "${note.quote}"`).join("\n")}`;
    }
    const saved = await priorRun(ctx);
    if (!saved) return "TOOL RESULT (search_notes): There is no research run.";
    const words = query.toLowerCase().split(/\s+/).filter(Boolean);
    const lines = saved.notes
      .filter((note) => {
        const text = `${note.claim} ${note.quote}`.toLowerCase();
        return words.length === 0 || words.some((word) => text.includes(word));
      })
      .slice(0, 20)
      .map((note) => `${note.id} (${note.sourceId}): ${note.claim}\n  "${note.quote}"`);
    const pages = await globalThis.window?.draggy?.research
      ?.search(query, { runId: saved.id, limit: 5 })
      .catch(swallowed("research", "only the notes are searched", null));
    for (const hit of (pages?.hits ?? []).filter((entry) => entry.kind === "source").slice(0, 3)) {
      lines.push(`page ${hit.ref}: ${hit.snippet}`);
    }
    if (lines.length === 0) return "TOOL RESULT (search_notes): Nothing in the earlier research matches. Search the web for this.";
    return `TOOL RESULT (search_notes):\n${lines.join("\n")}`;
  },
};

const finishResearch: ToolSpec = {
  name: "finish_research",
  group: "web",
  description:
    "End gathering and get the checked notes and sources to write the report from. Cite notes by id in square brackets, like [n1].",
  parameters: {},
  required: [],
  usage: "{} → the notes and sources to cite",
  annotations: READ_ONLY,
  available: webOn,
  run: async (_args, ctx) => {
    if (!liveRun(ctx)) return "TOOL RESULT (finish_research): There is no research run.";
    const finished = await requestFinish(ctx);
    if (!finished) return "TOOL RESULT (finish_research): The run could not be finished. Write the report from your notes.";
    // Rust words all three answers: turned back, held for empty sub-questions, or the brief to write from.
    return `TOOL RESULT (finish_research): ${finished.text}`;
  },
};

export const RESEARCH_TOOLS: ToolSpec[] = [startResearch, addNoteTool, recordContradictionTool, searchNotesTool, finishResearch];

export function registerResearchTools(): void {
  registerTools(RESEARCH_TOOLS);
}
