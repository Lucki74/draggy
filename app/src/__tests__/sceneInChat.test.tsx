// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, configure, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { defaultSettings } from "../app/settings";
import type { SceneOptions } from "../chat/drawing/scene";
import { sceneCss } from "../chat/drawing/sceneFrame";
import SCENE_SCRIPT from "../chat/drawing/scenePageScript.ts?page";
import { unstackScenes } from "../chat/drawing/unstackScenes";
import { buildFramePage } from "../chat/framePage";
import { HtmlBlock } from "../chat/HtmlBlock";
import { REPLY_COMPONENTS } from "../chat/markdown";
import StreamingMarkdown from "../chat/StreamingMarkdown";
import { TurnSettingsContext } from "../chat/turnSettings";
import { translations } from "../translations";

// A busy computer needs longer for a drawing than the second that a test waits.
configure({ asyncUtilTimeout: 10_000 });

/** Where the app draws a 3D scene of a reply, and how the finished page takes it over. The engine has its own tests. */

const engine = vi.hoisted(() => ({ isLoaded: false, made: [] as { options: SceneOptions; calls: unknown[][] }[] }));
vi.mock("../chat/drawing/scene", () => {
  engine.isLoaded = true;
  return {
    createScene(options: SceneOptions) {
      const calls: unknown[][] = [];
      engine.made.push({ options, calls });
      const note = (name: string) => (...given: unknown[]) => void calls.push([name, ...given]);
      return {
        read(element: Element, isWriting: boolean) {
          calls.push(["read", element.children.length, isWriting]);
          if (!isWriting && element.children.length === 0) options.host.setAttribute("data-empty-scene", options.host.title);
        },
        ...Object.fromEntries(["hold", "takeOver", "begin", "stand", "listen", "repaint", "end"].map((name) => [name, note(name)])),
        waiting: () => 0,
        state: () => ({ yaw: engine.made.length }),
      };
    },
  };
});

const en = translations.en;
const stage = vi.fn();
const block = (value: string, isWriting = true, isOn = true) => (
  <TurnSettingsContext.Provider value={{ ...defaultSettings, drawingScripts: isOn }}>
    <HtmlBlock language="html" value={value} isWriting={isWriting} />
  </TurnSettingsContext.Provider>
);
const draft = () => document.querySelector<HTMLIFrameElement>("iframe[aria-hidden]");
const drawn = () => draft()!.contentDocument!.body;
const callsOf = (index: number) => engine.made[index].calls;
const reads = (index: number) => callsOf(index).filter(([name]) => name === "read");

async function openDraft() {
  const view = draft()!.contentWindow as unknown as { Element: typeof Element };
  view.Element.prototype.animate = () => ({ finish() {}, onfinish: null }) as unknown as Animation;
  await act(async () => void fireEvent.load(draft()!));
  await waitFor(() => expect(drawn().childNodes.length).toBeGreaterThan(0));
}

beforeEach(() => {
  engine.made = [];
  stage.mockReset().mockResolvedValue({ success: true, token: "t1", url: "widget://t1/" });
  vi.stubGlobal("ResizeObserver", class { observe() {} disconnect() {} });
  vi.stubGlobal("navigator", { userAgent: "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/605.1.15", clipboard: {} });
  window.matchMedia = (() => ({ matches: false, addEventListener() {}, removeEventListener() {} })) as never;
  Object.assign(window, { draggy: { widgets: { stage, release: vi.fn(async () => ({ success: true })) } } });
});
afterEach(() => {
  cleanup();
  delete (window as { draggy?: unknown }).draggy;
  vi.unstubAllGlobals();
});

