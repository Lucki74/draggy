import { describe, expect, it } from "vitest";
import { translations } from "../translations";
import { createTimeLeft, timeLeftText } from "../timeLeft";

/** What llama-server b13642 reported while it read a 4,440-token prompt on a CPU: tokens read and milliseconds. */
const PROMPT: [number, number][] = [
  [0, 0], [512, 1560], [1024, 3154], [1536, 4760], [2048, 6264], [2560, 8888], [3072, 12274], [3584, 16065], [4096, 20823], [4440, 23050],
];

describe("the time a phase still takes", () => {
  it("says nothing until there is progress to measure", () => {
    const time = createTimeLeft();
    time.sample(0, 100, 0);
    expect(time.secondsLeft(5_000)).toBeNull();
    time.sample(1, 100, 1_000);
    expect(time.secondsLeft(1_000)).toBeNull();
    time.sample(10, 100, 10_000);
    expect(time.secondsLeft(10_000)).toBeCloseTo(90, 0);
  });

  it("counts down between reports, and falls silent once the time is up", () => {
    const time = createTimeLeft();
    time.sample(0, 100, 0);
    time.sample(50, 100, 10_000);
    expect(time.secondsLeft(10_000)).toBeCloseTo(10, 0);
    expect(time.secondsLeft(14_000)).toBeCloseTo(6, 0);
    expect(time.secondsLeft(20_500)).toBeNull();
  });

  it("does not jump when one step takes far longer than the rest", () => {
    const time = createTimeLeft();
    for (let second = 0; second <= 20; second++) time.sample(second, 100, second * 1000);
    const before = time.secondsLeft(20_000)!;
    // The next percent takes 5 seconds instead of 1.
    time.sample(21, 100, 25_000);
    const after = time.secondsLeft(25_000)!;
    // The bare speed of the last 10 seconds would have put the end 56 seconds later at once.
    expect(after - (before - 5)).toBeLessThan(20);
  });

  it("starts over for another prompt", () => {
    const time = createTimeLeft();
    time.sample(0, 100, 0);
    time.sample(50, 100, 10_000);
    time.sample(0, 80, 11_000);
    expect(time.secondsLeft(11_000)).toBeNull();
  });

  it("does not take the same report for a slower one", () => {
    const time = createTimeLeft();
    time.sample(0, 100, 0);
    time.sample(50, 100, 10_000);
    time.sample(50, 100, 14_000);
    expect(time.secondsLeft(14_000)).toBeCloseTo(6, 0);
  });

  it("closes in on the end of a prompt that llama-server really read", () => {
    const time = createTimeLeft();
    const end = PROMPT.at(-1)![1];
    const errors: number[] = [];
    let ends: number | null = null;
    for (const [read, ms] of PROMPT) {
      time.sample(read, 4440, ms);
      const left = time.secondsLeft(ms);
      if (left === null || ms === end) continue;
      errors.push(Math.abs(left - (end - ms) / 1000));
      const told = ms / 1000 + left;
      if (ends !== null) expect(Math.abs(told - ends)).toBeLessThan(6);
      ends = told;
    }
    expect(errors.length).toBeGreaterThan(5);
    expect(errors.at(-1)).toBeLessThan(3);
  });
});

describe("how the time left is worded", () => {
  const t = (key: string) => translations.en[key];

  it("rounds coarser the longer it is", () => {
    expect(timeLeftText(null, t)).toBe("");
    expect(timeLeftText(0.2, t)).toBe("about 1 s left");
    expect(timeLeftText(7.4, t)).toBe("about 7 s left");
    expect(timeLeftText(9.8, t)).toBe("about 10 s left");
    expect(timeLeftText(43, t)).toBe("about 45 s left");
    expect(timeLeftText(89, t)).toBe("about 90 s left");
    expect(timeLeftText(100, t)).toBe("about 2 min left");
    expect(timeLeftText(600, t)).toBe("about 10 min left");
  });
});
