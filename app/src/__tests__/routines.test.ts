import { describe, expect, it } from "vitest";
import { MAX_RUNS, addRun, dropExcerpts, runResult } from "../routines/history";
import { cronMatches, nextRun, parseSchedule } from "../routines/schedule";
import { dueRoutines, dueSlot, msToNextMinute, runTitle } from "../routines/scheduler";
import { markChangedRoutines, sanitizeRoutines, type Routine } from "../routines/store";
import type { Message } from "../types";

const cronOf = (text: string) => {
  const parsed = parseSchedule(text);
  return parsed.ok ? parsed.cron : null;
};

describe("parseSchedule", () => {
  it("reads plain words", () => {
    expect(cronOf("every day at 9")).toBe("0 9 * * *");
    expect(cronOf("Every weekday at 8:30")).toBe("30 8 * * 1-5");
    expect(cronOf("every monday")).toBe("0 9 * * 1");
    expect(cronOf("every friday at 5pm")).toBe("0 17 * * 5");
    expect(cronOf("every 2 hours")).toBe("0 */2 * * *");
    expect(cronOf("every 15 minutes")).toBe("*/15 * * * *");
    expect(cronOf("hourly")).toBe("0 * * * *");
    expect(cronOf("daily at noon")).toBe("0 12 * * *");
    expect(cronOf("every day at 12am")).toBe("0 0 * * *");
  });

  it("takes a raw five-field cron", () => {
    expect(cronOf("*/5 9-17 * * 1-5")).toBe("*/5 9-17 * * 1-5");
    expect(cronOf("0 0 1,15 * *")).toBe("0 0 1,15 * *");
  });

  it("rejects what it cannot read", () => {
    for (const text of ["", "sometimes", "every day at 25", "every blursday", "61 * * * *", "* * * *", "every 0 hours", "every 30 hours"]) {
      expect(parseSchedule(text).ok, text).toBe(false);
    }
  });

  it("shows the meaning back", () => {
    const parsed = parseSchedule("every weekday at 8:30");
    expect(parsed.ok && parsed.meaning).toEqual({ key: "routineMeanWeekdays", vars: { time: "08:30" } });
    const monday = parseSchedule("every monday");
    expect(monday.ok && monday.meaning).toEqual({ key: "routineMeanDow", vars: { day: "Monday", time: "09:00" } });
  });
});

describe("cron timing", () => {
  const at = (iso: string) => new Date(iso).getTime();

  it("matches the minute", () => {
    expect(cronMatches("30 8 * * 1-5", new Date(2026, 0, 5, 8, 30))).toBe(true);
    expect(cronMatches("30 8 * * 1-5", new Date(2026, 0, 4, 8, 30))).toBe(false);
  });

  it("finds the next slot", () => {
    const next = nextRun("30 8 * * 1-5", new Date(2026, 0, 2, 9, 0).getTime());
    expect(next && new Date(next)).toEqual(new Date(2026, 0, 5, 8, 30));
    expect(nextRun("not cron", at("2026-01-01T00:00:00"))).toBeNull();
  });

  it("is strictly after the given time", () => {
    const from = new Date(2026, 0, 5, 8, 30).getTime();
    const next = nextRun("30 8 * * *", from);
    expect(next && new Date(next)).toEqual(new Date(2026, 0, 6, 8, 30));
  });
});

const routine = (patch: Partial<Routine> = {}): Routine => ({
  id: "r1",
  name: "Digest",
  prompt: "Summarise the repo",
  schedule: "every day at 9",
  cron: "0 9 * * *",
  workspaceId: "w1",
  permissionMode: "acceptEdits",
  enabled: true,
  createdAt: new Date(2026, 0, 1, 12, 0).getTime(),
  lastRunAt: null,
  lastStatus: null,
  lastChatId: null,
  ...patch,
});

