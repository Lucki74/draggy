// @vitest-environment jsdom
import { afterAll, afterEach, beforeAll, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen, within } from "@testing-library/react";
import { useState } from "react";
import {
  HOUR_STEPS,
  MINUTE_STEPS,
  choiceOf,
  describeFrequency,
  frequencyCron,
  frequencyOf,
  readFrequency,
  timeText,
  uses12Hours,
  type Choice,
  type Frequency,
} from "../routines/frequency";
import { nextRun, parseSchedule } from "../routines/schedule";
import type { Routine } from "../routines/store";
import RoutinesPage from "../settings/RoutinesPage";
import { translations } from "../translations";
import { escapeIsFree } from "../ui/overlays";
import type { AppSettings, Workspace } from "../types";

afterEach(cleanup);

const tOf = (lang: string) => (key: string) => translations[lang][key] ?? key;

const EVERY_MODE: Frequency[] = [
  { mode: "minutes", every: 1 },
  { mode: "minutes", every: 15 },
  { mode: "hours", every: 1 },
  { mode: "hours", every: 6 },
  { mode: "days", hour: 7, minute: 5 },
  { mode: "weeks", days: [1, 3, 5], hour: 18, minute: 30 },
  { mode: "weeks", days: [0, 6], hour: 10, minute: 0 },
  { mode: "months", day: 15, hour: 0, minute: 45 },
];

