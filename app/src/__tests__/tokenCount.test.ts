import { afterEach, describe, expect, it, vi } from "vitest";
import { charsPerTokenOf, countTokens } from "../agent/tokenCount";
import { learnRatio } from "../agent/contextFit";
import { contextSizeFor, forgetContextSize, warmModel } from "../llama";

/** Token counts from the built-in engine's tokenizer: what is asked of it, what is kept, and what a
 * turn falls back to when it cannot answer. */

/** A tokenizer that gives one token per `charsPerToken` characters, and the requests it saw. */
function installEngine(options: { model: string | null; charsPerToken?: number; answer?: () => Response | Promise<Response> }) {
  const asked: { url: string; body: { model: string; content: string } }[] = [];
  const starts: { contextSize: number }[] = [];
  vi.stubGlobal("window", {
    draggy: {
      gguf: {
        status: async () =>
          options.model === null ? { running: false, model: null } : { running: true, model: options.model, contextSize: 4096 },
        listModels: async () => [],
        start: async (opts: { contextSize: number }) => {
          starts.push(opts);
          return { success: true };
        },
      },
    },
  });
  vi.stubGlobal(
    "fetch",
    vi.fn(async (url: string, init?: RequestInit) => {
      const body = JSON.parse(String(init?.body));
      asked.push({ url, body });
      if (options.answer) return options.answer();
      const tokens = Array.from({ length: Math.ceil(body.content.length / (options.charsPerToken ?? 2.5)) }, (_, i) => i);
      return new Response(JSON.stringify({ tokens }), { status: 200 });
    }),
  );
  return { asked, starts };
}

let modelSeq = 0;
/** A fresh model name per test, so counts kept by one test are not another's. */
const freshModel = () => `count-test-${++modelSeq}.gguf`;

afterEach(() => {
  vi.unstubAllGlobals();
  vi.useRealTimers();
});

describe("counting with the engine's tokenizer", () => {
  it("asks the engine's tokenize route for each text the model is running with", async () => {
    const model = freshModel();
    const { asked } = installEngine({ model, charsPerToken: 2.5 });

    expect(await countTokens(model, ["hello world", "x".repeat(25)])).toEqual([5, 10]);
    expect(asked.map((one) => one.url)).toEqual(["draggy-ai://tokenize", "draggy-ai://tokenize"]);
    expect(asked[0].body).toEqual({ model, content: "hello world" });
  });

  it("keeps each count, so a text already counted is not asked again", async () => {
    const model = freshModel();
    const { asked } = installEngine({ model });

    await countTokens(model, ["system prompt", "first message"]);
    expect(await countTokens(model, ["system prompt", "first message", "second message"])).toEqual([6, 6, 6]);
    expect(asked.map((one) => one.body.content)).toEqual(["system prompt", "first message", "second message"]);
  });

  it("counts an edited message again", async () => {
    const model = freshModel();
    const { asked } = installEngine({ model });

    await countTokens(model, ["the first draft"]);
    await countTokens(model, ["the first draft, edited"]);
    expect(asked.map((one) => one.body.content)).toEqual(["the first draft", "the first draft, edited"]);
  });

  it("never reuses one model's count for another model", async () => {
    const first = freshModel();
    const second = freshModel();
    installEngine({ model: first, charsPerToken: 2.5 });
    expect(await countTokens(first, ["x".repeat(100)])).toEqual([40]);

    const { asked } = installEngine({ model: second, charsPerToken: 4 });
    expect(await countTokens(second, ["x".repeat(100)])).toEqual([25]);
    expect(asked).toHaveLength(1);
  });

  it("forgets the oldest counts rather than growing without end", async () => {
    const model = freshModel();
    const { asked } = installEngine({ model });
    const texts = Array.from({ length: 2001 }, (_, i) => `text ${i}`);

    await countTokens(model, texts);
    asked.length = 0;
    await countTokens(model, ["text 2000", "text 0"]);
    expect(asked.map((one) => one.body.content)).toEqual(["text 0"]);
  });

  it("keeps a count used again ahead of older ones", async () => {
    const model = freshModel();
    const { asked } = installEngine({ model });

    await countTokens(model, Array.from({ length: 2000 }, (_, i) => `text ${i}`));
    await countTokens(model, ["text 0"]);
    await countTokens(model, ["one more"]);
    asked.length = 0;
    await countTokens(model, ["text 0", "text 1"]);
    expect(asked.map((one) => one.body.content)).toEqual(["text 1"]);
  });
});

