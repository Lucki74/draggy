// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";
import ChatScreen from "../ChatScreen";
import { AnswerQuestionContext } from "../chat/questionContext";
import { defaultSettings } from "../app/settings";
import { translations } from "../translations";
import type { Message, SearchStep } from "../types";

const t = (key: string) => translations.en[key] || key;
const command = (id: string, target: string): SearchStep => ({
  id,
  type: "approval",
  content: "",
  isComplete: false,
  approval: { id, tool: "run_command", kind: "command", target, reason: "", allows: ["npm"] },
});
const question: SearchStep = { id: "q", type: "question", content: "", isComplete: false, question: { id: "q", text: "Which port?", options: ["80", "8080"], multiple: false } };

const onApproval = vi.fn();
const onAnswer = vi.fn();
const onStop = vi.fn();
const noop = () => {};
// Drafts are kept by chat, so each test has its own.
let chatId = "";
const chat = (steps: SearchStep[], before: Message[] = []) => (
  <AnswerQuestionContext.Provider value={onAnswer}>
    <ChatScreen
      model="m"
      chat={{ id: chatId, title: "Chat", updatedAt: 0, isGenerating: true, messages: [...before, { id: "m1", role: "user", content: "Set it up" }, { id: "m2", role: "assistant", content: "", steps }] }}
      surface="chat"
      settings={defaultSettings}
      onPatchSettings={noop}
      onSendMessage={noop}
      onRegenerate={noop}
      onSwitchVersion={noop}
      onEditMessage={noop}
      onStopGeneration={onStop}
      onContinueGeneration={noop}
      onSelectModel={noop}
      onOpenSettings={noop}
      onNewChat={noop}
      onApproval={onApproval}
    />
  </AnswerQuestionContext.Provider>
);

const box = () => document.querySelector<HTMLTextAreaElement>("[data-region='composer'] form textarea")!;
const boxIsAway = () => box().closest(".hidden") !== null;
const card = () => document.querySelector("[data-ask-place] [data-approval]")!;
const held = () => card().closest("[inert]") !== null;
const wait = (ms: number) => act(() => void vi.advanceTimersByTime(ms));
const press = (key: string) => fireEvent.keyDown(document.activeElement ?? document.body, { key });

