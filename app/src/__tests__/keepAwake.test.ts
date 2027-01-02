// @vitest-environment jsdom
import { renderHook } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { useKeepAwake } from "../app/useKeepAwake";

describe("useKeepAwake", () => {
  afterEach(() => {
    delete window.draggy;
  });

  it("tells the shell each time the answer changes", () => {
    const keepAwake = vi.fn().mockResolvedValue({ held: false });
    window.draggy = { keepAwake } as unknown as typeof window.draggy;
    const { rerender } = renderHook((on: boolean) => useKeepAwake(on), { initialProps: false });
    rerender(true);
    rerender(true);
    rerender(false);
    expect(keepAwake.mock.calls).toEqual([[false], [true], [false]]);
  });
});
