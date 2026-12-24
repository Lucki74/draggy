// @vitest-environment jsdom
import { act, renderHook } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { everyVisible, useNow } from "../clock";

function show(hidden: boolean) {
  vi.spyOn(document, "hidden", "get").mockReturnValue(hidden);
  document.dispatchEvent(new Event("visibilitychange"));
}

beforeEach(() => {
  vi.useFakeTimers({ now: 10_000 });
});

afterEach(() => {
  vi.restoreAllMocks();
  vi.useRealTimers();
});

describe("timers of the window", () => {
  it("rest while the window is hidden and catch up at once when it shows again", () => {
    const run = vi.fn();
    const stop = everyVisible(run, 1000);
    vi.advanceTimersByTime(2000);
    expect(run).toHaveBeenCalledTimes(2);

    show(true);
    expect(vi.getTimerCount()).toBe(0);
    vi.advanceTimersByTime(60_000);
    expect(run).toHaveBeenCalledTimes(2);

    show(false);
    expect(run).toHaveBeenCalledTimes(3);
    vi.advanceTimersByTime(1000);
    expect(run).toHaveBeenCalledTimes(4);

    stop();
    show(false);
    expect(run).toHaveBeenCalledTimes(4);
    expect(vi.getTimerCount()).toBe(0);
  });

  it("start with a window that opens hidden only once it shows", () => {
    show(true);
    const run = vi.fn();
    const stop = everyVisible(run, 1000);
    expect(vi.getTimerCount()).toBe(0);
    show(false);
    expect(run).toHaveBeenCalledTimes(1);
    expect(vi.getTimerCount()).toBe(1);
    stop();
  });

  it("are one timer for every counter, gone with the last of them", () => {
    const first = renderHook(({ running }) => useNow(running, 0), { initialProps: { running: true } });
    const second = renderHook(() => useNow(true));
    expect(first.result.current).toBe(0);
    expect(second.result.current).toBe(10_000);
    expect(vi.getTimerCount()).toBe(1);

    act(() => void vi.advanceTimersByTime(1000));
    expect(first.result.current).toBe(11_000);
    expect(second.result.current).toBe(11_000);

    first.rerender({ running: false });
    act(() => void vi.advanceTimersByTime(1000));
    expect(first.result.current).toBe(11_000);
    expect(second.result.current).toBe(12_000);

    second.unmount();
    expect(vi.getTimerCount()).toBe(0);
  });
});
