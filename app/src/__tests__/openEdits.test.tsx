// @vitest-environment jsdom
import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { requestSkillDraft } from "../agent/skillDraft";
import { editAt, MAX_VERSIONS } from "../agent/turnHistory";
import { defaultSettings } from "../app/settings";
import { forgetOpenEdits } from "../chat/openEdits";
import { AnswerQuestionContext } from "../chat/questionContext";
import { Transcript } from "../chat/Transcript";
import { unfinished } from "../reload/unfinished";
import { translations } from "../translations";
import type { ChatSession, Message, SearchStep } from "../types";

vi.mock("../agent/skillDraft", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../agent/skillDraft")>()),
  requestSkillDraft: vi.fn(async () => ({ name: "ship", description: "Ships it.", body: "1. Tag." })),
}));

const t = (key: string) => translations.en[key] || key;
const nothing = () => {};
const none = async () => {};

const turns = (chatId: string, count: number): Message[] =>
  Array.from({ length: count }, (_, at) => ({ id: `${chatId}-${at}`, role: at % 2 ? "assistant" : "user", content: `${chatId} text ${at}` }));
const chat = (id: string, messages: Message[] = turns(id, 2)): ChatSession => ({ id, title: id, updatedAt: 0, isGenerating: false, messages });

const onEditMessage = vi.fn();
const answer = vi.fn();
const draw = (one: ChatSession) => (
  <AnswerQuestionContext.Provider value={answer}>
    <Transcript
      chat={one}
      copiedIndex={null}
      settings={defaultSettings}
      onRegenerate={nothing}
      onSwitchVersion={nothing}
      onEditMessage={onEditMessage}
      copyToClipboard={none}
      t={t}
    />
  </AnswerQuestionContext.Provider>
);

const box = () => screen.queryByRole<HTMLTextAreaElement>("textbox", { name: "Edit" });
function startEdit(text = "better wording") {
  fireEvent.click(screen.getAllByRole("button", { name: "Edit" })[0]);
  fireEvent.change(box()!, { target: { value: text } });
}

afterEach(() => {
  cleanup();
  for (const id of ["a", "b"]) forgetOpenEdits(id);
  vi.clearAllMocks();
  vi.unstubAllGlobals();
});

describe("the edit of a sent message", () => {
  it("is still there after another chat was open, and only in its own chat", () => {
    const view = render(draw(chat("a")));
    startEdit();
    view.rerender(draw(chat("b")));
    expect(box()).toBeNull();
    view.rerender(draw(chat("a")));
    expect(box()?.value).toBe("better wording");
    expect(document.activeElement).not.toBe(box());
    view.rerender(draw(chat("b", turns("a", 2))));
    expect(box()).toBeNull();
  });

  it("is still there after its row was scrolled far away", () => {
    let report: (entries: unknown[]) => void = nothing;
    const rows: Element[] = [];
    vi.stubGlobal(
      "IntersectionObserver",
      class {
        constructor(callback: typeof report) {
          report = callback;
        }
        observe = (row: Element) => rows.push(row);
        unobserve = nothing;
        disconnect = nothing;
      },
    );
    render(draw(chat("a", turns("a", 80))));
    const move = (some: Element[], isIntersecting: boolean) =>
      act(() => report(some.map((target) => ({ target, isIntersecting, boundingClientRect: { height: 50, top: 0, bottom: 50 }, rootBounds: null }))));
    move(rows, true);
    startEdit();
    move(rows.slice(0, 40), false);
    expect(box()).toBeNull();
    move(rows.slice(0, 1), true);
    expect(box()?.value).toBe("better wording");
  });

  it("does not turn up on the message that takes the place of one that is gone", () => {
    const view = render(draw(chat("a")));
    startEdit();
    view.rerender(draw(chat("a", [{ id: "new", role: "user", content: "another question" }])));
    expect(box()).toBeNull();
    expect(screen.getByText("another question")).toBeTruthy();
  });

  it("stays open while another version of the message arrives from elsewhere", () => {
    const before = chat("a");
    const view = render(draw(before));
    startEdit();
    view.rerender(draw(chat("a", editAt(before.messages, 0, "sent from the phone")!)));
    expect(box()?.value).toBe("better wording");
  });

  it("goes with Cancel, and does not come back with the chat", () => {
    const view = render(draw(chat("a")));
    startEdit();
    fireEvent.click(screen.getByRole("button", { name: "Cancel" }));
    view.rerender(draw(chat("b")));
    view.rerender(draw(chat("a")));
    expect(box()).toBeNull();
  });

  it("waits after Send until the new wording is the message, also when the oldest version makes room", () => {
    const versions = Array.from({ length: MAX_VERSIONS }, (_, at) => ({ content: `version ${at}`, tail: [] }));
    const [question, reply] = turns("a", 2);
    const before = chat("a", [{ ...question, versions, currentVersionIndex: MAX_VERSIONS }, reply]);
    const view = render(draw(before));
    startEdit();
    fireEvent.click(screen.getByRole("button", { name: "Send" }));
    expect(onEditMessage).toHaveBeenCalledExactlyOnceWith(0, "better wording");
    expect(box()?.value).toBe("better wording");

    const messages = editAt(before.messages, 0, "better wording")!;
    expect(messages[0].versions).toHaveLength(MAX_VERSIONS);
    view.rerender(draw(chat("a", messages)));
    expect(box()).toBeNull();
    expect(screen.getByText("better wording")).toBeTruthy();
  });

  it("holds a reload back while another chat is open, once something was typed", () => {
    const view = render(draw(chat("a")));
    startEdit("a text 0");
    expect(unfinished()).toEqual([]);
    fireEvent.change(box()!, { target: { value: "better wording" } });
    view.rerender(draw(chat("b")));
    expect(unfinished()).toEqual(["text"]);
    act(() => forgetOpenEdits("a"));
    expect(unfinished()).toEqual([]);
  });

  it("goes with its chat", () => {
    const view = render(draw(chat("a")));
    startEdit();
    view.rerender(draw(chat("b")));
    act(() => forgetOpenEdits("a"));
    view.rerender(draw(chat("a")));
    expect(box()).toBeNull();
  });
});

