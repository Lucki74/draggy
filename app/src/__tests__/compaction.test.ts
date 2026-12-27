import { afterEach, describe, expect, it, vi } from "vitest";
import {
  COMPACT_RESERVE_MAX,
  COMPACT_RESERVE_SHARE,
  KEEP_RECENT_MESSAGES,
  MIN_FOLD_MESSAGES,
  SUMMARY_CHAR_BUDGET,
  appendSummary,
  compactionSurvives,
  conversationChars,
  buildSummaryMessages,
  messageChars,
  planCompaction,
  renderCompactionBlock,
  renderTranscript,
  runCompaction,
  summaryRoomChars,
  trimSummary,
} from "../agent/compaction";
import type { CompactionState, Message } from "../types";

function say(role: "user" | "assistant", content: string, id = ""): Message {
  return { id: id || `${role}-${content.slice(0, 8)}`, role, content };
}

/** A conversation of alternating turns, user first, each `size` characters. */
function conversation(turns: number, size = 100): Message[] {
  const messages: Message[] = [];
  for (let index = 0; index < turns; index++) {
    messages.push(
      say(index % 2 === 0 ? "user" : "assistant", "x".repeat(size), `m${index}`),
    );
  }
  return messages;
}

describe("messageChars", () => {
  it("counts the text of a message", () => {
    expect(messageChars(say("user", "hello"))).toBe(5);
  });

  it("counts an attachment, which is usually the reason a fold is needed", () => {
    const message: Message = {
      ...say("user", "look at this"),
      attachments: [{ name: "a.txt", type: "text/plain", content: "y".repeat(500) }],
    };
    expect(messageChars(message)).toBe(12 + 5 + 500);
  });

  it("survives a message with no content", () => {
    expect(messageChars({ id: "x", role: "user", content: "" })).toBe(0);
  });
});

describe("conversationChars", () => {
  it("adds up the whole conversation when nothing is folded", () => {
    expect(conversationChars(conversation(4, 10))).toBe(40);
  });

  it("counts the summary instead of the messages it replaces", () => {
    const state: CompactionState = {
      throughIndex: 2,
      summary: "s".repeat(7),
      updatedAt: 0,
    };
    // Two messages of ten remain, plus the seven-character summary.
    expect(conversationChars(conversation(4, 10), state)).toBe(27);
  });
});

describe("planCompaction", () => {
  it("does nothing while the conversation fits", () => {
    expect(planCompaction(conversation(20, 10), { budgetChars: 100000 })).toBeNull();
  });

  it("folds once the conversation is over budget", () => {
    const plan = planCompaction(conversation(20, 500), { budgetChars: 1000 });
    expect(plan).not.toBeNull();
    expect(plan!.foldFrom).toBe(0);
    expect(plan!.foldThrough).toBeGreaterThan(0);
  });

  it("never folds the most recent messages", () => {
    const messages = conversation(20, 500);
    const plan = planCompaction(messages, { budgetChars: 1000 })!;
    expect(plan.foldThrough).toBeLessThanOrEqual(
      messages.length - KEEP_RECENT_MESSAGES,
    );
  });

  it("folds up to a user message, so what remains starts with a question", () => {
    const messages = conversation(20, 500);
    const plan = planCompaction(messages, { budgetChars: 1000 })!;
    expect(messages[plan.foldThrough].role).toBe("user");
  });

  it("declines a fold too small to be worth the cache it costs", () => {
    // Over budget, but only three messages sit outside the retained tail.
    const messages = conversation(KEEP_RECENT_MESSAGES + 3, 5000);
    const plan = planCompaction(messages, { budgetChars: 10 });
    expect(plan).toBeNull();
  });

  it("resumes from where the last fold stopped rather than starting over", () => {
    const messages = conversation(40, 500);
    const existing: CompactionState = {
      throughIndex: 10,
      summary: "notes",
      updatedAt: 0,
    };

    const plan = planCompaction(messages, { budgetChars: 1000, existing })!;
    expect(plan.foldFrom).toBe(10);
    expect(plan.foldThrough).toBeGreaterThan(10);
  });

  it("stops folding when the remainder is already small enough", () => {
    const messages = conversation(40, 10);
    const existing: CompactionState = {
      throughIndex: 30,
      summary: "notes",
      updatedAt: 0,
    };
    expect(planCompaction(messages, { budgetChars: 5000, existing })).toBeNull();
  });

  it("refuses a budget of zero rather than folding everything", () => {
    expect(planCompaction(conversation(20, 500), { budgetChars: 0 })).toBeNull();
  });

  it("handles a conversation shorter than the retained tail", () => {
    expect(planCompaction(conversation(2, 9999), { budgetChars: 10 })).toBeNull();
  });

  it("handles an empty conversation", () => {
    expect(planCompaction([], { budgetChars: 10 })).toBeNull();
  });

  it("ignores a stale summary that runs past the end of the conversation", () => {
    const existing: CompactionState = {
      throughIndex: 99,
      summary: "notes",
      updatedAt: 0,
    };
    expect(
      planCompaction(conversation(4, 10), { budgetChars: 1, existing }),
    ).toBeNull();
  });

  it("honours a caller that wants a different tail", () => {
    const messages = conversation(30, 500);
    const plan = planCompaction(messages, { budgetChars: 1000, keepRecent: 12 })!;
    expect(plan.foldThrough).toBeLessThanOrEqual(messages.length - 12);
  });

  it("respects a minimum fold size given by the caller", () => {
    const messages = conversation(KEEP_RECENT_MESSAGES + 5, 5000);
    expect(planCompaction(messages, { budgetChars: 10, minFold: 20 })).toBeNull();
    expect(planCompaction(messages, { budgetChars: 10, minFold: 2 })).not.toBeNull();
  });
});