describe("a question while the message box steps aside", () => {
  beforeEach(() => {
    vi.useFakeTimers();
    vi.clearAllMocks();
    chatId = crypto.randomUUID();
    // Laid out by no one here, every element counts as in view.
    vi.spyOn(Element.prototype, "getBoundingClientRect").mockReturnValue(new DOMRect(10, 10, 100, 20));
  });
  afterEach(() => {
    cleanup();
    vi.restoreAllMocks();
    vi.useRealTimers();
  });

  it("takes the box's place, says so to a screen reader, and gives the place and the focus back", () => {
    const { rerender } = render(chat([]));
    const status = () => screen.getAllByRole("status").some((one) => one.textContent === t("askWaiting"));
    expect(boxIsAway()).toBe(false);
    expect(status()).toBe(false);

    rerender(chat([command("a", "npm test")]));
    expect(boxIsAway()).toBe(true);
    expect(status()).toBe(true);
    wait(600);
    expect(document.activeElement).toBe(card());

    rerender(chat([{ ...command("a", "npm test"), answer: "once", isComplete: true }]));
    expect(boxIsAway()).toBe(false);
    expect(status()).toBe(false);
    expect(document.activeElement).toBe(box());
  });

  it("keeps Stop in reach while the box is away", () => {
    render(chat([command("a", "npm test")]));
    const stops = () => screen.getAllByRole("button", { name: /^Stop/ }).filter((one) => !one.closest(".hidden"));
    expect(stops()).toHaveLength(1);
    fireEvent.click(stops()[0]);
    expect(onStop).toHaveBeenCalledOnce();

    fireEvent.click(screen.getByRole("button", { name: t("askWriteMessage") }));
    expect(stops()).toHaveLength(1);
  });

  it("leaves the box where it is while something is written in it", () => {
    const { rerender } = render(chat([]));
    fireEvent.change(box(), { target: { value: "and then the docs" } });
    rerender(chat([command("a", "npm test")]));
    expect(boxIsAway()).toBe(false);
    expect(box().value).toBe("and then the docs");
    expect(card().textContent).toContain("npm test");

    wait(600);
    press("h");
    expect(document.activeElement).toBe(box());
    expect(onApproval).not.toHaveBeenCalled();
  });

  it("starts a message when a letter is typed, and answers nothing", () => {
    render(chat([command("a", "npm test")]));
    wait(600);
    press("h");
    expect(boxIsAway()).toBe(false);
    expect(document.activeElement).toBe(box());
    expect(onApproval).not.toHaveBeenCalled();
  });

  it("answers by number only once the card has stood still through half a second without a key", () => {
    render(chat([command("a", "npm test")]));
    wait(400);
    press("Shift");
    wait(400);
    expect(held()).toBe(true);
    press("1");
    expect(onApproval).not.toHaveBeenCalled();
    expect(document.activeElement).toBe(box());
  });

  it("answers by number after that", () => {
    render(chat([command("a", "npm test")]));
    wait(600);
    press("1");
    expect(onApproval).toHaveBeenCalledWith("a", "once");
  });

  it("lets a digit start a message while the box had the keys, until the user turns to the card", () => {
    const { rerender } = render(chat([]));
    act(() => box().focus());
    rerender(chat([command("a", "npm test")]));
    act(() => box().blur());
    wait(900);
    expect(document.activeElement).toBe(card());
    press("1");
    expect(onApproval).not.toHaveBeenCalled();
    expect(document.activeElement).toBe(box());

    rerender(chat([{ ...command("a", "npm test"), answer: "no", isComplete: true }]));
    rerender(chat([command("b", "npm publish")]));
    act(() => box().blur());
    wait(900);
    act(() => card().querySelector<HTMLElement>("pre")!.focus());
    press("1");
    expect(onApproval).toHaveBeenCalledWith("b", "once");
  });

  it.each([
    ["soon after the last one", 300, () => {}, true],
    ["long after it", 6000, () => {}, false],
    ["once the user typed again", 300, () => press("a"), false],
  ])("takes a number for the next question %s", (_when, gap, meanwhile, answers) => {
    const { rerender } = render(chat([command("a", "npm test")]));
    wait(600);
    press("1");
    expect(onApproval).toHaveBeenLastCalledWith("a", "once");
    const first = { ...command("a", "npm test"), answer: "once" as const, isComplete: true };
    rerender(chat([first]));
    expect(document.activeElement).toBe(box());
    meanwhile();
    wait(gap);
    rerender(chat([first, command("b", "npm publish")]));
    act(() => box().blur());
    wait(900);
    press("1");
    expect(onApproval).toHaveBeenCalledTimes(answers ? 2 : 1);
  });

  it("asks one after the other, says how many wait, and lets each one settle anew", () => {
    const { rerender } = render(chat([command("a", "npm test"), command("b", "npm publish")]));
    expect(screen.getByText(t("askBehind").replace("{n}", "1"))).toBeTruthy();
    expect(screen.getByText(t("askInLine"))).toBeTruthy();
    wait(600);
    rerender(chat([{ ...command("a", "npm test"), answer: "once", isComplete: true }, command("b", "npm publish")]));
    expect(card().textContent).toContain("npm publish");
    expect(held()).toBe(true);
    expect(screen.queryByText(t("askBehind").replace("{n}", "1"))).toBeNull();
  });

  it("puts a letter into the question's own field, and a number picks its option", () => {
    render(chat([question]));
    wait(600);
    press("h");
    expect(document.activeElement).toBe(card().querySelector("textarea"));
    expect(boxIsAway()).toBe(true);
    act(() => (document.activeElement as HTMLElement).blur());
    press("2");
    expect(onAnswer).toHaveBeenCalledWith("q", { choices: ["8080"], text: "" });
  });

  /** A request is asked below wherever it came up, also where its row is not drawn. */
  const helper = (id: string, steps: SearchStep[]): SearchStep => ({
    id,
    type: "subagent",
    content: "Check the docs",
    isComplete: false,
    subagent: { task: "Check the docs and list what is missing", label: "Check the docs", status: "running", steps } as SearchStep["subagent"],
  });

  it("asks for a subagent while its own chat is closed, and says who asks", () => {
    render(chat([helper("s", [command("a", "npm test")])]));
    expect(card().textContent).toContain("npm test");
    expect(card().textContent).toContain("Check the docs");
    wait(600);
    press("1");
    expect(onApproval).toHaveBeenCalledWith("a", "once");
  });

  it("asks for a call whose group of steps is closed", () => {
    const read = (id: string): SearchStep => ({ id, type: "reading", tool: "read_file", content: `Read **${id}.ts**`, isComplete: true });
    render(chat([read("r1"), read("r2"), command("a", "npm test"), read("r3")]));
    expect(document.querySelector("[data-region='transcript'] [data-testid='process-fold'] [aria-expanded='false']")).not.toBeNull();
    expect(card().textContent).toContain("npm test");
  });

  it("asks in a long chat that is scrolled far up, without a second bar about it", () => {
    const before = Array.from({ length: 80 }, (_, at): Message => ({ id: `old${at}`, role: at % 2 ? "assistant" : "user", content: `Message ${at}` }));
    const { rerender } = render(chat([], before));
    const box = document.querySelector<HTMLElement>("[data-scroller]")!;
    Object.defineProperties(box, { scrollHeight: { value: 9000 }, clientHeight: { value: 500 } });
    fireEvent.wheel(box, { deltaY: -500 });
    box.scrollTop = 0;
    fireEvent.scroll(box);
    rerender(chat([command("a", "npm test")], before));
    expect(card().textContent).toContain("npm test");
    expect(screen.queryByRole("button", { name: t("showApproval") })).toBeNull();
  });

  it("keeps the card on show when an earlier step asks as well", () => {
    const { rerender } = render(chat([helper("s", []), command("b", "npm publish")]));
    rerender(chat([helper("s", [command("a", "npm test")]), command("b", "npm publish")]));
    expect(card().textContent).toContain("npm publish");
    // Only the one on show is said to be below.
    expect(screen.getAllByText(t("askWaiting"), { selector: "span" })).toHaveLength(1);
  });

  it("leaves a request nobody waits for any more where it was asked", () => {
    const stopped = chat([command("a", "npm test")]);
    const props = stopped.props.children.props;
    render(<ChatScreen {...props} chat={{ ...props.chat, isGenerating: false }} />);
    expect(card()).toBeNull();
    expect(boxIsAway()).toBe(false);
  });
});
