// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import App from "../App";
import { runAgentTurn, type AgentResult } from "../agent/agentLoop";
import { askForChatName } from "../agent/askName";
import { setPendingPersona } from "../chat/personas";
import { SETTINGS_KEY } from "../storage";
import type { ChatSession, Message } from "../types";
import { titleFromContent } from "../utils";
import { clearFakeDraggyApi, installFakeDraggyApi, type FakeApi } from "./helpers/draggyApi";

vi.mock("../agent/agentLoop", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../agent/agentLoop")>()),
  runAgentTurn: vi.fn(),
}));
vi.mock("../agent/askName", () => ({ askForChatName: vi.fn() }));

/** A chat gets its short name once, after its first answer, in the whole app and under both runtimes. */

const MODEL = "qwen3:8b";
const QUESTION = "I have three days in Lisbon with two kids and no car. What should we see first?";
const ANSWER = "With kids in Lisbon, start at the Oceanarium.";
const FIRST_NAME = titleFromContent(QUESTION, "New chat");
const metrics = { promptTokens: 900, responseTokens: 60, promptMs: 1, responseMs: 1000, loadMs: 0, totalMs: 1, tokensPerSecond: 60, timeToFirstTokenMs: 1, contextWindow: 8192, model: MODEL, gpuPercent: null };
const answered = (change: Partial<AgentResult> = {}): AgentResult => ({
  content: ANSWER,
  textContent: ANSWER,
  steps: [],
  metrics,
  outOfContext: false,
  loops: 1,
  exhausted: false,
  aborted: false,
  toolCalls: {},
  ...change,
});

let api: FakeApi;
let give: (name: string | null) => void;
let signal: AbortSignal | undefined;

beforeEach(() => {
  signal = undefined;
  vi.mocked(runAgentTurn).mockReset().mockResolvedValue(answered());
  vi.mocked(askForChatName)
    .mockReset()
    .mockImplementation((_input, _chat, _exchange, stop) => {
      signal = stop;
      return new Promise((resolve) => (give = resolve));
    });
});

afterEach(() => {
  cleanup();
  clearFakeDraggyApi();
  localStorage.clear();
});

async function open(settings: Record<string, unknown> = {}) {
  localStorage.setItem(SETTINGS_KEY, JSON.stringify({ modelName: MODEL, language: "en", ...settings }));
  api = installFakeDraggyApi();
  render(<App />);
  await screen.findByRole("radio", { name: "Chat" });
  await act(async () => new Promise((resolve) => setTimeout(resolve, 50)));
}

async function send(text: string) {
  const composer = document.querySelector("form textarea") as HTMLTextAreaElement;
  fireEvent.change(composer, { target: { value: text } });
  await act(async () => fireEvent.submit(composer.closest("form") as HTMLFormElement));
}

const sidebar = () => document.querySelector<HTMLElement>("[data-region='sidebar']")!;
const row = (name: string) => sidebar()?.textContent?.includes(name) ?? false;
const settle = () => act(async () => new Promise((resolve) => setTimeout(resolve, 80)));
const asking = () => waitFor(() => expect(askForChatName).toHaveBeenCalledTimes(1));

