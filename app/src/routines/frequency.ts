/** The schedules the Set frequency dialog offers, written as and read back from the cron lines
 * `parseSchedule` already accepts. */
import { isValidCron, parseField } from "./schedule";

export type Frequency =
  | { mode: "minutes"; every: number }
  | { mode: "hours"; every: number }
  | { mode: "days"; hour: number; minute: number }
  | { mode: "weeks"; days: number[]; hour: number; minute: number }
  | { mode: "months"; day: number; hour: number; minute: number };

export type FrequencyMode = Frequency["mode"];

// Cron steps restart each hour or day, so only steps that divide it evenly keep the gaps equal.
export const MINUTE_STEPS = [1, 2, 3, 4, 5, 6, 10, 12, 15, 20, 30];
export const HOUR_STEPS = [1, 2, 3, 4, 6, 8, 12];
const WEEKDAYS = [1, 2, 3, 4, 5];

export function frequencyCron(frequency: Frequency): string {
  switch (frequency.mode) {
    case "minutes":
      return `*/${frequency.every} * * * *`;
    case "hours":
      return frequency.every === 1 ? "0 * * * *" : `0 */${frequency.every} * * *`;
    case "days":
      return `${frequency.minute} ${frequency.hour} * * *`;
    case "weeks":
      return `${frequency.minute} ${frequency.hour} * * ${[...frequency.days].sort((a, b) => a - b).join(",")}`;
    case "months":
      return `${frequency.minute} ${frequency.hour} ${frequency.day} * *`;
  }
}

const plain = (field: string) => (/^\d+$/.test(field) ? Number(field) : null);
const step = (field: string) => (field === "*" ? 1 : /^\*\/\d+$/.test(field) ? Number(field.slice(2)) : null);

/** The dialog's reading of a cron line, or null when the dialog cannot show it. */
export function readFrequency(cron: string): Frequency | null {
  if (!isValidCron(cron)) return null;
  const [minute, hour, dom, month, dow] = cron.trim().split(/\s+/);
  if (month !== "*") return null;
  if (hour === "*" && dom === "*" && dow === "*") {
    const every = step(minute);
    if (every !== null && MINUTE_STEPS.includes(every)) return { mode: "minutes", every };
  }
  if (minute === "0" && dom === "*" && dow === "*") {
    const every = step(hour);
    if (every !== null && HOUR_STEPS.includes(every)) return { mode: "hours", every };
  }
  const at = { minute: plain(minute), hour: plain(hour) };
  if (at.minute === null || at.hour === null) return null;
  const time = { hour: at.hour, minute: at.minute };
  if (dom === "*" && dow === "*") return { mode: "days", ...time };
  if (dom === "*") {
    const days = [...(parseField(dow, 0, 7) ?? [])].map((day) => day % 7);
    const unique = [...new Set(days)].sort((a, b) => a - b);
    return unique.length === 7 ? { mode: "days", ...time } : { mode: "weeks", days: unique, ...time };
  }
  const day = plain(dom);
  if (dow === "*" && day !== null) return { mode: "months", day, ...time };
  return null;
}

type Translate = (key: string) => string;

const fill = (template: string, vars: Record<string, string | number>) =>
  template.replace(/\{(\w+)\}/g, (match, name: string) => (name in vars ? String(vars[name]) : match));

/** Whether this computer writes times with AM and PM. The words follow the app's language. */
export function uses12Hours(): boolean {
  const cycle = new Intl.DateTimeFormat(undefined, { hour: "numeric" }).resolvedOptions().hourCycle;
  return cycle === "h11" || cycle === "h12";
}

// `locale` is always one of the app's four languages, which every engine knows.
const format = (locale: string, options: Intl.DateTimeFormatOptions, date: Date) =>
  new Intl.DateTimeFormat(locale, { hour12: uses12Hours(), ...options }).format(date);

export const timeText = (hour: number, minute: number, locale: string) =>
  format(locale, { hour: "numeric", minute: "2-digit" }, new Date(2024, 0, 1, hour, minute));

/** The language's words for before and after noon. */
export function dayPeriods(locale: string): [string, string] {
  const period = (hour: number) => {
    const parts = new Intl.DateTimeFormat(locale, { hour: "numeric", hour12: true }).formatToParts(new Date(2024, 0, 1, hour));
    return parts.find((part) => part.type === "dayPeriod")?.value ?? (hour < 12 ? "AM" : "PM");
  };
  return [period(9), period(21)];
}

export const whenText = (time: number, locale: string) =>
  format(locale, { weekday: "short", month: "short", day: "numeric", hour: "numeric", minute: "2-digit" }, new Date(time));