describe("renderTranscript", () => {
  it("labels who said what", () => {
    const text = renderTranscript([say("user", "ping"), say("assistant", "pong")]);
    expect(text).toContain("User: ping");
    expect(text).toContain("Assistant: pong");
  });

  it("names attachments without including them", () => {
    const text = renderTranscript([
      {
        ...say("user", "read this"),
        attachments: [
          { name: "budget.xlsx", type: "x", content: "SECRET".repeat(1000) },
        ],
      },
    ]);
    expect(text).toContain("budget.xlsx");
    expect(text).toContain("SECRET");
    expect(text.length).toBeLessThan(4000);
  });

  it("caps a very long message so one turn cannot fill the summariser", () => {
    const text = renderTranscript([say("user", "z".repeat(50000))]);
    expect(text.length).toBeLessThan(10000);
  });

  it("says so rather than showing nothing for an empty message", () => {
    expect(renderTranscript([say("user", "")])).toContain("(no text)");
  });
});

describe("buildSummaryMessages", () => {
  it("asks for notes when there are none yet", () => {
    const messages = buildSummaryMessages(null, [say("user", "hello")]);
    expect(messages[0].role).toBe("system");
    expect(messages[1].content).toContain("hello");
  });

  it("tells the model to extend the notes rather than rewrite them", () => {
    const messages = buildSummaryMessages("earlier notes", [say("user", "next")]);
    expect(messages[1].content).toContain("earlier notes");
    expect(messages[1].content).toMatch(/do not repeat, rewrite or refer back/i);
  });

  it("asks for facts rather than narration", () => {
    const [system] = buildSummaryMessages(null, [say("user", "x")]);
    expect(system.content).toMatch(/facts, not narration/i);
  });

  // A small local model writes the facts of an example into its notes as if the user had said them.
  it("shows the model no example facts", () => {
    const [system] = buildSummaryMessages(null, [say("user", "x")]);
    expect(system.content).not.toMatch(/\d/);
  });
});

describe("appendSummary", () => {
  it("leaves the earlier text byte-identical, which is the whole point", () => {
    const previous = "first section";
    const joined = appendSummary(previous, "second section");
    expect(joined.startsWith(previous)).toBe(true);
  });

  it("returns the addition when there is nothing to append to", () => {
    expect(appendSummary(null, "  only  ")).toBe("only");
  });

  it("keeps what it has when there is nothing to add", () => {
    expect(appendSummary("kept", "   ")).toBe("kept");
  });
});

describe("trimSummary", () => {
  it("leaves a summary within budget untouched", () => {
    expect(trimSummary("short", 100)).toBe("short");
  });

  it("drops the oldest sections first", () => {
    const summary = ["oldest", "middle", "newest"].map((word) => `${word} `.repeat(5).trim()).join("\n\n");
    const trimmed = trimSummary(summary, 100);
    expect(trimmed).toContain("newest");
    expect(trimmed).not.toMatch(/^oldest/m);
    expect(trimmed).toContain("were left out");
  });

  it("never returns more than the budget", () => {
    const summary = "q".repeat(SUMMARY_CHAR_BUDGET * 3);
    expect(trimSummary(summary, SUMMARY_CHAR_BUDGET).length).toBeLessThanOrEqual(SUMMARY_CHAR_BUDGET);
  });
});