describe("Set frequency schedules", () => {
  it("round-trips every mode through the stored schedule", () => {
    for (const frequency of EVERY_MODE) {
      const stored = frequencyCron(frequency);
      const parsed = parseSchedule(stored);
      expect(parsed.ok && parsed.cron, stored).toBe(stored);
      expect(readFrequency(stored), stored).toEqual(frequency);
      for (const twelve of [false, true]) {
        expect(frequencyOf(choiceOf(readFrequency(stored), twelve), twelve), stored).toEqual(frequency);
      }
    }
  });

  it("reads the schedules the words already made", () => {
    const read = (text: string) => {
      const parsed = parseSchedule(text);
      return parsed.ok ? readFrequency(parsed.cron) : "unparsed";
    };
    expect(read("every weekday at 8:30")).toEqual({ mode: "weeks", days: [1, 2, 3, 4, 5], hour: 8, minute: 30 });
    expect(read("every friday at 5pm")).toEqual({ mode: "weeks", days: [5], hour: 17, minute: 0 });
    expect(read("every day at 9")).toEqual({ mode: "days", hour: 9, minute: 0 });
    expect(read("hourly")).toEqual({ mode: "hours", every: 1 });
    expect(read("every 2 hours")).toEqual({ mode: "hours", every: 2 });
    expect(read("every 15 minutes")).toEqual({ mode: "minutes", every: 15 });
    expect(read("0 9 * * 0-6")).toEqual({ mode: "days", hour: 9, minute: 0 });
  });

  it("leaves to the old wording what the dialog cannot show", () => {
    for (const text of ["*/5 9-17 * * 1-5", "0 0 1,15 * *", "every 7 minutes", "every 5 hours", "0 9 */2 * *", "0 9 1 6 *", "30 */2 * * *", "0 9 1 * 1"]) {
      const parsed = parseSchedule(text);
      expect(parsed.ok && readFrequency(parsed.cron), text).toBeNull();
    }
  });

  it("keeps intervals that divide the hour or the day", () => {
    for (const every of MINUTE_STEPS) expect(60 % every).toBe(0);
    for (const every of HOUR_STEPS) expect(24 % every).toBe(0);
  });

  it("holds the typed fields to their bounds", () => {
    const base = choiceOf(null, false);
    const read = (patch: Partial<Choice>, twelve = false) => frequencyOf({ ...base, ...patch }, twelve);
    expect(read({ minute: "60" })).toBeNull();
    expect(read({ minute: "-1" })).toBeNull();
    expect(read({ minute: "" })).toBeNull();
    expect(read({ hour: "24" })).toBeNull();
    expect(read({ hour: "23", minute: "59" })).toEqual({ mode: "days", hour: 23, minute: 59 });
    expect(read({ hour: "0" }, true)).toBeNull();
    expect(read({ hour: "13" }, true)).toBeNull();
    expect(read({ hour: "12", pm: false }, true)).toEqual({ mode: "days", hour: 0, minute: 0 });
    expect(read({ hour: "12", pm: true }, true)).toEqual({ mode: "days", hour: 12, minute: 0 });
    expect(read({ hour: "7", pm: true }, true)).toEqual({ mode: "days", hour: 19, minute: 0 });
    expect(read({ mode: "months", day: "0" })).toBeNull();
    expect(read({ mode: "months", day: "32" })).toBeNull();
    expect(read({ mode: "months", day: "31" })).toEqual({ mode: "months", day: 31, hour: 9, minute: 0 });
    expect(read({ mode: "weeks", days: [] })).toBeNull();
  });

  it("keeps every schedule from the parser tests on the same next run", () => {
    const from = new Date(2026, 0, 2, 9, 0).getTime();
    const cases: [string, Date][] = [
      ["every day at 9", new Date(2026, 0, 3, 9, 0)],
      ["Every weekday at 8:30", new Date(2026, 0, 5, 8, 30)],
      ["every monday", new Date(2026, 0, 5, 9, 0)],
      ["every friday at 5pm", new Date(2026, 0, 2, 17, 0)],
      ["every 2 hours", new Date(2026, 0, 2, 10, 0)],
      ["every 15 minutes", new Date(2026, 0, 2, 9, 15)],
      ["hourly", new Date(2026, 0, 2, 10, 0)],
      ["daily at noon", new Date(2026, 0, 2, 12, 0)],
      ["every day at 12am", new Date(2026, 0, 3, 0, 0)],
      ["*/5 9-17 * * 1-5", new Date(2026, 0, 2, 9, 5)],
      ["0 0 1,15 * *", new Date(2026, 0, 15, 0, 0)],
    ];
    for (const [text, expected] of cases) {
      const parsed = parseSchedule(text);
      expect(parsed.ok, text).toBe(true);
      if (!parsed.ok) continue;
      expect(new Date(nextRun(parsed.cron, from) ?? 0), text).toEqual(expected);
      const frequency = readFrequency(parsed.cron);
      // A schedule the dialog rewrites must land on the same minutes.
      if (frequency) expect(new Date(nextRun(frequencyCron(frequency), from) ?? 0), text).toEqual(expected);
    }
  });

  it("says each mode in each language", () => {
    const sentences: Record<string, string[]> = {
      en: ["Every minute", "Every 15 minutes", "Every hour, on the hour", "Every 6 hours, on the hour", "Every day at {7:05}", "Every Monday, Wednesday, and Friday at {18:30}", "Every Sunday and Saturday at {10:00}", "Every month on day 15 at {0:45}", "Every weekday at {8:30}"],
      fr: ["Toutes les minutes", "Toutes les 15 minutes", "Toutes les heures, à l'heure pile", "Toutes les 6 heures, à l'heure pile", "Tous les jours à {7:05}", "Chaque lundi, mercredi et vendredi à {18:30}", "Chaque samedi et dimanche à {10:00}", "Tous les mois, le 15, à {0:45}", "Du lundi au vendredi à {8:30}"],
      es: ["Cada minuto", "Cada 15 minutos", "Cada hora, en punto", "Cada 6 horas, en punto", "Todos los días a las {7:05}", "Cada lunes, miércoles y viernes a las {18:30}", "Cada sábado y domingo a las {10:00}", "Cada mes el día 15 a las {0:45}", "De lunes a viernes a las {8:30}"],
      ru: ["Каждую минуту", "Раз в 15 мин", "Каждый час, в начале часа", "Раз в 6 ч, в начале часа", "Каждый день в {7:05}", "По дням недели: понедельник, среда и пятница, в {18:30}", "По дням недели: суббота и воскресенье, в {10:00}", "Каждый месяц 15-го числа в {0:45}", "По будням в {8:30}"],
    };
    const weekdays: Frequency = { mode: "weeks", days: [1, 2, 3, 4, 5], hour: 8, minute: 30 };
    for (const [lang, expected] of Object.entries(sentences)) {
      const filled = expected.map((line) =>
        line.replace(/\{(\d+):(\d+)\}/, (_, h: string, m: string) => timeText(Number(h), Number(m), lang)),
      );
      const said = [...EVERY_MODE, weekdays].map((frequency) => describeFrequency(frequency, tOf(lang), lang));
      expect(said, lang).toEqual(filled);
    }
  });
});

