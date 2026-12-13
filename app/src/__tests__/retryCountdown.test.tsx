// @vitest-environment jsdom
import { act, cleanup, render, screen } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { WorkBlock } from "../chat/WorkBlock";
import type { SearchStep } from "../types";

/** A provider's retry counts down to the next attempt. Under the core runtime every write of the chat hands the window
 * new step objects, the same retry included, so the countdown must follow the time, not the object. */

const translate = (key: string) => (key === "providerRetrying" ? "{seconds} s ({attempt} of {of})" : key);

const waiting = (attempt: number, until: number): SearchStep => ({
  id: "retry",
  type: "loading",
  content: "",
  isComplete: false,
  retry: { attempt, of: 2, until },
});

afterEach(() => {
  cleanup();
  vi.useRealTimers();
});

describe("the retry countdown", () => {
  it("starts the second wait at its own length while the chat keeps being written", () => {
    vi.useFakeTimers();
    vi.setSystemTime(10_000);
    const view = render(<WorkBlock step={waiting(1, 11_000)} t={translate} />);
    expect(screen.getByText("1 s (1 of 2)")).toBeTruthy();
    // The first wait, with a write of the chat every 100 ms carrying the same retry in a new object.
    for (let elapsed = 0; elapsed < 1_000; elapsed += 100) {
      act(() => vi.advanceTimersByTime(100));
      view.rerender(<WorkBlock step={waiting(1, 11_000)} t={translate} />);
    }
    view.rerender(<WorkBlock step={waiting(2, 13_000)} t={translate} />);
    expect(screen.getByText("2 s (2 of 2)")).toBeTruthy();
    act(() => vi.advanceTimersByTime(1_250));
    expect(screen.getByText("1 s (2 of 2)")).toBeTruthy();
  });
});
