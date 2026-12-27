// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, fireEvent, render, screen, within } from "@testing-library/react";
import App from "../App";
import { SETTINGS_KEY } from "../storage";
import { registerTool, type ToolSpec } from "../tools/registry";
import { clearFakeDraggyApi, installFakeDraggyApi } from "./helpers/draggyApi";
import { FIRST_LOAD } from "./helpers/waits";

/** The keys, the composer, the task manager and the loop together, with only the engine and the commands faked. */

const MAC = "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/605.1.15 (KHTML, like Gecko)";
const SEND_NOW = { metaKey: true, shiftKey: true };

interface Asked {
  question: string;
  signal: AbortSignal;
  write: (delta: Record<string, unknown>) => void;
  end: (reason: string) => void;
}

const asked: Asked[] = [];
/** A question the engine answers with an error. */
const REFUSED = "Refused question";

/** An engine that answers with what a test writes, and goes on until its reader leaves. */
async function engine(url: string, init?: RequestInit): Promise<Response> {
  if (!String(url).endsWith("chat")) throw new TypeError(`no answer from ${url}`);
  const body = JSON.parse(String(init!.body)) as { stream?: boolean; messages: { role: string; content: string }[] };
  // The composer counts what a turn would hold, which is no turn.
  if (!body.stream) return Response.json({ choices: [{ message: { content: "" } }], usage: { prompt_tokens: 10, completion_tokens: 1 } });
  const question = body.messages.filter((message) => message.role === "user").at(-1)!.content;
  if (question.includes(REFUSED)) return Response.json({ error: { message: "the engine refused" } }, { status: 400 });
  const signal = init!.signal!;
  const encoder = new TextEncoder();
  const stream = new ReadableStream<Uint8Array>({
    start(controller) {
      signal.addEventListener("abort", () => controller.error(new DOMException("stopped", "AbortError")));
      const send = (delta: Record<string, unknown>, finish_reason: string | null) =>
        controller.enqueue(encoder.encode(`data: ${JSON.stringify({ choices: [{ delta, finish_reason }] })}\n\n`));
      const end = (reason: string) => {
        send({}, reason);
        controller.close();
      };
      asked.push({ question, signal, write: (delta) => send(delta, null), end });
    },
  });
  return new Response(stream, { status: 200 });
}

const field = () => document.querySelector("form textarea") as HTMLTextAreaElement;
const settle = (wait = 60) => act(async () => new Promise((resolve) => setTimeout(resolve, wait)));

async function type(line: string, keys: { metaKey?: boolean; shiftKey?: boolean } = {}) {
  fireEvent.change(field(), { target: { value: line } });
  await act(async () => fireEvent.keyDown(field(), { key: "Enter", ...keys }));
  await settle();
}

/** Writes a sentence word by word, with the pauses the screen updates in. */
async function say(turn: Asked, sentence: string) {
  for (const word of sentence.split(/(?<= )/)) {
    await act(async () => turn.write({ content: word }));
    await settle();
  }
}

const openChat = async (title: RegExp) => {
  const sidebar = within(document.querySelector("[data-region='sidebar']") as HTMLElement);
  await act(async () => fireEvent.click(sidebar.getAllByText(title)[0]));
  await settle();
};
const shown = () => document.querySelector("[data-region='transcript']")?.textContent ?? "";

