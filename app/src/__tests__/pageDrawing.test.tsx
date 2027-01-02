// @vitest-environment jsdom
import { afterEach, beforeAll, beforeEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, configure, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { defaultSettings } from "../app/settings";
import { HtmlBlock } from "../chat/HtmlBlock";
import { AsksForCodeContext } from "../chat/asksForCode";
import { ProjectRootContext } from "../chat/openFileContext";
import { TurnSettingsContext } from "../chat/turnSettings";
import { translations } from "../translations";

// A busy computer needs longer for a drawing than the second that a test waits.
configure({ asyncUtilTimeout: 10_000 });

/** A drawing while it is written, and how the finished page takes its place. */

const en = translations.en;
const START = `<style>.card{padding:20px}</style><div class="card"><h3>Tip</h3><p id="sum"></p>`;
const PAGE = `${START}<button onclick="add(1)">More</button></div><script>function add(n) {}</script>`;

const stage = vi.fn();
let isReduced = false;
let moved: Element[] = [];
let watchers: (() => void)[] = [];

interface Options {
  isWriting?: boolean;
  root?: string | null;
  isOn?: boolean;
  wantsCode?: boolean;
}
const block = (value: string, { isWriting = true, root = null, isOn = true, wantsCode = false }: Options = {}) => (
  <AsksForCodeContext.Provider value={wantsCode}><ProjectRootContext.Provider value={root}>
    <TurnSettingsContext.Provider value={{ ...defaultSettings, drawingScripts: isOn }}>
      <HtmlBlock language="html" value={value} isWriting={isWriting} />
    </TurnSettingsContext.Provider>
  </ProjectRootContext.Provider></AsksForCodeContext.Provider>
);
const frames = () => [...document.querySelectorAll("iframe")];
const draft = () => document.querySelector<HTMLIFrameElement>("iframe[aria-hidden]");
const live = () => document.querySelector<HTMLIFrameElement>("iframe[sandbox=allow-scripts]");
const drawn = () => draft()!.contentDocument!.body;
const label = () => screen.queryByRole("status")?.textContent;
const wait = (ms: number) => act(() => new Promise((resolve) => setTimeout(resolve, ms)));

/** jsdom loads no srcdoc, moves nothing and measures nothing. */
async function openDraft(height = 100, isEmpty = false) {
  const view = draft()!.contentWindow as unknown as { Element: typeof Element };
  view.Element.prototype.animate = function () {
    moved.push(this);
    return { finish() {}, finished: Promise.resolve(), onfinish: null } as unknown as Animation;
  };
  view.Element.prototype.getBoundingClientRect = () => ({ left: 0, top: 0, right: 300, bottom: height, width: 300, height }) as DOMRect;
  await act(async () => void fireEvent.load(draft()!));
  if (!isEmpty) await waitFor(() => expect(drawn().childNodes.length).toBeGreaterThan(0));
}
async function openLive() {
  await waitFor(() => expect(live()).toBeTruthy());
  const posted = vi.fn();
  const view = { postMessage: posted };
  Object.defineProperty(live()!, "contentWindow", { value: view, configurable: true });
  const tell = (data: unknown) =>
    act(async () => {
      const event = new MessageEvent("message", { data });
      Object.defineProperty(event, "source", { value: view });
      fireEvent(window, event);
    });
  return { posted, tell };
}

/** What the first drawing loads. A busy computer needs longer for it than a test waits. */
beforeAll(() => Promise.all([import("../chat/drawing/draft"), import("../chat/framePage"), import("../chat/widgetFonts")]), 60_000);
beforeEach(() => {
  isReduced = false;
  moved = [];
  stage.mockReset().mockResolvedValue({ success: true, token: "t1", url: "widget://t1/" });
  watchers = [];
  vi.stubGlobal("ResizeObserver", class {
    constructor(run: () => void) {
      watchers.push(run);
    }
    observe() {}
    disconnect() {}
  });
  vi.stubGlobal("navigator", { userAgent: "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/605.1.15", clipboard: {} });
  window.matchMedia = ((query: string) => ({ matches: isReduced && query.includes("reduce"), addEventListener() {}, removeEventListener() {} })) as never;
  Object.assign(window, { draggy: { widgets: { stage, release: vi.fn(async () => ({ success: true })) } } });
});
afterEach(() => {
  cleanup();
  delete (window as { draggy?: unknown }).draggy;
  vi.unstubAllGlobals();
});

describe("a drawing while it is written", () => {
  it("shows each part once it is whole, and never makes it again", async () => {
    const view = render(block(START.slice(0, 60)));
    await openDraft();
    expect(drawn().querySelector(".card")).toBeTruthy();
    expect(drawn().querySelector("h3")).toBeNull();

    view.rerender(block(START));
    const heading = drawn().querySelector("h3")!;
    expect(heading.textContent).toBe("Tip");
    expect(moved.some((element) => heading.contains(element))).toBe(true);
    expect(drawn().querySelector("#sum .draft-words")).toBeTruthy();

    moved = [];
    view.rerender(block(`${START}<button>More</button>`));
    expect(drawn().querySelector("h3")).toBe(heading);
    expect(drawn().querySelector("button")?.textContent).toBe("More");
    expect(moved.some((element) => heading.contains(element))).toBe(false);
  });

  it.each([
    ["an arrow in a handler", `<button onclick="rows.forEach(row => show(row, 1))">Go</button>`],
    ["an arrow in a label", `<button aria-label="Next > the page after this">Go</button>`],
    ["an arrow in a comment", "<!-- the first row -> the second row -->"],
    ["a tag in a comment", "<!-- <b>an old row</b> is gone now -->"],
    ["a template", "<template><p>one row of it</p></template>"],
    ["a missing quote", `<b title="one row>old</b> <i title="another row">new</i>`],
    ["a frame", "<iframe>one <b>old</b> way out</iframe>"],
  ])("goes on after %s, wherever the text was cut", async (_, piece) => {
    const page = `<div style="padding:1px"><h3>Tip</h3>${piece}<p>After it</p><table><tr><td>One cell</td></tr></table></div>`;
    const words = page.split(/(?<=[ >])/);
    const view = render(block(words.slice(0, 4).join("")));
    await openDraft();
    for (let end = 5; end <= words.length; end++) view.rerender(block(words.slice(0, end).join("")));
    expect(drawn().textContent).toContain("After it");
    expect(drawn().querySelector("td")?.textContent).toBe("One cell");
  });

  it("runs nothing, loads nothing and cannot be pressed", async () => {
    render(block(`<div style="padding:1px" onclick="x()"><script>x()</script><img src="https://outside.example/a.png" srcset="https://outside.example/b.png"><a href="https://outside.example">go</a><i style="background:url(https://outside.example/c)">i</i><iframe src="https://outside.example"></iframe><input type="password"></div>`));
    expect(draft()!.getAttribute("sandbox")).toBe("allow-same-origin");
    expect(draft()!.getAttribute("srcdoc")).toContain("default-src 'none'");
    expect(draft()!.getAttribute("srcdoc")).toContain("img-src data:;");
    expect(draft()!.className).toContain("pointer-events-none");
    await openDraft();
    expect(drawn().textContent).toContain("go");
    expect(drawn().innerHTML).not.toMatch(/outside\.example|onclick|<script|<iframe|password/);
  });

  it("takes the styles of a part out of it, to clean them", async () => {
    render(block(`<ul style="padding:1px"><li><style>@import url(https://outside.example/a.css);.x{color:red}</style>One</li></ul>`));
    await openDraft();
    expect(drawn().querySelector("li")?.textContent).toBe("One");
    expect(drawn().querySelector("style")).toBeNull();
  });

  it("goes on when a field has the name of something the app reads", async () => {
    render(block(`<form style="padding:1px"><input name="children"><input name="querySelectorAll"><input name="matches"></form><img name="body"><p>After</p>`));
    await openDraft();
    expect(drawn().querySelectorAll("input")).toHaveLength(3);
    expect(drawn().textContent).toContain("After");
  });

  it("says what is being made", async () => {
    const view = render(block("<style>.a{"));
    expect(label()).toBe(`${en.htmlMakesStart}…`);
    await openDraft(0, true);
    await waitFor(() => expect(label()).toBe(`${en.htmlMakesLook}…`), { interval: 10 });
    view.rerender(block("<style>.a{color:red}</style><h2>Tip</h2><table><tr><td>a"));
    await waitFor(() => expect(label()).toBe(`${en.htmlMakesTable}…`));
  });

  it("never gets taller than a finished drawing may be", async () => {
    isReduced = true;
    render(block(START));
    await openDraft(9_000_000);
    await waitFor(() => expect(draft()!.parentElement!.style.height).toBe("6000px"));
    expect(draft()!.style.height).toBe("6000px");
  });

  it.each([
    ["in a style sheet", `<style>.a{min-height:100vh}</style><div class="a">`],
    ["on an element", `<div style="min-height:100vh">`],
  ])("does not grow with its own window when it is as tall as that %s", async (_, start) => {
    isReduced = true;
    const view = render(block(`${start}<p>One</p>`));
    await openDraft();
    // Each time it is measured in its own height, it asks for a little more.
    const root = drawn().ownerDocument.documentElement;
    root.getBoundingClientRect = () => ({ height: parseFloat(draft()!.style.height) + 40 }) as DOMRect;
    for (let n = 0; n < 20; n++) view.rerender(block(`${start}<p>One</p>${"<p>x</p>".repeat(n)}`));
    expect(parseFloat(draft()!.style.height)).toBeLessThan(400);
  });

  it("does not say that it is made to work where scripts are off", async () => {
    render(block(`${START}<script>add(1)`, { isOn: false }));
    await openDraft();
    await wait(600);
    expect(label()).not.toBe(`${en.htmlMakesWork}…`);
  });

  it("starts no selection in the chat when it is pressed", async () => {
    const view = render(block(START));
    await openDraft();
    const place = () => document.querySelector("iframe")!.parentElement!;
    expect(fireEvent.mouseDown(place())).toBe(false);
    view.rerender(block(PAGE, { isWriting: false, isOn: false }));
    await act(async () => void fireEvent.load(frames().find((frame) => frame !== draft())!));
    await waitFor(() => expect(draft()).toBeNull());
    expect(fireEvent.mouseDown(place())).toBe(true);
  });

  it("gets the new colours at once when the theme changes", async () => {
    render(block(START));
    const look = draft()!.contentDocument!.head.appendChild(Object.assign(document.createElement("style"), { id: "draggy-look" }));
    await openDraft();
    const part = drawn().firstElementChild;
    expect(look.textContent).toContain("color-scheme:light");
    await act(async () => void document.body.classList.add("dark"));
    await waitFor(() => expect(look.textContent).toContain("color-scheme:dark"));
    expect(drawn().firstElementChild).toBe(part);
    document.body.classList.remove("dark");
  });

  it("simply has its parts there for someone who wants no motion", async () => {
    isReduced = true;
    render(block(START));
    await openDraft();
    expect(drawn().querySelector("h3")).toBeTruthy();
    expect(moved).toEqual([]);
  });

  it("is code in a project, and when someone who asked for code gets plain tags", () => {
    render(block(START, { root: "/work" }));
    expect(frames()).toHaveLength(0);
    cleanup();
    render(block(`<ul>${"<li>An example of plain tags</li>".repeat(8)}`, { wantsCode: true }));
    expect(frames()).toHaveLength(0);
  });

  it.each([
    ["code", `<button class="btn" title="a > b">Save</button>`],
    ["code", `<!-- <b>A button</b> --> <button>Save</button>`],
    ["a drawing", `<table class="week"><tr><td>Monday</td></tr></table> <button>Done</button>`],
    ["a drawing", `<!-- A card --><div class="card" title="a" style="padding:1rem">One</div>`],
    ["a drawing", `<svg viewBox="0 0 1 1"><path d="M0 0"/></svg>`],
    ["a drawing", `<!doctype html><html><head><title>One</title></head><body>One</body></html>`],
  ])("is %s from the moment it shows, and nothing before: %s", (kind, page) => {
    const view = render(block(""));
    const seen = new Set<string>();
    for (let end = 0; end <= page.length; end++) {
      view.rerender(block(page.slice(0, end), { wantsCode: kind === "code" }));
      seen.add(frames().length > 0 ? "a drawing" : document.querySelector("[data-code]") ? "code" : "nothing");
    }
    expect([...seen]).toEqual(["nothing", kind]);
  });

  it.each([
    ["a drawing", `<h2>Room</h2><p>4 by <b>5</b> m</p><div class="a"><div style="padding:1rem">One</div></div>`],
    ["code", `<h1 class="title">Hello</h1><p>One</p><button>Save</button>`],
    ["code", `<h1>Hello</h1>${"<p>One more line of an example</p>".repeat(20)}`],
  ])("starts with a heading for someone who asked for code: an empty outline, then %s", (kind, page) => {
    const view = render(block(""));
    const seen: string[] = [];
    for (let end = 0; end <= page.length; end++) {
      view.rerender(block(page.slice(0, end), { wantsCode: true }));
      const now = label() ? (label() === `${en.htmlMakesStart}…` ? "outline" : "drawing") : document.querySelector("[data-code]") ? "code" : "nothing";
      if (seen.at(-1) !== now) seen.push(now);
    }
    expect(seen).toEqual(kind === "code" ? ["nothing", "outline", "code"] : ["nothing", "outline"]);
    expect(frames()).toHaveLength(kind === "code" ? 0 : 1);
  });

  it("leaves the outline empty until it is known to be a drawing", async () => {
    const view = render(block("<h2>Room</h2>", { wantsCode: true }));
    await openDraft(0, true);
    expect(drawn().childElementCount).toBe(0);
    view.rerender(block(`<h2>Room</h2><p style="color:red">4 by 5 m</p>`, { wantsCode: true }));
    await waitFor(() => expect(drawn().textContent).toContain("Room"));
    cleanup();
    render(block("<h1>Hello</h1>", { isWriting: false, wantsCode: true }));
    expect(frames()).toHaveLength(0);
    expect(document.querySelector("[data-code]")).toBeTruthy();
  });

  it("is code when it is too long to be drawn", () => {
    render(block(`<style>${"a".repeat(200_000)}`));
    expect(frames()).toHaveLength(0);
  });
});

describe("the finished page", () => {
  const written = async (options: Options = {}) => {
    const view = render(block(PAGE.slice(0, -10), options));
    await openDraft();
    view.rerender(block(PAGE, { ...options, isWriting: false }));
    return view;
  };

  it("is laid out behind the draft, takes its place when it says so, and the draft goes", async () => {
    await written();
    const place = draft()!.parentElement;
    const { posted, tell } = await openLive();
    const page = live()!;
    expect(stage.mock.calls[0][0]).toContain("draggyPage.startPage(");
    expect(page.className).toContain("opacity-0");
    expect(page.hasAttribute("inert")).toBe(true);
    await tell({ type: "resize", height: 210 });
    await tell({ type: "ready" });
    expect(page.className).toContain("opacity-0");
    expect(posted).toHaveBeenCalledWith({ type: "go" }, "*");
    expect(page.hasAttribute("inert")).toBe(true);
    await tell({ type: "started" });
    expect(page.className).not.toContain("opacity-0");
    expect(page.hasAttribute("inert")).toBe(false);
    expect(draft()).toBeTruthy();
    await wait(800);
    expect(frames()).toEqual([page]);
    expect(page.parentElement).toBe(place);
    await wait(300);
    expect(page.parentElement!.style.height).toBe("210px");
    expect(label()).toBeUndefined();
  });

  it("is shown as well when it never says that it is ready, and at once when someone uses it", async () => {
    await written();
    const { tell } = await openLive();
    await tell({ type: "resize", height: 210 });
    await wait(2000);
    expect(live()!.className).not.toContain("opacity-0");
    await tell({ type: "touched" });
    expect(draft()).toBeNull();
  });

  it("keeps the place of its draft for as long as it has not told its height", async () => {
    await written();
    const { tell } = await openLive();
    await tell({ type: "ready" });
    await tell({ type: "resize", height: 0 });
    await tell({ type: "started" });
    await wait(800);
    expect(draft()).toBeNull();
    expect(live()!.parentElement!.style.height).toBe("100px");
    await tell({ type: "resize", height: 210 });
    expect(live()!.parentElement!.style.height).toBe("210px");
  });

  it("is not measured before its frame has a width", async () => {
    isReduced = true;
    render(block(START));
    (draft()!.contentWindow as unknown as { innerWidth: number }).innerWidth = 0;
    await openDraft(1721);
    expect(draft()!.style.height).toBe("0px");
  });

  it("goes to its own height, whatever its draft still measures", async () => {
    await written();
    const { tell } = await openLive();
    await tell({ type: "resize", height: 60 });
    await tell({ type: "ready" });
    await tell({ type: "started" });
    const box = live()!.parentElement!;
    // A narrower column makes the draft taller.
    drawn().ownerDocument.documentElement.getBoundingClientRect = () => ({ height: 400 }) as DOMRect;
    act(() => watchers.forEach((run) => run()));
    await wait(400);
    expect(draft()).toBeTruthy();
    expect(parseFloat(box.style.height)).toBeLessThan(100);
  });

  it("stays a picture that says why where its scripts may not run", async () => {
    await written({ isOn: false });
    const still = frames().find((frame) => frame !== draft())!;
    expect(still.getAttribute("sandbox")).toBe("allow-same-origin");
    expect(still.hasAttribute("inert")).toBe(true);
    await act(async () => void fireEvent.load(still));
    await wait(800);
    expect(still.hasAttribute("inert")).toBe(false);
    expect(frames()).toEqual([still]);
    expect(screen.getByText(en.htmlScriptsOff)).toBeTruthy();
  });

  it("keeps what there is when the reply was stopped in the middle of its script", async () => {
    const view = render(block(PAGE.slice(0, -10)));
    await openDraft();
    view.rerender(block(PAGE.slice(0, -10), { isWriting: false }));
    await waitFor(() => expect(frames()).toHaveLength(2));
    const still = frames().find((frame) => frame !== draft())!;
    expect(still.srcdoc).toContain("More</button>");
    await act(async () => void fireEvent.load(still));
    await wait(800);
    expect(screen.getByText(en.htmlScriptsUnread)).toBeTruthy();
  });

  it("stays as tall as it was when its row is built again, and as short as the user made it", async () => {
    const page = PAGE.replace("Tip", "A tall one");
    const view = render(block(page.slice(0, -10)));
    await openDraft();
    view.rerender(block(page, { isWriting: false }));
    const { tell } = await openLive();
    await tell({ type: "resize", height: 900 });
    await tell({ type: "ready" });
    await tell({ type: "started" });
    await wait(800);
    const height = () => live()!.parentElement!.style.height;
    expect(height()).toBe("900px");
    const again = async () => {
      cleanup();
      render(block(page, { isWriting: false }));
      await (await openLive()).tell({ type: "resize", height: 900 });
    };
    await again();
    expect(height()).toBe("900px");
    fireEvent.click(screen.getByRole("button", { name: en.htmlShowLess }));
    await again();
    expect(height()).toBe("640px");
  });

  it("does not arrive again when the chat is opened later", async () => {
    render(block(PAGE, { isWriting: false }));
    const { posted, tell } = await openLive();
    expect(stage.mock.calls[0][0]).not.toMatch(/draggyPage\.startPage|data-soon/);
    await tell({ type: "resize", height: 210 });
    expect(live()!.className).not.toContain("opacity-0");
    expect(frames()).toHaveLength(1);
    expect(posted).not.toHaveBeenCalledWith(expect.objectContaining({ type: "go" }), "*");
  });
});
