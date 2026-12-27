// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import START from "../chat/framePageStart.js?raw";
import { paintDrawing } from "../chat/htmlDrawing";
import { widgetLooks } from "../chat/widgetLook";

/** Which colours a drawing gets, as a still picture and as a page with scripts. Both have code of their own for it: one
 * runs in the app, the other in the page. */

type Frame = Window & typeof globalThis;

const HEAD = `<style id="draggy-look"></style>`;
/** What the engine says about a colour on its way to another one is the old one. */
const watched = (view: Frame) => {
  const seen: string[] = [];
  const read = view.getComputedStyle.bind(view);
  view.getComputedStyle = (element: Element) => {
    const style = read(element);
    seen.push(style.transition);
    return style;
  };
  return { seen, read };
};
const open = (): Frame => {
  const frame = document.body.appendChild(document.createElement("iframe"));
  const view = frame.contentWindow as Frame;
  // Everything is shown, which this window cannot tell.
  view.Element.prototype.getClientRects = () => [{}] as unknown as DOMRectList;
  return view;
};

const still = (html: string) => {
  const view = open();
  view.document.documentElement.innerHTML = `<head>${HEAD}</head><body>${html}</body>`;
  const { seen, read } = watched(view);
  paintDrawing(view.document);
  return { view, seen, read };
};

const live = (html: string) => {
  const view = open();
  view.document.documentElement.innerHTML = `<head>${HEAD}<script nonce="n"></script></head><body>${html}</body>`;
  Object.defineProperty(view.document, "currentScript", { value: view.document.querySelector("script") });
  Object.assign(view, { MessageChannel, ResizeObserver: class { observe() {} }, SecurityPolicyViolationEvent: undefined });
  const { seen, read } = watched(view);
  const names = ["window", "document", "getComputedStyle", "Element", "HTMLElement", "SVGElement", "ShadowRoot", "Range", "Document", "DOMParser", "DOMImplementation", "CustomElementRegistry", "MutationRecord", "MutationObserver", "ResizeObserver", "NodeFilter", "RegExp"];
  const start = new Function(...names, "setup", `${START}\nstartFramePage(setup);`) as (...values: unknown[]) => void;
  start(...names.map((name) => (name === "window" ? view : name === "RegExp" ? class extends RegExp {} : (view as unknown as Record<string, unknown>)[name])), { looks: widgetLooks(), armed: "<(x)(y)", handler: "CODE" });
  view.dispatchEvent(new view.Event("load"));
  return { view, seen, read };
};

beforeEach(() => vi.useFakeTimers());
afterEach(() => {
  vi.useRealTimers();
  document.body.replaceChildren();
});

describe.each([
  ["a still picture", still],
  ["a page with scripts", live],
])("the colours of %s", (_, draw) => {
  const look = (view: Frame) => view.document.getElementById("draggy-look")!.textContent!;
  const colours = (html: string) => {
    const { view, read } = draw(html);
    const { color, backgroundColor } = read(view.document.querySelector("p")!);
    return { css: look(view), color, backgroundColor };
  };

  it("are the look's own when a page mixes up its text and background", () => {
    const { css, color } = colours(`<style>:root{--canvas:#202020;--text:#2a2a2a}p{color:var(--text);background:var(--canvas)}</style><p>x</p>`);
    expect(css).toContain("html,body{color-scheme:light!important;");
    expect(color).toBe("rgb(26, 30, 36)");
  });

  it("are the opposite ones when the look's own would make the text faint", () => {
    document.body.style.setProperty("--rule", "rgba(0, 0, 0, 0.1)");
    const { css } = colours(`<style>:root{--text:#1a1a1a;--line:#000}p{color:var(--line);background:var(--text)}</style><p>x</p>`);
    document.body.style.removeProperty("--rule");
    expect(css).toContain("html,body{color-scheme:dark!important;");
  });

  it("leave faint text to a page that wants it", () => {
    const { css } = colours("<style>p{color:rgba(0, 0, 0, 0.1);background:#fff}</style><p>x</p>");
    expect(css).toContain("color-scheme:light");
  });

  it("go with a background that the page has mixed", () => {
    const { css } = colours("<style>p{background:color(srgb 0.1 0.1 0.1)}</style><p>x</p>");
    expect(css).toContain("color-scheme:dark");
  });

  it("stay those of a page that sets them and can be read", () => {
    const { css, color } = colours(`<style>:root{--canvas:#202020;--text:#eee}p{color:var(--text);background:var(--canvas)}</style><p>x</p>`);
    expect(css).not.toContain("!important");
    expect(color).toBe("rgb(238, 238, 238)");
  });

  it("stay as they were when the look's own would not help", () => {
    const { css, color } = colours(`<style>:root{--accent:#f00}p{color:#333;background:#3a3a3a}</style><p>x</p>`);
    expect(css).not.toContain("!important");
    expect(color).toBe("rgb(51, 51, 51)");
  });

  it("are judged as they end up, not on their way there", () => {
    const { view, seen, read } = draw(`<style>button{transition:color 1s}</style><button>Go</button>`);
    expect(seen.length).toBeGreaterThan(0);
    expect(seen.filter((transition) => transition !== "none")).toEqual([]);
    expect(read(view.document.querySelector("button")!).transition).toBe("color 1s");
  });
});
