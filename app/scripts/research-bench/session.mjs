// An in-memory stand-in for the Rust research session behind window.draggy.research, for the vitest
// tests and the bench's pipeline mode. It keeps the same channel shapes as app/src-tauri/src/ipc/research.rs
// with a much simpler rule set: quotes must appear on the page as written, give or take case, spacing and
// punctuation. The real checks, stop rule and receipts are tested in core/crates/research.

const DEPTHS = {
  quick: { wallMs: 2 * 60_000, toolCalls: 20, maxQuestions: 3 },
  standard: { wallMs: 10 * 60_000, toolCalls: 80, maxQuestions: 6 },
  deep: { wallMs: 30 * 60_000, toolCalls: 200, maxQuestions: 8 },
};
const KINDS = ["web", "papers", "wiki", "code"];
const NUDGES = 3;

/** A source as the screen gets it: without the page text kept for checking quotes. */
const shown = (source) => {
  const copy = { ...source };
  delete copy.text;
  return copy;
};
const squash = (text) => String(text ?? "").toLowerCase().replace(/[^\p{L}\p{N}]+/gu, " ").trim();
const settled = (run) => run.status === "done" || run.status === "cancelled";
const hostOf = (url) => {
  try {
    return new URL(url).hostname.replace(/^www\./, "");
  } catch {
    return null;
  }
};

function readPlan(raw) {
  const question = String(raw?.question ?? "").trim();
  if (!question) return null;
  const depth = DEPTHS[raw.depth] ? raw.depth : "standard";
  const lines = Array.isArray(raw.subQuestions) ? raw.subQuestions.map(String) : String(raw.subQuestions ?? "").split("\n");
  const given = Array.isArray(raw.topics) ? raw.topics : [];
  const pairs = [];
  lines.forEach((line, index) => {
    const bare = line.replace(/^\s*(?:[-*]|\d+[.)])\s*/, "").trim();
    const split = bare.match(/^([^|]{1,40}?)\s*\|\s*(.+)$/);
    const text = (split ? split[2] : bare).trim();
    const topic = (typeof given[index] === "string" && given[index].trim()) || split?.[1].trim() || text;
    if (text && !pairs.some(([seen]) => seen === text)) pairs.push([text, topic]);
  });
  const kept = pairs.slice(0, DEPTHS[depth].maxQuestions);
  const kinds = Array.isArray(raw.sources) ? raw.sources.map(String) : String(raw.sources ?? "").split(/[\s,]+/);
  const sources = KINDS.filter((kind) => kinds.includes(kind));
  return {
    question,
    subQuestions: kept.length > 0 ? kept.map(([text]) => text) : [question],
    topics: kept.length > 0 ? kept.map(([, topic]) => topic) : [question],
    depth,
    sources: sources.length > 0 ? sources : ["web"],
  };
}

const notesFor = (run, index) => run.notes.filter((note) => note.subQuestion === index + 1).length;

function view(run) {
  return {
    id: run.id,
    depth: run.plan.depth,
    startedAt: run.startedAt,
    ...(run.endedAt !== undefined ? { endedAt: run.endedAt } : {}),
    wallMs: DEPTHS[run.plan.depth].wallMs,
    gathering: run.status === "gathering",
    questions: run.plan.subQuestions.map((text, index) => ({ text, topic: run.plan.topics[index], notes: notesFor(run, index) })),
    sources: run.sources.map(shown),
    notes: run.notes.map((note) => ({
      id: note.id,
      sourceId: note.sourceId,
      quote: note.quote,
      subQuestion: note.subQuestion,
      ...(note.verified !== undefined ? { verified: note.verified } : {}),
    })),
    hosts: [...run.hosts],
    ...(run.contradictions.length > 0 ? { contradictions: run.contradictions } : {}),
  };
}

