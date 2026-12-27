// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";
import ThinkingRow from "../chat/ThinkingRow";
import WorkBlock from "../chat/WorkBlock";
import MessageItem from "../chat/MessageItem";
import { TranscriptViewContext, type TranscriptView } from "../chat/transcriptView";
import { defaultSettings } from "../app/settings";
import { translations } from "../translations";
import type { SearchStep } from "../types";

const t = (key: string) => translations.en[key] || key;

const thought: SearchStep = { id: "think", type: "thinking", content: "The counts come first.\n\nThen the rain for the same days.", isComplete: true, thoughtTime: 12 };
const thinking: SearchStep = { ...thought, isComplete: false, thoughtTime: undefined };
const command: SearchStep = { id: "run", type: "command", content: "Ran `python compare.py`", isComplete: true, stdout: "22% fewer trips" };

/** jsdom has no layout, so the limited box reports the heights set here, and the text of a line its width. */
const layout = { content: 0, view: 288, target: 0 };
const watching = new Set<() => void>();

beforeEach(() => {
  layout.content = 0;
  layout.target = 0;
  vi.spyOn(Element.prototype, "scrollWidth", "get").mockImplementation(() => layout.target);
  const isBox = (node: Element) => node.getAttribute("data-testid") === "step-box";
  vi.spyOn(Element.prototype, "scrollHeight", "get").mockImplementation(function (this: Element) { return isBox(this) ? layout.content : 0; });
  vi.spyOn(Element.prototype, "clientHeight", "get").mockImplementation(function (this: Element) { return isBox(this) ? layout.view : 0; });
  vi.stubGlobal("ResizeObserver", class {
    run: () => void;
    constructor(callback: () => void) { this.run = callback; }
    observe() { watching.add(this.run); }
    disconnect() { watching.delete(this.run); }
  });
});

afterEach(() => {
  cleanup();
  watching.clear();
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
});

const grow = (to: number) => act(() => {
  layout.content = to;
  watching.forEach((run) => run());
});

const inView = (view: TranscriptView, node: React.ReactNode) => <TranscriptViewContext.Provider value={view}>{node}</TranscriptViewContext.Provider>;
const row = (step: SearchStep) => <ThinkingRow step={step} isGenerating={!step.isComplete} t={t} />;
const line = () => screen.getByTestId("step-details-toggle");
const isOpen = () => line().getAttribute("aria-expanded") === "true";

describe("a row's three steps", () => {
  it("goes from the line to a box, from the box to all of it, and back to the line", () => {
    layout.content = 900;
    render(row(thought));
    expect(line().textContent).toContain("The counts come first.");
    expect(line().textContent).toContain("12s");
    expect(screen.queryByTestId("step-box")).toBeNull();

    fireEvent.click(line());
    expect(line().textContent).toContain("Thought for 12s");
    expect(screen.getByTestId("step-box").classList).toContain("is-limited");
    expect(screen.getByRole("region", { name: "Thought for 12s" }).tabIndex).toBe(0);

    fireEvent.click(screen.getByRole("button", { name: "Show all" }));
    expect(screen.getByTestId("step-box").classList).not.toContain("is-limited");

    fireEvent.click(screen.getByRole("button", { name: "Close" }));
    expect(screen.queryByTestId("step-box")).toBeNull();
    expect(document.activeElement).toBe(line());
  });

  it("offers no second step when the box already shows everything", () => {
    layout.content = 100;
    render(row(thought));
    fireEvent.click(line());
    expect(screen.queryByRole("button", { name: "Show all" })).toBeNull();
    fireEvent.click(line());
    expect(isOpen()).toBe(false);
  });

  it("is the same for a tool call", () => {
    layout.content = 900;
    render(<WorkBlock step={command} t={t} />);
    expect(screen.queryByText("22% fewer trips")).toBeNull();
    fireEvent.click(line());
    expect(screen.getByText("22% fewer trips")).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "Show all" }));
    fireEvent.click(line());
    expect(screen.queryByText("22% fewer trips")).toBeNull();
  });
});

describe("the command inside an opened row", () => {
  const target = () => screen.queryByTestId("step-target")?.textContent;

  it("is left out while the line shows all of it", () => {
    render(<WorkBlock step={command} t={t} />);
    fireEvent.click(line());
    expect(target()).toBeUndefined();
  });

  it("is there in full once the line cuts it off, as when the window narrows", () => {
    render(<WorkBlock step={command} t={t} />);
    fireEvent.click(line());
    layout.target = 300;
    grow(100);
    expect(target()).toBe("python compare.py");
  });

  it("is there with its line breaks, and is enough to open a row that printed nothing", () => {
    render(<WorkBlock step={{ ...command, content: "Ran `cd data\npython compare.py`", stdout: "" }} t={t} />);
    fireEvent.click(line());
    expect(target()).toBe("cd data\npython compare.py");
  });
});

