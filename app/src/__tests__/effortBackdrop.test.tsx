// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { cleanup, render } from "@testing-library/react";
import type { EffortLevel } from "../types";

const play = vi.fn();
const destroy = vi.fn();

vi.mock("../chat/effortFx", async (importOriginal) => {
  const real = await importOriginal<typeof import("../chat/effortFx")>();
  return { ...real, createEffortBackdrop: vi.fn(() => ({ play, resize() {}, destroy })) };
});

const { EffortBackdrop } = await import("../chat/EffortBackdrop");
const fx = await vi.importActual<typeof import("../chat/effortFx")>("../chat/effortFx");

function stubMotion(reduce: boolean) {
  window.matchMedia = ((query: string) => ({ matches: reduce && query.includes("reduce") })) as unknown as typeof window.matchMedia;
}

beforeEach(() => {
  play.mockClear();
  destroy.mockClear();
  stubMotion(false);
});
afterEach(cleanup);

function mount(level: EffortLevel, quiet = false) {
  const view = render(<EffortBackdrop level={level} quiet={quiet} />);
  return (next: EffortLevel, nextQuiet = quiet) => view.rerender(<EffortBackdrop level={next} quiet={nextQuiet} />);
}

describe("EffortBackdrop", () => {
  it("plays nothing on the first render with a saved level", () => {
    mount("max");
    expect(play).not.toHaveBeenCalled();
  });

  it("plays the change between level indexes from the gauge", () => {
    const set = mount("low");
    set("high");
    expect(play).toHaveBeenCalledWith(1, 3, expect.objectContaining({ x: expect.any(Number), y: expect.any(Number) }));
    set("off");
    expect(play).toHaveBeenLastCalledWith(3, 0, expect.anything());
  });

  it("stays still while a turn runs", () => {
    const set = mount("low", true);
    set("max", true);
    expect(play).not.toHaveBeenCalled();
  });

  it("stays still under reduced motion", () => {
    stubMotion(true);
    const set = mount("low");
    set("max");
    expect(play).not.toHaveBeenCalled();
  });

  it("stops the engine on unmount", () => {
    const view = render(<EffortBackdrop level="low" quiet={false} />);
    view.unmount();
    expect(destroy).toHaveBeenCalled();
  });
});

describe("effort effects engine", () => {
  it("reads accent colours in hex and rgb form", () => {
    expect(fx.parseColor("#0072B2")).toEqual([0, 114, 178]);
    expect(fx.parseColor(" #fff")).toEqual([255, 255, 255]);
    expect(fx.parseColor("rgb(230, 159, 0)")).toEqual([230, 159, 0]);
    expect(fx.parseColor("")).toEqual([213, 94, 0]);
  });

  it("does nothing where the 2D canvas is missing", () => {
    const canvas = document.createElement("canvas");
    vi.spyOn(HTMLCanvasElement.prototype, "getContext").mockReturnValue(null);
    const engine = fx.createEffortBackdrop(canvas, () => ({ base: "#D55E00", dark: true }));
    expect(() => engine.play(0, 4, { x: 10, y: 10 })).not.toThrow();
    engine.destroy();
  });
});
