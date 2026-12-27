// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { defaultSettings } from "../app/settings";
import { applyDelta, deltaBetween } from "../remote/delta";
import { createRemoteHost, type HostDeps } from "../remote/host";
import type { RemoteChatPatch } from "../remote/protocol";
import { applyPatch, type OpenChat } from "../remote/ui/useRemote";
import type { ChatSession, Message, RemoteCall, SearchStep } from "../types";

const workspaces = ["default", "project"].map((kind) => ({
  id: kind, name: kind, kind, rootPath: "/w", permissionMode: "ask", settings: {}, grants: [],
}));

/** What the encrypted link does to a value. */
const overLink = <Value>(value: Value): Value => JSON.parse(JSON.stringify(value)) as Value;

const question = { id: "u", role: "user", content: "Fix the parser" } as Message;
const reply = (patch: Partial<Message> = {}) => ({ id: "a", role: "assistant", content: "", steps: [], ...patch }) as Message;
const step = (id: string, patch: Partial<SearchStep> = {}) => ({ id, type: "command", content: "", ...patch }) as SearchStep;

function world(first: Message[] = [question, reply()]) {
  const chatOf = (id: string, messages: Message[]) =>
    ({ id, title: "Parser", workspaceId: "project", messages, updatedAt: 1 }) as ChatSession;
  const sessions = new Map([["c1", chatOf("c1", first)], ["c2", chatOf("c2", [{ ...question, content: "Other" }])]]);
  const sent = new Map<string, RemoteChatPatch[]>();
  const held = new Map<string, OpenChat>();
  const receive = (deviceId: string, patch: RemoteChatPatch) => {
    sent.set(deviceId, [...(sent.get(deviceId) ?? []), overLink(patch)]);
    held.set(deviceId, applyPatch(held.get(deviceId) ?? null, overLink(patch)));
  };
  window.draggy = {
    remote: {
      reply: async ({ deviceId, value }: { deviceId: string; value: unknown }) => {
        if (value) receive(deviceId, value as RemoteChatPatch);
      },
      push: async ({ deviceId, name, value }: { deviceId: string; name: string; value: unknown }) => {
        if (name === "chat") receive(deviceId, value as RemoteChatPatch);
      },
    },
  } as unknown as typeof window.draggy;
  const deps = {
    store: { sessions: [], getSession: (id: string) => sessions.get(id), updateSession: vi.fn() },
    runs: { running: ["c1"], queues: {} },
    workspaces,
    settings: defaultSettings,
    model: "gemma",
  } as unknown as HostDeps;
  const host = createRemoteHost(() => deps);
  return {
    host,
    /** Leaves the first chat on disk, and returns what finishes reading it. */
    unload() {
      const loaded = sessions.get("c1")!;
      sessions.set("c1", { ...loaded, unloaded: true });
      let finish = () => {};
      const read = new Promise<boolean>((resolve) => {
        finish = () => {
          sessions.set("c1", loaded);
          resolve(true);
        };
      });
      deps.store.loadChat = (() => read) as unknown as typeof deps.store.loadChat;
      return finish;
    },
    open: (deviceId: string, args: object = { deltas: true }, chatId = "c1") =>
      host.handle({ deviceId, id: 1, name: "chats.open", args: { chatId, ...args } } as RemoteCall),
    /** Shows new messages to the host and lets every device receive them. */
    show(...messages: Message[]) {
      sessions.set("c1", { ...sessions.get("c1")!, messages });
      host.sync();
      vi.runAllTimers();
    },
    held: (deviceId: string) => held.get(deviceId)!,
    last: (deviceId: string) => sent.get(deviceId)!.at(-1)!,
    count: (deviceId: string) => sent.get(deviceId)!.length,
  };
}

beforeEach(() => void vi.useFakeTimers());
afterEach(() => void vi.useRealTimers());

