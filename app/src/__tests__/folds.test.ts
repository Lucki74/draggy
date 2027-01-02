import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { AgentHost, AgentRequest, AgentResult } from "../agent/agentLoop";
import type { AppSettings, ChatSession, CompactionState, Message, MessageVersion } from "../types";

/** Compaction as the user sees it: a running marker under the last reply, then "Compacted N
 * tokens", and a waiting message that says so. */

const turns = vi.hoisted(
  () =>
    [] as {
      request: AgentRequest;
      host: AgentHost;
      resolve: (result: AgentResult) => void;
      reject: (error: Error) => void;
    }[],
);

const folding = vi.hoisted(
  () =>
    [] as {
      request: { plan: { foldThrough: number }; windowTokens: number | null; signal?: AbortSignal };
      resolve: (state: CompactionState | null) => void;
    }[],
);

const slowModel = vi.hoisted(() => ({ value: false }));

vi.mock("../slowMode", async (importOriginal) => {
  const actual = await importOriginal<typeof import("../slowMode")>();
  return { ...actual, isSlowModel: async () => slowModel.value };
});

vi.mock("../agent/agentLoop", () => ({
  KEEP_ALIVE: "30m",
  runAgentTurn: (request: AgentRequest, host: AgentHost) =>
    new Promise<AgentResult>((resolve, reject) => {
      turns.push({ request, host, resolve, reject });
    }),
}));

vi.mock("../agent/compaction", async (importOriginal) => {
  const actual = await importOriginal<typeof import("../agent/compaction")>();

  return {
    ...actual,
    runCompaction: (request: { plan: { foldThrough: number }; windowTokens: number | null; signal?: AbortSignal }) =>
      new Promise<CompactionState | null>((resolve, reject) => {
        request.signal?.addEventListener("abort", () => {
          const error = new Error("aborted");
          error.name = "AbortError";
          reject(error);
        });
        folding.push({ request, resolve });
      }),
  };
});

vi.mock("../llama", async (importOriginal) => {
  const actual = await importOriginal<typeof import("../llama")>();
  return {
    ...actual,
    getModelInfo: async (model: string) =>
      model.startsWith("@")
        ? { contextLength: model.endsWith("/nowindow") ? null : 1_000_000, capabilities: ["tools"], cloud: model.startsWith("@openai/") }
        : { contextLength: 128_000, capabilities: ["tools"] },
  };
});

const { createTaskManager } = await import("../agent/taskManager");
const { COMPACT_RESERVE_SHARE, conversationChars } = await import("../agent/compaction");
const { FALLBACK_CHARS_PER_TOKEN } = await import("../agent/contextFit");
const { contextSizeFor, forgetContextSize } = await import("../llama");
const { engineFailure } = await import("../ai/engineErrors");
import type { TaskHost } from "../agent/taskManager";

const settle = () => new Promise((resolve) => setTimeout(resolve, 0));

const finished = (): AgentResult =>
  ({
    steps: [],
    textContent: "done",
    content: "done",
    exhausted: false,
    outOfContext: false,
  }) as unknown as AgentResult;

const say = (role: Message["role"], chars: number, index: number): Message => ({
  id: `${role}-${index}`,
  role,
  content: "x".repeat(chars),
});

/** A long conversation: well past any automatic limit on a 128k window. */
const longChat = (pairs = 8, chars = 30_000): Message[] =>
  Array.from({ length: pairs * 2 }, (_, index) =>
    say(index % 2 === 0 ? "user" : "assistant", chars, index),
  );

function createHost(settings: Partial<AppSettings> = {}, model = "qwen3:8b", summaryModel: string | null = null) {
  const sessions = new Map<string, ChatSession>();

  const host: TaskHost = {
    getModel: () => model,
    getRoleModel: () => summaryModel,
    getSettings: () => ({ customInstructions: [], compactLimit: null, ...settings }) as AppSettings,
    getEnvironment: () => ({ webMode: "off", codeExecution: false, libraryReady: false }),
    getWorkspaceId: () => "default",
    getPermission: () => ({ mode: "auto" as const, grants: [] }),
    onGrant: () => {},
    getSession: (chatId) => sessions.get(chatId),
    addSession: (session) => sessions.set(session.id, session),
    updateSession: (chatId, updater) => {
      const session = sessions.get(chatId);
      if (session) sessions.set(chatId, updater(session));
    },
    patchActiveMessage: (chatId, patch: Partial<MessageVersion>) => {
      const session = sessions.get(chatId);
      if (!session || session.messages.length === 0) return;

      const messages = session.messages.slice();
      messages[messages.length - 1] = { ...messages[messages.length - 1], ...patch };
      sessions.set(chatId, { ...session, messages });
    },
    t: (key) => key,
  };

  return { sessions, host };
}