function footer(run) {
  const lines = [
    `RESEARCH: ${run.plan.question}`,
    `Depth ${run.plan.depth}. Budget: ${run.calls} of ${DEPTHS[run.plan.depth].toolCalls} tool calls.`,
    "Sub-questions:",
    ...run.plan.subQuestions.map((text, index) => `${index + 1}. [${notesFor(run, index) > 0 ? "x" : " "}] ${text} (${notesFor(run, index)} notes)`),
  ];
  if (run.notes.length > 0) lines.push("Notes:", ...run.notes.map((note) => `${note.id} q${note.subQuestion} ${note.sourceId}: ${note.claim}`));
  return `\n\n${lines.join("\n")}`;
}

const state = (run) => ({ runId: run.id, status: run.status, run: view(run), footer: footer(run) });

function summary(run) {
  return {
    id: run.id,
    workspaceId: run.workspaceId ?? null,
    chatId: run.chatId ?? null,
    question: run.plan.question,
    depth: run.plan.depth,
    status: run.status,
    startedAt: run.startedAt,
    endedAt: run.endedAt ?? null,
    sourceCount: run.sources.filter((source) => source.status === "read").length,
    noteCount: run.notes.length,
  };
}

function brief(run) {
  const kept = run.notes.filter((note) => note.verified);
  const cited = new Set(kept.map((note) => note.sourceId));
  const sources = run.sources.filter((source) => cited.has(source.id));
  return [
    "Write the report now. Answer the question first, then one section per sub-question. Cite every fact with its note id like [n1]; do not cite anything else.",
    `Notes:\n${kept.map((note) => `${note.id} q${note.subQuestion} ${note.confidence}: ${note.claim}`).join("\n") || "(none)"}`,
    `Sources:\n${sources.map((source) => `${source.id} ${source.title} ${source.url}`).join("\n") || "(none)"}`,
  ].join("\n\n");
}

/** The research half of window.draggy, held in memory. `runs` and `updates` are there for tests to look at;
 * `live` is the set of runs a turn holds, as the Rust side keeps them. */