describe("a scene while it is written", () => {
  it("brings the engine only when there is one", async () => {
    render(block(`<div style="padding:1px"><p>No scene</p></div>`));
    await openDraft();
    expect(engine.isLoaded).toBe(false);
  });

  it("is drawn over its place and read until it is whole, then never again", async () => {
    const view = render(block(`<h3>Tower</h3><a-scene style="height:200px"><a-box></a-box><a-box`));
    await openDraft();
    await waitFor(() => expect(reads(0)).toEqual([["read", 1, true]]));
    const place = drawn().querySelector("a-scene")!;
    expect(place.children).toHaveLength(0);
    expect(engine.made[0].options.colours).toBe(place);
    expect(engine.made[0].options.host.ownerDocument).toBe(document);

    view.rerender(block(`<h3>Tower</h3><a-scene style="height:200px"><a-box></a-box><a-box/></a-scene>`));
    expect(reads(0).at(-1)).toEqual(["read", 2, false]);
    view.rerender(block(`<h3>Tower</h3><a-scene style="height:200px"><a-box></a-box><a-box/></a-scene><p>Text after it</p>`));
    expect(reads(0)).toHaveLength(2);
    expect(engine.made).toHaveLength(1);
    expect(drawn().querySelector("a-scene")).toBe(place);
  });

  it("goes on when more shapes come after a tag of a page inside it", async () => {
    const start = `<a-scene><a-box></a-box><label>Speed</label>`;
    const view = render(block(`${start}<`));
    await openDraft();
    const parts = () => [...drawn().children].map(({ textContent, localName }) => textContent || localName);
    await waitFor(() => expect(reads(0)).toEqual([["read", 1, true]]));
    expect(parts()).toEqual(["a-scene", "Speed"]);
    const page = `${start}<a-sphere></a-sphere></a-scene><p>End</p>`;
    view.rerender(block(`${page}<`));
    expect(reads(0).at(-1)).toEqual(["read", 3, false]);
    expect(parts()).toEqual(["a-scene", "End"]);
    view.rerender(block(`${page}<p>More</p><`));
    expect(parts()).toEqual(["a-scene", "End", "More"]);
    expect(engine.made).toHaveLength(1);
  });

  it("keeps the text below it when it is never closed", async () => {
    const start = `<a-scene><a-box></a-box><p>One</p>`;
    const view = render(block(`${start}<`));
    await openDraft();
    const one = await waitFor(() => {
      expect(drawn().querySelector("p")).toBeTruthy();
      return drawn().querySelector("p");
    });
    view.rerender(block(`${start}<p>Two</p><a-scene><a-cone></a-cone></a-scene><`));
    expect(drawn().querySelector("p")).toBe(one);
    expect([...drawn().children].map(({ textContent, localName }) => textContent || localName)).toEqual(["a-scene", "One", "Two", "a-scene"]);
  });

  it("lies over its place in the page, and nothing of the page over it", async () => {
    const view = render(block(`<p>Text</p><a-scene><a-box></a-box>`));
    await openDraft();
    await waitFor(() => expect(engine.made).toHaveLength(1));
    const place = drawn().querySelector<HTMLElement>("a-scene")!;
    place.getBoundingClientRect = () => ({ left: 12, top: 80 }) as DOMRect;
    for (const [name, value] of Object.entries({ clientLeft: 1, clientTop: 2, clientWidth: 300, clientHeight: 200 })) Object.defineProperty(place, name, { value });
    view.rerender(block(`<p>Text</p><a-scene><a-box></a-box></a-scene><div style="position:absolute;top:80px">Bar</div>`));
    const { left, top, width, height } = engine.made[0].options.host.style;
    expect([left, top, width, height]).toEqual(["13px", "82px", "300px", "200px"]);
    expect((drawn().lastElementChild as HTMLElement).style.position).toBe("relative");
  });

  it.each(["<table><tr><td>", "<ul><li>", "<button>", "<label>", `<div style="display:flex">`])("is found inside %s as well", async (around) => {
    render(block(`<style>p{margin:0}</style>${around}<a-scene><a-box></a-box>`));
    await openDraft();
    await waitFor(() => expect(reads(0)).toEqual([["read", 1, true]]));
  });

  it("is one line of text when it turns out to be empty", async () => {
    const view = render(block(`<style>p{margin:0}</style><a-scene title="The tower">`));
    await openDraft();
    await waitFor(() => expect(engine.made).toHaveLength(1));
    const place = drawn().querySelector("a-scene")!;
    expect(place.hasAttribute("data-empty-scene")).toBe(false);
    view.rerender(block(`<style>p{margin:0}</style><a-scene title="The tower"></a-scene><p>Text`));
    expect(place.getAttribute("data-empty-scene")).toBe("The tower");
  });

  it("says that a scene is being built", async () => {
    render(block(`<style>p{margin:0}</style><a-scene><a-box></a-box>`));
    await openDraft();
    await waitFor(() => expect(screen.getByRole("status").textContent).toBe(`${en.htmlMakesScene}…`));
  });
});

