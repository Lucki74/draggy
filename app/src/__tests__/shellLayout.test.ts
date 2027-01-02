// @vitest-environment jsdom
import { afterEach, describe, expect, it, vi } from "vitest";
import { act, renderHook } from "@testing-library/react";
import { useShellLayout } from "../app/useShellLayout";

afterEach(() => vi.unstubAllGlobals());

/** A work area of `width`, which holds the chat and the docked pane, with the window as wide. */
function layoutIn(width: number, pane: number) {
  vi.stubGlobal("innerWidth", width);
  vi.stubGlobal(
    "ResizeObserver",
    class {
      report: (entries: unknown[]) => void;
      constructor(report: (entries: unknown[]) => void) {
        this.report = report;
      }
      observe() {
        this.report([{ contentRect: { width } }]);
      }
      disconnect() {}
    },
  );
  const hook = renderHook(() => useShellLayout({ canvasPath: null, initialRightPaneWidth: pane }));
  act(() => {
    hook.result.current.observeWorkArea(document.createElement("div"));
  });
  return hook.result;
}

describe("dragging the side pane", () => {
  it("stops growing once the chat has no room left to give", () => {
    const result = layoutIn(1000, 400);

    const target = document.createElement("div");
    act(() => {
      result.current.paneResize.onStart({
        clientX: 1000,
        pointerId: 1,
        preventDefault() {},
        currentTarget: target,
      } as unknown as React.PointerEvent);
    });
    act(() => {
      window.dispatchEvent(new MouseEvent("pointermove", { clientX: 0 }));
      window.dispatchEvent(new MouseEvent("pointerup"));
    });

    // 1000 of work area less the 420 the chat keeps.
    expect(result.current.rightPaneWidth).toBe(580);
    expect(result.current.dockAbove).toBe(false);
  });

  it("moves from the keyboard too, up to the same limit", () => {
    const result = layoutIn(1000, 400);
    expect(result.current.paneResize.max).toBe(580);
    act(() => result.current.paneResize.onResize(416));
    expect(result.current.rightPaneWidth).toBe(416);
  });

  it("gives way to the chat when the work area shrinks under a wide pane", () => {
    const result = layoutIn(1000, 900);

    expect(result.current.rightPaneWidth).toBe(580);
    expect(result.current.dockAbove).toBe(false);
  });
});

describe("a side pane with the chat in a narrow window", () => {
  // 1280 px at 100 to 200 % and a 760 px window, each with the sidebar's 256 px and without them.
  it.each([1280, 1024, 1024 - 256, 914, 853, 760])("stands beside the chat in %i px and leaves it 420 px", (width) => {
    const result = layoutIn(width, 500);
    expect(result.current.dockAbove).toBe(false);
    expect(width - result.current.rightPaneWidth).toBeGreaterThanOrEqual(420);
  });

  it.each([914 - 256, 853 - 256, 640, 640 - 256, 760 - 256])("stands above the chat in %i px, where both have no room side by side", (width) => {
    expect(layoutIn(width, 500).current.dockAbove).toBe(true);
  });
});
