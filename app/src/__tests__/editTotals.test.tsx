// @vitest-environment jsdom
import { act, cleanup, render, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { onlyGrew, setLiveSession, settleLiveSessions } from "../app/liveSessions";
import { defaultSettings } from "../app/settings";
import { diffLines } from "../chat/diff";
import { Transcript } from "../chat/Transcript";
import { editTotals, stepTotals } from "../chat/workSummary";
import { translations } from "../translations";
import type { ChatSession, SearchStep } from "../types";

vi.mock("../chat/diff", async (importOriginal) => {
  const original = await importOriginal<typeof import("../chat/diff")>();
  return { ...original, diffLines: vi.fn(original.diffLines) };
});

const translate = (key: string) => translations.en[key] || key;
const nothing = () => {};

const edit = (id: string, before: string | undefined, after: string | undefined, extra: Partial<SearchStep> = {}): SearchStep => ({
  id,
  type: "edit_file",
  content: "",
  filename: `${id}.ts`,
  filepath: `/project/${id}.ts`,
  isComplete: true,
  before,
  after,
  ...extra,
});

const numbered = (count: number, word: string) => Array.from({ length: count }, (_, index) => `${word} ${index}`).join("\n");

beforeEach(() => {
  vi.mocked(diffLines).mockClear();
});
afterEach(() => {
  cleanup();
  settleLiveSessions([]);
});

describe("stepTotals", () => {
  it.each([
    ["an edit", "one\ntwo\nthree", "one\n2\nthree\nfour", { added: 2, removed: 1 }],
    ["a new file", "", "one\ntwo", { added: 2, removed: 0 }],
    ["a deleted file", "one\ntwo", "", { added: 0, removed: 2 }],
    ["an edit that changes nothing", "one", "one", { added: 0, removed: 0 }],
    ["an empty file", "", "", { added: 0, removed: 0 }],
    ["line endings alone", "one\r\ntwo", "one\ntwo", { added: 0, removed: 0 }],
    ["the largest change that is lined up", numbered(600, "old"), numbered(600, "new"), { added: 600, removed: 600 }],
    ["a change too big to line up", numbered(601, "old"), numbered(601, "new"), { added: 0, removed: 0 }],
  ])("counts %s the same on the first and on later calls, with one diff", (_name, before, after, expected) => {
    const step = edit("file", before, after);
    expect(stepTotals(step)).toEqual(expected);
    expect(stepTotals(step)).toEqual(expected);
    expect(editTotals([step])).toEqual(expected);
    expect(diffLines).toHaveBeenCalledTimes(1);
  });

  it("counts again when either text of the same step changes", () => {
    const step = edit("file", "one", "one\ntwo");
    expect(stepTotals(step)).toEqual({ added: 1, removed: 0 });
    step.after = "one\ntwo\nthree";
    expect(stepTotals(step)).toEqual({ added: 2, removed: 0 });
    step.before = "";
    expect(stepTotals(step)).toEqual({ added: 3, removed: 0 });
  });

  it("has no totals once a counted step loses a text or its type", () => {
    const step = edit("file", "one", "two");
    expect(stepTotals(step)).toEqual({ added: 1, removed: 1 });
    step.after = undefined;
    expect(stepTotals(step)).toBeNull();
    step.after = "two";
    step.type = "error";
    expect(stepTotals(step)).toBeNull();
  });

  it("has no totals for a step without both texts", () => {
    expect(stepTotals(edit("file", undefined, "one"))).toBeNull();
    expect(stepTotals(edit("file", "one", undefined))).toBeNull();
    expect(diffLines).not.toHaveBeenCalled();
  });

  it("keeps the counts of a failed or stopped edit", () => {
    const step = edit("file", "one", "two", { isComplete: false });
    expect(stepTotals(step)).toEqual({ added: 1, removed: 1 });
    step.failed = true;
    step.isComplete = true;
    expect(stepTotals(step)).toEqual({ added: 1, removed: 1 });
  });

  it("counts a step that replaces another under the same id by its own texts", () => {
    expect(stepTotals(edit("file", "one", "two"))).toEqual({ added: 1, removed: 1 });
    expect(stepTotals(edit("file", "one", "one\ntwo\nthree"))).toEqual({ added: 2, removed: 0 });
  });

  it("does not let the sum of a turn change what a step counted", () => {
    const steps = [edit("first", "one", "two"), edit("second", "", "one\ntwo")];
    expect(editTotals(steps)).toEqual({ added: 3, removed: 1 });
    expect(editTotals(steps)).toEqual({ added: 3, removed: 1 });
  });
});

describe("a reply streaming under finished edits", () => {
  const chat = (edits: SearchStep[], text: string): ChatSession => ({
    id: "chat",
    title: "Chat",
    updatedAt: 1,
    isGenerating: true,
    view: "thinking",
    messages: [
      { id: "ask", role: "user", content: "Refactor the storage layer" },
      { id: "reply", role: "assistant", content: "", steps: [...edits, { id: "prose", type: "text", content: text, isComplete: false }] },
    ],
  });
  const show = (session: ChatSession) => {
    setLiveSession(session);
    render(
      <Transcript chat={session} copiedIndex={null} settings={defaultSettings} onRegenerate={nothing} onSwitchVersion={nothing}
        onEditMessage={nothing} copyToClipboard={async () => {}} t={translate} />,
    );
  };
  const counts = () => screen.getAllByTestId("edit-card").map((card) => card.textContent?.match(/\+\d+ −\d+/)?.[0]);

  it("diffs each edit once, however many updates follow", async () => {
    const edits = [edit("first", "one", "one\ntwo"), edit("second", "one\ntwo", "three")];
    let session = chat(edits, "I changed");
    show(session);
    expect(counts()).toEqual(["+1 −0", "+1 −2"]);
    expect(diffLines).toHaveBeenCalledTimes(edits.length);

    for (let update = 0; update < 10; update += 1) {
      const next = chat(edits, `I changed file ${update} of the writer`);
      expect(onlyGrew(session, next)).toBe(true);
      act(() => setLiveSession(next));
      session = next;
    }
    // The words are revealed over a few frames, and the last one is held back.
    await waitFor(() => expect(document.body.textContent).toContain("file 9"));
    expect(counts()).toEqual(["+1 −0", "+1 −2"]);
    expect(diffLines).toHaveBeenCalledTimes(edits.length);
  });

  it("shows the new counts when a snapshot replaces the steps", () => {
    show(chat([edit("first", "one", "one\ntwo")], "I changed"));
    act(() => setLiveSession(chat([edit("first", "one", "one\ntwo\nthree")], "I changed it")));
    expect(counts()).toEqual(["+2 −0"]);
  });
});
