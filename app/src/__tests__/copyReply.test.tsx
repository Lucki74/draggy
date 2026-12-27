// @vitest-environment jsdom
import { afterEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { copyReply, replyHtml } from "../chat/replyHtml";
import ChatScreen from "../ChatScreen";
import { defaultSettings } from "../app/settings";

/** The copy button under an answer gives a code editor Markdown and an e-mail formatted text. */

afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
  Reflect.deleteProperty(navigator, "clipboard");
});

/** The pasted piece as an editor would hold it. */
const pasted = (markdown: string) => new DOMParser().parseFromString(replyHtml(markdown), "text/html").body;

describe("an answer pasted into an e-mail or a document", () => {
  it("arrives with its headings, lists, emphasis and links", () => {
    const body = pasted("## Trip\n\n1. **Pack** the [map](https://example.com/map)\n   - and *water*\n2. Go\n\n- [x] tickets\n- [ ] hotel");

    expect(body.querySelector("h2")?.textContent).toBe("Trip");
    expect(body.querySelector("ol > li > strong")?.textContent).toBe("Pack");
    expect(body.querySelector("ol ul em")?.textContent).toBe("water");
    expect(body.querySelector("a")?.getAttribute("href")).toBe("https://example.com/map");
    expect(body.textContent).toContain("☑ tickets");
    expect(body.textContent).toContain("☐ hotel");
  });

  it("arrives with a table that shows its lines and keeps its columns aligned", () => {
    const body = pasted("| Day | Cost |\n| --- | ---: |\n| Mon | 40 \\| 50 |");
    const table = body.querySelector("table")!;

    expect(table.getAttribute("border")).toBe("1");
    expect([...table.querySelectorAll("tr")].map((row) => [...row.children].map((cell) => cell.textContent))).toEqual([
      ["Day", "Cost"],
      ["Mon", "40 | 50"],
    ]);
    expect((table.querySelector("td:last-child") as HTMLElement).style.textAlign).toBe("right");
  });

  it("arrives with code as written, without the block's label, buttons or colours", () => {
    const code = "const a = 1;\n\nif (a < 2) {\n  run(\"<b>\");\n}";
    const html = replyHtml(`Run this:\n\n\`\`\`ts\n${code}\n\`\`\``);
    const body = new DOMParser().parseFromString(html, "text/html").body;

    expect(body.querySelector("pre > code")?.textContent).toBe(code);
    expect(body.textContent?.trim()).toBe(`Run this:\n${code}`);
    expect(html).not.toMatch(/class=|style=|<span/);
  });

  it("gives the code of a page or a diagram, never the drawing", () => {
    expect(pasted("```html\n<h1>Hi</h1>\n```").querySelector("pre")?.textContent).toBe("<h1>Hi</h1>");
    expect(pasted("```mermaid\ngraph TD; A-->B\n```").querySelector("pre")?.textContent).toBe("graph TD; A-->B");
  });

  it.each([
    ["$E = mc^2$", "<i>E</i>=<i>m</i><i>c</i><sup>2</sup>"],
    ["$\\frac{a+b}{2}$", "(<i>a</i>+<i>b</i>)/2"],
    ["$\\frac{1}{2}mv^2$", "(1/2)<i>m</i><i>v</i><sup>2</sup>"],
    ["$\\dfrac{1}{2}mv^2$", "(1/2)<i>m</i><i>v</i><sup>2</sup>"],
    ["$\\frac{\\frac{a}{b}}{c}$", "(<i>a</i>/<i>b</i>)/<i>c</i>"],
    ["$\\sqrt{x_1}$", "√(<i>x</i><sub>1</sub>)"],
    ["$\\left(\\frac{a}{b}\\right)^2$", "(<i>a</i>/<i>b</i>)<sup>2</sup>"],
    ["$\\sum_{i=1}^n i$", "∑<sub><i>i</i>=1</sub><sup><i>n</i></sup><i>i</i>"],
    ["$\\binom{n}{k}$", "<code>\\binom{n}{k}</code>"],
    ["$\\hat{x}$", "<code>\\hat{x}</code>"],
  ])("writes the formula %s once, so that no editor can lose its meaning", (tex, html) => {
    expect(replyHtml(tex)).toBe(`<p>${html}</p>`);
  });

  it("links a web picture instead of loading it", () => {
    const body = pasted("![A lake](https://example.com/lake.png)\n\n{image}img_2|My chart{image}");

    expect(body.querySelector("img")).toBeNull();
    expect(body.querySelector("a")?.getAttribute("href")).toBe("https://example.com/lake.png");
    expect(body.textContent).toContain("A lake");
    expect(body.textContent).toContain("My chart");
  });

  it("keeps a callout's title and leaves its icon and the empty line out", () => {
    const body = pasted("> [!TIP]\n> Book early");

    expect(body.textContent?.replace(/\s+/g, " ").trim()).toBe("Tip Book early");
    expect(body.querySelector("br")).toBeNull();
    expect(body.querySelector("svg")).toBeNull();
  });
});

describe("the copy button under an answer", () => {
  /** The chat screen itself, with one question and one answer. */
  const openChat = () => {
    const ignore = () => {};
    const messages = [
      { id: "m1", role: "user" as const, content: "Say **hi**" },
      { id: "m2", role: "assistant" as const, content: "**Hi**" },
    ];
    render(
      <ChatScreen
        model="m" chat={{ id: "c1", title: "Chat", updatedAt: 0, isGenerating: false, messages }} surface="chat" settings={defaultSettings}
        onPatchSettings={ignore} onSendMessage={ignore} onRegenerate={ignore} onSwitchVersion={ignore} onEditMessage={ignore}
        onStopGeneration={ignore} onContinueGeneration={ignore} onSelectModel={ignore} onOpenSettings={ignore} onNewChat={ignore}
      />,
    );
    return screen.getAllByRole("button", { name: /^copy/i });
  };

  class Item {
    readonly parts: Record<string, Blob>;
    constructor(parts: Record<string, Blob>) {
      this.parts = parts;
    }
  }

  it("puts Markdown and HTML on the clipboard before the click is over", async () => {
    const write = vi.fn((_items: Item[]) => Promise.resolve());
    const writeText = vi.fn(() => Promise.resolve());
    vi.stubGlobal("ClipboardItem", Item);
    Object.defineProperty(navigator, "clipboard", { configurable: true, value: { write, writeText } });
    const [question, answer] = openChat();

    fireEvent.click(question);
    expect(writeText).toHaveBeenCalledWith("Say **hi**");
    expect(write).not.toHaveBeenCalled();

    fireEvent.click(answer);
    expect(write).toHaveBeenCalledTimes(1);
    const { parts } = write.mock.calls[0][0][0];
    expect(await parts["text/plain"].text()).toBe("**Hi**");
    expect(await parts["text/html"].text()).toBe("<p><strong>Hi</strong></p>");
  });

  it("still copies the Markdown where the system refuses formatted text", async () => {
    const writeText = vi.fn(() => Promise.resolve());
    vi.stubGlobal("ClipboardItem", Item);
    const write = () => Promise.reject(new Error("NotAllowedError"));
    Object.defineProperty(navigator, "clipboard", { configurable: true, value: { write, writeText } });

    await expect(copyReply("**Hi**")).resolves.toBe(true);
    expect(writeText).toHaveBeenCalledWith("**Hi**");
  });
});