function seed(sessions: Map<string, ChatSession>, messages: Message[]) {
  sessions.set("chat", {
    id: "chat",
    title: "chat",
    messages,
    updatedAt: 0,
    isGenerating: false,
  });
}

const lastReply = (sessions: Map<string, ChatSession>) => {
  const messages = sessions.get("chat")!.messages;
  return [...messages].reverse().find((message) => message.role === "assistant");
};

beforeEach(() => {
  turns.length = 0;
  folding.length = 0;
  slowModel.value = false;
});

describe("a fold the user asks for", () => {
  it("finds nothing to do in a conversation that has barely started", async () => {
    const { sessions, host } = createHost();
    seed(sessions, [say("user", 10, 0), say("assistant", 10, 1)]);

    const manager = createTaskManager(host);

    await expect(manager.compact("chat")).resolves.toBe("nothing");
    expect(folding).toHaveLength(0);
  });

  it("shows a running marker under the last reply, then how much it folded", async () => {
    const { sessions, host } = createHost();
    seed(sessions, longChat(3, 300));

    const manager = createTaskManager(host);
    const outcome = manager.compact("chat");
    await settle();

    expect(lastReply(sessions)?.fold?.status).toBe("running");

    folding[0].resolve({ throughIndex: 4, summary: "notes", updatedAt: 1 });

    await expect(outcome).resolves.toBe("done");
    expect(lastReply(sessions)?.fold).toMatchObject({ status: "done", tokens: 400 });
    expect(sessions.get("chat")?.compaction?.summary).toBe("notes");
  });

  it("counts only what a fold that stopped partway reached", async () => {
    const { sessions, host } = createHost();
    seed(sessions, longChat(3, 300));

    const manager = createTaskManager(host);
    const outcome = manager.compact("chat");
    await settle();
    expect(lastReply(sessions)?.fold?.tokens).toBe(400);

    folding[0].resolve({ throughIndex: 2, summary: "notes", updatedAt: 1 });

    await expect(outcome).resolves.toBe("done");
    expect(lastReply(sessions)?.fold).toMatchObject({ status: "done", tokens: 200 });
  });

  it("takes the marker away again when the fold fails", async () => {
    const { sessions, host } = createHost();
    seed(sessions, longChat(3, 400));

    const manager = createTaskManager(host);
    const outcome = manager.compact("chat");
    await settle();

    folding[0].resolve(null);

    await expect(outcome).resolves.toBe("failed");
    expect(lastReply(sessions)?.fold).toBeUndefined();
  });

  it("ends when the user presses Stop, and changes nothing", async () => {
    const { sessions, host } = createHost();
    seed(sessions, longChat(3, 400));

    const manager = createTaskManager(host);
    const outcome = manager.compact("chat");
    await settle();

    manager.stop("chat");

    expect(folding[0].request.signal?.aborted).toBe(true);
    await expect(outcome).resolves.toBe("failed");
    expect(lastReply(sessions)?.fold).toBeUndefined();
    expect(sessions.get("chat")?.compaction).toBeUndefined();
  });

  it("waits for a reply that is still being written", async () => {
    const { sessions, host } = createHost();
    seed(sessions, longChat(3, 400));

    const manager = createTaskManager(host);
    manager.send("chat", "one more thing");

    await expect(manager.compact("chat")).resolves.toBe("busy");
  });
});

