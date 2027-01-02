// @vitest-environment jsdom
import { afterEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";
import ProcessFold from "../chat/ProcessFold";
import Rail, { type RailEntry } from "../chat/Rail";
import TurnTime from "../chat/TurnTime";
import { stepIcon } from "../chat/workSummary";
import type { TranscriptView } from "../chat/transcriptView";
import type { SearchStep } from "../types";

afterEach(cleanup);

const step = (id: string, type: SearchStep["type"], extra: Partial<SearchStep> = {}): SearchStep => ({
  id,
  type,
  content: id,
  isComplete: true,
  ...extra,
});

const words: Record<string, string> = {
  working: "Working",
  workingFor: "Working for {time}",
  workedFor: "Worked for {time}",
  thoughtFor: "Thought for",
  workRead_one: "Read {n} file",
  workRead_other: "Read {n} files",
  workFailed_one: "{n} failed",
  workFailed_other: "{n} failed",
  earlierSteps_one: "{n} earlier step",
  earlierSteps_other: "{n} earlier steps",
};
const t = (key: string) => words[key] ?? key;
const entry = (key: string, state: RailEntry["state"] = "done"): RailEntry => ({ key, state, node: <p>{key}</p> });

describe("TurnTime", () => {
  it("says how long the turn has run, then how long it took, and nothing when that is not known", () => {
    vi.useFakeTimers();
    const { rerender } = render(<TurnTime turnId="turn" running t={t} />);
    expect(screen.getByText("Working")).toBeTruthy();
    act(() => vi.advanceTimersByTime(21_000));
    expect(screen.getByText("Working for 21s")).toBeTruthy();
    rerender(<TurnTime turnId="turn" running={false} durationMs={65_000} t={t} />);
    expect(screen.getByText("Worked for 1m 05s")).toBeTruthy();
    rerender(<TurnTime turnId="turn" running={false} t={t} />);
    expect(screen.queryByTestId("process-time")).toBeNull();
    vi.useRealTimers();
  });
});

describe("ProcessFold", () => {
  const read = (id: string) => step(id, "reading");
  const failed = (id: string) => step(id, "error");
  const fold = (steps: SearchStep[], { live = false, view = "normal" as TranscriptView, waits = "" } = {}) => (
    <ProcessFold steps={steps} entries={steps.map((one) => ({ ...entry(one.id), waits: one.id === waits }))} live={live} view={view} language="en" t={t} />
  );
  const rows = () => [...document.querySelectorAll(".rail-item")].map((row) => row.textContent);

  it("keeps finished steps on one line above the step it is on", () => {
    const { rerender } = render(fold([read("a")], { live: true }));
    expect(rows()).toEqual(["a"]);
    rerender(fold([read("a"), read("b")], { live: true }));
    expect(rows()).toEqual(["a", "b"]);
    rerender(fold([read("a"), read("b"), read("c")], { live: true }));
    expect(rows()).toEqual(["Read 2 files", "c"]);
    rerender(fold([read("a"), read("b"), read("c")]));
    expect(rows()).toEqual(["Read 3 files"]);
  });

  it("lists every step on a click and folds them again on the next", () => {
    render(fold([read("a"), read("b")]));
    fireEvent.click(screen.getByRole("button", { expanded: false }));
    expect(rows()).toEqual(["Read 2 files", "a", "b"]);
    fireEvent.click(screen.getByRole("button", { expanded: true }));
    expect(rows()).toEqual(["Read 2 files"]);
  });

  it("lists every step from the start in the thinking and verbose views", () => {
    for (const view of ["thinking", "verbose"] as const) {
      render(fold([read("a"), read("b")], { view }));
      expect(rows()).toEqual(["Read 2 files", "a", "b"]);
      cleanup();
    }
  });

  it("keeps a step that waits for an answer in sight", () => {
    render(fold([read("a"), read("b"), read("ask"), read("c")], { live: true, waits: "ask" }));
    expect(rows()).toEqual(["Read 3 files", "ask", "c"]);
  });

  it("names what failed in red, with a dot only between two parts", () => {
    const line = (steps: SearchStep[]) => {
      render(fold(steps));
      const text = screen.getByRole("button").textContent;
      expect(screen.getByText(/failed/).className).toContain("text-danger");
      cleanup();
      return text;
    };
    expect(line([failed("a"), failed("b")])).toBe("2 failed");
    expect(line([read("r"), failed("a")])).toBe("Read 1 file·1 failed");
  });

  it("is the last thought when there was nothing but thoughts, and their time once open", () => {
    render(fold([step("The counts first.", "thinking", { thoughtTime: 4 }), step("Then the rain.", "thinking", { thoughtTime: 5 })]));
    expect(rows()).toEqual(["Then the rain.9s"]);
    fireEvent.click(screen.getByRole("button"));
    expect(rows()[0]).toBe("Thought for 9s");
  });

  it("says what became of the last approval when that is all there is to sum up", () => {
    const asked = (id: string, answer?: SearchStep["answer"]) => step(id, "approval", { answer, isComplete: Boolean(answer) });
    const running = step("npm test", "command", { isComplete: false });
    const line = (...steps: SearchStep[]) => {
      render(fold([...steps, running], { live: true, view: "verbose" }));
      const first = rows()[0];
      cleanup();
      return first;
    };
    expect(line(asked("a", "once"))).toBe("approvalAllowed");
    expect(line(asked("a", "no"), asked("b", "task"))).toBe("approvalAllowed");
    expect(line(asked("a", "once"), asked("b", "no"))).toBe("approvalDeclined");
    expect(line(asked("a"))).toBe("approvalNeeded");
  });

  it("shows edit counts only while the steps are folded", () => {
    const edit = (id: string) => step(id, "edit_file", { before: "a\n", after: "b\n" });
    render(fold([edit("a"), edit("b")]));
    expect(screen.getByText("+2")).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { expanded: false }));
    expect(screen.queryByText("+2")).toBeNull();
  });
});

describe("a step's icon", () => {
  it("follows what the step does, and is the same while its call is still being written", () => {
    expect(stepIcon(step("a", "thinking"))).toBe("brain");
    expect(stepIcon(step("a", "command"))).toBe("terminal");
    expect(stepIcon(step("a", "tool_call", { tool: "run_command" }))).toBe("terminal");
    expect(stepIcon(step("a", "reading"))).toBe("file-text");
    expect(stepIcon(step("a", "reading", { url: "https://example.com" }))).toBe("globe-simple");
    expect(stepIcon(step("a", "extension"))).toBe("gear-six");
    expect(stepIcon(step("a", "approval", { answer: "once" }))).toBe("shield-check");
    expect(stepIcon(step("a", "approval", { answer: "no" }))).toBe("shield-slash");
  });
});

describe("Rail", () => {
  const five = ["a", "b", "c", "d", "e"].map((key, index) => entry(key, index === 4 ? "live" : "done"));

  it("keeps only the newest step in focus and counts the rest", () => {
    const { container } = render(<Rail entries={five} focus t={t} />);
    expect(container.querySelectorAll(".rail-gone")).toHaveLength(4);
    fireEvent.click(screen.getByText("4 earlier steps"));
    expect(container.querySelectorAll(".rail-gone")).toHaveLength(0);
  });

  it("shows every step without focus and marks the live one", () => {
    const { container } = render(<Rail entries={five} focus={false} t={t} />);
    expect(container.querySelectorAll(".rail-gone")).toHaveLength(0);
    expect(container.querySelectorAll(".rail-item.is-live")).toHaveLength(1);
    expect(screen.queryByText(/earlier step/)).toBeNull();
  });
});
