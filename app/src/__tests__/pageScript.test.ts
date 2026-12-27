// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { startPage } from "../chat/drawing/pageScript";
import { fakeMotion, type Movement } from "./helpers/fakeMotion";

let movements: Movement[];
let sent: string[];
let app: Window;

/** The page as the frame shows it: its scripts have run, and it has loaded. */
const openPage = (html: string, setup = { isStill: false }) => {
  document.body.innerHTML = html;
  startPage(setup);
  window.dispatchEvent(new Event("load"));
};
const tellPage = (type: string, source: Window = app) => window.dispatchEvent(new MessageEvent("message", { data: { type }, source }));

beforeEach(() => {
  vi.useFakeTimers();
  movements = fakeMotion();
  sent = [];
  app = { postMessage: ({ type }: { type: string }) => sent.push(type) } as unknown as Window;
  vi.stubGlobal("parent", app);
  vi.stubGlobal("CanvasRenderingContext2D", class {});
  vi.stubGlobal("requestAnimationFrame", (frame: FrameRequestCallback) => frame(0));
});
afterEach(() => {
  vi.advanceTimersByTime(5000);
  vi.useRealTimers();
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
});

describe("the arrival of the finished page", () => {
  it("waits for the app, moves what the scripts filled in, and says so", () => {
    openPage(`<p>Written</p><ul data-soon><li>Filled in</li></ul><i data-grow style="height:40px"></i>`);
    vi.mocked(Element.prototype.getBoundingClientRect).mockReturnValue(new DOMRect(0, 0, 10, 40));
    expect(sent).toEqual(["ready"]);
    expect(movements).toEqual([]);
    tellPage("go");
    tellPage("go");
    expect(sent).toEqual(["ready", "started"]);
    expect(movements.map(({ element }) => element.localName)).toEqual(["li", "i"]);
    expect(movements[1].frames[0]).toMatchObject({ transform: "scaleY(0)" });
  });

  it("leaves nothing of itself in the page", () => {
    const html = `<ul data-soon><li>Filled in</li></ul>`;
    openPage(html);
    tellPage("go");
    vi.advanceTimersByTime(700);
    expect(document.body.innerHTML).toBe(html.replace(` data-soon=""`, "").replace(" data-soon", ""));
    expect(document.documentElement.children).toHaveLength(2);
    expect(movements.every(({ isDone }) => isDone)).toBe(true);
    window.dispatchEvent(new Event("pointerdown"));
    expect(sent).toEqual(["ready", "started"]);
  });

  it("ends at the first touch, once", () => {
    openPage(`<ul data-soon><li>Filled in</li></ul>`);
    tellPage("go");
    window.dispatchEvent(new Event("pointerdown"));
    window.dispatchEvent(new Event("keydown"));
    expect(movements.every(({ isDone }) => isDone)).toBe(true);
    expect(sent).toEqual(["ready", "started", "touched"]);
  });

  it("listens to the app only", () => {
    openPage(`<ul data-soon><li>Filled in</li></ul>`);
    tellPage("go", window);
    expect(sent).toEqual(["ready"]);
    expect(movements).toEqual([]);
  });

  it("moves nothing when the user wants no motion", () => {
    openPage(`<ul data-soon><li>Filled in</li></ul>`, { isStill: true });
    tellPage("go");
    expect(sent).toEqual(["ready", "started"]);
    expect(movements).toEqual([]);
  });
});
