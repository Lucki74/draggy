// @vitest-environment jsdom
import { afterEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, renderHook } from "@testing-library/react";
import { onlyGrew, setLiveSession, settleLiveSessions, useLiveMessage } from "../app/liveSessions";
import type { ChatSession, Message, SearchStep } from "../types";

afterEach(() => {
  cleanup();
  settleLiveSessions([]);
});

const step = (fields: Partial<SearchStep> = {}) => ({ id: "step", type: "thinking", status: "running", content: "Hm", ...fields }) as SearchStep;
const reply = (fields: Partial<Message> = {}): Message => ({ id: "reply", role: "assistant", content: "Hel", ...fields });
const chat = (message: Message, fields: Partial<ChatSession> = {}): ChatSession => ({
  id: "chat",
  title: "Chat",
  updatedAt: 1,
  isGenerating: true,
  messages: [{ id: "ask", role: "user", content: "Hi" }, message],
  ...fields,
});

describe("telling growth from change", () => {
  const steps = [step()];

  it("takes longer text in a reply, a step or a subagent as growth", () => {
    expect(onlyGrew(chat(reply()), chat(reply({ content: "Hello" }), { updatedAt: 2 }))).toBe(true);
    expect(onlyGrew(chat(reply({ steps })), chat(reply({ steps: [step({ content: "Hmm" })] })))).toBe(true);
    const nested = (content: string) => [step({ subagent: { steps: [step({ content })] } as unknown as SearchStep["subagent"] })];
    expect(onlyGrew(chat(reply({ steps: nested("a") })), chat(reply({ steps: nested("ab") })))).toBe(true);
  });

  it("takes more output of a running command as growth, also inside a subagent", () => {
    const command = (stdout?: string) => step({ type: "command", stdout, isComplete: false });
    const nested = (stdout: string) => step({ subagent: { steps: [command(stdout)] } as unknown as SearchStep["subagent"] });
    expect(onlyGrew(chat(reply({ steps: [command("a")] })), chat(reply({ steps: [command("ab")] })))).toBe(true);
    expect(onlyGrew(chat(reply({ steps: [nested("a")] })), chat(reply({ steps: [nested("ab")] })))).toBe(true);
    expect(onlyGrew(chat(reply({ steps: [command()] })), chat(reply({ steps: [command("a")] })))).toBe(false);
  });

  it("takes the end of a command as a change, whatever it printed last", () => {
    const running = step({ type: "command", stdout: "a", isComplete: false });
    const before = chat(reply({ steps: [running] }));
    const ends: Partial<SearchStep>[] = [{ isComplete: true }, { isComplete: true, failed: true }, { isComplete: true, type: "error" }];
    for (const end of ends) expect(onlyGrew(before, chat(reply({ steps: [{ ...running, stdout: "ab", ...end }] })))).toBe(false);
  });

  it("takes anything else as a change", () => {
    const before = chat(reply({ steps }));
    expect(onlyGrew(before, chat(reply({ steps: [step({ status: "complete" } as Partial<SearchStep>)] })))).toBe(false);
    expect(onlyGrew(before, chat(reply({ steps: [...steps, step({ id: "next" })] })))).toBe(false);
    expect(onlyGrew(before, { ...before, isGenerating: false })).toBe(false);
    expect(onlyGrew(before, { ...before, title: "Renamed" })).toBe(false);
    expect(onlyGrew(before, { ...before, messages: before.messages.slice(1) })).toBe(false);
  });

  it("takes the first characters of a reply as a change, since they bring it into view", () => {
    expect(onlyGrew(chat(reply({ content: "" })), chat(reply()))).toBe(false);
  });
});

describe("the live reply", () => {
  it("renders the row that grew and leaves the others alone", () => {
    const shown = chat(reply());
    const other = vi.fn();
    const live = renderHook(() => useLiveMessage("chat", shown.messages[1], 1));
    renderHook(() => other(useLiveMessage("chat", shown.messages[0], 0)));
    act(() => setLiveSession({ ...shown, messages: [shown.messages[0], reply({ content: "Hello" })] }));

    expect(live.result.current.content).toBe("Hello");
    expect(other).toHaveBeenCalledTimes(1);
  });

  it("finds a message that moved, and falls back to the one given when it is gone", () => {
    const shown = chat(reply());
    const live = renderHook(() => useLiveMessage("chat", shown.messages[1], 1));
    act(() => setLiveSession({ ...shown, messages: [reply({ content: "Moved" })] }));
    expect(live.result.current.content).toBe("Moved");
    act(() => setLiveSession({ ...shown, messages: [] }));
    expect(live.result.current.content).toBe("Hel");
  });
});
