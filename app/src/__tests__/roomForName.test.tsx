// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, render, screen } from "@testing-library/react";
import { ComposerPreview } from "../ui/gallery/ComposerPreview";

/** The model button shows some letters of the name or only the logo, and always says the whole name. */

/** The room the row leaves the name, in px. The name needs 60, and the button is 40 wider, or 28 in all without it. */
let room = 0;
let fontSize = "12px";
let resized: (() => void)[] = [];
const isShown = () => !document.querySelector("[data-model-button]")!.className.includes("sr-only");

beforeEach(() => {
  resized = [];
  fontSize = "12px";
  vi.stubGlobal("ResizeObserver", class {
    constructor(changed: () => void) { resized.push(changed); }
    observe() {}
    disconnect() {}
  });
  const isName = (element: Element) => element.matches("[data-model-button] > .truncate");
  vi.spyOn(Element.prototype, "scrollWidth", "get").mockImplementation(function (this: Element) { return isName(this) ? 60 : 0; });
  vi.spyOn(Element.prototype, "clientWidth", "get").mockImplementation(function (this: Element) { return isName(this) ? Math.min(room, 60) : 0; });
  vi.spyOn(Element.prototype, "getBoundingClientRect").mockImplementation(function (this: Element) {
    const wide = (width: number) => new DOMRect(0, 0, width, 28);
    if (this.matches("[data-testid=composer-row]")) return wide(140 + room);
    if (this.matches("[data-testid=composer-tools]")) return wide(100);
    if (this.querySelector("[data-model-button]")) return wide(isShown() ? 40 + Math.min(room, 60) : 28);
    return wide(0);
  });
  const real = window.getComputedStyle;
  vi.spyOn(window, "getComputedStyle").mockImplementation((element, pseudo) => {
    const style = real(element, pseudo);
    if (!element.matches("[data-model-button]")) return style;
    return { fontSize, getPropertyValue: (name: string) => style.getPropertyValue(name) } as CSSStyleDeclaration;
  });
});

afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
});

const resizeTo = (width: number) => act(async () => {
  room = width;
  resized.forEach((changed) => changed());
});

describe("the model's name in the message box", () => {
  it("gives way to the logo when only a sliver of it fits, and comes back with the room", async () => {
    room = 200;
    render(<ComposerPreview />);
    expect(isShown()).toBe(true);
    await resizeTo(45);
    expect(isShown()).toBe(true);
    await resizeTo(12);
    expect(isShown()).toBe(false);
    await resizeTo(41);
    expect(isShown()).toBe(false);
    await resizeTo(80);
    expect(isShown()).toBe(true);
  });

  it("settles at every width", async () => {
    render(<ComposerPreview />);
    for (const way of [1, -1]) {
      for (let step = 0; step <= 80; step += 1) {
        const width = way > 0 ? step : 80 - step;
        await resizeTo(width);
        expect(isShown(), `${width} px`).toBe(width >= 42 + (way > 0 ? 1 : 0));
      }
    }
  });

  it("is measured anew when the text changes its size", async () => {
    room = 30;
    render(<ComposerPreview />);
    expect(isShown()).toBe(false);
    fontSize = "8px";
    await resizeTo(30);
    expect(isShown()).toBe(true);
  });

  it("comes back when the buttons beside it fold away right after it went", () => {
    room = 12;
    const { rerender } = render(<ComposerPreview />);
    expect(isShown()).toBe(false);
    room = 60;
    rerender(<ComposerPreview narrow />);
    expect(isShown()).toBe(true);
    room = 12;
    rerender(<ComposerPreview />);
    expect(isShown()).toBe(false);
  });

  it("is still said and in the tooltip while only the logo shows", () => {
    room = 12;
    render(<ComposerPreview />);
    expect(isShown()).toBe(false);
    const button = screen.getByRole("button", { name: /qwen3/ });
    expect(button.title).toContain("qwen3");
  });
});
