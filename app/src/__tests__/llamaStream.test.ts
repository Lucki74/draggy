import { describe, expect, it, vi } from "vitest";
import {
  accumulateToolCalls,
  finalizeToolCalls,
  drainToolCalls,
  ggufErrorMessage,
  readFailure,
  toLlamaMessages,
  readLlamaMetrics,
  readLlamaSseStream,
  sseToLlamaChunks,
} from "../ai/llamaStream";
import type { StreamChunk } from "../ai/llamaStream";
import * as logger from "../logger";

describe("llamaStream tool accumulator", () => {
  it("accumulates fragmented argument deltas across multiple chunks", () => {
    const pending = new Map();

    accumulateToolCalls(pending, [
      { index: 0, id: "call_1", function: { name: "readFile", arguments: '{"path":' } },
    ]);
    accumulateToolCalls(pending, [
      { index: 0, function: { arguments: ' "notes.txt"}' } },
    ]);

    const finalized = finalizeToolCalls(pending);
    expect(finalized).toHaveLength(1);
    expect(finalized[0].name).toBe("readFile");
    expect(finalized[0].args).toEqual({ path: "notes.txt" });
  });

  it("handles multiple interleaved tool calls by index", () => {
    const pending = new Map();

    accumulateToolCalls(pending, [
      { index: 0, id: "call_a", function: { name: "toolA", arguments: '{"a": 1' } },
      { index: 1, id: "call_b", function: { name: "toolB", arguments: '{"b":' } },
    ]);
    accumulateToolCalls(pending, [
      { index: 0, function: { arguments: "}" } },
      { index: 1, function: { arguments: ' "hello"}' } },
    ]);

    const finalized = finalizeToolCalls(pending);
    expect(finalized).toHaveLength(2);
    expect(finalized[0]).toEqual({ id: "call_a", name: "toolA", args: { a: 1 } });
    expect(finalized[1]).toEqual({ id: "call_b", name: "toolB", args: { b: "hello" } });
  });

  it("keeps the text of arguments that are no JSON object", () => {
    const pending = new Map();
    accumulateToolCalls(pending, [
      { index: 0, function: { name: "brokenTool", arguments: "{incomplete json..." } },
    ]);

    const finalized = finalizeToolCalls(pending);
    expect(finalized).toHaveLength(1);
    expect(finalized[0].name).toBe("brokenTool");
    expect(finalized[0].args).toBe("{incomplete json...");
  });
});

describe("llamaStream metrics parser", () => {
  it("extracts generation metrics from timings payload", () => {
    const metrics = readLlamaMetrics(
      {
        timings: {
          prompt_n: 15,
          prompt_ms: 30,
          prompt_per_second: 500,
          predicted_n: 50,
          predicted_ms: 500,
          predicted_per_second: 100,
        },
      },
      "qwen2.5:7b",
      8192,
      120,
    );

    expect(metrics).not.toBeNull();
    expect(metrics?.promptTokens).toBe(15);
    expect(metrics?.responseTokens).toBe(50);
    expect(metrics?.tokensPerSecond).toBe(100);
    expect(metrics?.timeToFirstTokenMs).toBe(120);
    expect(metrics?.contextWindow).toBe(8192);
  });
});

