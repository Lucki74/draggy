import { describe, expect, it } from "vitest";
import { firstWords, newestWords } from "../chat/thoughtLine";

describe("a finished thought's line", () => {
  it("is its first words as typed, on one line", () => {
    expect(firstWords("\n\nI will call **run_subagent** and\n<b>wait</b>")).toBe("I will call **run_subagent** and <b>wait</b>");
  });

  it("reads only the start of a long thought", () => {
    expect(firstWords("word ".repeat(100_000)).length).toBeLessThanOrEqual(600);
  });
});

describe("a thought's line while it streams", () => {
  it("is the sentence being written", () => {
    expect(newestWords("First the counts. Then I look at the rain")).toBe("Then I look at the rain");
  });

  it("keeps the last sentence until the next has a few words", () => {
    expect(newestWords("First the counts. Then")).toBe("First the counts. Then");
  });

  it("does not take a decimal for the end of a sentence", () => {
    expect(newestWords("It fell by 2.5 points in all")).toBe("It fell by 2.5 points in all");
  });
});
