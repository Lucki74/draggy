// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, render, screen } from "@testing-library/react";
import { ComposerPreview } from "../ui/gallery/ComposerPreview";

/** The model button shows some letters of the name or only the logo, and always says the whole name. */

/** The room the row leaves the name, in px. The name needs 60 and starts 6 behind the logo. */
let room = 0;
let resized: (() => void)[] = [];
const isShown = () => !document.querySelector("[data-model-button]")!.className.includes("sr-only");

beforeEach(() => {
  resized = [];
  vi.stubGlobal("ResizeObserver", class {
    constructor(changed: () => void) { resized.push(changed); }
    observe() {}
    disconnect() {}
  });
  const isName = (element: Element) => element.matches("[data-model-button] > .truncate");
  vi.spyOn(Element.prototype, "scrollWidth", "get").mockImplementation(function (this: Element) { return isName(this) ? 60 : 0; });
  vi.spyOn(Element.prototype, "clientWidth", "get").mockImplementation(function (this: Element) { return isName(this) ? Math.min(room, 60) : 0; });
  vi.spyOn(Element.prototype, "getBoundingClientRect").mockImplementation(function (this: Element) {
    return this.matches("[data-model-button]") ? new DOMRect(100 + room, 0, 28, 28) : new DOMRect(0, 0, 100, 28);
  });
  const real = window.getComputedStyle;
  vi.spyOn(window, "getComputedStyle").mockImplementation((element, pseudo) => {
    const style = real(element, pseudo);
    if (!element.matches("[data-model-button]")) return style;
    return { fontSize: "12px", columnGap: "6px", getPropertyValue: (name: string) => style.getPropertyValue(name) } as CSSStyleDeclaration;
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
    await resizeTo(48);
    expect(isShown()).toBe(false);
    await resizeTo(80);
    expect(isShown()).toBe(true);
  });

  it("is still said and in the tooltip while only the logo shows", () => {
    room = 12;
    render(<ComposerPreview />);
    expect(isShown()).toBe(false);
    const button = screen.getByRole("button", { name: /qwen3/ });
    expect(button.title).toContain("qwen3");
  });
});