describe("the name of a new chat", () => {
  it("changes once after the first answer, and nothing of the request reaches the chat", async () => {
    await open();
    await send(QUESTION);
    await asking();
    expect(row(FIRST_NAME)).toBe(true);
    await act(async () => give("Lisbon Kids Trip"));
    expect(row("Lisbon Kids Trip")).toBe(true);
    expect(row(FIRST_NAME)).toBe(false);
    const [input, , exchange] = vi.mocked(askForChatName).mock.calls[0];
    expect(input.messages.map((message) => message.role)).toEqual(["user", "assistant"]);
    expect(exchange).toMatchObject({ question: QUESTION, answer: ANSWER, model: MODEL });

    await send("And on a rainy day?");
    await settle();
    expect(askForChatName).toHaveBeenCalledTimes(1);
    expect(vi.mocked(runAgentTurn).mock.calls[1][0].messages.map((message) => message.textContent || message.content)).toEqual([QUESTION, ANSWER, "And on a rainy day?"]);
  });

  it("stays when the model gave none that is better", async () => {
    await open();
    await send(QUESTION);
    await asking();
    await act(async () => give(null));
    expect(row(FIRST_NAME)).toBe(true);
  });

  it("gives way to the next message, and is not asked for again", async () => {
    await open();
    await send(QUESTION);
    await asking();
    vi.mocked(runAgentTurn).mockImplementation(() => new Promise(() => {}));
    await send("And on a rainy day?");
    expect(signal?.aborted).toBe(true);
    await act(async () => give("Lisbon Kids Trip"));
    await settle();
    expect(row(FIRST_NAME)).toBe(true);
    expect(askForChatName).toHaveBeenCalledTimes(1);
  });

  it("is asked for with the chat's persona, so the engine finds the prompt it has read", async () => {
    const persona = { id: "p1", name: "Guide", instructions: "Speak like a tour guide.", model: "", voice: "", toolsOff: ["web"] };
    setPendingPersona("blank-default", "p1");
    await open({ personas: [persona] });
    await send(QUESTION);
    await asking();
    const [input] = vi.mocked(askForChatName).mock.calls[0];
    expect(input.settings.customInstructions).toContain(persona.instructions);
    expect(input.environment.webMode).toBe("off");
  });

  it("is asked for with the instructions of the chat's project", async () => {
    await open();
    await act(async () => within(sidebar()).getByRole("button", { name: "New project" }).click());
    fireEvent.change(screen.getByRole("textbox", { name: "Name" }), { target: { value: "Lisbon" } });
    await act(async () => screen.getByRole("button", { name: "Save" }).click());
    await act(async () => screen.getByRole("button", { name: "Add instruction" }).click());
    fireEvent.change(screen.getByRole("textbox", { name: "Instructions" }), { target: { value: "Think of the kids." } });
    await act(async () => screen.getByRole("button", { name: "Save" }).click());
    await send(QUESTION);
    await asking();
    const [input] = vi.mocked(askForChatName).mock.calls[0];
    expect(input.settings.projectInstructions).toBe("Think of the kids.");
    expect(input.workspaceId).not.toBe("default");
  });

  it("never replaces a name typed while the request runs", async () => {
    await open();
    await send(QUESTION);
    await asking();
    fireEvent.keyDown(screen.getByText(FIRST_NAME, { selector: "[data-region='sidebar'] span" }).closest("button")!, { key: "F2" });
    const field = document.querySelector<HTMLInputElement>("[data-region='sidebar'] input")!;
    fireEvent.change(field, { target: { value: "Our holiday" } });
    await act(async () => void fireEvent.keyDown(field, { key: "Enter" }));
    expect(signal?.aborted).toBe(true);
    await act(async () => give("Lisbon Kids Trip"));
    expect(row("Our holiday")).toBe(true);
    expect(row("Lisbon Kids Trip")).toBe(false);
  });

  it("still comes when another chat is opened meanwhile", async () => {
    await open();
    await send(QUESTION);
    await asking();
    await act(async () => screen.getAllByRole("button", { name: /new chat/i })[0].click());
    expect(signal?.aborted).toBe(false);
    await act(async () => give("Lisbon Kids Trip"));
    expect(row("Lisbon Kids Trip")).toBe(true);
  });

  it.each<[string, Partial<AgentResult>]>([
    ["stopped", { aborted: true }],
    ["out of room", { outOfContext: true }],
    ["empty", { content: "", textContent: "" }],
  ])("is not asked for after an answer that was %s", async (_what, change) => {
    vi.mocked(runAgentTurn).mockResolvedValue(answered(change));
    await open();
    await send(QUESTION);
    await settle();
    expect(askForChatName).not.toHaveBeenCalled();
  });

  it("is not asked for after a failure, nor with the setting off", async () => {
    vi.mocked(runAgentTurn).mockRejectedValue(new Error("no connection"));
    await open();
    await send(QUESTION);
    await settle();
    expect(askForChatName).not.toHaveBeenCalled();
    cleanup();
    localStorage.clear();
    vi.mocked(runAgentTurn).mockResolvedValue(answered());
    await open({ nameChats: false });
    await send(QUESTION);
    await settle();
    expect(runAgentTurn).toHaveBeenCalledTimes(2);
    expect(askForChatName).not.toHaveBeenCalled();
  });

  it("comes the same way when Rust runs the chats", async () => {
    await open({ agentRuntime: "core" });
    await send(QUESTION);
    const sent = await vi.waitFor(() => {
      const call = api.agentCalls.find((one) => one.channel === "task" && one.payload.type === "send");
      expect(call).toBeTruthy();
      return call!.payload as { chatId: string };
    });
    const chat = (messages: Message[], isGenerating: boolean): ChatSession => ({ id: sent.chatId, title: FIRST_NAME, updatedAt: 1, workspaceId: "default", messages, isGenerating });
    const user: Message = { id: "u1", role: "user", content: QUESTION };
    await act(async () => {
      api.agentTasks.emit({ type: "running", chats: [sent.chatId] });
      api.chatState.emit({ chatId: sent.chatId, revision: 1, session: chat([user, { id: "a1", role: "assistant", content: "" }], true) });
    });
    expect(askForChatName).not.toHaveBeenCalled();
    await act(async () => {
      api.chatState.emit({ chatId: sent.chatId, revision: 2, session: chat([user, { id: "a1", role: "assistant", content: ANSWER, metrics }], false) });
      api.agentTasks.emit({ type: "running", chats: [] });
    });
    await asking();
    await act(async () => give("Lisbon Kids Trip"));
    expect(row("Lisbon Kids Trip")).toBe(true);
    expect(runAgentTurn).not.toHaveBeenCalled();
  });
});