describe("dueRoutines", () => {
  it("waits for the slot", () => {
    expect(dueRoutines([routine()], new Date(2026, 0, 2, 8, 59).getTime())).toHaveLength(0);
    expect(dueRoutines([routine()], new Date(2026, 0, 2, 9, 0).getTime())).toHaveLength(1);
  });

  it("catches up one missed run after sleep, once", () => {
    const woke = new Date(2026, 0, 10, 15, 0).getTime();
    expect(dueRoutines([routine()], woke)).toHaveLength(1);
    // After that run starts, the days it missed do not run again.
    expect(dueRoutines([routine({ lastRunAt: woke })], woke + 60_000)).toHaveLength(0);
  });

  it("waits for the next slot when switched on again after a long pause", () => {
    const paused = routine({ enabled: false, lastRunAt: new Date(2026, 0, 2, 9, 0).getTime() });
    const on = new Date(2026, 1, 10, 15, 0).getTime();
    const [saved] = markChangedRoutines([paused], [{ ...paused, enabled: true }], on);
    expect(dueRoutines([saved], on + 60_000)).toHaveLength(0);
    expect(dueRoutines([saved], new Date(2026, 1, 11, 8, 59).getTime())).toHaveLength(0);
    expect(dueRoutines([saved], new Date(2026, 1, 11, 9, 0).getTime())).toHaveLength(1);
  });

  it("waits for the next slot of a changed schedule", () => {
    const before = routine({ lastRunAt: new Date(2026, 0, 5, 9, 0).getTime() });
    const changed = new Date(2026, 0, 5, 15, 0).getTime();
    const [saved] = markChangedRoutines([before], [{ ...before, schedule: "every day at 12", cron: "0 12 * * *" }], changed);
    expect(dueRoutines([saved], changed + 60_000)).toHaveLength(0);
    expect(dueRoutines([saved], new Date(2026, 0, 6, 12, 0).getTime())).toHaveLength(1);
  });

  it("still catches up a slot missed after it was switched on, also across a restart", () => {
    const paused = routine({ enabled: false });
    const on = new Date(2026, 1, 10, 15, 0).getTime();
    const saved = sanitizeRoutines(JSON.parse(JSON.stringify(markChangedRoutines([paused], [{ ...paused, enabled: true }], on))));
    expect(dueRoutines(saved, on + 60_000)).toHaveLength(0);
    expect(dueRoutines(saved, new Date(2026, 1, 13, 15, 0).getTime())).toHaveLength(1);
  });

  it("does not count a new name, a run or switching off as a change of when it runs", () => {
    const before = routine();
    const now = new Date(2026, 1, 10, 15, 0).getTime();
    for (const patch of [{ name: "Report" }, { lastRunAt: now, lastStatus: "running" as const }, { enabled: false }]) {
      const after = { ...before, ...patch };
      expect(markChangedRoutines([before], [after], now)).toEqual([after]);
    }
  });

  it("skips disabled, running, empty and unparsed routines", () => {
    const now = new Date(2026, 0, 10, 15, 0).getTime();
    expect(dueRoutines([routine({ enabled: false })], now)).toHaveLength(0);
    expect(dueRoutines([routine()], now, new Set(["r1"]))).toHaveLength(0);
    expect(dueRoutines([routine({ prompt: "  " })], now)).toHaveLength(0);
    expect(dueRoutines([routine({ cron: "" })], now)).toHaveLength(0);
  });

  it("ticks on the minute and titles the chat", () => {
    expect(msToNextMinute(120_000)).toBe(60_050);
    expect(runTitle("Digest", new Date(2026, 2, 4))).toBe("Digest · 2026-03-04");
  });
});

describe("sanitizeRoutines", () => {
  it("fills what an older save lacks", () => {
    const [saved] = sanitizeRoutines([{ id: "a", name: "Old", prompt: "p", schedule: "hourly", workspaceId: "w" }]);
    expect(saved).toMatchObject({
      cron: "0 * * * *",
      permissionMode: "ask",
      enabled: true,
      lastRunAt: null,
      lastChatId: null,
    });
  });

  it("never invents a mode above what was saved and resets an unknown one", () => {
    const [saved] = sanitizeRoutines([{ id: "a", schedule: "hourly", permissionMode: "god" }]);
    expect(saved.permissionMode).toBe("ask");
    // Smart at the start of the app: smartMove.ts knows whether it may.
    const [old] = sanitizeRoutines([{ id: "a", schedule: "hourly", permissionMode: "acceptEdits" }]);
    expect(old.permissionMode).toBe("acceptEdits");
    const [plan] = sanitizeRoutines([{ id: "a", schedule: "hourly", permissionMode: "plan" }]);
    expect(plan.permissionMode).toBe("plan");
  });

  it("switches off a routine whose schedule does not parse and fails a run cut off by quitting", () => {
    const [bad, cut] = sanitizeRoutines([
      { id: "a", schedule: "whenever", enabled: true },
      { id: "b", schedule: "hourly", lastStatus: "running" },
    ]);
    expect(bad.enabled).toBe(false);
    expect(bad.cron).toBe("");
    expect(cut.lastStatus).toBe("failed");
  });

  it("drops junk and duplicates", () => {
    expect(sanitizeRoutines(null)).toEqual([]);
    expect(sanitizeRoutines([null, 3, { name: "no id" }, { id: "a" }, { id: "a" }])).toHaveLength(1);
  });
});

