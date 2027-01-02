import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { createSpring } from "../chat/drawing/spring";

/** The height of a drawing that is being written: it grows to where it is asked, and never past it or back. */

let next: ((now: number) => void) | undefined;
let now = 0;
const run = (ms: number, step = 16) => {
  for (const end = now + ms; now < end && next; ) {
    now += step;
    const call = next;
    next = undefined;
    call(now);
  }
};

beforeEach(() => {
  now = 0;
  vi.spyOn(performance, "now").mockImplementation(() => now);
  vi.stubGlobal("requestAnimationFrame", (call: (now: number) => void) => ((next = call), 1));
  vi.stubGlobal("cancelAnimationFrame", () => (next = undefined));
});
afterEach(() => {
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
});

describe("the height of a drawing that is being written", () => {
  it.each([16, 7, 60, 400])("only grows, also when a new part comes on the way, with a picture every %i ms", (step) => {
    const shown: number[] = [];
    const spring = createSpring((height) => shown.push(height));
    spring.jump(0);
    for (const height of [80, 90, 300]) {
      spring.to(height);
      run(120, step);
    }
    run(1500, step);
    expect(shown.at(-1)).toBe(300);
    expect(shown.every((height, index) => index === 0 || height >= shown[index - 1])).toBe(true);
    expect(next).toBeUndefined();
  });

  it("is there within the time the end may take", () => {
    let height = 0;
    const spring = createSpring((shown) => (height = shown));
    spring.to(400, true);
    run(560);
    expect(height).toBe(400);
  });

  it("does nothing any more once it has ended", () => {
    const show = vi.fn();
    const spring = createSpring(show);
    spring.to(100);
    spring.end();
    run(500);
    expect(show).not.toHaveBeenCalled();
  });
});