describe("send now in the running app", () => {
  beforeEach(async () => {
    asked.length = 0;
    Object.defineProperty(window.navigator, "userAgent", { value: MAC, configurable: true });
    localStorage.setItem(SETTINGS_KEY, JSON.stringify({ modelName: "qwen3:8b", language: "en" }));
    vi.stubGlobal("fetch", engine);
    installFakeDraggyApi();
    const bridge = window.draggy as unknown as { gguf: Record<string, unknown> };
    const model = { filename: "qwen3:8b", contextLength: 32768, blockCount: 32, architecture: "gguf", fileType: 0, capabilities: ["tools"] };
    bridge.gguf = Object.assign(Object.create(bridge.gguf), {
      status: async () => ({ running: true, model: "qwen3:8b", contextSize: 32768 }),
      listModels: async () => [model],
      start: async () => ({ success: true }),
    });
    render(<App />);
    await screen.findByRole("radio", { name: "Chat" }, FIRST_LOAD);
    await settle();
  });

  afterEach(() => {
    cleanup();
    clearFakeDraggyApi();
    vi.unstubAllGlobals();
    localStorage.clear();
    delete (window.navigator as { userAgent?: string }).userAgent;
  });

  /** The first turn was cut and the newest one asks this. */
  function expectReplacedBy(question: string) {
    expect(asked[0].signal.aborted).toBe(true);
    expect(asked).toHaveLength(2);
    expect(asked[1].question).toContain(question);
    expect(asked[1].signal.aborted).toBe(false);
  }

  it("cuts a reply being written and keeps its words", async () => {
    await type("First question");
    await say(asked[0], "Half an answer so far");
    await type("Second question", SEND_NOW);
    expectReplacedBy("Second question");
    expect(shown()).toMatch(/First question.*Half an answer.*Stopped.*Second question/);
  });

  it("cuts a turn that has said nothing yet", async () => {
    await type("First question");
    await type("Second question", SEND_NOW);
    expectReplacedBy("Second question");
  });

  it("does not wait for a tool that never ends", async () => {
    let toolSignal: AbortSignal | undefined;
    const endless: ToolSpec = {
      name: "endless_tool",
      group: "web",
      description: "Never answers.",
      parameters: {},
      required: [],
      usage: "endless_tool",
      run: (_args, context) => {
        toolSignal = context.signal;
        return new Promise(() => {});
      },
    };
    registerTool(endless);
    await type("First question");
    await act(async () => {
      asked[0].write({ tool_calls: [{ index: 0, id: "call_0", function: { name: "endless_tool", arguments: "{}" } }] });
      asked[0].end("tool_calls");
    });
    await vi.waitFor(() => expect(toolSignal).toBeDefined());

    await type("Second question", SEND_NOW);

    expect(toolSignal?.aborted).toBe(true);
    expect(asked).toHaveLength(2);
    expect(asked[1].question).toContain("Second question");
  });

  it("is not put behind another chat that waits for the engine", async () => {
    await type("First question");
    await say(asked[0], "Half an answer so far");
    await act(async () => fireEvent.click(screen.getAllByRole("button", { name: /New chat/i })[0]));
    await settle();
    await type("Other chat");
    expect(asked).toHaveLength(1);

    await openChat(/First question/);
    await type("Second question", SEND_NOW);
    expectReplacedBy("Second question");
  });

  it("sends a note that waits for the next turn, from its button", async () => {
    await type("First question");
    await say(asked[0], "Half an answer so far");
    await type("Queued question", { metaKey: true });
    await type("A note for later");
    expect(asked).toHaveLength(1);

    const note = document.querySelector("form li[data-steer]") as HTMLElement;
    await act(async () => fireEvent.click(within(note).getByRole("button", { name: "Send now" })));
    await settle();

    expectReplacedBy("A note for later");
    expect(document.querySelector("form li[data-steer]")).toBeNull();
    expect(document.querySelector("form li")?.getAttribute("aria-label")).toBe("1. Queued question");
  });

  describe("the row of ways to send", () => {
    const row = () => screen.queryByRole("button", { name: /^Add to the queue/ });

    it("is there while a reply is made and gone once it ends", async () => {
      expect(row()).toBeNull();
      await type("First question");
      expect(row()).not.toBeNull();
      await say(asked[0], "The whole answer");
      expect(row()).not.toBeNull();

      await act(async () => asked[0].end("stop"));
      await vi.waitFor(() => expect(row()).toBeNull());
      await vi.waitFor(() => expect(shown()).toContain("The whole answer"));
      // With nothing waiting either, no empty strip is left above the field.
      expect(screen.queryByRole("region", { name: "Queued messages" })).toBeNull();
    });

    it("goes when the reply is stopped", async () => {
      await type("First question");
      await say(asked[0], "Half an answer");
      await act(async () => fireEvent.click(screen.getByRole("button", { name: /^Stop/ })));
      await settle();
      expect(row()).toBeNull();
    });

    it("goes when the reply fails", async () => {
      await type(REFUSED);
      await vi.waitFor(() => expect(shown()).toContain("the engine refused"));
      expect(row()).toBeNull();
    });

    it("is not in a chat whose message waits behind another chat's reply", async () => {
      await type("First question");
      await say(asked[0], "Half an answer");
      await act(async () => fireEvent.click(screen.getAllByRole("button", { name: /New chat/i })[0]));
      await settle();
      expect(row()).toBeNull();
      await type("Other chat");
      expect(row()).toBeNull();

      await act(async () => asked[0].end("stop"));
      await vi.waitFor(() => expect(asked).toHaveLength(2));
      await settle();
      expect(row()).not.toBeNull();
    });
  });
});
