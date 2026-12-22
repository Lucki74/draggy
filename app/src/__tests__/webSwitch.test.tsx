// @vitest-environment jsdom
import { afterEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";
import { useState } from "react";
import { SWITCH_MS, WebSwitch } from "../chat/WebSwitch";

afterEach(() => {
  cleanup();
  vi.useRealTimers();
});

function Host({ start = false }: { start?: boolean }) {
  const [on, setOn] = useState(start);
  return <WebSwitch on={on} disabled={false} label="Web access" title="Web access" onToggle={() => setOn((v) => !v)} />;
}

describe("WebSwitch", () => {
  it("shows its saved state without playing the switch", () => {
    render(<Host start />);
    const button = screen.getByTestId("web-switch");
    expect(button.getAttribute("aria-pressed")).toBe("true");
    expect(button.hasAttribute("data-on")).toBe(true);
    expect(button.hasAttribute("data-fresh")).toBe(false);
  });

  it("plays the switch on a click and clears it when the sequence ends", () => {
    vi.useFakeTimers();
    render(<Host />);
    const button = screen.getByTestId("web-switch");
    expect(button.hasAttribute("data-on")).toBe(false);
    fireEvent.click(button);
    expect(button.hasAttribute("data-on")).toBe(true);
    expect(button.getAttribute("data-fresh")).toBe("on");
    act(() => vi.advanceTimersByTime(SWITCH_MS));
    expect(button.hasAttribute("data-fresh")).toBe(false);
    fireEvent.click(button);
    expect(button.getAttribute("data-fresh")).toBe("off");
  });

  it("takes no click while disabled", () => {
    const onToggle = vi.fn();
    render(<WebSwitch on={false} disabled label="Web access" title="Not available" onToggle={onToggle} />);
    fireEvent.click(screen.getByTestId("web-switch"));
    expect(onToggle).not.toHaveBeenCalled();
  });
});