describe("the three views", () => {
  const depth = () => {
    const box = screen.queryByTestId("step-box");
    return box ? (box.classList.contains("is-limited") ? "box" : "full") : "line";
  };

  it.each([
    ["normal", "line", "line"],
    ["thinking", "box", "line"],
    ["verbose", "full", "full"],
  ] as const)("%s shows a finished thought as its %s and a tool call as its %s", (view, forThought, forStep) => {
    render(inView(view, row(thought)));
    expect(depth()).toBe(forThought);
    cleanup();
    render(inView(view, <WorkBlock step={command} t={t} />));
    expect(depth()).toBe(forStep);
  });

  it("gives way to a click on the row", () => {
    render(inView("thinking", row(thought)));
    fireEvent.click(line());
    expect(depth()).toBe("line");
  });
});

describe("a thought while it streams", () => {
  it("shows its newest words, and tells a screen reader only that it is thinking", () => {
    const { rerender } = render(row(thinking));
    expect(line().textContent).toContain("Then the rain for the same days.");
    expect(screen.getByRole("status").textContent).toBe("Thinking");
    expect(screen.getByRole("button", { name: "Thinking" })).toBe(line());
    rerender(row({ ...thinking, content: `${thinking.content} Now I compare the weekdays` }));
    expect(line().textContent).toContain("Now I compare the weekdays");
    expect(screen.getByRole("button", { name: "Thinking" })).toBe(line());
  });

  it("keeps the newest text in view until the reader scrolls up", () => {
    layout.content = 400;
    render(row(thinking));
    fireEvent.click(line());
    const box = screen.getByTestId("step-box");
    expect(box.scrollTop).toBe(400);
    fireEvent.scroll(box);
    grow(600);
    expect(box.scrollTop).toBe(600);
    fireEvent.scroll(box);

    box.scrollTop = 100;
    fireEvent.scroll(box);
    grow(900);
    expect(box.scrollTop).toBe(100);

    box.scrollTop = 900 - layout.view;
    fireEvent.scroll(box);
    grow(1200);
    expect(box.scrollTop).toBe(1200);
  });
});

describe("thinking a provider keeps to itself", () => {
  it("is one plain sentence that can't be opened", () => {
    render(row({ ...thought, content: "", hiddenTokens: 840 }));
    expect(screen.getByText(t("thoughtNotShared"))).toBeTruthy();
    expect(screen.queryByTestId("step-details-toggle")).toBeNull();
  });

  it("draws nothing while a thought has no text and no count", () => {
    const { container } = render(row({ ...thinking, content: "" }));
    expect(container.textContent).toBe("");
  });
});