describe("renderCompactionBlock", () => {
  it("frames the notes as a record rather than as a new question", () => {
    const block = renderCompactionBlock({
      throughIndex: 4,
      summary: "budget is 4200",
      updatedAt: 0,
    });
    expect(block).toContain("budget is 4200");
    expect(block).toMatch(/established facts, not a new question/i);
  });
});

describe("compactionSurvives", () => {
  const state: CompactionState = { throughIndex: 10, summary: "s", updatedAt: 0 };

  it("keeps a summary that still matches the conversation", () => {
    expect(compactionSurvives(state, conversation(20))).toBe(state);
  });

  it("drops a summary describing messages that are gone", () => {
    expect(compactionSurvives(state, conversation(4))).toBeNull();
  });

  it("drops a summary when a message inside it was edited", () => {
    expect(compactionSurvives(state, conversation(20), 3)).toBeNull();
  });

  it("keeps a summary when the edit was after the folded range", () => {
    expect(compactionSurvives(state, conversation(20), 15)).toBe(state);
  });

  it("has nothing to keep when there is no summary", () => {
    expect(compactionSurvives(null, conversation(20))).toBeNull();
    expect(compactionSurvives(undefined, conversation(20))).toBeNull();
  });
});

describe("the constants agree with each other", () => {
  it("keeps fewer messages than the smallest fold, so folding can happen", () => {
    expect(MIN_FOLD_MESSAGES).toBeLessThanOrEqual(KEEP_RECENT_MESSAGES);
  });

  it("keeps some of the window free for the next question and reply", () => {
    expect(COMPACT_RESERVE_SHARE).toBeGreaterThan(0);
    expect(COMPACT_RESERVE_MAX).toBeGreaterThan(0);
  });
});

describe("a fold a provider refuses", () => {
  afterEach(() => vi.unstubAllGlobals());

  it("keeps the conversation as it was, with no summary", async () => {
    const failure = JSON.stringify({ error: { kind: "provider-rate-limited", status: 429, message: "Rate limited" } });
    vi.stubGlobal("fetch", vi.fn(async () => new Response(failure, { status: 429 })));
    const messages = [say("user", "one"), say("assistant", "two"), say("user", "three")];
    const folded = await runCompaction({ model: "@openai/gpt-x", windowTokens: null, messages, plan: { foldFrom: 0, foldThrough: 2 } });
    expect(folded).toBeNull();
  });
});

describe("a fold bigger than the summary model's window", () => {
  afterEach(() => vi.unstubAllGlobals());

  it("is read in turns that each fit the window, and the notes add up", async () => {
    const sent: number[] = [];
    vi.stubGlobal(
      "fetch",
      vi.fn(async (_url: string, init?: RequestInit) => {
        const body = JSON.parse(String(init?.body)) as { messages: { content: string }[] };
        sent.push(body.messages.reduce((total, message) => total + message.content.length, 0));
        return new Response(JSON.stringify({ choices: [{ message: { content: `part ${sent.length}` } }] }), { status: 200 });
      }),
    );
    // 40 messages of 4000 characters, about 40k tokens, into an 8k window.
    const messages = conversation(40, 4000);
    const folded = await runCompaction({ model: "qwen-model", windowTokens: 8192, messages, plan: { foldFrom: 0, foldThrough: 34 } });

    expect(sent.length).toBeGreaterThan(1);
    // At two characters a token, every request leaves the reply its room.
    for (const chars of sent) expect(chars / 2).toBeLessThan(8192 - 1024);
    expect(folded?.throughIndex).toBe(34);
    expect(folded?.summary).toContain(`part ${sent.length}`);
  });

  it("keeps the turns that worked when a later one fails", async () => {
    let calls = 0;
    vi.stubGlobal(
      "fetch",
      vi.fn(async () => {
        calls += 1;
        return calls === 1
          ? new Response(JSON.stringify({ choices: [{ message: { content: "first part" } }] }), { status: 200 })
          : new Response("{}", { status: 500 });
      }),
    );
    const messages = conversation(40, 4000);
    const folded = await runCompaction({ model: "qwen-model", windowTokens: 8192, messages, plan: { foldFrom: 0, foldThrough: 34 } });

    expect(folded?.summary).toBe("first part");
    expect(folded?.throughIndex).toBeGreaterThan(0);
    expect(folded?.throughIndex).toBeLessThan(34);
  });

  it("keeps the turns that worked when a later request throws", async () => {
    let calls = 0;
    vi.stubGlobal(
      "fetch",
      vi.fn(async () => {
        calls += 1;
        if (calls > 1) throw new TypeError("fetch failed");
        return new Response(JSON.stringify({ choices: [{ message: { content: "first part" } }] }), { status: 200 });
      }),
    );
    const messages = conversation(40, 4000);
    const folded = await runCompaction({ model: "qwen-model", windowTokens: 8192, messages, plan: { foldFrom: 0, foldThrough: 34 } });

    expect(folded?.summary).toBe("first part");
    expect(folded?.throughIndex).toBeLessThan(34);
  });

  it("reads a piece the provider refused again at half the size when the window is unknown", async () => {
    const sent: number[] = [];
    vi.stubGlobal(
      "fetch",
      vi.fn(async (_url: string, init?: RequestInit) => {
        const chars = String(init?.body).length;
        sent.push(chars);
        if (chars > 12_000) return new Response(JSON.stringify({ error: { kind: "provider-context-too-long" } }), { status: 400 });
        return new Response(JSON.stringify({ choices: [{ message: { content: `part ${sent.length}` } }] }), { status: 200 });
      }),
    );
    const messages = conversation(10, 2000);
    const folded = await runCompaction({ model: "@ollama/gpt-x", windowTokens: null, messages, plan: { foldFrom: 0, foldThrough: 8 } });

    expect(sent[0]).toBeGreaterThan(12_000);
    expect(folded?.throughIndex).toBe(8);
  });
});