describe("readLlamaSseStream", () => {
  function createMockReader(chunks: string[]): ReadableStreamDefaultReader<Uint8Array> {
    const encoder = new TextEncoder();
    let index = 0;

    return {
      read: async () => {
        if (index >= chunks.length) return { done: true, value: undefined };
        const value = encoder.encode(chunks[index++]);
        return { done: false, value };
      },
      releaseLock: () => {},
      cancel: async () => {},
      closed: Promise.resolve(undefined),
    };
  }

  it("streams text, reasoning, and finalized tool calls", async () => {
    const sseLines = [
      'data: {"choices":[{"index":0,"delta":{"content":"Hello "}}]}\n\n',
      'data: {"choices":[{"index":0,"delta":{"reasoning_content":"Thinking... "}}]}\n\n',
      'data: {"choices":[{"index":0,"delta":{"tool_calls":[{"index":0,"function":{"name":"search","arguments":"{\\"q\\":\\"test\\"}"}}]}}]}\n\n',
      'data: {"choices":[{"index":0,"delta":{},"finish_reason":"tool_calls"}]}\n\n',
      "data: [DONE]\n\n",
    ];

    const reader = createMockReader(sseLines);
    const collected: StreamChunk[] = [];

    await readLlamaSseStream(reader, "qwen2.5:7b", 8192, (chunk) => {
      collected.push(chunk);
    });

    expect(collected.some((c) => c.content === "Hello ")).toBe(true);
    expect(collected.some((c) => c.reasoning === "Thinking... ")).toBe(true);

    const toolChunk = collected.find((c) => c.toolCalls && c.toolCalls.length > 0);
    expect(toolChunk).toBeDefined();
    expect(toolChunk?.toolCalls?.[0]).toEqual({ name: "search", args: { q: "test" } });
  });

  it("warns about a broken piece by its length and keeps the rest of the reply", async () => {
    const write = vi.spyOn(logger, "logRendererEvent").mockImplementation(() => {});
    const lines = ['data: {"secret plan\n\n', "data:\n\n", 'data: {"choices":[{"index":0,"delta":{"content":"ok"}}]}\n\n', "data: [DONE]\n\n"];
    const collected: StreamChunk[] = [];
    await readLlamaSseStream(createMockReader(lines), "m", 8192, (chunk) => {
      collected.push(chunk);
    });

    expect(collected.map((chunk) => chunk.content).filter(Boolean)).toEqual(["ok"]);
    expect(write.mock.calls).toEqual([["chat", "WARN", "skipped a broken piece of a reply", { chars: 13 }]]);
    write.mockRestore();
  });

  it("yields normalised chunks through sseToLlamaChunks", async () => {
    const sseLines = [
      'data: {"choices":[{"index":0,"delta":{"content":"Hi "}}]}\n\n',
      'data: {"choices":[{"index":0,"delta":{"content":"there"}}]}\n\n',
      'data: {"choices":[{"index":0,"delta":{},"finish_reason":"stop"}],"usage":{"prompt_tokens":5,"completion_tokens":2}}\n\n',
      "data: [DONE]\n\n",
    ];

    const reader = createMockReader(sseLines);
    const chunks = [];
    for await (const chunk of sseToLlamaChunks(reader)) {
      chunks.push(chunk);
    }

    expect(chunks.length).toBeGreaterThan(0);
    expect(chunks[0].message?.content).toBe("Hi ");
    expect(chunks[1].message?.content).toBe("there");
    expect(chunks[2].done).toBe(true);
    expect(chunks[2].prompt_eval_count).toBe(5);
  });

  it("hands over the prompt's progress as a chunk of its own", async () => {
    const reader = createMockReader([
      'data: {"choices":[{"finish_reason":null,"index":0,"delta":{"role":"assistant","content":null}}],"prompt_progress":{"total":5944,"cache":4440,"processed":4952,"time_ms":3735}}\n\n',
      'data: {"choices":[{"index":0,"delta":{"content":"Hi"}}]}\n\n',
      "data: [DONE]\n\n",
    ]);
    const chunks = [];
    for await (const chunk of sseToLlamaChunks(reader)) chunks.push(chunk);

    expect(chunks[0]).toEqual({ prompt_progress: { total: 5944, cache: 4440, processed: 4952, time_ms: 3735 } });
    expect(chunks[1].message?.content).toBe("Hi");
  });

  it("yields done: true and captures metrics when finish_reason and usage are split across chunks (llama-server behavior)", async () => {
    const sseLines = [
      'data: {"choices":[{"index":0,"delta":{"content":"Hi "}}]}\n\n',
      'data: {"choices":[{"index":0,"delta":{"content":"there"}}]}\n\n',
      'data: {"choices":[{"index":0,"delta":{},"finish_reason":"stop"}]}\n\n',
      'data: {"choices":[],"usage":{"prompt_tokens":120,"completion_tokens":45},"timings":{"prompt_per_second":250,"predicted_per_second":42.5,"predicted_ms":1058.8,"prompt_ms":480.2}}\n\n',
      "data: [DONE]\n\n",
    ];

    const reader = createMockReader(sseLines);
    const chunks = [];
    for await (const chunk of sseToLlamaChunks(reader)) {
      chunks.push(chunk);
    }

    expect(chunks.length).toBeGreaterThanOrEqual(3);
    const lastChunk = chunks[chunks.length - 1];
    expect(lastChunk.done).toBe(true);
    expect(lastChunk.prompt_eval_count).toBe(120);
    expect(lastChunk.eval_count).toBe(45);
    expect(lastChunk.timings?.predicted_per_second).toBe(42.5);
  });
});