describe("when the engine cannot count", () => {
  it("never asks for a provider's model", async () => {
    const { asked } = installEngine({ model: "@openai/gpt-x" });
    expect(await countTokens("@openai/gpt-x", ["hello"])).toBeNull();
    expect(asked).toHaveLength(0);
  });

  it("does not wait on an engine that is not running, or runs another model", async () => {
    const model = freshModel();
    const cold = installEngine({ model: null });
    expect(await countTokens(model, ["hello"])).toBeNull();
    expect(cold.asked).toHaveLength(0);

    const other = installEngine({ model: "another.gguf" });
    expect(await countTokens(model, ["hello"])).toBeNull();
    expect(other.asked).toHaveLength(0);
  });

  it("sends nothing when stopped while it checks the engine", async () => {
    const model = freshModel();
    const { asked } = installEngine({ model });
    const stop = new AbortController();
    vi.stubGlobal("window", {
      draggy: {
        gguf: {
          status: async () => {
            stop.abort();
            return { running: true, model, contextSize: 4096 };
          },
        },
      },
    });

    expect(await countTokens(model, ["hello"], stop.signal)).toBeNull();
    expect(asked).toHaveLength(0);
  });

  it("gives up on a refusal or an error", async () => {
    const model = freshModel();
    installEngine({ model, answer: () => new Response("loading model", { status: 503 }) });
    expect(await countTokens(model, ["hello"])).toBeNull();

    installEngine({ model, answer: () => Promise.reject(new TypeError("connection refused")) });
    expect(await countTokens(model, ["hello"])).toBeNull();

    installEngine({ model, answer: () => new Response(JSON.stringify({ error: "nope" }), { status: 200 }) });
    expect(await countTokens(model, ["hello"])).toBeNull();
  });

  it("gives up on an engine that does not answer within two seconds", async () => {
    vi.useFakeTimers();
    const model = freshModel();
    installEngine({ model, answer: () => new Promise<Response>(() => {}) });
    vi.stubGlobal(
      "fetch",
      vi.fn(
        (_url: string, init?: RequestInit) =>
          new Promise<Response>((_resolve, reject) =>
            init?.signal?.addEventListener("abort", () => reject(new DOMException("aborted", "AbortError"))),
          ),
      ),
    );

    const counting = countTokens(model, ["hello"]);
    await vi.advanceTimersByTimeAsync(2000);
    expect(await counting).toBeNull();
  });

  it("falls back to the model's last real count, then to three characters a token", async () => {
    const model = freshModel();
    installEngine({ model: null });
    expect(await charsPerTokenOf(model, ["x".repeat(300)])).toBe(3);

    learnRatio(model, { tokens: 1000, chars: 2600 });
    expect(await charsPerTokenOf(model, ["x".repeat(300)])).toBe(2.6);
  });

  it("uses the exact count once the engine runs the model", async () => {
    const model = freshModel();
    learnRatio(model, { tokens: 1000, chars: 3800 });
    installEngine({ model, charsPerToken: 2.5 });
    expect(await charsPerTokenOf(model, ["x".repeat(250), "y".repeat(500)])).toBe(2.5);
  });

  it("caps the exact count at 4 characters a token for a run the tokenizer packs tight", async () => {
    const model = freshModel();
    installEngine({ model, charsPerToken: 40 });
    expect(await charsPerTokenOf(model, ["x".repeat(400)])).toBe(4);
  });

  it.each([
    ["Chinese", "漢字", 1.25],
    ["emoji", "🙂", 0.5],
  ])("keeps a low exact count for %s, so the prompt is never estimated short", async (_text, unit, engineRatio) => {
    const model = freshModel();
    installEngine({ model, charsPerToken: engineRatio });
    expect(await charsPerTokenOf(model, [unit.repeat(200)])).toBe(engineRatio);
  });
});

describe("sizing a local window", () => {
  afterEach(() => forgetContextSize("sizing-test.gguf"));

  it("asks for the window the real count needs, not four characters a token", async () => {
    const model = "sizing-test.gguf";
    installEngine({ model, charsPerToken: 2.5 });
    // 9000 characters: 2250 tokens at four a token fit 4k with the reply, 3600 real tokens do not.
    const tokens = 9000 / (await charsPerTokenOf(model, ["x".repeat(9000)]));
    expect(contextSizeFor(model, tokens, 131072)).toBe(8192);
  });

  it("starts a cold engine from the model's last real count", async () => {
    const model = "sizing-test.gguf";
    const { starts, asked } = installEngine({ model: null });
    vi.stubGlobal("window", { draggy: { gguf: { ...(window as unknown as { draggy: { gguf: object } }).draggy.gguf, listModels: async () => [{ filename: model, contextLength: 131072 }] } } });
    learnRatio(model, { tokens: 1000, chars: 1500 });

    // 4000 characters and the 6000 the prompt adds: 6667 tokens at 1.5 a token, 2500 at four.
    await warmModel(model, "5m", 4000);
    expect(starts.at(-1)?.contextSize).toBe(16384);
    expect(asked).toHaveLength(0);
  });
});