describe("daylight saving", () => {
  const zone = process.env.TZ;
  beforeAll(() => {
    process.env.TZ = "America/New_York";
  });
  afterAll(() => {
    if (zone === undefined) delete process.env.TZ;
    else process.env.TZ = zone;
  });

  it("misses a run in the skipped hour and runs a repeated hour once, as the clock note says", () => {
    const spring = nextRun("30 2 * * *", new Date(2026, 2, 7, 3, 0).getTime());
    expect(new Date(spring ?? 0)).toEqual(new Date(2026, 2, 9, 2, 30));
    const first = nextRun("30 1 * * *", new Date(2026, 9, 31, 2, 0).getTime()) ?? 0;
    const second = nextRun("30 1 * * *", first) ?? 0;
    expect(second - first).toBe(25 * 60 * 60 * 1000);
  });
});

const workspace = { id: "w1", name: "Repo", kind: "project", rootPath: "/repo", permissionMode: "ask", settings: {}, grants: [] } as unknown as Workspace;

const routine = (schedule: string): Routine => {
  const parsed = parseSchedule(schedule);
  return {
    id: "r1",
    name: "Digest",
    prompt: "Summarise the repo",
    schedule,
    cron: parsed.ok ? parsed.cron : "",
    workspaceId: "w1",
    permissionMode: "acceptEdits",
    enabled: true,
    createdAt: new Date(2026, 0, 1).getTime(),
    lastRunAt: null,
    lastStatus: null,
    lastChatId: null,
  };
};

function Page({ schedule, onUpdate }: { schedule: string; onUpdate: (patch: Partial<AppSettings>) => void }) {
  const [routines, setRoutines] = useState([routine(schedule)]);
  return (
    <RoutinesPage
      settings={{ routines } as AppSettings}
      onUpdate={(patch) => {
        onUpdate(patch);
        if (patch.routines) setRoutines(patch.routines);
      }}
      workspaces={[workspace]}
      model=""
      onRunNow={() => {}}
      onOpenChat={() => {}}
      t={tOf("en")}
    />
  );
}

/** Opens the routine's form from the menu at the end of its row. */
const editFirst = () => {
  fireEvent.click(screen.getByRole("button", { name: "More: Digest" }));
  fireEvent.click(screen.getByRole("menuitem", { name: "Edit" }));
};

const openPicker = (schedule: string) => {
  const onUpdate = vi.fn();
  render(<Page schedule={schedule} onUpdate={onUpdate} />);
  editFirst();
  fireEvent.click(screen.getByRole("button", { name: "Set frequency" }));
  return { onUpdate, dialog: screen.getByRole("dialog", { name: "Set frequency" }) };
};

const saveRoutine = () => fireEvent.click(screen.getAllByRole("button", { name: "Save" }).at(-1) as HTMLElement);

describe("the routine form", () => {
  it("gives the prompt a labelled box of five lines", () => {
    render(<Page schedule="every day at 9" onUpdate={() => {}} />);
    editFirst();
    expect((screen.getByRole("textbox", { name: "Prompt" }) as HTMLTextAreaElement).rows).toBe(5);
  });
});

