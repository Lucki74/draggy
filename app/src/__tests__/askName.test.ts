// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { measureTurn, type TurnInput } from "../agent/agentLoop";
import { askForChatName } from "../agent/askName";
import { defaultSettings } from "../app/settings";
import { NAME_START, NAME_TOKENS, nameQuestion, type FirstExchange } from "../chat/chatName";
import { beginLlamaWork, forgetContextSize, forgetModelInfo } from "../llama";
import { registerTool, resetRegistry } from "../tools/registry";
import type { MetricRow, ProviderInstance, ProviderModel } from "../types";

/** The request for a chat's name: at the end of the chat's own prompt on the built-in engine, a small one of its own to
 * a provider, and none at all wherever it could hold up the person's next message. */

const LOCAL = "name-model";
const CLOUD = "@work/some-model";
const QUESTION = "I have three days in Lisbon with two kids and no car. What should we see first?";
const ANSWER = "With kids in Lisbon, start at the Oceanarium: the metro takes you there without a car.";

const exchange = (model: string, speed = 40): FirstExchange => ({ question: QUESTION, answer: ANSWER, model, speed });
const input = (model: string, settings: Partial<TurnInput["settings"]> = {}): TurnInput => ({
  model,
  settings: { ...defaultSettings, modelName: model, ...settings },
  environment: { webMode: "off", codeExecution: false, libraryReady: false },
  messages: [
    { id: "u1", role: "user", content: QUESTION },
    { id: "a1", role: "assistant", content: ANSWER },
  ],
});

let sent: Record<string, unknown>[];
let rows: MetricRow[];
let starts: number;
let loaded: number | null;
let thinks: boolean;
let design: string;
let instances: Partial<ProviderInstance>[];
let listed: Partial<ProviderModel>;
let reply: (init?: RequestInit) => Response | Promise<Response>;

const named = (message: Record<string, unknown>) =>
  new Response(
    JSON.stringify({ choices: [{ message }], usage: { prompt_tokens: 900, completion_tokens: 6 }, timings: { predicted_ms: 300 } }),
    { status: 200 },
  );
const ask = (model: string, options: { speed?: number; signal?: AbortSignal; settings?: Partial<TurnInput["settings"]> } = {}) =>
  askForChatName(input(model, options.settings), "c1", exchange(model, options.speed), options.signal ?? new AbortController().signal);

beforeEach(() => {
  sent = [];
  rows = [];
  starts = 0;
  loaded = 32768;
  thinks = false;
  design = "qwen3";
  instances = [{ id: "work", type: "anthropic", kind: "cloud" }];
  listed = { id: "some-model", capabilities: ["tools", "thinking"], answersAtOnce: true };
  reply = () => named({ content: "Lisbon Kids Trip" });
  resetRegistry();
  registerTool({
    definition: { type: "function", function: { name: "look_up", description: "Looks a place up.", parameters: { type: "object", properties: {} } } },
    enabled: () => true,
    run: async () => {
      throw new Error("a request for a name ran a tool");
    },
  } as unknown as Parameters<typeof registerTool>[0]);
  forgetModelInfo(LOCAL);
  forgetContextSize(LOCAL);
  (window as unknown as { draggy: unknown }).draggy = {
    gguf: {
      status: async () => (loaded === null ? { running: false, model: null } : { running: true, model: LOCAL, contextSize: loaded }),
      listModels: async () => [
        { filename: LOCAL, contextLength: 32768, blockCount: 32, architecture: design, fileType: 0, capabilities: thinks ? ["tools", "thinking"] : ["tools"] },
      ],
      start: async () => {
        starts++;
        return { success: true };
      },
    },
    providers: { list: async () => instances, catalog: async () => [], models: async () => ({ success: true, models: [listed] }) },
    metrics: { record: async (row: MetricRow) => void rows.push(row) },
  };
  vi.stubGlobal(
    "fetch",
    vi.fn(async (url: string, init?: RequestInit) => {
      if (url !== "draggy-ai://chat") return new Response("{}", { status: 404 });
      sent.push(JSON.parse(String(init?.body)));
      return reply(init);
    }),
  );
});

afterEach(() => {
  vi.unstubAllGlobals();
  delete (window as unknown as { draggy?: unknown }).draggy;
});