export function memoryResearch() {
  const runs = new Map();
  const live = new Set();
  const listeners = new Set();
  const updates = [];
  const emit = (run) => {
    const update = { runId: run.id, status: run.status, run: view(run) };
    updates.push(update);
    for (const listener of [...listeners]) listener(update);
  };
  const fail = (error) => ({ success: false, error });
  /** One call on a run: answers with its state and whatever the call adds, and pushes an update when it changed. */
  const on = (runId, work) => {
    const run = runs.get(runId);
    if (!run) return fail(`unknown research run '${runId}'`);
    if (!settled(run)) live.add(runId);
    const [extra, changed] = work(run);
    if (changed) emit(run);
    if (settled(run)) live.delete(runId);
    return { success: true, ...state(run), ...extra };
  };
  const ended = (run) => {
    run.status = "writing";
    for (const source of run.sources) if (source.status === "reading") source.status = "skipped";
  };
  let nextRun = 0;

  const session = {
    ready: async () => ({ success: true }),
    start: async (options) => {
      const plan = readPlan(options?.plan);
      if (!plan) return fail("the research plan has no question");
      const id = options.id ?? `research-${(nextRun += 1)}`;
      if (runs.has(id)) return fail(`research run '${id}' already exists`);
      const run = {
        id,
        plan,
        workspaceId: options.workspaceId,
        chatId: options.chatId,
        status: "planning",
        startedAt: Date.now(),
        calls: 0,
        sources: [],
        notes: [],
        queries: [],
        hosts: [],
        contradictions: [],
        nudges: 0,
        finishRefused: false,
      };
      runs.set(id, run);
      live.add(id);
      emit(run);
      return { success: true, ...state(run) };
    },
    approve: async (runId, edited) =>
      on(runId, (run) => {
        const plan = edited ? readPlan({ ...edited, question: run.plan.question }) : null;
        if (plan) run.plan = plan;
        run.status = "gathering";
        return [{}, true];
      }),
    resume: async (runId) => on(runId, () => [{}, false]),
    spend: async (runId) =>
      on(runId, (run) => {
        if (run.status !== "gathering") return [{ stop: run.status === "writing" || run.status === "verifying" }, false];
        run.calls += 1;
        const stop = run.calls >= DEPTHS[run.plan.depth].toolCalls;
        if (stop) ended(run);
        return [{ stop }, true];
      }),
    repeatSearch: async (runId, query, kind = "web") =>
      on(runId, (run) => {
        const earlier = run.queries.find((entry) => entry.key === squash(query) && entry.kind === kind);
        return [{ urls: earlier ? earlier.urls : null }, false];
      }),
    recordSearch: async (runId, query, kind, urls) =>
      on(runId, (run) => {
        if (run.status !== "gathering") return [{}, false];
        run.queries.push({ query, key: squash(query), kind, urls });
        return [{}, true];
      }),
    recordReading: async (runId, url) =>
      on(runId, (run) => {
        if (run.status !== "gathering") return [{}, false];
        if (!run.sources.some((source) => source.url === url)) {
          run.sources.push({ id: `p${run.sources.length + 1}`, url, title: url, status: "reading" });
        }
        const host = hostOf(url);
        if (host && !run.hosts.includes(host)) run.hosts.push(host);
        return [{}, true];
      }),
    recordRead: async (runId, page) =>
      on(runId, (run) => {
        if (run.status !== "gathering") return [{ source: null }, false];
        const read = run.sources.filter((source) => source.id.startsWith("s")).length;
        let source = run.sources.find((entry) => entry.url === page.url);
        if (!source) {
          source = { id: `p${run.sources.length + 1}`, url: page.url, title: page.url, status: "reading" };
          run.sources.push(source);
        }
        if (page.ok && source.status !== "read") source.id = `s${read + 1}`;
        Object.assign(source, {
          title: page.title || source.title,
          status: page.ok ? "read" : "failed",
          ...(page.site ? { site: page.site } : {}),
          ...(page.published ? { published: page.published } : {}),
          ...(page.oaProvider ? { oaProvider: page.oaProvider, rescuedUrl: page.rescuedUrl } : {}),
          ...(page.ok && page.text ? { text: page.text } : {}),
        });
        for (const url of [page.url, page.rescuedUrl]) {
          const host = url && hostOf(url);
          if (host && !run.hosts.includes(host)) run.hosts.push(host);
        }
        return [{ source: shown(source) }, true];
      }),
    addNote: async (runId, args) =>
      on(runId, (run) => {
        const reject = (rejected) => [{ rejected }, false];
        if (run.status !== "gathering") return reject("Gathering is over, so no more notes are kept. Write the report from the notes you have.");
        const claim = String(args.claim ?? "").trim();
        const quote = String(args.quote ?? "").trim();
        if (!claim) return reject("The note had no claim. Write what you learned in one sentence.");
        if (!quote) return reject("The note had no quote. Copy the exact sentence from the page that supports it.");
        const ref = String(args.source_id ?? "");
        const source = run.sources.find((entry) => entry.id === ref || entry.url === ref);
        if (!source) return reject("That source is not one you have read. Use the source id read_url gave, such as s1.");
        if (source.status !== "read") return reject(`Source ${source.id} was not read successfully, so it cannot support a note.`);
        const supersedes = args.supersedes ? String(args.supersedes) : undefined;
        if (supersedes && !run.notes.some((note) => note.id === supersedes)) {
          return reject(`Not saved. There is no note ${supersedes} to replace. Leave supersedes out or use an existing note id.`);
        }
        const found = squash(quote).split(" ").length >= 3 && squash(source.text).includes(squash(quote));
        if (!found) {
          return reject(
            `Not saved. The quote was not found on ${source.id}. It does not appear on that page. Copy one sentence exactly as the page has it, with at least three words, or read the page again.`,
          );
        }
        const asked = Math.round(Number(args.sub_question)) || 1;
        const note = {
          id: `n${run.notes.length + 1}`,
          subQuestion: Math.min(Math.max(asked, 1), run.plan.subQuestions.length),
          claim,
          quote,
          sourceId: source.id,
          confidence: ["confirmed", "single_source", "disputed"].includes(args.confidence) ? args.confidence : "single_source",
          verified: true,
          ...(supersedes ? { supersedes } : {}),
        };
        run.notes.push(note);
        return [{ note }, true];
      }),
    recordContradiction: async (runId, firstNote, secondNote, summaryText) =>
      on(runId, (run) => {
        const known = (id) => run.notes.some((note) => note.id === id);
        if (!known(firstNote) || !known(secondNote)) return [{ rejected: "Name two notes this run kept, such as n1 and n3." }, false];
        if (firstNote === secondNote) return [{ rejected: "A note cannot contradict itself. Name two different notes." }, false];
        const contradiction = { id: `c${run.contradictions.length + 1}`, noteIds: [firstNote, secondNote], summary: summaryText };
        run.contradictions.push(contradiction);
        return [{ contradiction }, true];
      }),
    searchNotes: async (runId, query) =>
      on(runId, (run) => {
        const words = squash(query).split(" ").filter(Boolean);
        const notes = run.notes.filter((note) => words.length === 0 || words.some((word) => squash(`${note.claim} ${note.quote}`).includes(word)));
        return [{ notes: notes.slice(0, 20) }, false];
      }),
    nudge: async (runId) =>
      on(runId, (run) => {
        const empty = run.plan.subQuestions.filter((_, index) => notesFor(run, index) === 0);
        if (run.status !== "gathering" || empty.length === 0 || run.nudges >= NUDGES) return [{ nudge: null }, false];
        run.nudges += 1;
        return [{ nudge: `The research is still gathering and some sub-questions have no notes. Do not write the report yet. Call a tool now.${footer(run)}` }, true];
      }),
    finish: async (runId) =>
      on(runId, (run) => {
        const found = run.queries.some((entry) => entry.urls.length > 0);
        if (run.status === "gathering" && run.notes.length === 0 && found && !run.finishRefused) {
          run.finishRefused = true;
          return [{ outcome: "refused", text: "Not finished. No notes are kept, so the report would have no sources." }, true];
        }
        if (run.status === "gathering") ended(run);
        return [{ outcome: "ready", text: brief(run), dropped: 0 }, true];
      }),
    complete: async (runId, report) =>
      on(runId, (run) => {
        if (run.status !== "writing") return [{ check: null }, false];
        const refs = String(report).match(/\bn\d+\b/g) ?? [];
        run.status = "done";
        run.endedAt = Date.now();
        const supported = refs.filter((ref) => run.notes.some((note) => note.id === ref)).length;
        return [{ check: { citations: refs.length, supported, passed: refs.length > 0 && supported === refs.length } }, true];
      }),
    stop: async (runId) =>
      on(runId, (run) => {
        if (run.status !== "gathering") return [{ stopped: false }, false];
        ended(run);
        return [{ stopped: true }, true];
      }),
    cancel: async (runId) =>
      on(runId, (run) => {
        if (settled(run)) return [{ cancelled: false }, false];
        run.status = "cancelled";
        run.endedAt = Date.now();
        return [{ cancelled: true }, true];
      }),
    detach: async (runId) => {
      live.delete(runId);
      return { success: true };
    },
    prepareWire: async (runId, wire) => on(runId, () => [{ wire, receipts: 0, dropped: 0 }, false]),
  };

  return {
    runs,
    live,
    updates,
    session,
    resumable: async () => ({
      success: true,
      runs: [...runs.values()].filter((run) => !settled(run) && !live.has(run.id)).map(summary),
    }),
    onRunUpdated: (callback) => {
      listeners.add(callback);
      return () => {
        listeners.delete(callback);
      };
    },
    list: async () => ({ success: true, runs: [...runs.values()].filter(settled).map(summary) }),
    get: async (id) => {
      const run = runs.get(id);
      if (!run) return { success: true, run: null };
      return {
        success: true,
        run: { ...summary(run), plan: run.plan, sources: run.sources.map(shown), notes: run.notes },
      };
    },
    search: async () => ({ success: true, hits: [] }),
    save: async () => ({ success: true }),
    remove: async (id) => {
      runs.delete(id);
      live.delete(id);
      return { success: true };
    },
  };
}