describe("sseToLlamaChunks reads the same events however the bytes are cut", () => {
  const contentEvent = (content: string) => `data: ${JSON.stringify({ choices: [{ index: 0, delta: { content } }] })}`;

  /** Each reply text with the read that completed it, and how the stream ended. */
  async function readPieces(pieces: Uint8Array[]): Promise<string[]> {
    let reads = 0;
    const reader = {
      read: async () => {
        const value = pieces[reads++];
        return value ? { done: false, value } : { done: true, value: undefined };
      },
    } as ReadableStreamDefaultReader<Uint8Array>;
    const seen: string[] = [];
    try {
      for await (const chunk of sseToLlamaChunks(reader)) {
        if (chunk.message) seen.push(`${reads}:${chunk.message.content}`);
      }
      seen.push(`${reads}:end`);
    } catch {
      seen.push(`${reads}:lost`);
    }
    return seen;
  }

  /** The plain way: read everything received so far again after each piece. */
  function expectedOf(pieces: Uint8Array[]): string[] {
    const decoder = new TextDecoder();
    const seen: string[] = [];
    let received = "";
    let handled = 0;
    for (let reads = 1; reads <= pieces.length + 1; reads++) {
      const ended = reads > pieces.length;
      received += ended ? `${decoder.decode()}\n\n` : decoder.decode(pieces[reads - 1], { stream: true });
      const settled = received.endsWith("\r") ? received.slice(0, -1) : received;
      const events = settled.replace(/\r\n?/g, "\n").split("\n\n").slice(0, -1);
      for (const event of events.slice(handled)) {
        const dataLines = event.split("\n").filter((line) => line.startsWith("data:"));
        const data = dataLines.map((line) => line.slice(5).trimStart()).join("\n");
        if (data === "[DONE]") return [...seen, `${reads}:end`];
        try {
          seen.push(`${reads}:${JSON.parse(data).choices[0].delta.content}`);
        } catch {
          continue;
        }
      }
      handled = events.length;
    }
    return [...seen, `${pieces.length + 1}:lost`];
  }

  const encoder = new TextEncoder();

  it("at every pair of cuts, for each kind of line end", async () => {
    for (const lineEnd of ["\n", "\r\n", "\r"]) {
      const blankLine = lineEnd + lineEnd;
      const bytes = encoder.encode(`${contentEvent("é😀")}${blankLine}: note${lineEnd}data: x${blankLine}data: [DONE]${blankLine}`);
      const single = Array.from(bytes, (byte) => Uint8Array.of(byte));
      expect(await readPieces(single)).toEqual(expectedOf(single));
      for (let first = 0; first <= bytes.length; first++) {
        for (let second = first; second <= bytes.length; second += 3) {
          const pieces = [bytes.subarray(0, first), bytes.subarray(first, second), bytes.subarray(second)];
          expect(await readPieces(pieces)).toEqual(expectedOf(pieces));
        }
      }
    }
  });

  it("for random streams cut at random, whether finished or dropped", async () => {
    let seed = 0x2545f491;
    const random = (limit: number) => {
      seed ^= seed << 13;
      seed ^= seed >>> 17;
      seed ^= seed << 5;
      return (seed >>> 0) % limit;
    };
    const lineEnds = ["\n", "\r\n", "\r", "\n\n", "\r\n\r\n", "\r\r", "\n\r", "\n\r\n"];
    const lines = [
      contentEvent("one"),
      contentEvent("é€😀"),
      'data: {"choices":\ndata: [{"delta":{"content":"two lines"}}]}',
      'data: {"broken',
      ": note",
      "event: message",
      "",
    ];
    for (let round = 0; round < 2_000; round++) {
      let stream = "";
      for (let count = random(12); count > 0; count--) stream += lines[random(lines.length)] + lineEnds[random(lineEnds.length)];
      if (random(2)) stream += `\n\ndata: [DONE]${lineEnds[random(lineEnds.length)]}`;
      const bytes = encoder.encode(stream);
      const longest = 1 + random(60);
      const pieces: Uint8Array[] = [];
      for (let start = 0; start < bytes.length;) {
        const end = start + random(longest + 1);
        pieces.push(bytes.subarray(start, end));
        start = end;
      }
      expect(await readPieces(pieces), JSON.stringify(stream)).toEqual(expectedOf(pieces));
    }
  });

  it("reads a large event in small pieces in time that grows with its size, not its square", async () => {
    const content = "a".repeat(1024 * 1024);
    const bytes = encoder.encode(`${contentEvent(content)}\n\ndata: [DONE]\n\n`);
    const pieces: Uint8Array[] = [];
    for (let start = 0; start < bytes.length; start += 64) pieces.push(bytes.subarray(start, start + 64));

    const seen = await readPieces(pieces);
    expect(seen).toHaveLength(2);
    expect(seen[0].endsWith(`:${content}`)).toBe(true);
  }, 2_000);
});

