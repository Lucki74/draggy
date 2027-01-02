// @vitest-environment jsdom
import { afterEach, describe, expect, it, vi } from "vitest";
import { installZoom, parseZoom, stepZoom, zoomAction } from "../platform/zoom";

const key = (init: Partial<KeyboardEvent>) => ({
  ctrlKey: false,
  metaKey: false,
  altKey: false,
  shiftKey: false,
  key: "",
  code: "",
  ...init,
});

const press = (init: Partial<KeyboardEvent>) =>
  document.body.dispatchEvent(
    new KeyboardEvent("keydown", { bubbles: true, cancelable: true, ...init }),
  );

const flush = async () => {
  await new Promise((resolve) => setTimeout(resolve, 0));
};

let stop = () => {};

/** Starts the zoom keys as the app does, with this zoom saved before. */
async function start(saved: string | null) {
  stop();
  const kept = { value: saved };
  const draggy = { db: { get: async () => ({ success: true, value: kept.value }), set: async (_key: string, value: string) => void (kept.value = value) } };
  Object.assign(window, { draggy });
  const apply = vi.fn();
  stop = installZoom(window, apply);
  return { apply, kept };
}

afterEach(() => {
  stop();
  delete (window as { draggy?: unknown }).draggy;
});

describe("parseZoom", () => {
  it("keeps a usable factor within the limits and takes 1 for anything else", () => {
    for (const unusable of [null, undefined, "", "abc", "-1", "0", "NaN"]) expect(parseZoom(unusable)).toBe(1);
    expect(["0.1", "1.2", "1.234", "9.5"].map(parseZoom)).toEqual([0.5, 1.2, 1.23, 3]);
  });
});

describe("stepZoom", () => {
  it("steps cleanly without floating-point drift and resets to 1", () => {
    let current = 1;
    current = stepZoom(current, "in");
    expect(current).toBe(1.1);
    current = stepZoom(current, "in");
    expect(current).toBe(1.2);
    current = stepZoom(current, "in");
    expect(current).toBe(1.3);
    current = stepZoom(current, "out");
    expect(current).toBe(1.2);
    expect(stepZoom(current, "reset")).toBe(1);
    expect(stepZoom(3, "in")).toBe(3);
    expect(stepZoom(0.5, "out")).toBe(0.5);
    expect(stepZoom(2.95, "in")).toBe(3);
    expect(stepZoom(0.55, "out")).toBe(0.5);
  });
});

describe("zoomAction", () => {
  it("matches Ctrl/Cmd with +, =, -, 0 and numpad keys, and ignores bare or Alt chords", () => {
    expect(zoomAction(key({ ctrlKey: true, key: "=", code: "Equal" }), false)).toBe("in");
    expect(zoomAction(key({ ctrlKey: true, key: "+", code: "Equal", shiftKey: true }), false)).toBe("in");
    expect(zoomAction(key({ metaKey: true, key: "=", code: "Equal" }), true)).toBe("in");
    expect(zoomAction(key({ metaKey: true, key: "+", code: "Equal", shiftKey: true }), true)).toBe("in");
    expect(zoomAction(key({ ctrlKey: true, key: "=", code: "Equal" }), true)).toBeNull();
    expect(zoomAction(key({ ctrlKey: true, key: "-", code: "Minus" }), false)).toBe("out");
    expect(zoomAction(key({ metaKey: true, key: "-", code: "Minus" }), true)).toBe("out");
    expect(zoomAction(key({ ctrlKey: true, key: "0", code: "Digit0" }), false)).toBe("reset");
    expect(zoomAction(key({ metaKey: true, key: "0", code: "Digit0" }), true)).toBe("reset");
    expect(zoomAction(key({ ctrlKey: true, key: "+", code: "NumpadAdd" }), false)).toBe("in");
    expect(zoomAction(key({ ctrlKey: true, key: "-", code: "NumpadSubtract" }), false)).toBe("out");
    expect(zoomAction(key({ ctrlKey: true, key: "0", code: "Numpad0" }), false)).toBe("reset");
    // Without NumLock this is Ctrl+Insert, which copies.
    expect(zoomAction(key({ ctrlKey: true, key: "Insert", code: "Numpad0" }), false)).toBeNull();
    expect(zoomAction(key({ ctrlKey: true, shiftKey: true, key: "°", code: "Digit0" }), false)).toBeNull();
    expect(zoomAction(key({ ctrlKey: true, shiftKey: true, key: "?", code: "Equal" }), false)).toBeNull();
    expect(zoomAction(key({ key: "0", code: "Digit0" }), false)).toBeNull();
    expect(zoomAction(key({ ctrlKey: true, altKey: true, key: "=", code: "Equal" }), false)).toBeNull();
    expect(zoomAction(key({ metaKey: true, altKey: true, key: "0", code: "Digit0" }), true)).toBeNull();
  });
});

describe("installZoom", () => {
  it("goes on from the saved zoom after a restart, and saves every step", async () => {
    const { apply, kept } = await start("1.2");
    const scene = vi.fn();
    document.body.addEventListener("keydown", scene, { once: true });
    press({ key: "=", code: "Equal", ctrlKey: true });
    await flush();
    expect(apply.mock.calls).toEqual([[1.2], [1.3]]);
    expect(kept.value).toBe("1.3");
    expect(scene).not.toHaveBeenCalled();

    press({ key: "0", code: "Digit0", ctrlKey: true });
    await flush();
    expect(apply).toHaveBeenLastCalledWith(1);
    expect(kept.value).toBe("1");
  });

  it("zooms with Ctrl and the wheel, one step a notch, before a terminal scrolls, and leaves a picture its own", async () => {
    const { apply } = await start(null);
    const turn = async (deltaY: number, ctrlKey = true, on: EventTarget = document.body) => {
      on.dispatchEvent(new WheelEvent("wheel", { deltaY, ctrlKey, bubbles: true, cancelable: true }));
      await flush();
    };

    await turn(-120, false);
    expect(apply).not.toHaveBeenCalled();
    await turn(-120);
    expect(apply).toHaveBeenLastCalledWith(1.1);
    for (let i = 0; i < 10; i += 1) await turn(10);
    expect(apply.mock.calls).toEqual([[1.1], [1]]);

    const terminal = document.body.appendChild(document.createElement("div"));
    terminal.className = "xterm";
    const scroll = vi.fn();
    terminal.addEventListener("wheel", scroll);
    await turn(-120, true, terminal);
    expect(apply).toHaveBeenLastCalledWith(1.1);
    await turn(-120, false, terminal);
    expect(scroll).toHaveBeenCalledTimes(1);

    const picture = document.body.appendChild(document.createElement("div"));
    picture.addEventListener("wheel", (event) => event.preventDefault());
    await turn(-120, true, picture);
    expect(apply).toHaveBeenCalledTimes(3);
  });
});