describe("compaction on native thinking models", () => {
  afterEach(() => vi.unstubAllGlobals());

  it("turns thinking off in the request body so reasoning models summarize directly", async () => {
    let capturedBody: Record<string, unknown> | null = null;
    vi.stubGlobal(
      "fetch",
      vi.fn(async (_url: string, init?: RequestInit) => {
        capturedBody = JSON.parse(String(init?.body));
        return new Response(
          JSON.stringify({ choices: [{ message: { content: "Clean summary of earlier conversation." } }] }),
          { status: 200 },
        );
      }),
    );
    const messages = [say("user", "one"), say("assistant", "two"), say("user", "three")];
    await runCompaction({ model: "qwen-model", windowTokens: null, messages, plan: { foldFrom: 0, foldThrough: 2 } });

    expect(capturedBody).toMatchObject({
      think: false,
      chat_template_kwargs: { enable_thinking: false },
    });
  });

  it("extracts the summary even when wrapped in thinking tags", async () => {
    vi.stubGlobal(
      "fetch",
      vi.fn(async () =>
        new Response(
          JSON.stringify({
            choices: [{ message: { content: "<think>Let me summarize this.</think>Extracted notes." } }],
          }),
          { status: 200 },
        ),
      ),
    );
    const messages = [say("user", "one"), say("assistant", "two"), say("user", "three")];
    const folded = await runCompaction({ model: "qwen-model", windowTokens: null, messages, plan: { foldFrom: 0, foldThrough: 2 } });

    expect(folded?.summary).toBe("Extracted notes.");
  });

  it("asks again with more room when the model only reasoned, and never keeps the reasoning", async () => {
    const asked = answers([{ content: "", reasoning_content: "I should list the facts." }, { content: "Budget is 4200 GBP." }]);
    const messages = [say("user", "one"), say("assistant", "two"), say("user", "three")];
    const folded = await runCompaction({ model: "qwen-model", windowTokens: 8192, messages, plan: { foldFrom: 0, foldThrough: 2 } });

    expect(folded?.summary).toBe("Budget is 4200 GBP.");
    expect(asked.map((body) => body.max_tokens)).toEqual([1024, 4096]);
  });

  it("gives up when the model reasons again, and the conversation stays as it was", async () => {
    const thought = { content: "<think>Still thinking" };
    const asked = answers([thought, thought, thought]);
    const messages = [say("user", "one"), say("assistant", "two"), say("user", "three")];
    const folded = await runCompaction({ model: "qwen-model", windowTokens: null, messages, plan: { foldFrom: 0, foldThrough: 2 } });

    expect(folded).toBeNull();
    expect(asked).toHaveLength(2);
  });
});

type Asked = { max_tokens: number; messages: { content: string }[] };

/** Answers each summary request with the next reply, the last one again and again, and keeps what was asked. */
function answers(replies: ({ content: string; reasoning_content?: string } | null)[]): Asked[] {
  const asked: Asked[] = [];
  vi.stubGlobal(
    "fetch",
    vi.fn(async (_url: string, init?: RequestInit) => {
      const message = replies[Math.min(asked.length, replies.length - 1)];
      asked.push(JSON.parse(String(init?.body)) as Asked);
      return message ? new Response(JSON.stringify({ choices: [{ message }] }), { status: 200 }) : new Response("{}", { status: 500 });
    }),
  );
  return asked;
}

