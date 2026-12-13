// @vitest-environment jsdom
import { act, cleanup, render, screen } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { WorkBlock } from "../chat/WorkBlock";
import type { SearchStep } from "../types";

/** A provider's retry counts down to the next attempt. Under the core runtime every write of the chat hands the window
 * new step objects, the same retry included; under the web runtime the step keeps its object until it changes. */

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

describe.each([
  ["core", (step: SearchStep) => ({ ...step, retry: { ...step.retry! } })],
  ["web", (step: SearchStep) => step],
] as const)("the retry countdown under the %s runtime", (_runtime, written) => {
  it("counts the first wait down while the chat is written, and starts the second at its own length", () => {
    vi.useFakeTimers();
    vi.setSystemTime(10_000);
    const first = waiting(1, 22_000);
    const view = render(<WorkBlock step={written(first)} t={translate} />);
    expect(screen.getByText("12 s (1 of 2)")).toBeTruthy();
    // A write of the chat every 100 ms during the first wait.
    for (let elapsed = 0; elapsed < 1_250; elapsed += 100) {
      act(() => vi.advanceTimersByTime(100));
      view.rerender(<WorkBlock step={written(first)} t={translate} />);
    }
    expect(screen.getByText("11 s (1 of 2)")).toBeTruthy();
    // The second wait arrives between two ticks, 2 s from now.
    const second = waiting(2, Date.now() + 2_000);
    view.rerender(<WorkBlock step={written(second)} t={translate} />);
    expect(screen.getByText("2 s (2 of 2)")).toBeTruthy();
    act(() => vi.advanceTimersByTime(1_250));
    expect(screen.getByText("1 s (2 of 2)")).toBeTruthy();
  });
});