describe("updates of an open chat", () => {
  it("sends only the text a reply gained", async () => {
    const { open, show, last, held } = world([question, reply({ content: "Hello" })]);
    await open("phone");
    show(question, reply({ content: "Hello, wor" }));
    show(question, reply({ content: "Hello, world" }));
    expect(last("phone")).toMatchObject({ messages: [], deltas: [["a", { fields: [["content", { append: "ld" }]] }]] });
    expect(last("phone")).not.toHaveProperty("order");
    expect(held("phone").messages.at(-1)!.content).toBe("Hello, world");
  });

  it("sends only the output a running step gained", async () => {
    const done = step("s1", { stdout: "x".repeat(5000), isComplete: true });
    const { open, show, last, held } = world([question, reply({ steps: [done, step("s2", { stdout: "one\n" })] })]);
    await open("phone");
    show(question, reply({ steps: [done, step("s2", { stdout: "one\ntwo\n" })] }));
    expect(JSON.stringify(last("phone")).length).toBeLessThan(500);
    expect(held("phone").messages.at(-1)!.steps!.map((one) => one.stdout!.length)).toEqual([5000, 8]);
  });

  it("keeps a device equal to one that gets whole messages on every tick of an agent turn", async () => {
    const { open, show, held, count } = world();
    await open("phone");
    await open("old", {});
    let steps: SearchStep[] = [];
    let message = reply();
    const tick = (patch: Partial<Message>) => {
      message = { ...message, ...patch };
      show(question, message);
      expect(held("phone")).toEqual(held("old"));
    };
    const tickSteps = (next: SearchStep[]) => tick({ steps: (steps = next) });
    for (let round = 0; round < 12; round++) {
      const settled = steps;
      tickSteps([...settled, step(`load${round}`, { type: "loading", prompt: { done: round } as never })]);
      // The loading row goes away and another kind of step takes its place.
      tickSteps([...settled, step(`think${round}`, { type: "thinking", content: "Look" })]);
      tickSteps([...settled, step(`think${round}`, { type: "thinking", content: "Look closer 😀" })]);
      const thought = [...settled, step(`think${round}`, { type: "thinking", content: "Look closer 😀 now", isComplete: true, thoughtTime: 2 })];
      tick({ content: `Round ${round}`, thinkingContent: "Look closer" });
      tickSteps([...thought, step(`call${round}`, { type: "tool_call", liveArgs: { entries: [], invalid: false, complete: false } })]);
      tickSteps([...thought, step(`run${round}`, { stdout: "" })]);
      tickSteps([...thought, step(`run${round}`, { stdout: "out\n".repeat(9000) })]);
      // Past the length a phone is sent, where the text stops growing and ends in a mark.
      tickSteps([...thought, step(`run${round}`, { stdout: "out\n".repeat(11_000) })]);
      tickSteps([...thought, step(`run${round}`, { stdout: "out\n".repeat(12_000), isComplete: true, failed: round % 2 === 0 })]);
      const child = (count: number) =>
        step(`child${round}`, { type: "subagent", subagent: { status: "running", steps: Array.from({ length: count }, (_, at) => step(`n${at}`, { content: "nested" })) } as never });
      tickSteps([...steps, child(1)]);
      tickSteps([...steps.slice(0, -1), child(3)]);
    }
    // Removed from the middle, reordered, emptied, then the ending with a version of the reply.
    tickSteps(steps.filter((_, index) => index !== 1));
    tickSteps([...steps].reverse());
    tickSteps([]);
    tick({ content: "Rewritten", thinkingContent: null });
    tick({ steps: undefined, failed: true, error: "offline" });
    tick({ failed: undefined, error: undefined, versions: [{ content: "first" }, { content: "second" }], currentVersionIndex: 1 });
    show(question);
    expect(held("phone")).toEqual(held("old"));
    show(question, message, { ...question, id: "u2" }, reply({ id: "a2" }));
    expect(held("phone")).toEqual(held("old"));
    expect(count("phone")).toBeGreaterThan(130);
  });

  it("sends rewritten text whole, never as an addition", async () => {
    const { open, show, last, held } = world([question, reply({ content: "Hello there" })]);
    await open("phone");
    for (const content of ["Hello", "Goodbye", ""]) {
      show(question, reply({ content }));
      expect(last("phone").deltas).toEqual([["a", { fields: [["content", { set: content }]], removed: [] }]]);
      expect(held("phone").messages.at(-1)!.content).toBe(content);
    }
  });

  it("sends the whole message when the device does not hold it", async () => {
    const { open, show, last } = world([question]);
    await open("phone");
    show(question, reply({ content: "Hi" }));
    expect(last("phone")).toMatchObject({ order: ["u", "a"], messages: [{ id: "a", content: "Hi" }] });
    expect(last("phone")).not.toHaveProperty("deltas");
  });

  it("says nothing when only what stays on this computer changed", async () => {
    const { open, show, count } = world([question, reply({ content: "Hi" })]);
    await open("phone");
    show(question, reply({ content: "Hi" }));
    const before = count("phone");
    show(question, reply({ content: "Hi", toolResults: ["raw"] }));
    expect(count("phone")).toBe(before);
  });

  it("starts from the whole chat again after a dropped link", async () => {
    const { host, open, show, last, held } = world([question, reply({ content: "One" })]);
    await open("phone");
    show(question, reply({ content: "One two" }));
    host.keep([], ["phone"]);
    show(question, reply({ content: "One two three" }));
    expect(held("phone").messages.at(-1)!.content).toBe("One two");
    await open("phone");
    expect(last("phone")).toMatchObject({ order: ["u", "a"], messages: [{ id: "u" }, { content: "One two three" }] });
    expect(last("phone")).not.toHaveProperty("base");
    show(question, reply({ content: "One two three four" }));
    expect(last("phone").base).toBeDefined();
    expect(held("phone").messages.at(-1)!.content).toBe("One two three four");
  });

  it("starts from the whole chat again when the device comes back from another one", async () => {
    const { open, show, last, held } = world([question, reply({ content: "One" })]);
    await open("phone");
    await open("phone", { deltas: true }, "c2");
    expect(held("phone").messages.map(({ content }) => content)).toEqual(["Other"]);
    show(question, reply({ content: "One two" }));
    await open("phone");
    expect(last("phone").messages).toHaveLength(2);
    expect(held("phone").messages.at(-1)!.content).toBe("One two");
  });

  it("answers with the whole chat when another one was opened while it was read", async () => {
    const { open, unload, last } = world([question, reply({ content: "One" })]);
    const finish = unload();
    const first = open("phone");
    await open("phone", { deltas: true }, "c2");
    finish();
    await first;
    expect(last("phone")).toMatchObject({ order: ["u", "a"], messages: [{ content: "Fix the parser" }, { content: "One" }] });
    expect(last("phone")).not.toHaveProperty("base");
  });

  it("works out each device's changes from what that device holds", async () => {
    const { open, show, last, held } = world([question, reply({ content: "One" })]);
    await open("phone");
    show(question, reply({ content: "One two" }));
    await open("laptop");
    const joined = last("laptop").revision;
    show(question, reply({ content: "One two three" }));
    expect(last("laptop").base).toBe(joined);
    expect(last("phone").base).not.toBe(joined);
    expect(held("phone")).toEqual(held("laptop"));
    // One reads the chat again while the other keeps its place.
    await open("phone");
    show(question, reply({ content: "One two three four" }));
    expect(held("phone")).toEqual(held("laptop"));
    expect(held("phone").messages.at(-1)!.content).toBe("One two three four");
  });

  it("sends whole messages to an interface that did not ask for deltas", async () => {
    const { open, show, last } = world([question, reply({ content: "One" })]);
    for (const args of [{}, { deltas: "yes" }]) {
      await open("old", args);
      show(question, reply({ content: "One two", steps: [step("s1")] }));
      expect(Object.keys(last("old")).sort()).toEqual(["chat", "messages", "order"]);
      expect(last("old")).toMatchObject({ order: ["u", "a"], messages: [{ id: "a", content: "One two", steps: [{ id: "s1" }] }] });
      show(question, reply({ content: "One" }));
    }
  });
});