describe("ggufErrorMessage", () => {
  it("reads the message out of llama-server's error object instead of printing [object Object]", () => {
    const body = JSON.stringify({ error: { code: 500, message: "Failed to parse tool call arguments", type: "server_error" } });
    expect(ggufErrorMessage(body, "Internal Server Error")).toBe("Failed to parse tool call arguments");
  });

  it("still accepts a plain string error", () => {
    expect(ggufErrorMessage(JSON.stringify({ error: "model not loaded" }), "Bad Request")).toBe("model not loaded");
  });

  it("falls back to the raw body, then the status text", () => {
    expect(ggufErrorMessage("upstream exploded", "Bad Gateway")).toBe("upstream exploded");
    expect(ggufErrorMessage("", "Bad Gateway")).toBe("Bad Gateway");
  });
});

describe("toLlamaMessages", () => {
  const history = [
    { role: "user", content: "read it" },
    { role: "assistant", content: "", tool_calls: [{ function: { name: "read_file", arguments: { path: "a.ts" } } }] },
    { role: "tool", content: "export const a = 1;" },
  ];

  it("adds the function type llama-server rejects a replayed tool call without", () => {
    const [, assistant] = toLlamaMessages(history);
    expect(assistant.tool_calls).toEqual([
      { type: "function", function: { name: "read_file", arguments: { path: "a.ts" } } },
    ]);
  });

  it("leaves messages without tool calls, and the input, untouched", () => {
    const converted = toLlamaMessages(history);
    expect(converted[0]).toBe(history[0]);
    expect(converted[2]).toBe(history[2]);
    expect(history[1].tool_calls?.[0]).not.toHaveProperty("type");
  });

  it("gives a blank assistant turn a space, since the server rejects one with neither content nor calls", () => {
    const [, blank, withCalls] = toLlamaMessages([
      { role: "user", content: "hi" },
      { role: "assistant", content: "", thinking: "hmm" },
      { role: "assistant", content: "", tool_calls: [{ function: { name: "x" } }] },
    ]);
    expect(blank).toMatchObject({ content: " ", reasoning_content: "hmm" });
    expect(withCalls.content).toBe("");
  });

  it("keeps a type that is already there", () => {
    const [call] = toLlamaMessages([{ tool_calls: [{ type: "function", function: { name: "x" } }] }])[0].tool_calls ?? [];
    expect(call).toEqual({ type: "function", function: { name: "x" } });
  });
});

