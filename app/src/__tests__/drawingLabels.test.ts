import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { createLabelLine } from "../chat/drawing/labels";

describe("the line under a drawing while it is made", () => {
  beforeEach(() => void vi.useFakeTimers());
  afterEach(() => void vi.useRealTimers());

  it("shows each label long enough to read, and leaves out what came and went in between", () => {
    const shown: string[] = [];
    const line = createLabelLine((label) => shown.push(label));
    line.say("look");
    line.say("heading");
    line.say("table");
    vi.advanceTimersByTime(440);
    expect(shown).toEqual(["look"]);
    vi.advanceTimersByTime(20);
    expect(shown).toEqual(["look", "table"]);
  });

  it("shows a label at once when the last one has stood for long enough", () => {
    const shown: string[] = [];
    const line = createLabelLine((label) => shown.push(label));
    line.say("look");
    vi.advanceTimersByTime(1000);
    line.say("table");
    expect(shown).toEqual(["look", "table"]);
  });

  it("shows nothing more once it has ended", () => {
    const shown: string[] = [];
    const line = createLabelLine((label) => shown.push(label));
    line.say("look");
    line.say("table");
    line.end();
    vi.advanceTimersByTime(1000);
    expect(shown).toEqual(["look"]);
  });
});