describe("a waiting research plan", () => {
  const plan: SearchStep = {
    id: "plan",
    type: "research_plan",
    content: "",
    isComplete: false,
    question: { id: "plan", text: "", options: ["approve"], multiple: false },
    researchPlan: { question: "How fast is X?", subQuestions: ["Speed", "Cost"], depth: "standard", sources: ["web"] },
  };
  const waiting = chat("a", [turns("a", 1)[0], { id: "a-reply", role: "assistant", content: "", steps: [plan] }]);

  it("keeps its changed questions, depth and sources while another chat is open", () => {
    const view = render(draw(waiting));
    fireEvent.change(screen.getByLabelText("Sub-questions 2"), { target: { value: "Price" } });
    fireEvent.click(screen.getByRole("radio", { name: /Deep/ }));
    view.rerender(draw(chat("b")));
    view.rerender(draw(waiting));
    fireEvent.click(screen.getByRole("button", { name: t("researchApprove") }));
    expect(JSON.parse(answer.mock.calls[0][1].text)).toMatchObject({ subQuestions: ["Speed", "Price"], depth: "deep", sources: ["web"] });
  });
});

describe("a skill draft", () => {
  const offered = chat("a", [
    ...turns("a", 2),
    { id: "offer", role: "user", content: "", notice: "skill_draft", skillDraft: { chatId: "a", model: "m", ask: "", tools: [] } },
  ]);
  const name = () => screen.queryByRole<HTMLInputElement>("textbox", { name: /Name/ });

  it("keeps what was typed while another chat is open, and is not asked for again", async () => {
    const view = render(draw(offered));
    fireEvent.click(screen.getByRole("button", { name: t("skillOfferDraft") }));
    await vi.waitFor(() => expect(name()?.value).toBe("ship"));
    fireEvent.change(name()!, { target: { value: "ship-release" } });
    view.rerender(draw(chat("b")));
    view.rerender(draw(offered));
    expect(name()?.value).toBe("ship-release");
    expect(requestSkillDraft).toHaveBeenCalledOnce();
  });

  it("is gone for good once it is discarded", async () => {
    const view = render(draw(offered));
    fireEvent.click(screen.getByRole("button", { name: t("skillOfferDraft") }));
    await vi.waitFor(() => expect(name()).toBeTruthy());
    fireEvent.click(screen.getByRole("button", { name: t("skillDiscard") }));
    view.rerender(draw(chat("b")));
    view.rerender(draw(offered));
    expect(name()).toBeNull();
  });
});