describe("tool calls are delivered once", () => {
  const finish = [
    'data: {"choices":[{"index":0,"delta":{"tool_calls":[{"index":0,"function":{"name":"read_file","arguments":"{\\"path\\":\\"a.ts\\"}"}}]}}]}\n\n',
    'data: {"choices":[{"index":0,"delta":{"tool_calls":[{"index":1,"function":{"name":"search_files","arguments":"{\\"q\\":\\"x\\"}"}}]}}]}\n\n',
    'data: {"choices":[{"index":0,"delta":{},"finish_reason":"tool_calls"}]}\n\n',
    "data: [DONE]\n\n",
  ];

  function readerOf(chunks: string[]): ReadableStreamDefaultReader<Uint8Array> {
    const encoder = new TextEncoder();
    let index = 0;
    return {
      read: async () =>
        index >= chunks.length
          ? { done: true, value: undefined }
          : { done: false, value: encoder.encode(chunks[index++]) },
      releaseLock: () => {},
      cancel: async () => {},
      closed: Promise.resolve(undefined),
    } as ReadableStreamDefaultReader<Uint8Array>;
  }

  it("hands each call to readLlamaSseStream once, not again at [DONE]", async () => {
    const delivered: string[] = [];
    await readLlamaSseStream(readerOf(finish), "m", 8192, (chunk) => {
      for (const call of chunk.toolCalls ?? []) delivered.push(call.name);
    });

    expect(delivered).toEqual(["read_file", "search_files"]);
  });

  it("hands each call to sseToLlamaChunks once, not again at [DONE]", async () => {
    const delivered: string[] = [];
    for await (const chunk of sseToLlamaChunks(readerOf(finish))) {
      for (const call of chunk.message?.tool_calls ?? []) delivered.push(call.function.name);
    }

    expect(delivered).toEqual(["read_file", "search_files"]);
  });

  it("still delivers calls from a stream that ends without a finish reason", async () => {
    const delivered: string[] = [];
    for await (const chunk of sseToLlamaChunks(readerOf([finish[0], "data: [DONE]\n\n"]))) {
      for (const call of chunk.message?.tool_calls ?? []) delivered.push(call.function.name);
    }

    expect(delivered).toEqual(["read_file"]);
  });

  it("fails a stream that closes before the reply finished, as an engine that died mid-answer leaves it", async () => {
    const read = async (chunks: string[]) => {
      for await (const _ of sseToLlamaChunks(readerOf(chunks)));
    };
    const text = 'data: {"choices":[{"index":0,"delta":{"content":"Hel"}}]}\n\n';

    await expect(read([])).rejects.toThrow(/could not reach its model engine/);
    await expect(read([text])).rejects.toThrow(/could not reach its model engine/);
  });

  it("drainToolCalls empties the map it reads", () => {
    const pending = new Map([[0, { id: "", name: "read_file", argsString: "{}" }]]);

    expect(drainToolCalls(pending)).toHaveLength(1);
    expect(drainToolCalls(pending)).toHaveLength(0);
  });
});

describe("toLlamaMessages with images", () => {
  it("sends an image as an image_url part the server can read, typed from its bytes", () => {
    const [message] = toLlamaMessages([{ role: "user", content: "What is this?", images: ["iVBORw0KGgo="] }]);

    expect(message).not.toHaveProperty("images");
    expect(message.content).toEqual([
      { type: "text", text: "What is this?" },
      { type: "image_url", image_url: { url: "data:image/png;base64,iVBORw0KGgo=" } },
    ]);
  });

  it("keeps every image in order and tells a jpeg from a png", () => {
    const [message] = toLlamaMessages([{ role: "user", content: "Compare", images: ["/9j/4AAQ", "iVBORw0K"] }]);
    const urls = (message.content as unknown as { image_url?: { url: string } }[]).flatMap((part) => (part.image_url ? [part.image_url.url] : []));

    expect(urls).toEqual(["data:image/jpeg;base64,/9j/4AAQ", "data:image/png;base64,iVBORw0K"]);
  });

  it("leaves a message with no images exactly as it was", () => {
    const plain = { role: "user", content: "hi" };
    expect(toLlamaMessages([plain])[0]).toBe(plain);
  });

  it("drops an empty images list rather than sending it", () => {
    const [message] = toLlamaMessages([{ role: "user", content: "hi", images: [] }]);
    expect(message).toEqual({ role: "user", content: "hi" });
  });
});

