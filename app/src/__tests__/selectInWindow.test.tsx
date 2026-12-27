// @vitest-environment jsdom
import { afterEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { Select } from "../settings/Controls";
import { TEXT_SIZE_OPTIONS } from "../app/settings";

const LIST_HEIGHT = 256;
const OPTION_HEIGHT = 32;

/** jsdom lays nothing out: the button sits at `top` in a window 600 high, and the list is `LIST_HEIGHT` tall. */
function openAt(top: number) {
  window.innerHeight = 600;
  vi.spyOn(HTMLElement.prototype, "getBoundingClientRect").mockReturnValue(new DOMRect(0, top, 240, 32));
  vi.spyOn(HTMLElement.prototype, "offsetHeight", "get").mockImplementation(function (this: HTMLElement) {
    return this.role === "listbox" ? LIST_HEIGHT : OPTION_HEIGHT;
  });
  vi.spyOn(HTMLElement.prototype, "clientHeight", "get").mockImplementation(function (this: HTMLElement) {
    return Math.min(LIST_HEIGHT, Number.parseFloat(this.style.maxHeight) || LIST_HEIGHT);
  });
  vi.spyOn(HTMLElement.prototype, "offsetTop", "get").mockImplementation(function (this: HTMLElement) {
    return [...(this.parentElement?.children ?? [])].indexOf(this) * OPTION_HEIGHT;
  });
  render(<Select label="Text size" value="13" options={TEXT_SIZE_OPTIONS} onChange={() => {}} />);
  fireEvent.click(screen.getByRole("combobox", { name: "Text size" }));
  return screen.getByRole("listbox");
}

afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
});

describe("a select's list near the window's edge", () => {
  it("opens above its button when the window ends below it", () => {
    const list = openAt(480);
    expect(list.className).toContain("bottom-full");
    expect(list.style.maxHeight).toBe("256px");
  });

  it("is no taller than the room the window leaves", () => {
    const list = openAt(330);
    const room = list.className.includes("bottom-full") ? 330 : 600 - 362;
    expect(Number.parseFloat(list.style.maxHeight)).toBeLessThan(room);
  });

  it("opens under its button where there is room, with the choice in use in view", () => {
    const list = openAt(20);
    expect(list.className).toContain("top-full");
    const chosen = screen.getByRole("option", { name: "13 px" });
    expect(list.scrollTop).toBeGreaterThan(0);
    expect(chosen.offsetTop).toBeGreaterThanOrEqual(list.scrollTop);
    expect(chosen.offsetTop + OPTION_HEIGHT).toBeLessThanOrEqual(list.scrollTop + LIST_HEIGHT);
  });

  it("scrolls the list alone when it opens, never the page around it", () => {
    const scrollIntoView = vi.fn();
    Object.defineProperty(HTMLElement.prototype, "scrollIntoView", { configurable: true, value: scrollIntoView });
    try {
      expect(openAt(480).scrollTop).toBeGreaterThan(0);
      expect(scrollIntoView).not.toHaveBeenCalled();
    } finally {
      Reflect.deleteProperty(HTMLElement.prototype, "scrollIntoView");
    }
  });
});
