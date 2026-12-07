// @vitest-environment jsdom
import { afterEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, renderHook, waitFor } from "@testing-library/react";

/** On a Mac the title bar leaves room for the traffic lights, which full screen hides along with the gap. */

const win = vi.hoisted(() => {
  Object.defineProperty(navigator, "userAgent", { value: "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/605.1.15", configurable: true });
  return {
    isFullscreen: vi.fn(async () => false),
    resized: [] as (() => void)[],
    stopped: vi.fn(),
    onResized: vi.fn(async (handler: () => void) => {
      win.resized.push(handler);
      return win.stopped;
    }),
  };
});

vi.mock("@tauri-apps/api/window", () => ({ getCurrentWindow: () => win }));

const { useTitleBarStart } = await import("../app/windowChrome");

afterEach(() => {
  cleanup();
  win.resized.length = 0;
  vi.clearAllMocks();
});

describe("the title bar's start on macOS", () => {
  it("leaves room for the traffic lights in a window", async () => {
    const { result } = renderHook(() => useTitleBarStart());
    await act(async () => {});
    expect(result.current).toBe("ps-[78px]");
  });

  it("drops that room in full screen and takes it back on leaving", async () => {
    const { result } = renderHook(() => useTitleBarStart());
    await act(async () => {});
    win.isFullscreen.mockResolvedValue(true);
    act(() => win.resized.forEach((handler) => handler()));
    await waitFor(() => expect(result.current).toBe("ps-3"));

    win.isFullscreen.mockResolvedValue(false);
    act(() => win.resized.forEach((handler) => handler()));
    await waitFor(() => expect(result.current).toBe("ps-[78px]"));
  });

  it("keeps the latest full screen state when an older read answers last", async () => {
    let answerOld: (value: boolean) => void = () => undefined;
    win.isFullscreen.mockImplementationOnce(() => new Promise<boolean>((resolve) => (answerOld = resolve)));
    const { result } = renderHook(() => useTitleBarStart());
    win.isFullscreen.mockResolvedValue(false);
    act(() => win.resized.forEach((handler) => handler()));
    await act(async () => {});
    await act(async () => answerOld(true));
    expect(result.current).toBe("ps-[78px]");
  });

  it("opens in full screen without the gap", async () => {
    win.isFullscreen.mockResolvedValue(true);
    const { result } = renderHook(() => useTitleBarStart());
    await waitFor(() => expect(result.current).toBe("ps-3"));
  });

  it("stops listening to resizes when the title bar goes", async () => {
    const { unmount } = renderHook(() => useTitleBarStart());
    await act(async () => {});
    unmount();
    await waitFor(() => expect(win.stopped).toHaveBeenCalledOnce());
  });
});
