// @vitest-environment jsdom
import { afterEach, beforeAll, beforeEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, configure, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { defaultSettings } from "../app/settings";
import { FILL_EVENT, RESTORE_EVENT } from "../chat/mentions";
import { REPLY_COMPONENTS } from "../chat/markdown";
import { AsksForCodeContext } from "../chat/asksForCode";
import { ProjectRootContext } from "../chat/openFileContext";
import { SettledMarkdown } from "../chat/SettledMarkdown";
import { TurnSettingsContext } from "../chat/turnSettings";
import { translations } from "../translations";

// A busy computer needs longer for a drawing than the second that a test waits.
configure({ asyncUtilTimeout: 10_000 });

/** A page with scripts in a reply: it runs in a frame of its own, and stays a still picture wherever it may not. */

const en = translations.en;
const PAGE = `<div style="padding:1rem"><h3>Tip</h3><button onclick="add(1)">More</button></div><script>function add(n) {}</script>`;
const LINUX = "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/605.1.15";

const stage = vi.fn();
const release = vi.fn(async () => ({ success: true }));

interface Options {
  page?: string;
  isOn?: boolean;
  root?: string | null;
}
const reply = ({ page = PAGE, isOn = true, root = null }: Options = {}) => (
  <ProjectRootContext.Provider value={root}>
    <TurnSettingsContext.Provider value={{ ...defaultSettings, drawingScripts: isOn }}>
      <SettledMarkdown source={`Here:\n\n\`\`\`html\n${page}\n\`\`\``} components={REPLY_COMPONENTS} />
    </TurnSettingsContext.Provider>
  </ProjectRootContext.Provider>
);
const show = (options?: Options) => render(reply(options));
const frame = () => document.querySelector("iframe");
const live = async () => {
  await waitFor(() => expect(frame()?.getAttribute("sandbox")).toBe("allow-scripts"));
  const element = frame()!;
  const posted = vi.fn();
  const view = { postMessage: posted };
  Object.defineProperty(element, "contentWindow", { value: view, configurable: true });
  const tell = (data: unknown, source: unknown = view) =>
    act(async () => {
      const event = new MessageEvent("message", { data });
      Object.defineProperty(event, "source", { value: source });
      fireEvent(window, event);
    });
  return { element, posted, tell };
};
/** Still, with the line that says why. */
const isStill = async (why: string) => {
  await waitFor(() => expect(screen.getByText(why)).toBeTruthy());
  expect(frame()?.getAttribute("sandbox")).toBe("allow-same-origin");
  expect(frame()?.srcdoc).toContain("More</button>");
  expect(frame()?.srcdoc).not.toContain("add(");
};

/** The first page with scripts loads the parser. A busy computer needs longer for it than a test waits. */
beforeAll(() => Promise.all([import("../chat/framePage"), import("../chat/widgetFonts")]), 60_000);
beforeEach(() => {
  stage.mockReset().mockResolvedValue({ success: true, token: "t1", url: "widget://t1/" });
  release.mockClear();
  vi.stubGlobal("ResizeObserver", class { observe() {} disconnect() {} });
  vi.stubGlobal("navigator", { userAgent: LINUX, clipboard: {} });
  Object.assign(window, { draggy: { widgets: { stage, release } } });
});
afterEach(() => {
  cleanup();
  delete (window as { draggy?: unknown }).draggy;
  vi.unstubAllGlobals();
});

describe("a page with scripts in a reply", () => {
  it("runs in a frame with an origin of its own, and its address goes when the reply does", async () => {
    show();
    const { element } = await live();
    expect(element.getAttribute("src")).toBe("widget://t1/");
    expect(element.hasAttribute("srcdoc")).toBe(false);
    const [html, nonce] = stage.mock.calls[0];
    expect(html).toContain(`function add(n) {draggyStep();}`);
    expect(html).toContain(`nonce="${nonce}"`);
    cleanup();
    expect(release).toHaveBeenCalledWith("t1");
  });

  it("appears once it has told its height, and never gets taller than a page may be", async () => {
    show();
    const { element, tell } = await live();
    expect(element.className).toContain("opacity-0");
    expect(element.parentElement!.style.height).toBe("0px");
    await tell({ type: "resize", height: 210 });
    expect(element.className).not.toContain("opacity-0");
    expect(element.parentElement!.style.height).toBe("210px");
    await tell({ type: "resize", height: 1e9 });
    expect(element.style.height).toBe("6000px");
    expect(element.parentElement!.style.height).toBe("640px");
    fireEvent.click(screen.getByRole("button", { name: en.htmlShowAll }));
    expect(element.parentElement!.style.height).toBe("6000px");
  });

  it("is laid out in the same window each time the user scrolls back to it", async () => {
    const page = PAGE.replace("Tip", "Orbit of Europa");
    show({ page });
    const first = await live();
    const window = first.element.style.height;
    await first.tell({ type: "resize", height: 418 });
    expect(first.element.style.height).toBe("418px");
    cleanup();
    show({ page });
    const { element } = await live();
    expect(element.parentElement!.style.height).toBe("418px");
    expect(element.style.height).toBe(window);
  });

  it("hears only its own frame, and nothing it does not know", async () => {
    show();
    const { element, tell } = await live();
    await tell({ type: "resize", height: 210 });
    await tell({ type: "resize", height: 400 }, window);
    for (const data of [null, "resize", { type: "resize", height: -5 }, { type: "resize", height: "400" }, { type: "tool", name: "x" }]) await tell(data);
    expect(element.parentElement!.style.height).toBe("210px");
  });

  it("gets the new colours when the theme changes, and does not start again", async () => {
    show();
    const { posted, tell } = await live();
    await tell({ type: "resize", height: 210 });
    posted.mockClear();
    await act(async () => void document.body.classList.toggle("dark"));
    await waitFor(() => expect(posted).toHaveBeenCalledWith({ type: "looks", looks: expect.any(Array) }, "*"));
    expect(posted.mock.lastCall![0].looks[0].dark).toBe(true);
    expect(stage).toHaveBeenCalledTimes(1);
    document.body.classList.remove("dark");
  });

  it("keeps what it has drawn after an error, and Fix it only writes the message, ahead of what is typed", async () => {
    show();
    const filled = vi.fn();
    const replaced = vi.fn();
    window.addEventListener(RESTORE_EVENT, (event) => filled((event as CustomEvent<string>).detail), { once: true });
    window.addEventListener(FILL_EVENT, replaced, { once: true });
    const { element, tell } = await live();
    await tell({ type: "resize", height: 210 });
    await tell({ type: "trouble", text: `$& x is not defined\n${"y".repeat(900)}` });
    expect(screen.getByText(en.htmlTrouble)).toBeTruthy();
    expect(frame()).toBe(element);
    expect(filled).not.toHaveBeenCalled();
    fireEvent.click(screen.getByRole("button", { name: en.htmlFixIt }));
    expect(filled.mock.calls[0][0]).toContain("error: $& x is not defined yyy");
    expect(replaced).not.toHaveBeenCalled();
    expect(filled.mock.calls[0][0].length).toBeLessThan(400);
  });

  it("starts afresh for another version of the answer", async () => {
    const { rerender } = show({ page: PAGE.replace("{}", "{") });
    await isStill(en.htmlScriptsUnread);
    rerender(reply());
    const { element, tell } = await live();
    await tell({ type: "resize", height: 210 });
    await tell({ type: "trouble", text: "x is not defined" });
    rerender(reply({ page: PAGE.replace("Tip", "Another tip") }));
    await waitFor(() => expect(frame()).not.toBe(element));
    expect(screen.queryByText(en.htmlTrouble)).toBeNull();
    await live();
  });

  it("says that it was stopped when it never paused", async () => {
    show();
    const { tell } = await live();
    await tell({ type: "trouble", isSlow: true });
    expect(screen.getByText(en.htmlTooSlow)).toBeTruthy();
  });

  it.each([
    ["its script cannot be read", { page: PAGE.replace("{}", "{") }, undefined, en.htmlScriptsUnread],
    ["it is too large", {}, { success: false, reason: "too large" }, en.htmlTooLarge],
    ["it cannot start", {}, { success: false, reason: "no randomness" }, en.htmlScriptsFailed],
  ])("stays a picture when %s, and says so", async (_, options, answer, why) => {
    if (answer) stage.mockResolvedValue(answer);
    show(options);
    await isStill(why);
    fireEvent.click(screen.getByRole("button", { name: en.htmlShowCode }));
    expect(document.querySelector("[data-code] code")?.textContent).toContain("<script>");
  });

  it("stays a picture when the user turned scripts off", async () => {
    show({ isOn: false });
    await isStill(en.htmlScriptsOff);
    expect(stage).not.toHaveBeenCalled();
  });

  it("runs on macOS", async () => {
    vi.stubGlobal("navigator", { userAgent: "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/605.1.15", clipboard: {} });
    show();
    await live();
  });

  it("does not run on Windows yet", async () => {
    vi.stubGlobal("navigator", { userAgent: "Mozilla/5.0 (Windows NT 10.0; Win64; x64) Edg/131.0", clipboard: {} });
    show();
    await isStill(en.htmlScriptsOff);
  });

  it("starts with its code in a project, where it may need the files next to it", async () => {
    show({ root: "/work/shop" });
    expect(frame()).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: en.preview }));
    await live();
  });

  it("runs without a look of its own too, but stays code for someone who asked for code", async () => {
    const page = "<button>Go</button>\n<script>go()</script>";
    render(<AsksForCodeContext.Provider value>{reply({ page })}</AsksForCodeContext.Provider>);
    expect(frame()).toBeNull();
    cleanup();
    show({ page });
    await live();
  });
});
