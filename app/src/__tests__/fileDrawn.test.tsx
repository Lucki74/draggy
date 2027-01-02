// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";
import { ProjectRootContext } from "../chat/openFileContext";
import { Transcript } from "../chat/Transcript";
import WorkBlock from "../chat/WorkBlock";
import { defaultSettings } from "../app/settings";
import { translations } from "../translations";
import type { ChatSession, SearchStep } from "../types";

/** A finished page the model saved as a file is drawn in the chat, like one written in the reply. */

const en = translations.en;
const t = (key: string) => en[key] ?? key;
const CARD = `<div style="padding: 20px; background: #f8fafc; color: #1e293b"><h3>Three plans</h3></div>`;

const file = (more: Partial<SearchStep> = {}): SearchStep =>
  ({ id: "f1", type: "create_file", content: "", isComplete: true, filename: "pricing.html", filepath: "/files/pricing.html", fileContent: CARD, ...more });
const show = (step = file(), root: string | null = null) =>
  render(<ProjectRootContext.Provider value={root}><WorkBlock step={step} t={t} /></ProjectRootContext.Provider>);
const drawing = () => document.querySelector<HTMLIFrameElement>("[data-code=html] iframe");

beforeEach(() => vi.stubGlobal("ResizeObserver", class { observe() {} unobserve() {} disconnect() {} }));
afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
});

describe("a page the model saved as a file", () => {
  it("is drawn in the chat, and the file is still there to open", () => {
    show();
    expect(drawing()?.getAttribute("srcdoc")).toContain("Three plans");
    expect(drawing()?.getAttribute("sandbox")).toBe("allow-same-origin");
    expect(screen.getByText("pricing.html")).toBeTruthy();
    expect(screen.getByRole("button", { name: en.openFile })).toBeTruthy();
  });

  it("shows its code on request, like any drawing", () => {
    show();
    fireEvent.click(screen.getByRole("button", { name: en.htmlShowCode }));
    expect(drawing()).toBeNull();
    expect(document.querySelector("[data-code=html] code")?.textContent).toBe(CARD);
  });

  it("does not stretch the chat when it is as long as a website", async () => {
    show();
    const view = drawing()!.contentWindow as unknown as { Element: typeof Element };
    Object.defineProperty(view.Element.prototype, "scrollHeight", { configurable: true, get: () => 9000 });
    await act(async () => void fireEvent.load(drawing()!));
    expect(drawing()!.parentElement!.style.height).toBe("480px");
    fireEvent.click(screen.getByRole("button", { name: en.htmlShowAll }));
    expect(drawing()!.parentElement!.style.height).toBe("6000px");
  });

  it.each([
    ["it was made in a project", file(), "/work/shop"],
    ["it is still being written", file({ isComplete: false }), null],
    ["it is no web page", file({ filename: "pricing.md", fileContent: "# Three plans" }), null],
    ["there is nothing to see in it", file({ fileContent: "<script>start()</script>" }), null],
    ["it is too long to draw", file({ fileContent: CARD + "<!-- -->".repeat(30_000) }), null],
  ])("stays a file card when %s", (_, step, root) => {
    show(step, root);
    expect(drawing()).toBeNull();
    expect(screen.getByTestId("file-step")).toBeTruthy();
  });

  it("is a still picture when its scripts may not run, and says so", () => {
    show(file({ fileContent: `${CARD}<script>start()</script>` }));
    expect(drawing()?.getAttribute("sandbox")).toBe("allow-same-origin");
    expect(drawing()?.getAttribute("srcdoc")).not.toContain("start()");
    expect(screen.getByText(en.htmlScriptsOff)).toBeTruthy();
  });

  it("opens on its code when only its scripts would draw something, and says that they are off when previewed", () => {
    const game = `<style>canvas{width:100%}</style><canvas id="board"></canvas><script>start()</script>`;
    show(file({ fileContent: game }));
    expect(drawing()).toBeNull();
    expect(screen.getByTestId("live-args-tail").textContent).toBe(game);
    expect(screen.queryByText(en.htmlScriptsOff)).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: en.preview }));
    expect(screen.queryByTestId("live-args-tail")).toBeNull();
    expect(screen.getByText(en.htmlScriptsOff)).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: en.source }));
    expect(screen.getByTestId("live-args-tail")).toBeTruthy();
  });

  it("follows a file being written, and shows a finished one from its first line", () => {
    const height = vi.spyOn(Element.prototype, "scrollHeight", "get").mockReturnValue(900);
    const card = (isComplete: boolean) => <WorkBlock step={file({ isComplete, filename: "rename.py", fileContent: "import os\n".repeat(60) })} t={t} />;
    const { rerender } = render(card(false));
    expect(screen.getByTestId("live-args-tail").scrollTop).toBe(900);
    rerender(card(true));
    expect(screen.getByTestId("live-args-tail").scrollTop).toBe(0);
    height.mockRestore();
  });

  it("stays as it is with scripts in a project", () => {
    show(file({ fileContent: `${CARD}<script>start()</script>` }), "/work/shop");
    expect(screen.queryByTestId("live-args-tail")).toBeNull();
    expect(screen.queryByText(en.htmlScriptsOff)).toBeNull();
  });

  it("stays in sight when the turn is over, whatever was done before and after it", () => {
    const command = (id: string): SearchStep => ({ id, type: "command", content: "npm test", isComplete: true, stdout: "all passed" });
    const chat = (isGenerating: boolean) =>
      ({
        id: "c1", title: "Prices", isGenerating,
        messages: [
          { id: "u1", role: "user", content: "Show me the prices" },
          { id: "a1", role: "assistant", content: isGenerating ? "" : "Here are the three plans.", steps: [command("before"), file(), command("after")] },
        ],
      }) as unknown as ChatSession;
    const transcript = (isGenerating: boolean) => (
      <Transcript chat={chat(isGenerating)} copiedIndex={null} settings={defaultSettings} onRegenerate={vi.fn()} onSwitchVersion={vi.fn()} onEditMessage={vi.fn()} copyToClipboard={vi.fn()} t={t} />
    );
    const isInSight = () => {
      expect(screen.getAllByTestId("process-fold").length).toBeGreaterThan(0);
      expect(drawing()).not.toBeNull();
      expect(drawing()!.closest("[data-testid=process-fold]")).toBeNull();
    };
    const { rerender, unmount } = render(transcript(true));
    isInSight();
    rerender(transcript(false));
    isInSight();
    unmount();
    render(transcript(false));
    isInSight();
  });
});
