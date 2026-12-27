// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { cleanup, renderHook } from "@testing-library/react";
import { createAnswerNotices, NOTICE_AFTER_MS, NOTICE_GAP_MS, useAnswerNotices, type NoticeView } from "../app/answerNotices";
import { translations } from "../translations";
import type { ChatSession, SearchStep } from "../types";

/** When Draggy calls the user back to a chat, as the notifications the system gets to show. */

const en = translations.en as Record<string, string>;
const LONG = NOTICE_AFTER_MS + 1000;

/** What the window is, as the desktop side sees it, and what it showed. */
let focused = false;
let shown: { title: string; body: string; chatId?: string }[] = [];

const chat = (id: string, steps: Partial<SearchStep>[] = []) =>
  ({
    id,
    title: `About ${id}`,
    messages: [
      { role: "user", content: "secret question" },
      { role: "assistant", content: "secret answer", steps },
    ],
  }) as unknown as ChatSession;

const idle: NoticeView = {
  enabled: true,
  running: [],
  sessions: [],
  isRoutineRun: () => false,
  goesOn: () => false,
  openChat: () => {},
  t: (key) => en[key],
};

function started() {
  const notices = createAnswerNotices();
  let view = idle;
  const update = (patch: Partial<NoticeView>) => notices.update((view = { ...view, ...patch }));
  return { notices, update };
}

const pass = (ms: number) => vi.advanceTimersByTimeAsync(ms);

beforeEach(() => {
  vi.useFakeTimers();
  focused = false;
  shown = [];
  (window as unknown as { draggy: unknown }).draggy = {
    notifyDone: async (title: string, body: string, chatId?: string) => {
      if (focused) return { shown: false };
      shown.push({ title, body, chatId });
      return { shown: true };
    },
  };
});

afterEach(() => {
  vi.useRealTimers();
  delete (window as unknown as { draggy?: unknown }).draggy;
});

describe("an answer that is ready", () => {
  it("is announced once, with the chat's title and nothing that was written in it", async () => {
    const { notices, update } = started();
    update({ running: ["rome"], sessions: [chat("rome")] });
    await pass(LONG);
    notices.finished("rome", false);
    update({ running: [] });
    await pass(LONG * 10);
    expect(shown).toEqual([{ title: "About rome", body: en.noticeReady, chatId: "rome" }]);
    expect(JSON.stringify(shown)).not.toContain("secret");
  });

  it("is not announced after a short turn, a stopped one, or with the setting off", async () => {
    const { notices, update } = started();
    update({ running: ["rome"], sessions: [chat("rome")] });
    await pass(NOTICE_AFTER_MS - 1);
    notices.finished("rome", false);
    update({ running: [] });

    update({ running: ["rome"] });
    await pass(LONG);
    update({ running: [] });

    update({ running: ["rome"], enabled: false });
    await pass(LONG);
    notices.finished("rome", false);
    await pass(LONG * 10);
    expect(shown).toEqual([]);
  });

  it("does not count a stopped turn's time for the next one", async () => {
    const { notices, update } = started();
    update({ running: ["rome"], sessions: [chat("rome")] });
    await pass(LONG);
    update({ running: [] });
    update({ running: ["rome"] });
    await pass(1000);
    notices.finished("rome", false);
    await pass(LONG);
    expect(shown).toEqual([]);
  });

  it("is not announced to a user who is at the window, nor made up for later", async () => {
    const { notices, update } = started();
    focused = true;
    update({ running: ["rome"], sessions: [chat("rome")] });
    await pass(LONG);
    notices.finished("rome", false);
    await pass(0);
    focused = false;
    await pass(LONG * 10);
    expect(shown).toEqual([]);
  });

  it("does not call a failed answer ready", async () => {
    const { notices, update } = started();
    update({ running: ["rome"], sessions: [chat("rome")] });
    await pass(LONG);
    notices.finished("rome", true);
    await pass(0);
    expect(shown.map(({ body }) => body)).toEqual([en.noticeFailed]);
  });

  it("waits for the messages queued behind it, and counts the whole wait", async () => {
    const { notices, update } = started();
    update({ running: ["rome"], sessions: [chat("rome")], goesOn: () => true });
    await pass(LONG);
    notices.finished("rome", false);
    await pass(0);
    expect(shown).toEqual([]);
    update({ goesOn: () => false });
    await pass(1000);
    notices.finished("rome", false);
    await pass(0);
    expect(shown).toHaveLength(1);
  });

  it("leaves a routine's run to the routine's own notification", async () => {
    const { notices, update } = started();
    update({ running: ["daily"], sessions: [chat("daily")], isRoutineRun: (chatId) => chatId === "daily" });
    await pass(LONG);
    update({ isRoutineRun: () => false });
    notices.finished("daily", false);
    await pass(LONG);
    expect(shown).toEqual([]);
  });
});