describe("deltaBetween", () => {
  it("never cuts a character in two", () => {
    const [half, whole] = ["Hi \ud83d", "Hi \ud83d\ude00"];
    expect(deltaBetween(half, whole)).toEqual({ set: whole });
  });

  it("carries keys that objects inherit", () => {
    const next = JSON.parse('{"__proto__":{"a":1},"constructor":"b"}') as object;
    const built = applyDelta({}, overLink(deltaBetween({}, next)!)) as object;
    expect(Object.keys(built)).toEqual(["__proto__", "constructor"]);
    expect(Object.getPrototypeOf(built)).toBe(Object.prototype);
  });

  it("rebuilds any value from any other", () => {
    let seed = 7;
    const pick = (below: number) => (seed = (seed * 48_271) % 2_147_483_647) % below;
    const random = (depth: number): unknown => {
      const kind = pick(depth ? 7 : 5);
      if (kind < 2) return "abab".slice(0, pick(5));
      if (kind < 5) return [null, true, pick(3)][kind - 2];
      const values = Array.from({ length: pick(4) }, () => random(depth - 1));
      return kind === 5 ? values : Object.fromEntries(values.map((value) => [["a", "b", "c", "d"][pick(4)], value]));
    };
    for (let round = 0; round < 20_000; round++) {
      const [held, next] = [random(3), random(3)];
      const before = JSON.stringify(held);
      const delta = deltaBetween(held, next);
      expect(delta ? applyDelta(held, overLink(delta)) : held).toStrictEqual(next);
      expect(JSON.stringify(held)).toBe(before);
    }
  });
});