describe("the fold that follows a turn", () => {
  it("starts on its own once a long conversation's turn ends", async () => {
    const { sessions, host } = createHost();
    seed(sessions, longChat());

    const manager = createTaskManager(host);
    manager.send("chat", "and then?");
    await settle();

    turns[0].resolve(finished());
    await settle();

    expect(folding).toHaveLength(1);
    expect(lastReply(sessions)?.fold?.status).toBe("running");
  });

  it("does not start on a slow model, but still folds when asked", async () => {
    slowModel.value = true;
    const { sessions, host } = createHost();
    seed(sessions, longChat());

    const manager = createTaskManager(host);
    manager.send("chat", "and then?");
    await settle();

    turns[0].resolve(finished());
    await settle();
    await settle();

    expect(folding).toHaveLength(0);
    void manager.compact("chat");
    await settle();
    await settle();
    expect(folding).toHaveLength(1);
  });

  it("follows the user's own limit rather than the window", async () => {
    // Short enough never to fold on its own, long enough to pass a small limit.
    const { sessions, host } = createHost({ compactLimit: 2000 });
    seed(sessions, longChat(6, 2000));

    const manager = createTaskManager(host);
    manager.send("chat", "and then?");
    await settle();

    turns[0].resolve(finished());
    await settle();
    await settle();

    expect(folding).toHaveLength(1);
  });

  it("folds a paid provider's conversation at its cap, long before a million-token window fills", async () => {
    const folded = async (model: string, limit: number | null = null) => {
      folding.length = 0;
      turns.length = 0;
      const { sessions, host } = createHost({ compactLimit: limit }, model);
      seed(sessions, longChat(6, 30_000));
      const manager = createTaskManager(host);
      manager.send("chat", "and then?");
      await settle();
      turns[0].resolve(finished());
      await settle();
      await settle();
      return folding.length;
    };

    expect(await folded("@openai/gpt-x")).toBe(1);
    expect(await folded("@ollama/big")).toBe(0);
    expect(await folded("@openai/gpt-x", 500_000)).toBe(0);
  });

  it("does not start when the conversation is under the limit", async () => {
    const { sessions, host } = createHost({ compactLimit: 1_000_000 });
    seed(sessions, longChat(6, 2000));

    const manager = createTaskManager(host);
    manager.send("chat", "and then?");
    await settle();

    turns[0].resolve(finished());
    await settle();
    await settle();

    expect(folding).toHaveLength(0);
  });
});

describe("where the fold point sits", () => {
  /** Runs one turn over a long conversation and says whether a fold started after it. */
  const foldsAfterTurn = async (
    model: string,
    settings: Partial<AppSettings> = {},
    messages: Message[] = longChat(6, 30_000),
    summaryModel: string | null = null,
  ) => {
    folding.length = 0;
    turns.length = 0;
    const { sessions, host } = createHost(settings, model, summaryModel);
    seed(sessions, messages);
    const manager = createTaskManager(host);
    manager.send("chat", "and then?");
    await settle();
    turns[0].resolve(finished());
    await settle();
    await settle();
    return folding.length > 0;
  };

  it("folds a paid model whose window is unknown at the paid cap", async () => {
    // 90k tokens of chat: past the 64k cap.
    expect(await foldsAfterTurn("@openai/nowindow")).toBe(true);
  });

  it.each(["en", "fr"])("folds an unpaid model whose window is unknown once the provider refuses a turn as too long (%s)", async (lang) => {
    expect(await foldsAfterTurn("@ollama/nowindow")).toBe(false);

    folding.length = 0;
    turns.length = 0;
    const { sessions, host } = createHost({}, "@ollama/nowindow");
    seed(sessions, longChat(6, 30_000));
    const manager = createTaskManager(host);
    manager.send("chat", "and then?");
    await settle();
    vi.stubGlobal("document", { documentElement: { lang } });
    const refusal = engineFailure({ kind: "provider-context-too-long", params: { provider: "Ollama" } }, { markdown: true });
    vi.unstubAllGlobals();
    turns[0].reject(new Error(refusal));
    await settle();
    await settle();

    expect(folding).toHaveLength(1);
  });

  it("counts the instructions and tools every turn carries", async () => {
    // 70k tokens of chat under a 96k fold point, but 40k of prompt parts on top of it.
    const messages = longChat(7, 20_000);
    const last = messages.length - 1;
    messages[last] = {
      ...messages[last],
      metrics: {
        breakdown: { messages: 70_000, system: 10_000, tools: 30_000, memory: 0, skills: 0, loadedSkills: 0, summary: 0 },
      } as Message["metrics"],
    };

    expect(await foldsAfterTurn("qwen3:8b", {}, messages)).toBe(true);
  });

  it("keeps a local window lock and the summary model's window away from a provider's model", async () => {
    const locked = { fixedContextSize: 8192 };
    // A paid model still folds at its cap, and a million-token window is not folded as if it were 8k.
    expect(await foldsAfterTurn("@openai/gpt-x", locked)).toBe(true);
    expect(await foldsAfterTurn("@ollama/big", locked)).toBe(false);
    // 120k tokens: past a 128k summary model's fold point, far under the chat model's million.
    expect(await foldsAfterTurn("@ollama/big", {}, longChat(8, 30_000), "qwen3:8b")).toBe(false);
  });

  it("sizes the summary request from the summary model's own window", async () => {
    const { sessions, host } = createHost({}, "qwen3:8b", "@ollama/big");
    seed(sessions, longChat(3, 400));
    void createTaskManager(host).compact("chat");
    await settle();
    await settle();

    expect(folding[0].request.windowTokens).toBe(1_000_000);
  });
});

