// @vitest-environment node
import { describe, expect, it } from "vitest";
// @ts-expect-error plain script, no types
import { regressions, repeated } from "../../scripts/ui-bench/compare.mjs";

/** When the UI benchmark calls a pull request slower than its base branch. */

const measured = (frameP95Ms: number, more: Record<string, number> = {}) => ({ "200 tokens/s": { frameP95Ms, ...more } });
const slower = (before: number, after: number) => ({ scenario: "200 tokens/s", name: "frameP95Ms", before, after });

describe("one measurement", () => {
  it("finds a value that is slower by more than the noise", () => {
    expect(regressions(measured(24), measured(40))).toEqual([slower(24, 40)]);
  });

  it.each([
    ["as fast", 32, 32],
    ["faster", 40, 24],
    ["slower within the noise", 24, 36],
    ["slower by a small part of a large value", 200, 230],
  ])("accepts a value that is %s", (_, before, after) => {
    expect(regressions(measured(before), measured(after))).toEqual([]);
  });

  it("lets the share of slow key presses vary as three runs of the same app do", () => {
    const presses = (slowPressPercent: number) => ({ "200 tokens/s": { slowPressPercent } });
    expect(regressions(presses(14), presses(39))).toEqual([]);
    expect(regressions(presses(14), presses(40))).toHaveLength(1);
  });

  it.each(["longestTaskMs", "longTaskTotalMs"])("counts %s from 50 ms on, as the browser reports no shorter task", (name) => {
    const found = (before: number, after: number) => regressions({ "200 tokens/s": { [name]: before } }, { "200 tokens/s": { [name]: after } });
    expect(found(0, 52)).toEqual([]);
    expect(found(0, 60)).toEqual([]);
    expect(found(0, 70)).toHaveLength(1);
    expect(found(60, 200)).toEqual([{ scenario: "200 tokens/s", name, before: 60, after: 200 }]);
  });

  it("skips what only one of the two apps was measured for", () => {
    expect(regressions(measured(24), {})).toEqual([]);
    expect(regressions({}, measured(400))).toEqual([]);
  });
});

describe("a second measurement", () => {
  const first = regressions(measured(24), measured(40));

  it("clears noise that does not come back", () => {
    expect(repeated(first, regressions(measured(32), measured(32)))).toEqual([]);
  });

  it("confirms a slowdown that comes back, with the new numbers", () => {
    expect(repeated(first, regressions(measured(32), measured(56)))).toEqual([slower(32, 56)]);
  });

  it("does not count another value, nor the same one in another scenario", () => {
    const other = regressions(measured(24, { cpuPercent: 20 }), measured(24, { cpuPercent: 60 }));
    const elsewhere = regressions({ "50 tokens/s": { frameP95Ms: 24 } }, { "50 tokens/s": { frameP95Ms: 40 } });
    expect(other).toHaveLength(1);
    expect(elsewhere).toHaveLength(1);
    expect(repeated(first, [...other, ...elsewhere])).toEqual([]);
  });
});
