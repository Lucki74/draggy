const REGRESSION = 1.2;
/** A shared CI machine jitters by a few milliseconds, so a change below this is never a regression. */
const NOISE = { ms: 12, count: 10, mb: 5, percent: 3 };
/** The browser Long Tasks API only reports pauses over 50 ms, so anything shorter reads as 0. */
const LONG_TASK_FLOOR_MS = 50;

/** The values that got worse than the baseline by more than the noise. */
export function regressions(baseline, results) {
  const found = [];
  for (const [scenario, values] of Object.entries(baseline)) {
    for (const [name, before] of Object.entries(values)) {
      const after = results[scenario]?.[name];
      if (after === undefined) continue;
      const base = name === "longestTaskMs" ? Math.max(before, LONG_TASK_FLOOR_MS) : before;
      const current = name === "longestTaskMs" ? Math.max(after, LONG_TASK_FLOOR_MS) : after;
      const slack = name.endsWith("Ms") ? NOISE.ms : name.endsWith("Mb") ? NOISE.mb : name.endsWith("Percent") ? NOISE.percent : NOISE.count;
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
