// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { createReadingPlace } from "../chat/readingPlace";

/** What is being read stays still while something above it changes height, and a moving scroll is not interrupted. */

const VIEW = 400;

let box: HTMLElement;
let content: HTMLElement;
let scrollTop: number;
let heights: Map<Element, number>;
let isDragged: boolean;
const onScroll = vi.fn();

const rect = (top: number, height: number) => ({ top, bottom: top + height, height }) as DOMRect;
const heightOf = (node: Element): number => heights.get(node) ?? [...node.children].reduce((sum, child) => sum + heightOf(child), 0);
const margin = () => parseFloat(content.style.marginTop) || 0;

/** jsdom has no layout: children lie below each other, each as high as the test says or as what is in it. */
const topOf = (node: Element): number => {
  if (node === content) return margin() - scrollTop;
  let top = topOf(node.parentElement!);
  for (let before = node.previousElementSibling; before; before = before.previousElementSibling) top += heightOf(before);
  return top;
};

const block = (height?: number, ...children: Element[]) => {
  const node = document.createElement("div");
  if (height !== undefined) heights.set(node, height);
  if (children.length) node.append(...children);
  else node.append(document.createElement("span"));
  return node;
};

const place = () => createReadingPlace(box, content, { onScroll, isDragged: () => isDragged });
const rest = () => vi.advanceTimersByTime(400);

beforeEach(() => {
  vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout", "requestAnimationFrame", "performance"] });
  heights = new Map();
  scrollTop = 0;
  isDragged = false;
  // jsdom says yes to every property.
  vi.stubGlobal("CSS", { supports: () => false });
  box = document.createElement("div");
  content = document.createElement("div");
  box.append(content);
  document.body.append(box);
  Object.defineProperties(box, {
    clientHeight: { value: VIEW },
    scrollTop: {
      get: () => scrollTop,
      set: (value: number) => (scrollTop = Math.max(0, Math.min(value, margin() + heightOf(content) - VIEW))),
    },
  });
  vi.spyOn(Element.prototype, "getBoundingClientRect").mockImplementation(function (this: Element) {
    return this === box ? rect(0, VIEW) : rect(topOf(this), heightOf(this));
  });
  vi.spyOn(Element.prototype, "getClientRects").mockImplementation(() => [{}] as unknown as DOMRectList);
});

afterEach(() => {
  document.body.replaceChildren();
  onScroll.mockClear();
  vi.useRealTimers();
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
});

describe("the reading place", () => {
  /** Ten turns of 300 px, with the fifth at the top of the view. */
  const turns = () => {
    const rows = Array.from({ length: 10 }, () => block(300));
    content.append(...rows);
    box.scrollTop = 4 * 300;
    return rows;
  };

  it("stays where it is when a turn above it grows, and the box is scrolled once it rests", () => {
    const rows = turns();
    const reading = place();
    reading.take();
    heights.set(rows[1], 800);
    reading.hold();

    expect(topOf(rows[4])).toBe(0);
    expect(scrollTop).toBe(1200);

    rest();
    expect(topOf(rows[4])).toBe(0);
    expect(scrollTop).toBe(1700);
    expect(margin()).toBe(0);
    expect(onScroll).toHaveBeenCalledWith(500);
  });

  it("follows the user's own scrolling", () => {
    const rows = turns();
    const reading = place();
    reading.take();
    box.scrollTop -= 250;
    reading.scrolled();
    expect(topOf(rows[4])).toBe(250);

    heights.set(rows[1], 340);
    reading.hold();
    expect(topOf(rows[4])).toBe(250);
  });

  it("does not scroll the box while it is still moving or its scrollbar is held", () => {
    const rows = turns();
    const reading = place();
    reading.take();
    heights.set(rows[1], 800);
    reading.hold();

    vi.advanceTimersByTime(250);
    box.scrollTop -= 10;
    reading.scrolled();
    vi.advanceTimersByTime(250);
    expect(scrollTop).toBe(1190);

    isDragged = true;
    vi.advanceTimersByTime(2000);
    expect(scrollTop).toBe(1190);

    isDragged = false;
    rest();
    expect(scrollTop).toBe(1690);
    expect(topOf(rows[4])).toBe(10);
  });

  it("holds the turn below one that is not built yet", () => {
    const rows = turns();
    rows[4].replaceChildren();
    const reading = place();
    reading.take();
    heights.set(rows[4], 700);
    reading.hold();
    expect(topOf(rows[5])).toBe(300);
  });

  it("holds the turn below one that the browser still skips", () => {
    const rows = turns();
    Object.defineProperty(rows[4].firstElementChild!, "checkVisibility", { value: () => false });
    const reading = place();
    reading.take();
    heights.set(rows[4], 700);
    reading.hold();
    expect(topOf(rows[5])).toBe(300);
  });

  it("holds the line itself when what is above it is in the same turn", () => {
    const picture = block(50);
    const line = block(20);
    const turn = block(undefined, picture, block(200), line, block(600));
    content.append(block(900), turn, block(900));
    box.scrollTop = 900 + 250;
    const reading = place();
    reading.take();
    heights.set(picture, 590);
    reading.hold();
    expect(topOf(line)).toBe(0);
  });

  it("falls back to the turn when the line in it was replaced", () => {
    const rows = turns();
    const line = block(300);
    heights.delete(rows[4]);
    rows[4].replaceChildren(line);
    const reading = place();
    reading.take();
    line.replaceWith(block(300));
    heights.set(rows[0], 360);
    reading.hold();
    expect(topOf(rows[4])).toBe(0);
  });

  it("holds the node a jump brought there", () => {
    const rows = turns();
    rows[3].replaceChildren();
    box.scrollTop = 4 * 300 - 16;
    const reading = place();
    reading.take(rows[4]);
    heights.set(rows[3], 900);
    reading.hold();
    expect(topOf(rows[4])).toBe(16);
  });

  it("scrolls the box at once near the top, where the offset would hide the start of the chat", () => {
    const rows = turns();
    box.scrollTop = 350;
    const reading = place();
    reading.take();
    heights.set(rows[0], 500);
    reading.hold();
    expect(topOf(rows[1])).toBe(-50);
    expect(margin()).toBe(0);
    expect(scrollTop).toBe(550);
  });

  it("lets go when the view follows the end again", () => {
    const rows = turns();
    const reading = place();
    reading.take();
    reading.drop();
    heights.set(rows[0], 500);
    reading.hold();
    expect(margin()).toBe(0);
  });

  it("leaves it to a browser that holds the place by itself", () => {
    vi.stubGlobal("CSS", { supports: () => true });
    const rows = turns();
    const reading = place();
    reading.take();
    heights.set(rows[1], 800);
    reading.hold();
    expect(margin()).toBe(0);
  });
});