describe("asking the built-in engine", () => {
  it.each([false, true])("reuses the chat's prompt to the letter, with only the question after it (thinking model: %s)", async (thinking) => {
    thinks = thinking;
    // What the app already sends after each answer to count the chat: the prompt the engine holds.
    await measureTurn(input(LOCAL), { signal: new AbortController().signal, allowLoad: false });
    expect(await ask(LOCAL)).toBe("Lisbon Kids Trip");
    const [counted, asked] = sent;
    const messages = asked.messages as unknown[];
    expect(JSON.stringify(messages.slice(0, -2))).toBe(JSON.stringify(counted.messages));
    expect(messages.slice(-2)).toEqual([
      { role: "user", content: nameQuestion(QUESTION) },
      { role: "assistant", content: NAME_START },
    ]);
    expect(JSON.stringify(asked.tools)).toBe(JSON.stringify(counted.tools));
    expect(asked).toMatchObject({ stream: false, max_tokens: NAME_TOKENS, cache_prompt: true, tool_choice: "none" });
    expect(asked.think).toBe(thinking ? false : undefined);
  });

  it("leaves a thinking model alone whose switch stands at the top of the prompt, or whose design is unknown", async () => {
    thinks = true;
    design = "gemma4";
    expect(await ask(LOCAL)).toBeNull();
    forgetModelInfo(LOCAL);
    design = "";
    expect(await ask(LOCAL)).toBeNull();
    expect(sent).toHaveLength(0);
    forgetModelInfo(LOCAL);
    thinks = false;
    design = "gemma4";
    expect(await ask(LOCAL)).toBe("Lisbon Kids Trip");
  });

  it("reads the name behind the words the reply began with", async () => {
    reply = () => named({ content: `${NAME_START}Lisbon Kids Trip` });
    expect(await ask(LOCAL)).toBe("Lisbon Kids Trip");
  });

  it("drops a reply that calls a tool, and runs none", async () => {
    reply = () => named({ content: "Lisbon Kids Trip", tool_calls: [{ id: "1", function: { name: "look_up", arguments: "{}" } }] });
    expect(await ask(LOCAL)).toBeNull();
  });

  it("counts toward Usage beside the replies, never as one", async () => {
    await ask(LOCAL);
    expect(rows).toHaveLength(1);
    expect(rows[0]).toMatchObject({ chatId: "c1", model: LOCAL, promptTokens: 900, responseTokens: 6, background: true });
  });

  it("asks nothing on a slow engine, with no model loaded or while a reply is written", async () => {
    expect(await ask(LOCAL, { speed: 24 })).toBeNull();
    loaded = null;
    expect(await ask(LOCAL)).toBeNull();
    loaded = 32768;
    const end = beginLlamaWork();
    expect(await ask(LOCAL)).toBeNull();
    end();
    expect(sent).toHaveLength(0);
    expect(starts).toBe(0);
    expect(rows).toHaveLength(0);
  });

  it("stops the moment a reply starts", async () => {
    let stopped = false;
    reply = (init) =>
      new Promise((_resolve, reject) =>
        init?.signal?.addEventListener("abort", () => {
          stopped = true;
          reject(new DOMException("Aborted", "AbortError"));
        }),
      );
    const asking = ask(LOCAL).catch(() => null);
    await vi.waitFor(() => expect(sent).toHaveLength(1));
    const end = beginLlamaWork();
    expect(stopped).toBe(true);
    end();
    expect(await asking).toBeNull();
    expect(rows).toHaveLength(0);
  });
});

describe("asking a provider", () => {
  it("sends the question, the message and the start of the answer, and nothing else of the chat", async () => {
    expect(await ask(CLOUD)).toBe("Lisbon Kids Trip");
    expect(sent).toHaveLength(1);
    expect(sent[0]).toMatchObject({ stream: false, max_tokens: NAME_TOKENS, think: false, draggy_once: true });
    expect(sent[0].tools).toBeUndefined();
    expect(JSON.stringify(sent[0]).length).toBeLessThan(1200);
    expect(rows[0]).toMatchObject({ model: CLOUD, background: true });
  });

  it.each([
    ["a server of the person's own", { id: "work", type: "custom", kind: "cloud" }],
    ["a local server", { id: "work", type: "ollama", kind: "local" }],
    ["a provider that is gone", { id: "other", type: "anthropic", kind: "cloud" }],
  ])("asks nothing of %s", async (_what, instance) => {
    instances = [instance as Partial<ProviderInstance>];
    expect(await ask(CLOUD)).toBeNull();
    expect(sent).toHaveLength(0);
  });

  it("pays for no request where the model would think first, or where nothing says it does not", async () => {
    listed = { ...listed, answersAtOnce: undefined };
    expect(await ask(CLOUD)).toBeNull();
    listed = { ...listed, id: "another-model", answersAtOnce: true };
    expect(await ask(CLOUD)).toBeNull();
    expect(sent).toHaveLength(0);
    expect(rows).toHaveLength(0);
  });

  it("sends no thinking switch to a model that has none, since it may refuse it", async () => {
    listed = { ...listed, capabilities: ["tools"] };
    expect(await ask(CLOUD)).toBe("Lisbon Kids Trip");
    expect(sent[0].think).toBeUndefined();
    expect(sent[0].chat_template_kwargs).toBeUndefined();
  });

  it("stays silent after a limit and does not try again", async () => {
    reply = () => new Response("{}", { status: 429 });
    expect(await ask(CLOUD)).toBeNull();
    expect(sent).toHaveLength(1);
    expect(rows).toHaveLength(0);
  });
});
