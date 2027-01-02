import { describe, expect, it } from "vitest";
import { lastStop } from "../app/lastStop";
import { translations } from "../translations";
import type { ChatSession, Message, SearchStep } from "../types";

const t = (key: string) => translations.en[key] || key;
const step = (rest: Partial<SearchStep>): SearchStep => ({ id: "s", type: "command", content: "", isComplete: true, ...rest }) as SearchStep;
const stopOf = (reply: Partial<Message>, chat: Partial<ChatSession> = {}) =>
  lastStop(
    { id: "c", title: "", updatedAt: 1, isGenerating: false, messages: [{ id: "q", role: "user", content: "Q" }, { id: "a", role: "assistant", content: "", ...reply }], ...chat } as ChatSession,
    "en",
    t,
  );

describe("where a chat stopped", () => {
  it("names what the last reply changed, with its lines", () => {
    const edit = step({ type: "edit_file", filename: "a.ts", before: "a\n", after: "a\nb\n" });
    expect(stopOf({ content: "Done.", steps: [edit, step({})] })).toMatchObject({ state: "ended", text: "Edited 1 file and ran 1 command", icon: "pencil-simple", added: 1, removed: 0 });
  });

  it("gives the first words of an answer that changed nothing, without their formatting", () => {
    const steps = [step({ type: "reading" })];
    expect(stopOf({ content: "### Short\n\nMore", steps })?.text).toBe("Short");
    expect(stopOf({ content: "It is a **threshold**, see [the docs](https://nodejs.org).\n\nMore", steps })?.text).toBe("It is a threshold, see the docs.");
  });

  it("says what it asks, in full view of characters that hide", () => {
    const approval = { id: "s", tool: "run_command", kind: "command" as const, target: "npm run\u200b release", reason: "" };
    expect(stopOf({ steps: [step({ type: "approval", isComplete: false, approval })] }, { isGenerating: true })).toMatchObject({ state: "asks", text: "Needs your approval: npm run⟨U+200B⟩ release" });
    const question = { id: "s", text: "Which database?", options: [], multiple: false };
    expect(stopOf({ steps: [step({ type: "question", isComplete: false, question })] })).toMatchObject({ state: "asks", text: "Question: Which database?" });
  });

  it("says that it works while it does, and nothing about an empty chat", () => {
    expect(stopOf({}, { isGenerating: true })).toMatchObject({ state: "works", text: "Working" });
    expect(stopOf({}, { messages: [] })).toBeNull();
  });
});