describe("Set frequency dialog", () => {
  it("has no free text schedule field", () => {
    render(<Page schedule="every day at 9" onUpdate={() => {}} />);
    editFirst();
    expect(screen.queryByRole("textbox", { name: "Schedule" })).toBeNull();
  });

  it("opens an existing routine in its own mode", () => {
    const { dialog } = openPicker("every weekday at 8:30");
    expect(screen.getByRole("radio", { name: "Weeks" }).getAttribute("aria-checked")).toBe("true");
    const pressed = Array.from(dialog.querySelectorAll("[aria-pressed='true']")).map((chip) => chip.getAttribute("title"));
    expect(pressed).toEqual(["Monday", "Tuesday", "Wednesday", "Thursday", "Friday"]);
    expect((screen.getByRole("spinbutton", { name: "Minute" }) as HTMLInputElement).value).toBe("30");
    expect((screen.getByRole("spinbutton", { name: "Hour" }) as HTMLInputElement).value).toBe("8");
    expect(dialog.textContent).toContain(`Every weekday at ${timeText(8, 30, "en")}`);
    expect(dialog.textContent).toContain("Next run: ");
  });

  it("counts the next run from now, not from when the routine was made", () => {
    const { dialog } = openPicker("every day at 9");
    const slot = new Date(nextRun("0 9 * * *", Date.now()) ?? 0);
    const day = new Intl.DateTimeFormat("en", { day: "numeric" }).format(slot);
    expect(dialog.textContent).toMatch(new RegExp(`Next run: .*\\b${day}\\b`));
  });

  it("saves the picked frequency as a schedule the scheduler reads", () => {
    const { onUpdate } = openPicker("every day at 9");
    fireEvent.click(screen.getByRole("radio", { name: "Months" }));
    fireEvent.change(screen.getByRole("spinbutton", { name: "Day of the month" }), { target: { value: "31" } });
    expect(screen.getByRole("dialog").textContent).toContain("Months with no day 31 are skipped.");
    if (uses12Hours()) {
      fireEvent.change(screen.getByRole("spinbutton", { name: "Hour" }), { target: { value: "7" } });
      fireEvent.click(screen.getByRole("radio", { name: "PM" }));
    } else {
      fireEvent.change(screen.getByRole("spinbutton", { name: "Hour" }), { target: { value: "19" } });
    }
    fireEvent.change(screen.getByRole("spinbutton", { name: "Minute" }), { target: { value: "15" } });
    fireEvent.keyDown(screen.getByRole("spinbutton", { name: "Minute" }), { key: "Enter" });
    expect(screen.queryByRole("dialog")).toBeNull();
    saveRoutine();
    const saved = onUpdate.mock.calls.at(-1)?.[0].routines[0] as Routine;
    expect(saved.schedule).toBe("15 19 31 * *");
    expect(saved.cron).toBe("15 19 31 * *");
  });

  it("shows a schedule it cannot represent and leaves it untouched until a save replaces it", () => {
    const { onUpdate, dialog } = openPicker("*/5 9-17 * * 1-5");
    expect(dialog.textContent).toContain("Current schedule");
    expect(dialog.textContent).toContain("Runs on the cron schedule */5 9-17 * * 1-5");
    fireEvent.click(within(dialog).getByRole("button", { name: "Cancel" }));
    expect(screen.queryByRole("dialog")).toBeNull();
    saveRoutine();
    expect((onUpdate.mock.calls.at(-1)?.[0].routines[0] as Routine).schedule).toBe("*/5 9-17 * * 1-5");

    editFirst();
    fireEvent.click(screen.getByRole("button", { name: "Set frequency" }));
    fireEvent.click(screen.getByRole("radio", { name: "Hours" }));
    fireEvent.click(within(screen.getByRole("dialog")).getByRole("button", { name: "Save" }));
    saveRoutine();
    expect((onUpdate.mock.calls.at(-1)?.[0].routines[0] as Routine).schedule).toBe("0 * * * *");
  });

  it("shows a schedule that does not parse as its raw text", () => {
    const { dialog } = openPicker("sometimes");
    expect(dialog.textContent).toContain("sometimes");
    expect(screen.getAllByText(/Draggy cannot read this schedule/).length).toBeGreaterThan(0);
  });

  it("takes Escape for itself, so neither the settings page nor a running agent sees it", () => {
    const settingsEscape = vi.fn();
    window.addEventListener("keydown", settingsEscape);
    openPicker("every day at 9");
    const probe = new KeyboardEvent("keydown", { key: "Escape" });
    expect(escapeIsFree(probe)).toBe(false);
    fireEvent.keyDown(screen.getByRole("radio", { name: "Days" }), { key: "Escape" });
    expect(screen.queryByRole("dialog")).toBeNull();
    expect(settingsEscape).not.toHaveBeenCalled();
    expect(escapeIsFree(probe)).toBe(true);
    window.removeEventListener("keydown", settingsEscape);
  });
});