describe("the gateway's own events", () => {
  const events = [
    'data: {"draggy_retry":{"attempt":1,"of":2,"retryAfterMs":4000}}\n\n',
    'data: {"choices":[{"index":0,"delta":{"content":"Hi"}}]}\n\n',
    'data: {"provider_state":{"instanceId":"anthropic","state":{"signature":"s1"}}}\n\n',
    'data: {"error":{"kind":"provider-rate-limited","status":429,"message":"Rate limited","retryAfter":30}}\n\n',
    "data: [DONE]\n\n",
  ];

  function readerOf(chunks: string[]): ReadableStreamDefaultReader<Uint8Array> {
    const encoder = new TextEncoder();
    let index = 0;
    return {
      read: async () =>
        index >= chunks.length
          ? { done: true, value: undefined }
          : { done: false, value: encoder.encode(chunks[index++]) },
      releaseLock: () => {},
      cancel: async () => {},
      closed: Promise.resolve(undefined),
    } as ReadableStreamDefaultReader<Uint8Array>;
  }

  it("reach readLlamaSseStream's caller in order, beside the text", async () => {
    const seen: StreamChunk[] = [];
    await readLlamaSseStream(readerOf(events), "m", 8192, (chunk) => void seen.push(chunk));

    expect(seen[0].retry).toEqual({ attempt: 1, of: 2, retryAfterMs: 4000 });
    expect(seen[1].content).toBe("Hi");
    expect(seen[2].providerState).toEqual({ instanceId: "anthropic", state: { signature: "s1" } });
    expect(seen[3].error).toEqual({ kind: "provider-rate-limited", status: 429, message: "Rate limited", retryAfter: 30 });
    expect(seen.at(-1)?.done).toBe(true);
  });

  it("reach sseToLlamaChunks's caller in order, beside the text", async () => {
    const seen = [];
    for await (const chunk of sseToLlamaChunks(readerOf(events))) seen.push(chunk);

    expect(seen[0].retry).toEqual({ attempt: 1, of: 2, retryAfterMs: 4000 });
    expect(seen[0].message).toBeUndefined();
    expect(seen[1].message?.content).toBe("Hi");
    expect(seen[2].provider_state).toEqual({ instanceId: "anthropic", state: { signature: "s1" } });
    expect(seen[3].error?.kind).toBe("provider-rate-limited");
    expect(seen.at(-1)?.done).toBe(true);
  });
});

describe("readFailure", () => {
  it("reads a provider's failure by its kind, keeping the provider's own words", () => {
    const body = JSON.stringify({
      error: { kind: "provider-rate-limited", status: 429, message: "Rate limited", providerMessage: "Slow down", resetsAt: "12:00" },
    });
    expect(readFailure(body, "Too Many Requests")).toEqual({
      error: "Slow down",
      kind: "provider-rate-limited",
      params: { status: "429", resetsAt: "12:00" },
    });
  });

  it("reads llama-server's own errors exactly as before, with no kind", () => {
    const body = JSON.stringify({ error: { code: 500, message: "Failed to parse tool call arguments", type: "server_error" } });
    expect(readFailure(body, "Internal Server Error")).toEqual({ error: "Failed to parse tool call arguments" });
    expect(readFailure("", "Bad Gateway")).toEqual({ error: "Bad Gateway" });
  });
});