describe("a conversation that keeps growing", () => {
  // Instructions and tools ride along on every turn, about 2.2k tokens; the mocked model reports 128k.
  const FIXED_CHARS = 8800;
  const MAX_CONTEXT = 128_000;

  it("grows the window toward the model's maximum before folding anything", async () => {
    forgetContextSize("qwen3:8b");
    const { sessions, host } = createHost();
    const manager = createTaskManager(host);

    let loaded = 0;
    let foldedAtTokens: number | null = null;

    for (let turn = 0; turn < 300 && foldedAtTokens === null; turn++) {
      manager.send("chat", "q".repeat(400));
      await settle();

      // Sized the way a real pass sizes its window, from everything the turn sends.
      const { request, host: agent, resolve } = turns[turns.length - 1];
      const wireChars = FIXED_CHARS + conversationChars(request.messages, request.compaction);
      loaded = contextSizeFor(request.model, wireChars / FALLBACK_CHARS_PER_TOKEN, MAX_CONTEXT);
      expect(wireChars / FALLBACK_CHARS_PER_TOKEN).toBeLessThan(loaded);

      agent.onPatch({ content: "a".repeat(12_000), textContent: "", steps: [] });
      resolve(finished());
      await settle();
      await settle();

      if (folding.length > 0) {
        foldedAtTokens = conversationChars(sessions.get("chat")!.messages) / FALLBACK_CHARS_PER_TOKEN;
      }
    }

    expect(foldedAtTokens).not.toBeNull();
    expect(loaded).toBeGreaterThan(16_384);
    expect(foldedAtTokens!).toBeGreaterThan(MAX_CONTEXT * (1 - COMPACT_RESERVE_SHARE) * 0.95);
    expect(foldedAtTokens!).toBeLessThan(MAX_CONTEXT);
  }, 30_000);
});

describe("a small window whose tokenizer runs under four characters a token", () => {
  const WINDOW = 4096;
  let charsPerToken = 2.5;
  const realTokens = (chars: number) => Math.ceil(chars / charsPerToken);

  /** The built-in engine running the chat model, with a tokenizer that gives `ratio` characters a token. */
  function installEngine(counts: boolean, ratio: number) {
    charsPerToken = ratio;
    const asked: string[] = [];
    vi.stubGlobal("window", {
      addEventListener: () => {},
      removeEventListener: () => {},
      draggy: { gguf: { status: async () => ({ running: true, model: "qwen3:8b", contextSize: WINDOW }) } },
    });
    vi.stubGlobal(
      "fetch",
      vi.fn(async (url: string, init?: RequestInit) => {
        asked.push(url);
        if (!counts) return new Response("", { status: 500 });
        const { content } = JSON.parse(String(init?.body));
        return new Response(JSON.stringify({ tokens: new Array(realTokens(content.length)).fill(1) }), { status: 200 });
      }),
    );
    return asked;
  }

  /** Turns of 1400 characters until the first fold; every request sent before it has to fit the window. */
  async function tokensAtFold(): Promise<number> {
    const { sessions, host } = createHost({ fixedContextSize: WINDOW });
    const manager = createTaskManager(host);

    for (let turn = 0; turn < 40; turn++) {
      manager.send("chat", "q".repeat(400));
      await settle();
      const { request, host: agent, resolve } = turns[turns.length - 1];
      expect(realTokens(conversationChars(request.messages, request.compaction))).toBeLessThanOrEqual(WINDOW);

      agent.onPatch({ content: "a".repeat(1000), textContent: "", steps: [] });
      resolve(finished());
      for (let tick = 0; tick < 4; tick++) await settle();
      if (folding.length > 0) return realTokens(conversationChars(sessions.get("chat")!.messages));
    }
    throw new Error("never folded");
  }

  afterEach(() => vi.unstubAllGlobals());

  it("folds at the engine's own count, once the conversation passes the fold point", async () => {
    // At two a token, folding at the fallback's three would send 4608 tokens into the 4096 window.
    const asked = installEngine(true, 2);
    const tokens = await tokensAtFold();

    expect(asked.length).toBeGreaterThan(0);
    expect(asked.every((url) => url === "draggy-ai://tokenize")).toBe(true);
    expect(tokens).toBeGreaterThan(WINDOW * (1 - COMPACT_RESERVE_SHARE));
    expect(tokens).toBeLessThan(WINDOW);
  });

  it("still folds before it overflows when the engine cannot count", async () => {
    installEngine(false, 2.5);
    expect(await tokensAtFold()).toBeLessThan(WINDOW);
  });
});