describe("missed runs", () => {
  // A daily 9:00 routine last run on the 1st, looked at three days later at noon.
  const at = (day: number, hour = 9, minute = 0) => new Date(2026, 5, day, hour, minute).getTime();
  const daily = (patch: Partial<Routine> = {}) =>
    sanitizeRoutines([{ id: "r", prompt: "p", workspaceId: "w", schedule: "0 9 * * *", lastRunAt: at(1), ...patch }])[0];

  it("runs once for all of them by default", () => {
    expect(daily().catchUp).toBeUndefined();
    expect(dueSlot(daily(), at(4, 12))).toBe(at(2));
    expect(dueSlot(daily({ lastRunAt: at(4, 12) }), at(4, 12, 1))).toBeNull();
  });

  it("skips them and still runs on time", () => {
    const routine = daily({ catchUp: "skip" });
    expect(dueSlot(routine, at(4, 12))).toBeNull();
    expect(dueSlot(routine, at(5, 9, 1))).toBe(at(5));
  });

  it("runs each in turn", () => {
    expect(dueSlot(daily({ catchUp: "all" }), at(4, 12))).toBe(at(2));
    expect(dueSlot(daily({ catchUp: "all", caughtUpTo: at(2), lastRunAt: at(4, 12) }), at(4, 12, 1))).toBe(at(3));
    expect(dueSlot(daily({ catchUp: "all", caughtUpTo: at(4) }), at(4, 12))).toBeNull();
    const behind = daily({ catchUp: "all", caughtUpTo: at(2) });
    const [reworded] = markChangedRoutines([behind], [{ ...behind, prompt: "Summarise it" }], at(4, 12));
    expect(dueSlot(reworded, at(4, 12, 1))).toBe(at(3));
  });

  it("goes back ten runs at most", () => {
    expect(dueSlot(daily({ catchUp: "all" }), at(30, 12))).toBe(at(21));
  });
});

describe("run history", () => {
  const reply = (content: string, costMicros?: number) =>
    ({ id: content, role: "assistant", content, metrics: costMicros === undefined ? null : { cost: { costMicros, kind: "billed" } } }) as unknown as Message;

  it("keeps the newest runs", () => {
    let history = addRun(undefined, { chatId: "0", startedAt: 0, status: "done" });
    for (let i = 1; i <= MAX_RUNS; i++) history = addRun(history, { chatId: String(i), startedAt: i, status: "done" });
    expect(history).toHaveLength(MAX_RUNS);
    expect(history[0].chatId).toBe(String(MAX_RUNS));
  });

  it("takes the last reply and adds up the cost", () => {
    const result = runResult([reply("first", 100), reply("last", 50)]);
    expect(result.excerpt).toBe("last");
    expect(result.cost?.costMicros).toBe(150);
    expect(runResult([reply("local")]).cost).toBeUndefined();
  });

  it("drops the excerpt of a deleted chat and keeps the run", () => {
    const history = [
      { chatId: "gone", startedAt: 2, status: "done" as const, excerpt: "secret" },
      { chatId: "kept", startedAt: 1, status: "done" as const, excerpt: "fine" },
    ];
    const [routine] = dropExcerpts([{ id: "r", history } as Routine], ["gone"])!;
    expect(routine.history).toEqual([{ chatId: "gone", startedAt: 2, status: "done" }, history[1]]);
    expect(dropExcerpts([routine], ["gone"])).toBeNull();
  });

  it("reads a run the app closed on as failed", () => {
    const [routine] = sanitizeRoutines([{ id: "r", history: [{ chatId: "c", startedAt: 1, status: "running" }, { status: "done" }] }]);
    expect(routine.history).toEqual([{ chatId: "c", startedAt: 1, status: "failed" }]);
  });
});