/** A weekday's name; 2024-01-07 was a Sunday. */
export const weekdayName = (day: number, locale: string, width: "long" | "short") =>
  format(locale, { weekday: width, timeZone: "UTC" }, new Date(Date.UTC(2024, 0, 7 + day)));

/** Weekdays in the order the language's calendar starts its week. */
export function weekOrder(locale: string): number[] {
  const info = new Intl.Locale(locale) as Intl.Locale & {
    getWeekInfo?: () => { firstDay: number };
    weekInfo?: { firstDay: number };
  };
  // Older WebKit has only the `weekInfo` getter; without either, Monday comes first.
  const first = (info.getWeekInfo?.() ?? info.weekInfo)?.firstDay ?? 1;
  return Array.from({ length: 7 }, (_, index) => (first + index) % 7);
}

/** One sentence for the schedule, from a whole template per mode so each language keeps its own word order. */
export function describeFrequency(frequency: Frequency, t: Translate, locale: string): string {
  switch (frequency.mode) {
    case "minutes":
      return frequency.every === 1 ? t("routineEveryMinute") : fill(t("routineEveryMinutes"), { n: frequency.every });
    case "hours":
      return frequency.every === 1 ? t("routineEveryHour") : fill(t("routineEveryHours"), { n: frequency.every });
  }
  const time = timeText(frequency.hour, frequency.minute, locale);
  if (frequency.mode === "days") return fill(t("routineEveryDay"), { time });
  if (frequency.mode === "months") return fill(t("routineEveryMonth"), { day: frequency.day, time });
  if (frequency.days.join() === WEEKDAYS.join()) return fill(t("routineEveryWeekday"), { time });
  const names = weekOrder(locale)
    .filter((day) => frequency.days.includes(day))
    .map((day) => weekdayName(day, locale, "long"));
  const days = new Intl.ListFormat(locale, { type: "conjunction" }).format(names);
  return fill(t("routineEveryWeekOn"), { days, time });
}

/** The dialog's controls. Typed fields stay text until they read as a number in range; `hour` is
 * what the field shows, 1 to 12 with `pm` on a clock with AM and PM, else 0 to 23. */
export interface Choice {
  mode: FrequencyMode;
  minutes: number;
  hours: number;
  hour: string;
  pm: boolean;
  minute: string;
  days: number[];
  day: string;
}

export function choiceOf(frequency: Frequency | null, twelve: boolean): Choice {
  const at = (hour: number, minute: number) => ({
    hour: String(twelve ? hour % 12 || 12 : hour),
    pm: hour >= 12,
    minute: String(minute).padStart(2, "0"),
  });
  const start: Choice = { mode: "days", minutes: 15, hours: 1, ...at(9, 0), days: [1, 2, 3, 4, 5], day: "1" };
  if (!frequency) return start;
  if (frequency.mode === "minutes") return { ...start, mode: "minutes", minutes: frequency.every };
  if (frequency.mode === "hours") return { ...start, mode: "hours", hours: frequency.every };
  const time = { mode: frequency.mode, ...at(frequency.hour, frequency.minute) };
  if (frequency.mode === "weeks") return { ...start, ...time, days: frequency.days };
  if (frequency.mode === "months") return { ...start, ...time, day: String(frequency.day) };
  return { ...start, ...time };
}

export const whole = (text: string, min: number, max: number) => {
  const value = /^\d{1,2}$/.test(text.trim()) ? Number(text) : NaN;
  return value >= min && value <= max ? value : null;
};

/** The hour on a 24-hour clock, or null while the field is out of range. */
export function hourOf(choice: Choice, twelve: boolean): number | null {
  if (!twelve) return whole(choice.hour, 0, 23);
  const hour = whole(choice.hour, 1, 12);
  return hour === null ? null : (hour % 12) + (choice.pm ? 12 : 0);
}

/** What the controls describe, or null while a field is out of range or no weekday is picked. */
export function frequencyOf(choice: Choice, twelve: boolean): Frequency | null {
  if (choice.mode === "minutes") return { mode: "minutes", every: choice.minutes };
  if (choice.mode === "hours") return { mode: "hours", every: choice.hours };
  const hour = hourOf(choice, twelve);
  const minute = whole(choice.minute, 0, 59);
  if (hour === null || minute === null) return null;
  const time = { hour, minute };
  if (choice.mode === "days") return { mode: "days", ...time };
  if (choice.mode === "weeks") {
    return choice.days.length ? { mode: "weeks", days: [...choice.days].sort((a, b) => a - b), ...time } : null;
  }
  const day = whole(choice.day, 1, 31);
  return day === null ? null : { mode: "months", day, ...time };
}