describe("the finished scene", () => {
  const SCENES = `<style>p{margin:0}</style><a-scene id="one"><a-box/></a-scene><p>Text</p><a-scene id="two"></a-scene>`;
  const written = async (page: string, isOn = true) => {
    const view = render(block(`${page}<b`, true, isOn));
    await openDraft();
    await waitFor(() => expect(engine.made).toHaveLength(2));
    view.rerender(block(page, false, isOn));
    return view;
  };

  it("goes on in the page from where each of them was", async () => {
    await written(SCENES);
    const page = await waitFor(() => {
      const live = document.querySelector<HTMLIFrameElement>("iframe[sandbox=allow-scripts]");
      expect(live).toBeTruthy();
      return live!;
    });
    expect(stage.mock.calls[0][0]).toContain("--scene-most:");
    const posted = vi.fn();
    const source = { postMessage: posted };
    Object.defineProperty(page, "contentWindow", { value: source, configurable: true });
    const event = new MessageEvent("message", { data: { type: "ready" } });
    Object.defineProperty(event, "source", { value: source });
    await act(async () => void fireEvent(window, event));
    expect(posted).toHaveBeenCalledWith({ type: "go", scenes: [{ yaw: 2 }, { yaw: 2 }] }, "*");
    expect(callsOf(0).at(-1)).toEqual(["hold"]);

    // The page is seen a few pictures after it is shown. The scene of the draft stays over it for as long.
    const layer = draft()!.nextElementSibling!;
    const next: FrameRequestCallback[] = [];
    vi.stubGlobal("requestAnimationFrame", (run: FrameRequestCallback) => next.push(run));
    const picture = () => act(async () => void next.splice(0).forEach((run) => run(0)));
    const shown = new MessageEvent("message", { data: { type: "started" } });
    Object.defineProperty(shown, "source", { value: source });
    await act(async () => void fireEvent(window, shown));
    for (let count = 0; count < 3; count++) await picture();
    expect(layer.classList).not.toContain("hidden");
    expect(posted).not.toHaveBeenCalledWith({ type: "clear" }, "*");
    await picture();
    expect(layer.classList).toContain("hidden");
    expect(posted).toHaveBeenLastCalledWith({ type: "clear" }, "*");
  });

  it.each([false, true])("stays in the app and stands still where scripts are off, and can be turned (less motion: %s)", async (isReduced) => {
    window.matchMedia = ((query: string) => ({ matches: isReduced && query.includes("reduce"), addEventListener() {}, removeEventListener() {} })) as never;
    await written(`${SCENES}<script>spin()</script>`, false);
    const still = [...document.querySelectorAll("iframe")].find((frame) => frame !== draft())!;
    const inside = new DOMParser().parseFromString(still.srcdoc, "text/html");
    expect(inside.querySelectorAll("a-scene")).toHaveLength(2);
    expect(inside.querySelector("a-scene *")).toBeNull();
    still.contentDocument!.body.innerHTML = inside.body.innerHTML;
    await act(async () => void fireEvent.load(still));
    await waitFor(() => expect(engine.made).toHaveLength(4));
    const { options, calls } = engine.made[2];
    expect(options).toMatchObject({ isStill: true, lightComes: !isReduced });
    expect(options.state).toEqual({ yaw: 2 });
    expect(calls.map(([name]) => name)).toEqual(expect.arrayContaining(["read", "listen", "takeOver"]));
    await waitFor(() => expect(calls.at(-1)).toEqual(["begin"]));
    expect(options.host.closest(".pointer-events-none")).toBeNull();
    expect(await screen.findByText(en.htmlScriptsOff)).toBeTruthy();
  });

  it("is drawn anew when another version of the page is shown without scripts", async () => {
    const show = async (page: string) => {
      const still = document.querySelector("iframe")!;
      still.contentDocument!.body.innerHTML = page;
      await act(async () => void fireEvent.load(still));
    };
    const [first, second] = [`<a-scene id="one"><a-box></a-box></a-scene>`, `<a-scene id="two"><a-box></a-box><a-cone></a-cone></a-scene>`];
    const view = render(block(first, false, false));
    await show(first);
    await waitFor(() => expect(reads(0)).toEqual([["read", 1, false]]));
    view.rerender(block(second, false, false));
    await show(second);
    await waitFor(() => expect(engine.made).toHaveLength(2));
    expect(reads(1)).toEqual([["read", 2, false]]);
    expect(callsOf(0).at(-1)).toEqual(["end"]);
  });

  it("stands there as it ends when the chat is opened later", async () => {
    render(block(SCENES, false, false));
    const still = document.querySelector("iframe")!;
    still.contentDocument!.body.innerHTML = SCENES;
    await act(async () => void fireEvent.load(still));
    await waitFor(() => expect(callsOf(1).map(([name]) => name)).toContain("stand"));
    expect(screen.queryByText(en.htmlScriptsOff)).toBeNull();
  });

  it("is drawn by the script for scenes, also when the reply is only opened again", () => {
    const build = (arrival?: { isStill: boolean }) => buildFramePage("<a-scene></a-scene>", { scenes: { script: "var draggyPage = {}", isStill: false }, arrival }).html;
    expect(build({ isStill: false })).toMatch(/var draggyPage = {}\s+draggyPage.startPage\({"isStill":false,"arrives":true}\)/);
    expect(build()).toContain(`draggyPage.startPage({"isStill":false,"arrives":false})`);
  });

  it("brings its script of less than 95 KB only to a page with a scene", async () => {
    expect(new Blob([SCENE_SCRIPT]).size).toBeLessThan(95 * 1024);
    expect(SCENE_SCRIPT).toContain("void main() {\n");
    expect(SCENE_SCRIPT).not.toMatch(/^[ \t]|\/\/ /m);
    render(<>{block(`<div style="padding:1px">No scene</div><script>go()</script>`, false)}{block("<a-scene></a-scene>", false)}</>);
    await waitFor(() => expect(stage).toHaveBeenCalledTimes(2));
    const pages = stage.mock.calls.map(([html]) => html as string);
    expect(pages.map((html) => html.includes(SCENE_SCRIPT))).toEqual(pages.map((html) => html.includes("<a-scene")));
    expect(pages.filter((html) => html.includes(SCENE_SCRIPT))).toHaveLength(1);
  });

  it("does not miss the library that scenes are written for", () => {
    const page = `<script src="https://aframe.io/releases/1.7.0/aframe.min.js"></script><a-scene></a-scene>`;
    expect(buildFramePage(page, { scenes: { script: "", isStill: false } }).isMissingScripts).toBe(false);
    expect(buildFramePage(page).isMissingScripts).toBe(true);
  });
});

