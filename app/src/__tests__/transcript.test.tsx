// @vitest-environment jsdom
import { afterEach, beforeAll, beforeEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";
import { Transcript } from "../chat/Transcript";
import { ComposerQueueContext, type ComposerQueue } from "../chat/composerQueue";
import { defaultSettings } from "../app/settings";
import { translations } from "../translations";
import type { ChatSession, SearchStep } from "../types";

/** Scrolling up while the turn waits on an approval must not lose the question. */

const t = (key: string) => translations.en[key] || key;

const approval: SearchStep = {
  id: "step-1",
  type: "approval",
  content: "Needs your approval",
  isComplete: false,
  approval: { id: "step-1", tool: "write_file", target: "notes.md", reason: "Writes a file." },
};

const chatWith = (steps: SearchStep[]): ChatSession =>
  ({
    id: "c1",
    title: "Chat",
    isGenerating: true,
    messages: [
      { id: "u1", role: "user", content: "Write the notes." },
      { id: "a1", role: "assistant", content: "", steps },
    ],
  }) as unknown as ChatSession;

const renderTranscript = (chat: ChatSession) =>
  render(
    <Transcript
      chat={chat}
      copiedIndex={null}
      settings={defaultSettings}
      onRegenerate={vi.fn()}
      onSwitchVersion={vi.fn()}
      onEditMessage={vi.fn()}
      onApproval={vi.fn()}
      copyToClipboard={vi.fn()}
      t={t}
    />,
  );

const scrollUp = (container: HTMLElement) =>
  fireEvent.wheel(container.querySelector(".overflow-y-auto")!, { deltaY: -100 });

beforeAll(() => {
  Element.prototype.scrollIntoView = vi.fn();
});

afterEach(cleanup);

describe("the end of a turn", () => {
  const ended = (extra: object) =>
    ({ ...chatWith([]), isGenerating: false, messages: [{ id: "u1", role: "user", content: "Hi" }, { id: "a1", role: "assistant", content: "Hel", ...extra }] }) as unknown as ChatSession;
  const end = (extra: object) => {
    const { rerender } = renderTranscript(chatWith([]));
    rerender(
      <Transcript chat={ended(extra)} copiedIndex={null} settings={defaultSettings} onRegenerate={vi.fn()} onSwitchVersion={vi.fn()} onEditMessage={vi.fn()} onApproval={vi.fn()} copyToClipboard={vi.fn()} t={t} />,
    );
  };

  it("announces a finished reply as complete", () => {
    end({});
    expect(screen.queryByText(t("turnComplete"))).toBeTruthy();
  });

  it("does not announce a reply that was cut off or failed as complete", () => {
    end({ cut: true });
    expect(screen.queryByText(t("turnComplete"))).toBeNull();
    cleanup();
    end({ failed: true, error: "The connection failed." });
    expect(screen.queryByText(t("turnComplete"))).toBeNull();
  });
});

describe("scrolling away from the latest turn", () => {
  it("offers a way back to the latest message", () => {
    const { container } = renderTranscript(chatWith([]));
    scrollUp(container);

    expect(screen.getByRole("button", { name: "Jump to latest" })).toBeTruthy();
  });

  it("keeps a waiting approval in reach instead", () => {
    const { container } = renderTranscript(chatWith([approval]));
    scrollUp(container);

    expect(screen.getByRole("status").textContent).toContain("Needs your approval");
    expect(screen.queryByRole("button", { name: "Jump to latest" })).toBeNull();

    fireEvent.click(screen.getByRole("button", { name: "Show" }));
    expect(document.activeElement).toBe(screen.getByRole("button", { name: "Allow once" }));
  });

  it("drops the bar once the approval is answered", () => {
    const { container } = renderTranscript(chatWith([{ ...approval, answer: "once" }]));
    scrollUp(container);

    expect(screen.queryByRole("status")).toBeNull();
  });

  it("marks scrolled away on scroll up event without pointer dragging", () => {
    const { container } = renderTranscript(chatWith([]));
    const scroller = container.querySelector(".overflow-y-auto") as HTMLDivElement;

    Object.defineProperty(scroller, "scrollHeight", { value: 1000, configurable: true });
    Object.defineProperty(scroller, "clientHeight", { value: 400, configurable: true });
    Object.defineProperty(scroller, "scrollTop", { value: 600, writable: true, configurable: true });

    fireEvent.scroll(scroller);

    scroller.scrollTop = 200;
    fireEvent.scroll(scroller);

    const jumpBtn = screen.getByRole("button", { name: "Jump to latest" });
    expect(jumpBtn).toBeTruthy();

    fireEvent.click(jumpBtn);
    expect(screen.queryByRole("button", { name: "Jump to latest" })).toBeNull();
  });

  it("resets scroll position and jump button when switching chat sessions", () => {
    const { container, rerender } = renderTranscript(chatWith([]));
    scrollUp(container);
    expect(screen.getByRole("button", { name: "Jump to latest" })).toBeTruthy();

    const otherChat = { ...chatWith([]), id: "c2" };
    rerender(
      <Transcript
        chat={otherChat}
        copiedIndex={null}
        settings={defaultSettings}
        onRegenerate={vi.fn()}
        onSwitchVersion={vi.fn()}
        onEditMessage={vi.fn()}
        onApproval={vi.fn()}
        copyToClipboard={vi.fn()}
        t={t}
      />,
    );

    expect(screen.queryByRole("button", { name: "Jump to latest" })).toBeNull();
  });
});

describe("a note added before the next turn", () => {
  const queueWith = (pendingSteers: string[], chatId = "c1"): ComposerQueue =>
    ({ chatId, queue: [], pendingSteers }) as unknown as ComposerQueue;

  const renderWith = (queue: ComposerQueue, chat = chatWith([])) =>
    render(
      <ComposerQueueContext.Provider value={queue}>
        <Transcript
          chat={chat}
          copiedIndex={null}
          settings={defaultSettings}
          onRegenerate={vi.fn()}
          onSwitchVersion={vi.fn()}
          onEditMessage={vi.fn()}
          onApproval={vi.fn()}
          copyToClipboard={vi.fn()}
          t={t}
        />
      </ComposerQueueContext.Provider>,
    );

  it("shows in the transcript as sent while the turn runs", () => {
    renderWith(queueWith(["use tabs"]));

    const note = screen.getByText("use tabs").parentElement!;
    expect(note.textContent).toContain("You added");
    expect(note.textContent).toContain("before the next turn");
  });

  it("stays out of another chat and out of a finished turn", () => {
    renderWith(queueWith(["use tabs"], "elsewhere"));
    expect(screen.queryByText("use tabs")).toBeNull();
    cleanup();

    renderWith(queueWith(["use tabs"]), { ...chatWith([]), isGenerating: false });
    expect(screen.queryByText("use tabs")).toBeNull();
  });
});

describe("opening a saved chat", () => {
  /** jsdom has no layout: the box reports a height the test sets and clamps scrollTop like a browser. */
  const observers: { callback: ResizeObserverCallback; observed: number; disconnected: boolean }[] = [];
  let height = 0;
  let top = 0;

  beforeEach(() => {
    observers.length = 0;
    vi.stubGlobal(
      "ResizeObserver",
      class {
        entry: (typeof observers)[number];
        constructor(callback: ResizeObserverCallback) {
          this.entry = { callback, observed: 0, disconnected: false };
          observers.push(this.entry);
        }
        observe() {
          this.entry.observed++;
        }
        disconnect() {
          this.entry.disconnected = true;
        }
      },
    );
  });

  afterEach(() => vi.unstubAllGlobals());

  const savedChat = (id: string) =>
    ({
      id,
      title: "Saved",
      isGenerating: false,
      messages: Array.from({ length: 40 }, (_, i) => ({ id: `${id}-${i}`, role: i % 2 ? "assistant" : "user", content: `Turn ${i}` })),
    }) as unknown as ChatSession;

  const transcript = (chat: ChatSession) => (
    <Transcript chat={chat} copiedIndex={null} settings={defaultSettings} onRegenerate={vi.fn()} onSwitchVersion={vi.fn()} onEditMessage={vi.fn()} copyToClipboard={vi.fn()} t={t} />
  );

  /** Gives the scroll box a fake layout before the switch effect reads it. */
  const withLayout = () => {
    height = 1000;
    top = 0;
    const descriptors = {
      scrollHeight: { get: () => height, configurable: true },
      clientHeight: { get: () => 400, configurable: true },
      scrollTop: { get: () => top, set: (value: number) => (top = Math.max(0, Math.min(value, height - 400))), configurable: true },
    };
    Object.defineProperties(HTMLDivElement.prototype, descriptors);
  };

  afterEach(() => {
    for (const name of ["scrollHeight", "clientHeight", "scrollTop"]) delete (HTMLDivElement.prototype as unknown as Record<string, unknown>)[name];
  });

  /** Late content (pictures, highlighted code, diagrams) makes the transcript taller. */
  const grow = (to: number) => {
    height = to;
    for (const one of observers.filter((entry) => !entry.disconnected)) one.callback([], {} as ResizeObserver);
  };

  const gap = () => height - top - 400;

  it("ends within 1px of the bottom after pictures and code blocks render", () => {
    withLayout();
    render(transcript(savedChat("c1")));
    expect(gap()).toBeLessThanOrEqual(1);

    grow(2600);
    grow(4100);
    expect(gap()).toBeLessThanOrEqual(1);
  });

  it("stays put when a row is opened at the end of the chat", () => {
    withLayout();
    const chat = savedChat("c1");
    const steps = [{ id: "think", type: "thinking", content: "The counts come first.", isComplete: true }];
    chat.messages[chat.messages.length - 1] = { id: "last", role: "assistant", content: "Fewer trips.", steps } as ChatSession["messages"][number];
    render(transcript(chat));
    grow(2600);
    expect(top).toBe(2200);

    fireEvent.click(screen.getByTestId("step-details-toggle"));
    act(() => grow(2900));
    expect(top).toBe(2200);
    expect(screen.getByRole("button", { name: "Jump to latest" })).toBeTruthy();

    // The scroll that keeps a row in place ends near the bottom, which is not the user going back there.
    top = 2450;
    fireEvent.scroll(document.querySelector("[data-scroller]")!);
    act(() => grow(3000));
    expect(top).toBe(2450);
  });

  it("stays where the user scrolled while the rest loads", () => {
    withLayout();
    const { container } = render(transcript(savedChat("c1")));
    grow(2600);
    const scroller = container.querySelector(".overflow-y-auto")!;

    fireEvent.wheel(scroller, { deltaY: -100 });
    grow(4100);
    expect(top).toBe(2200);

    fireEvent.click(screen.getByRole("button", { name: "Jump to latest" }));
    grow(4500);
    expect(gap()).toBeLessThanOrEqual(1);
  });

  it("drops Jump to latest when a rewind cuts the transcript back to where the user is", () => {
    withLayout();
    const { container } = render(transcript(savedChat("c1")));
    grow(2600);
    fireEvent.wheel(container.querySelector(".overflow-y-auto")!, { deltaY: -100 });
    top = 900;
    grow(3000);
    expect(screen.getByRole("button", { name: "Jump to latest" })).toBeTruthy();

    // The later turns are gone and the list now ends at the view, with no scroll event.
    act(() => grow(top + 400));
    expect(screen.queryByRole("button", { name: "Jump to latest" })).toBeNull();
    grow(1800);
    expect(gap()).toBeLessThanOrEqual(1);
  });

  it("turns the browser's own scroll anchoring off only while it follows the end", () => {
    withLayout();
    const { container } = render(transcript(savedChat("c1")));
    const scroller = container.querySelector<HTMLElement>(".overflow-y-auto")!;
    expect(scroller.getAttribute("style")).toContain("overflow-anchor: none");

    fireEvent.wheel(scroller, { deltaY: -100 });
    expect(scroller.getAttribute("style") ?? "").not.toContain("overflow-anchor");
  });

  it("stays put after a scrollbar or keyboard scroll up too", () => {
    withLayout();
    const { container } = render(transcript(savedChat("c1")));
    const scroller = container.querySelector(".overflow-y-auto")!;
    fireEvent.scroll(scroller);
    top = 300;
    fireEvent.scroll(scroller);

    grow(3000);
    expect(top).toBe(300);
  });

  it("keeps following when a row goes and a card comes before the browser reports the move", () => {
    withLayout();
    const chat = savedChat("c1");
    const { container, rerender } = render(transcript(chat));
    const scroller = container.querySelector(".overflow-y-auto")!;
    fireEvent.scroll(scroller);

    // The shorter transcript moves the box up by itself; the card lands before that scroll event is handled.
    height = 800;
    top = 400;
    rerender(transcript({ ...chat, messages: [...chat.messages] }));
    height = 1100;
    fireEvent.scroll(scroller);
    grow(1100);

    expect(gap()).toBeLessThanOrEqual(1);
    expect(screen.queryByRole("button", { name: "Jump to latest" })).toBeNull();
  });

  const input: Record<string, (scroller: Element) => void> = {
    wheel: (scroller) => fireEvent.wheel(scroller, { deltaY: -40 }),
    "arrow key": () => fireEvent.keyDown(document.body, { key: "ArrowUp" }),
    scrollbar: (scroller) => fireEvent.pointerDown(scroller),
    touch: (scroller) => fireEvent.touchStart(scroller),
  };

  it.each(Object.keys(input))("stays put after a small scroll up by %s while the reply grows", (how) => {
    withLayout();
    const { container } = render(transcript(savedChat("c1")));
    const scroller = container.querySelector(".overflow-y-auto")!;
    grow(2600);
    fireEvent.scroll(scroller);

    // A new line lands between two frames, so the scroll event comes before the observer.
    input[how](scroller);
    height = 2624;
    top = 2160;
    fireEvent.scroll(scroller);
    grow(2624);

    expect(top).toBe(2160);
  });

  it("keeps following content that shrinks after a drag that ended outside the transcript", () => {
    withLayout();
    const { container } = render(transcript(savedChat("c1")));
    const scroller = container.querySelector(".overflow-y-auto")!;
    fireEvent.scroll(scroller);
    fireEvent.pointerDown(scroller);
    fireEvent.pointerUp(document.body);

    height = 1100;
    top = 400;
    fireEvent.scroll(scroller);
    grow(1100);

    expect(gap()).toBeLessThanOrEqual(1);
  });

  it("does not go back to following on a scroll event that did not move down", () => {
    withLayout();
    const { container } = render(transcript(savedChat("c1")));
    const scroller = container.querySelector(".overflow-y-auto")!;
    fireEvent.scroll(scroller);
    fireEvent.wheel(scroller, { deltaY: -40 });
    top = 560;
    fireEvent.scroll(scroller);
    fireEvent.scroll(scroller);

    expect(screen.getByRole("button", { name: "Jump to latest" })).toBeTruthy();
    grow(1500);
    expect(top).toBe(560);
  });

  it("lets go of the end when the scroll event of its last step down comes after the user's wheel", () => {
    withLayout();
    const { container } = render(transcript(savedChat("c1")));
    const scroller = container.querySelector(".overflow-y-auto")!;
    fireEvent.scroll(scroller);
    grow(1060);
    fireEvent.wheel(scroller, { deltaY: -40 });
    fireEvent.scroll(scroller);
    grow(1120);

    expect(top).toBe(660);
    expect(screen.getByRole("button", { name: "Jump to latest" })).toBeTruthy();
  });

  describe("where the browser does not hold the place being read", () => {
    /** How much higher the first turn is than the others, which are 100 px each. */
    let extra = 0;

    const laidOut = () => {
      withLayout();
      extra = 0;
      vi.stubGlobal("CSS", { supports: () => false });
      vi.spyOn(Element.prototype, "getClientRects").mockReturnValue([{}] as unknown as DOMRectList);
      const { container } = render(transcript(savedChat("c1")));
      const scroller = container.querySelector<HTMLElement>(".overflow-y-auto")!;
      const content = scroller.firstElementChild as HTMLElement;
      const margin = () => parseFloat(content.style.marginTop) || 0;
      vi.spyOn(Element.prototype, "getBoundingClientRect").mockImplementation(function (this: Element) {
        const index = [...content.children].findIndex((row) => row.contains(this));
        if (index < 0) return { top: 0, bottom: 400, height: 400 } as DOMRect;
        const from = margin() - top + index * 100 + (index ? extra : 0);
        return { top: from, bottom: from + 100 + (index ? 0 : extra) } as DOMRect;
      });
      grow(4000);
      const rowAt = (index: number) => content.children[index].getBoundingClientRect().top;
      const growFirst = (by: number) => {
        extra += by;
        grow(height + by);
      };
      return { scroller, rowAt, growFirst };
    };

    afterEach(() => vi.restoreAllMocks());

    it("keeps the turn being read still when one above it grows", () => {
      const { scroller, rowAt, growFirst } = laidOut();
      fireEvent.wheel(scroller, { deltaY: -100 });
      top = 3000;
      fireEvent.scroll(scroller);
      expect(rowAt(30)).toBe(0);

      growFirst(540);
      expect(rowAt(30)).toBe(0);
      expect(screen.getByRole("button", { name: "Jump to latest" })).toBeTruthy();
    });

    it("still ends at the latest message after the place was held", () => {
      const { scroller, growFirst } = laidOut();
      fireEvent.wheel(scroller, { deltaY: -100 });
      top = 3000;
      fireEvent.scroll(scroller);
      growFirst(540);

      fireEvent.click(screen.getByRole("button", { name: "Jump to latest" }));
      grow(height);
      expect((scroller.firstElementChild as HTMLElement).style.marginTop).toBe("");
      expect(gap()).toBeLessThanOrEqual(1);
    });
  });

  it("lets go of the old chat's observer on a switch and on unmount", () => {
    withLayout();
    const { rerender, unmount } = render(transcript(savedChat("c1")));
    rerender(transcript(savedChat("c2")));
    expect(observers.map((one) => one.disconnected)).toEqual([true, false]);

    unmount();
    expect(observers.every((one) => one.disconnected)).toBe(true);
  });
});