describe("sending while a fold is running", () => {
  it("says the reply is waiting on the fold, and starts once it is done", async () => {
    const { sessions, host } = createHost();
    seed(sessions, longChat(3, 400));

    const manager = createTaskManager(host);
    void manager.compact("chat");
    await settle();

    manager.send("chat", "next question");
    await settle();

    const waiting = sessions.get("chat")!.messages.at(-1)!;
    expect(waiting.steps?.[0]).toMatchObject({
      type: "loading",
      content: "compactingConversation",
    });
    expect(turns).toHaveLength(0);

    folding[0].resolve({ throughIndex: 4, summary: "notes", updatedAt: 1 });
    await settle();
    await settle();

    expect(turns).toHaveLength(1);
    expect(turns[0].request.compaction?.summary).toBe("notes");
    expect(sessions.get("chat")!.messages.at(-1)!.steps).toEqual([]);

    // The marker stays under the reply the fold followed.
    expect(sessions.get("chat")!.messages[5].fold?.status).toBe("done");
  });

  it("cancels the fold instead when the turn rewrites history", async () => {
    const { sessions, host } = createHost();
    seed(sessions, longChat(3, 400));

    const manager = createTaskManager(host);
    const outcome = manager.compact("chat");
    await settle();

    manager.regenerate("chat", 1);

    await expect(outcome).resolves.toBe("failed");
    expect(sessions.get("chat")!.messages.some((message) => message.fold)).toBe(false);
  });
  it("lets Retry after a too-long reply wait for the fold that makes room", async () => {
    const { sessions, host } = createHost({ fixedContextSize: 8192 });
    seed(sessions, longChat(3, 400));

    const manager = createTaskManager(host);
    manager.send("chat", "and then?");
    await settle();
    turns[0].reject(new Error("the request exceeds the available context size"));
    await settle();
    await settle();
    expect(folding).toHaveLength(1);

    manager.regenerate("chat");
    await settle();
    expect(folding[0].request.signal?.aborted).toBe(false);
    expect(turns).toHaveLength(1);

    folding[0].resolve({ throughIndex: 4, summary: "notes", updatedAt: 1 });
    await settle();
    await settle();

    expect(turns).toHaveLength(2);
    expect(turns[1].request.compaction?.summary).toBe("notes");
  });

  it("keeps waiting for the fold when Retry is clicked twice", async () => {
    const { sessions, host } = createHost({ fixedContextSize: 8192 });
    seed(sessions, longChat(3, 400));

    const manager = createTaskManager(host);
    manager.send("chat", "and then?");
    await settle();
    turns[0].reject(new Error("the request exceeds the available context size"));
    await settle();
    await settle();

    manager.regenerate("chat");
    await settle();
    manager.regenerate("chat");
    await settle();
    expect(folding).toHaveLength(1);
    expect(folding[0].request.signal?.aborted).toBe(false);
    expect(turns).toHaveLength(1);

    folding[0].resolve({ throughIndex: 4, summary: "notes", updatedAt: 1 });
    await settle();
    await settle();

    expect(turns).toHaveLength(2);
    expect(turns[1].request.compaction?.summary).toBe("notes");
  });
});