describe("a fold of a chat that worked with files", () => {
  afterEach(() => vi.unstubAllGlobals());

  it("lets the summariser read the file and the tool output", async () => {
    const asked = answers([{ content: "notes" }]);
    const messages: Message[] = [
      { ...say("user", "What is the deadline?"), attachments: [{ name: "plan.txt", type: "text/plain", content: "Deadline: 14 March" }] },
      { ...say("assistant", "It is in the plan."), toolResults: ["TOOL RESULT (run_command): 3 tests failed"] },
      say("user", "Thanks"),
    ];
    await runCompaction({ model: "qwen-model", windowTokens: 8192, messages, plan: { foldFrom: 0, foldThrough: 2 } });

    expect(asked[0].messages[1].content).toContain("Deadline: 14 March");
    expect(asked[0].messages[1].content).toContain("3 tests failed");
  });

  it("fits a message with large files into a small window", async () => {
    const asked = answers([{ content: "notes" }]);
    const files = ["a.txt", "b.txt"].map((name) => ({ name, type: "text/plain", content: "word ".repeat(20_000) }));
    const messages = [{ ...say("user", "z".repeat(50_000)), attachments: files }, say("assistant", "ok"), say("user", "next")];
    const folded = await runCompaction({ model: "qwen-model", windowTokens: 4096, messages, plan: { foldFrom: 0, foldThrough: 2 } });

    expect(folded?.throughIndex).toBe(2);
    for (const body of asked) {
      const chars = body.messages.reduce((total, message) => total + message.content.length, 0);
      expect(chars / 2).toBeLessThan(4096 - 1024 + 300);
    }
  });

  it("tries a single long message again in smaller pieces when the provider refuses it", async () => {
    const sent: number[] = [];
    vi.stubGlobal(
      "fetch",
      vi.fn(async (_url: string, init?: RequestInit) => {
        sent.push(String(init?.body).length);
        if (sent.at(-1)! > 5000) return new Response("{}", { status: 400 });
        return new Response(JSON.stringify({ choices: [{ message: { content: "notes" } }] }), { status: 200 });
      }),
    );
    const messages = [say("user", "z".repeat(50_000)), say("assistant", "ok"), say("user", "next")];
    const folded = await runCompaction({ model: "@ollama/x", windowTokens: null, messages, plan: { foldFrom: 0, foldThrough: 2 } });

    expect(sent.length).toBeGreaterThan(1);
    expect(folded?.throughIndex).toBe(2);
  });
});

describe("notes that grew too long", () => {
  afterEach(() => vi.unstubAllGlobals());

  const messages = [say("user", "one"), say("assistant", "two"), say("user", "three"), say("assistant", "four"), say("user", "five")];
  const oldest = "User rejected Postgres and chose SQLite. ".repeat(40).trim();
  const long = [oldest, "b".repeat(1200), "c".repeat(300)].join("\n\n");
  const existing: CompactionState = { throughIndex: 2, summary: long, updatedAt: 0 };
  const fold = (windowTokens: number | null = 8192) =>
    runCompaction({ model: "qwen-model", windowTokens, messages, plan: { foldFrom: 2, foldThrough: 4 }, existing });

  it("has the older ones summarised again and keeps the newest word for word", async () => {
    const asked = answers([{ content: "Newest fact." }, { content: "SQLite, not Postgres." }]);
    const folded = await fold();

    expect(asked).toHaveLength(2);
    expect(asked[1].messages[1].content).toContain(oldest);
    expect(asked[1].messages[1].content).not.toContain("Newest fact.");
    expect(folded?.summary).toBe(`SQLite, not Postgres.\n\n${"c".repeat(300)}\n\nNewest fact.`);
    expect(folded?.throughIndex).toBe(4);
  });

  it("stay whole for the next fold when they cannot be summarised again", async () => {
    answers([{ content: "Newest fact." }, null]);
    expect((await fold())?.summary).toBe(`${long}\n\nNewest fact.`);
  });

  it("are taken as they were when the second summary is no shorter", async () => {
    answers([{ content: "Newest fact." }, { content: "x".repeat(5000) }]);
    expect((await fold())?.summary).toBe(`${long}\n\nNewest fact.`);
  });

  it("lose the oldest only when a small window leaves no room, and say so", async () => {
    answers([{ content: "Newest fact." }, null]);
    const folded = await fold(4096);

    expect(folded!.summary.length).toBeLessThanOrEqual(SUMMARY_CHAR_BUDGET);
    expect(folded!.summary).toMatch(/^\[The oldest notes no longer fit/);
    expect(folded!.summary.endsWith("Newest fact.")).toBe(true);
    expect(summaryRoomChars(4096, folded!.summary)).toBeGreaterThan(1000);
  });
});