describe("a turn", () => {
  const turn = (steps: SearchStep[], isGenerating: boolean) => (
    <MessageItem
      msg={{ id: "turn", role: "assistant", content: isGenerating ? "" : "Fewer trips.", steps }}
      idx={0}
      isGenerating={isGenerating}
      isLast
      onRegenerate={vi.fn()}
      onSwitchVersion={vi.fn()}
      copiedIndex={null}
      copyToClipboard={vi.fn()}
      settings={defaultSettings}
      onEditMessage={vi.fn()}
    />
  );

  const running = { ...command, isComplete: false, stdout: undefined };
  const failedRead = { id: "read", type: "error", content: "Reading **2024.csv**", isComplete: true, reason: "Not found." } as SearchStep;
  const prose = { id: "prose", type: "text", content: "Rain explains most of it.", isComplete: true } as SearchStep;
  const question = { id: "ask", type: "question", content: "", isComplete: true, question: { id: "q", text: "Which year?", options: [], multiple: false }, reply: "cancelled" } as unknown as SearchStep;
  /** The rows on screen, a summary included, in order. */
  const rows = () => screen.queryAllByTestId("work-rail").flatMap((rail) => [...rail.querySelectorAll(".rail-item")]);
  const texts = () => rows().map((one) => one.textContent);
  const buttonOf = (one: Element) => one.querySelector("button")!;

  it("keeps the line of a stored reply that only thought, and the thought behind it", () => {
    render(turn([thought], false));
    expect(texts()).toHaveLength(1);
    expect(texts()[0]).toContain("The counts come first.");
    expect(texts()[0]).toContain("12s");
    expect(screen.getByText("Fewer trips.")).toBeTruthy();
    fireEvent.click(line());
    expect(screen.getByTestId("step-box").textContent).toBe(thought.content);
  });

  it("keeps text and work in the order they happened, with one line for the work between two texts", () => {
    const { container } = render(turn([thought, prose, command, failedRead], false));
    expect(texts()).toHaveLength(2);
    expect(texts()[1]).toBe("Ran 1 command·1 failed");
    expect(screen.getByText("1 failed").className).toContain("text-danger");
    const order = ["The counts come first.", "Rain explains most of it.", "Ran 1 command", "Fewer trips."].map((words) => container.textContent!.indexOf(words));
    expect(order).toEqual([...order].sort((a, b) => a - b));
    expect(order).not.toContain(-1);
  });

  it("keeps the step it is on as the last line while it runs", () => {
    const { rerender } = render(turn([thinking], true));
    expect(texts()).toHaveLength(1);
    rerender(turn([thought, running], true));
    expect(texts()).toHaveLength(2);
    rerender(turn([thought, command, { ...thinking, id: "next", content: "Rain explains it all." }], true));
    expect(texts()).toHaveLength(2);
    expect(texts()[0]).toBe("Ran 1 command");
    expect(texts()[1]).toContain("Rain explains it all.");
    rerender(turn([thought, command, { ...thought, id: "next" }], false));
    expect(texts()).toEqual(["Ran 1 command"]);
  });

  it("lists its steps after a click on the summary, and goes on doing so to the end", () => {
    const { rerender } = render(turn([thought, command, running], true));
    fireEvent.click(buttonOf(rows()[0]));
    expect(rows()).toHaveLength(4);
    expect(screen.queryByTestId("step-box")).toBeNull();
    rerender(turn([thought, command, { ...command, id: "again" }, { ...running, id: "last" }], true));
    expect(rows()).toHaveLength(5);
    rerender(turn([thought, command, { ...command, id: "again" }, { ...command, id: "last" }], false));
    expect(rows()).toHaveLength(5);
    fireEvent.click(buttonOf(rows()[0]));
    expect(rows()).toHaveLength(1);
  });

  it("keeps an opened thought open as steps arrive and at the end, and folds once it is closed", () => {
    const { rerender } = render(turn([thinking], true));
    fireEvent.click(line());
    rerender(turn([thought, command, running], true));
    expect(screen.getByTestId("step-box").textContent).toContain("Then the rain");
    rerender(turn([thought, command, { ...command, id: "again" }], false));
    expect(screen.getByTestId("step-box").textContent).toContain("Then the rain");
    fireEvent.click(buttonOf(rows()[0]));
    expect(texts()).toEqual(["Ran 2 commands"]);
    expect(document.activeElement).toBe(buttonOf(rows()[0]));
  });

  it("never hides a question or an approval, and says so when a call was declined", () => {
    const approval = { id: "ok", type: "approval", content: "", isComplete: false, approval: { id: "ok", kind: "command", tool: "run_command", target: "npm run chart", reason: "Runs a command." } } as unknown as SearchStep;
    const { rerender } = render(turn([thought, command, approval], true));
    expect(screen.getByText("npm run chart")).toBeTruthy();
    expect(texts()).toEqual(["Ran 1 command"]);
    rerender(turn([thought, command, question, { ...command, id: "second" }, { ...command, id: "third" }], false));
    expect(screen.getByText("Which year?")).toBeTruthy();
    expect([texts()[0], texts().at(-1)]).toEqual(["Ran 1 command", "Ran 2 commands"]);
    rerender(turn([{ ...approval, isComplete: true, answer: "no" } as SearchStep], false));
    expect(texts()[0]).toContain("Declined");
  });
});

describe("a thought that holds HTML and Markdown", () => {
  const typed = [
    "Could provide:",
    '<div style="border: 1px solid; padding: 20px"><h3>Hello</h3></div>',
    'A link <a href="https://example.com">but no need for one.',
    "",
    "It is **bold**, and $x^2$ too.",
    "```html",
    "<p>code</p>",
    "```",
    "    ![chart](https://example.com/chart.png)",
  ].join("\n");
  const step = { ...thought, content: typed };
  const drawn = "h3, a, strong, pre, code, img, .katex, [style]";

  it.each(["normal", "thinking", "verbose"] as const)("shows as typed in the %s view", (view) => {
    const { container } = render(inView(view, row(step)));
    expect(container.querySelector(drawn)).toBeNull();
    if (view === "normal") {
      expect(line().textContent).toContain('<div style="border: 1px solid; padding: 20px"><h3>Hello</h3></div>');
      fireEvent.click(line());
    }
    const words = screen.getByText((_, node) => node?.textContent === typed && node.children.length === 0);
    expect(words.className).toContain("whitespace-pre-wrap");
    expect(container.querySelector(drawn)).toBeNull();
  });

  it("shows as typed while it streams and inside a subagent", () => {
    const { container } = render(row({ ...step, isComplete: false, thoughtTime: undefined }));
    fireEvent.click(line());
    expect(container.querySelector(drawn)).toBeNull();
    cleanup();
    const agent = { id: "agent", type: "subagent", content: "", isComplete: true, subagent: { task: "Scan", label: "", status: "done", readOnly: true, toolCount: 0, steps: [step] } } as unknown as SearchStep;
    const child = render(inView("verbose", <WorkBlock step={agent} t={t} />));
    expect(child.container.textContent).toContain(typed);
    expect(child.container.querySelector(drawn)).toBeNull();
  });
});
