// @vitest-environment jsdom
import { act, cleanup, renderHook } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { askForChatName } from "../agent/askName";
import { useChatNames } from "../app/useChatNames";
import { defaultSettings } from "../app/settings";
import type { ChatSession } from "../types";
import { titleFromContent } from "../utils";

vi.mock("../agent/askName", () => ({ askForChatName: vi.fn() }));

/** Chats that run where nobody looks, such as those started from the phone, get their names too. */

const MODEL = "qwen3:8b";
const QUESTIONS: Record<string, string> = {
  desk: "Which plants survive on a north facing balcony in a windy city?",
  phone: "I have three days in Lisbon with two kids and no car. What should we see first?",
};
const metrics = { responseTokens: 60, responseMs: 1000, model: MODEL } as never;
const chat = (id: string, answer?: string): ChatSession => ({
  id,
  title: titleFromContent(QUESTIONS[id], "New chat"),
  updatedAt: 1,
  workspaceId: "default",
  isGenerating: answer === undefined,
  messages: [
    { id: `${id}-1`, role: "user", content: QUESTIONS[id] },
    { id: `${id}-2`, role: "assistant", content: answer ?? "", ...(answer ? { metrics } : {}) },
  ],
});

type Props = { sessions: ChatSession[]; running: string[]; chatId?: string | null; model?: string; enabled?: boolean };
let calls: { chatId: string; signal: AbortSignal; isLatest?: boolean; customInstructions: unknown; give: (name: string | null) => void }[];
let named: Record<string, string>;

beforeEach(() => {
  calls = [];
  named = {};
  vi.mocked(askForChatName).mockImplementation(
    (input, chatId, _exchange, signal, isLatest) =>
      new Promise((give) => calls.push({ chatId, signal, isLatest, customInstructions: input.settings.customInstructions, give })),
  );
});
afterEach(cleanup);

function start(first: Props) {
  let sessions = first.sessions;
  const turnBaseOf = (id: string) => ({
    settings: { ...defaultSettings, customInstructions: [`For ${id}`] },
    environment: { webMode: "off" as const, codeExecution: false, libraryReady: false },
    workspaceId: "default",
  });
  const updateSession = (id: string, updater: (session: ChatSession) => ChatSession) => {
    const before = sessions.find((one) => one.id === id)!;
    const after = updater(before);
    if (after !== before) named[id] = after.title;
  };
  const t = () => "New chat";
  const hook = renderHook(
    (props: Props) => useChatNames({ chatId: null, model: MODEL, enabled: true, turnBaseOf, updateSession, t, ...props }),
    { initialProps: first },
  );
  return async (next: Props) => {
    sessions = next.sessions;
    await act(async () => hook.rerender(next));
  };
}

it("names a chat that nobody looks at, with what its own turn was built from", async () => {
  const show = start({ sessions: [chat("phone")], running: ["phone"] });
  await show({ sessions: [chat("phone", "Start at the Oceanarium.")], running: [] });
  expect(calls).toMatchObject([{ chatId: "phone", isLatest: true, customInstructions: ["For phone"] }]);
  await act(async () => calls[0].give("Lisbon Kids Trip"));
  expect(named).toEqual({ phone: "Lisbon Kids Trip" });
});

it("asks for one name at a time, the latest answer first, and only while nothing runs", async () => {
  const show = start({ sessions: [chat("desk"), chat("phone")], running: ["desk", "phone"] });
  const answered = [chat("desk", "Ferns do."), chat("phone", "Start at the Oceanarium.")];
  await show({ sessions: [answered[0], chat("phone")], running: ["phone"] });
  expect(calls).toHaveLength(0);
  await show({ sessions: answered, running: [] });
  expect(calls.map(({ chatId, isLatest }) => [chatId, isLatest])).toEqual([["phone", true]]);
  await act(async () => calls[0].give(null));
  expect(calls.map(({ chatId, isLatest }) => [chatId, isLatest])).toEqual([["phone", true], ["desk", false]]);
  await act(async () => calls[1].give("Windy Balcony Plants"));
  expect(calls).toHaveLength(2);
  expect(named).toEqual({ desk: "Windy Balcony Plants" });
});

it("stops for a message in another chat, and tries once more after it", async () => {
  const show = start({ sessions: [chat("phone")], running: ["phone"] });
  const answered = chat("phone", "Start at the Oceanarium.");
  await show({ sessions: [answered], running: [] });
  for (let message = 0; message < 3; message++) {
    await show({ sessions: [answered], running: ["busy"] });
    await show({ sessions: [answered], running: [] });
  }
  expect(calls.map((call) => call.signal.aborted)).toEqual([true, true]);
  expect(named).toEqual({});
});

it("leaves chats alone that were there before, and all of them with the setting off", async () => {
  const answered = chat("phone", "Start at the Oceanarium.");
  const show = start({ sessions: [answered], running: [] });
  await show({ sessions: [chat("phone")], running: ["phone"], enabled: false });
  await show({ sessions: [answered], running: [], enabled: false });
  expect(calls).toHaveLength(0);
});

it("waits while another model is picked for the chat on screen", async () => {
  const show = start({ sessions: [chat("desk")], running: ["desk"], chatId: "desk" });
  const sessions = [chat("desk", "Ferns do.")];
  await show({ sessions, running: [], chatId: "desk", model: "another" });
  expect(calls).toHaveLength(0);
  await show({ sessions, running: [], chatId: "desk" });
  expect(calls).toHaveLength(1);
  await show({ sessions, running: [], chatId: "desk", model: "another" });
  expect(calls[0].signal.aborted).toBe(true);
});