describe("a scene without a code fence", () => {
  const drawing = (source: string, streaming = false) => {
    render(<StreamingMarkdown source={source} streaming={streaming} animateOnMount={false} components={REPLY_COMPONENTS} drawsPages />);
    return document.querySelector("[data-source]")?.getAttribute("data-source");
  };
  const scene = `<h2>Tower</h2>\n<a-scene>\n<a-box></a-box>\n\n<a-sphere></a-sphere>\n\n<!-- on top -->\n\n    <a-cone></a-cone>`;

  it("goes on after a blank line", () => {
    expect(drawing(`Here:\n\n${scene}\n</a-scene>\n\nTurn it with the mouse.`)).toBe(`${scene}\n</a-scene>`);
    expect(screen.getByText("Turn it with the mouse.")).toBeTruthy();
  });

  it.each(["", "\n\n<", "\n\n<a-to", "\n\n</a-sce"])("goes on while it is written, up to %j", (rest) => {
    expect(drawing(scene + rest, true)).toBe(scene + rest);
  });

  it.each([true, false])("leaves the text after it alone when it is never closed (while it is written: %s)", (streaming) => {
    expect(drawing(`${scene}\n\nThis is the tower.\n\nAnd more about it.`, streaming)).toBe(scene);
    expect([...document.querySelectorAll("p")].map(({ textContent }) => textContent)).toEqual(["This is the tower.", "And more about it."]);
  });
});

describe("the place of a scene", () => {
  it("is never taller than most of the window", () => {
    expect(sceneCss()).toContain(`--scene-most:${Math.round(window.innerHeight * 0.7)}px`);
    vi.stubGlobal("innerHeight", 2000);
    expect(sceneCss()).toContain("--scene-most:560px");
  });

  it("has nothing laid over it: that stands above or below, in a colour one can read there", () => {
    document.body.innerHTML = `<div id="stage" style="position:fixed;top:0">
      <a-scene></a-scene>
      <div id="bar" style="position:absolute;bottom:10px;left:50%;transform:translateX(-50%);color:white">Buttons</div>
      <div id="card" style="position:absolute;color:white;background:rgb(0, 0, 0)">Card</div>
      <div id="gauge" style="position:relative"><i id="needle" style="position:absolute;left:5px"></i></div>
    </div><p id="badge" style="position:absolute;left:1px">Badge</p>`;
    unstackScenes(document);
    const style = (id: string) => document.getElementById(id)!.style;
    for (const id of ["stage", "bar", "card", "badge"]) expect([id, style(id).position, style(id).transform]).toEqual([id, "relative", "none"]);
    expect(style("bar").color).toBe("var(--text)");
    expect(["stage", "bar", "badge"].map((id) => [style(id).marginTop, style(id).marginBottom])).toEqual([["", ""], ["0.5rem", ""], ["0.5rem", ""]]);
    expect(style("card").color).toBe("white");
    expect(style("needle").position).toBe("absolute");
    expect(style("gauge").position).toBe("relative");
    document.body.replaceChildren();
  });
});
