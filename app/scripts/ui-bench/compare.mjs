const REGRESSION = 1.2;
/** A shared CI machine jitters by a few milliseconds, so a change below this is never a regression. */
const NOISE = { ms: 12, count: 10, mb: 5, percent: 3 };
/** Points. Two measurements of the same app rarely differ by more, while 20 ms more for every key added about 65. */
const SLOW_PRESS_NOISE = 25;
/** The browser Long Tasks API only reports pauses over 50 ms, so anything shorter reads as 0. */
const LONG_TASK_FLOOR_MS = 50;
const LONG_TASK_VALUES = ["longestTaskMs", "longTaskTotalMs"];

function noiseOf(name) {
  if (name === "slowPressPercent") return SLOW_PRESS_NOISE;
  if (name.endsWith("Ms")) return NOISE.ms;
  if (name.endsWith("Mb")) return NOISE.mb;
  return name.endsWith("Percent") ? NOISE.percent : NOISE.count;
}

/** The values that got worse than the baseline by more than the noise. */
export function regressions(baseline, results) {
  const found = [];
  for (const [scenario, values] of Object.entries(baseline)) {
    for (const [name, before] of Object.entries(values)) {
      const after = results[scenario]?.[name];
      if (after === undefined) continue;
      const floor = LONG_TASK_VALUES.includes(name) ? LONG_TASK_FLOOR_MS : 0;
      const base = Math.max(before, floor);
      const current = Math.max(after, floor);
      const slack = noiseOf(name);
      if (current <= base * REGRESSION || current - base <= slack) continue;
      found.push({ scenario, name, before, after });
    }
  }
  return found;
}

/** The regressions of a second measurement that the first one had too. A jump of the machine rarely hits the same value twice. */
export function repeated(first, second) {
  return second.filter((late) => first.some((early) => early.scenario === late.scenario && early.name === late.name));
}