describe("a chat that waits for the user", () => {
  it.each([
    ["approval", en.noticeApproval],
    ["question", en.noticeQuestion],
    ["research_plan", en.noticeQuestion],
  ] as const)("announces an open %s once the turn has taken a while", async (type, body) => {
    const { update } = started();
    update({ running: ["rome"], sessions: [chat("rome", [{ type, isComplete: false }])] });
    await pass(NOTICE_AFTER_MS - 1);
    expect(shown).toEqual([]);
    await pass(1);
    expect(shown).toEqual([{ title: "About rome", body, chatId: "rome" }]);
  });

  it("finds an approval a subagent asks for", async () => {
    const { update } = started();
    const steps = [{ type: "subagent", isComplete: false, subagent: { steps: [{ type: "approval", isComplete: false }] } }];
    update({ running: ["rome"], sessions: [chat("rome", steps as unknown as Partial<SearchStep>[])] });
    await pass(LONG);
    expect(shown.map(({ body }) => body)).toEqual([en.noticeApproval]);
  });

  it("says nothing when it is answered or stopped before then", async () => {
    const { update } = started();
    update({ running: ["rome", "oslo"], sessions: [chat("rome", [{ type: "approval", isComplete: false }]), chat("oslo", [{ type: "approval", isComplete: false }])] });
    await pass(1000);
    update({ running: ["rome"], sessions: [chat("rome", [{ type: "approval", isComplete: true }]), chat("oslo")] });
    await pass(LONG);
    expect(shown).toEqual([]);
  });

  it("calls once per absence: not again for the same turn until the user has been back", async () => {
    const { notices, update } = started();
    const asking = [chat("rome", [{ type: "approval", isComplete: false }])];
    const answered = [chat("rome", [{ type: "approval", isComplete: true }])];
    update({ running: ["rome"], sessions: asking });
    await pass(LONG);
    update({ sessions: answered });
    update({ sessions: asking });
    await pass(NOTICE_GAP_MS * 2);
    expect(shown).toHaveLength(1);

    notices.returned();
    update({ sessions: answered });
    await pass(LONG);
    notices.finished("rome", false);
    await pass(0);
    expect(shown.map(({ body }) => body)).toEqual([en.noticeApproval, en.noticeReady]);
  });
});

describe("a turn that asked, was answered elsewhere and finished", () => {
  it("is announced once while the user is away", async () => {
    const { notices, update } = started();
    update({ running: ["rome"], sessions: [chat("rome", [{ type: "approval", isComplete: false }])] });
    await pass(LONG);
    update({ sessions: [chat("rome", [{ type: "approval", isComplete: true }])] });
    await pass(NOTICE_GAP_MS * 2);
    notices.finished("rome", false);
    await pass(NOTICE_GAP_MS * 2);
    expect(shown.map(({ body }) => body)).toEqual([en.noticeApproval]);
  });
});

describe("several chats at once", () => {
  const cities = ["rome", "oslo", "lima"];

  it("come as one notification, not one each", async () => {
    const { notices, update } = started();
    update({ running: cities, sessions: cities.map((id) => chat(id)) });
    await pass(LONG);
    for (const id of cities) notices.finished(id, false);
    await pass(NOTICE_GAP_MS);
    expect(shown).toEqual([
      { title: "About rome", body: en.noticeReady, chatId: "rome" },
      { title: "Draggy", body: en.noticeSeveral.replace("{n}", "2"), chatId: undefined },
    ]);
  });

  it("are dropped once the user is back", async () => {
    const { notices, update } = started();
    update({ running: cities, sessions: cities.map((id) => chat(id)) });
    await pass(LONG);
    for (const id of cities) notices.finished(id, false);
    await pass(0);
    notices.returned();
    await pass(NOTICE_GAP_MS * 2);
    expect(shown).toHaveLength(1);
  });
});

describe("a click on a notification", () => {
  it("is heard by one listener through every update, and opens a chat made after the first render", () => {
    let click = (_chatId: string) => {};
    const stop = vi.fn();
    const onNotifyOpen = vi.fn((callback: (chatId: string) => void) => {
      click = callback;
      return stop;
    });
    Object.assign((window as unknown as { draggy: object }).draggy, { onNotifyOpen });
    const notices = createAnswerNotices();
    const opened: string[] = [];
    const show = (render: number, ids: string[]): NoticeView => ({
      ...idle,
      sessions: ids.map((id) => chat(id)),
      openChat: (chatId) => opened.push(`${chatId} on render ${render}`),
    });

    const { rerender } = renderHook((view: NoticeView) => useAnswerNotices(notices, view), { initialProps: show(1, ["rome"]) });
    rerender(show(2, ["rome"]));
    rerender(show(3, ["rome", "oslo"]));
    expect(onNotifyOpen).toHaveBeenCalledTimes(1);
    expect(stop).not.toHaveBeenCalled();

    click("oslo");
    click("deleted");
    expect(opened).toEqual(["oslo on render 3"]);

    cleanup();
    expect(stop).toHaveBeenCalledTimes(1);
  });
});
