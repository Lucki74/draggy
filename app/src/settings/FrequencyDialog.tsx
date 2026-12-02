import { useState } from "react";
import { NUMBER_FIELD, Segmented } from "./Controls";
import { Button } from "../ui/Button";
import { Chip } from "../ui/Chip";
import { Dialog } from "../ui/Dialog";
import { SegmentedControl } from "../ui/SegmentedControl";
import {
  HOUR_STEPS,
  MINUTE_STEPS,
  describeFrequency,
  frequencyCron,
  readFrequency,
  dayPeriods,
  hourOf,
  uses12Hours,
  weekOrder,
  weekdayName,
  whenText,
  choiceOf,
  frequencyOf,
  whole,
  type Choice,
  type FrequencyMode,
} from "../routines/frequency";
import { nextRun } from "../routines/schedule";

type Translate = (key: string) => string;

function Line({ label, children }: { label: string; children: React.ReactNode }) {
  return (
    <div className="flex flex-wrap items-center gap-x-4 gap-y-2">
      <span className="w-28 flex-shrink-0 text-[0.8125rem] leading-5 text-text-secondary">{label}</span>
      <div className="flex min-w-0 flex-wrap items-center gap-2">{children}</div>
    </div>
  );
}

/** Set frequency: builds a schedule from plain choices. A `cron` the dialog cannot show is shown as
 * `current` and kept until a save replaces it. `since` is when the scheduler counts the next run from. */
export function FrequencyDialog({
  cron,
  current,
  since,
  onSave,
  onClose,
  t,
  locale,
}: {
  cron: string;
  current: string;
  since: number | null;
  onSave: (cron: string) => void;
  onClose: () => void;
  t: Translate;
  locale: string;
}) {
  const known = readFrequency(cron);
  const [twelve] = useState(uses12Hours);
  const [choice, setChoice] = useState<Choice>(() => choiceOf(known, twelve));
  const [now] = useState(() => Date.now());
  const set = (patch: Partial<Choice>) => setChoice((before) => ({ ...before, ...patch }));
  const frequency = frequencyOf(choice, twelve);

  const save = () => {
    if (frequency) onSave(frequencyCron(frequency));
  };

  let next: string | null = null;
  if (frequency) {
    const slot = nextRun(frequencyCron(frequency), since ?? now);
    if (slot !== null) next = slot <= now ? t("routineNextRunSoon") : t("routineNextRun").replace("{when}", whenText(slot, locale));
  }
  const day = whole(choice.day, 1, 31);
  const problem =
    hourOf(choice, twelve) === null
      ? t("routineHourRange").replace("{min}", twelve ? "1" : "0").replace("{max}", twelve ? "12" : "23")
      : whole(choice.minute, 0, 59) === null
      ? t("routineMinuteRange")
      : choice.mode === "weeks"
        ? t("routinePickDay")
        : t("routineDayRange");
  const zone = Intl.DateTimeFormat().resolvedOptions().timeZone;

  const modes: { id: FrequencyMode; label: string }[] = [
    { id: "minutes", label: t("routineModeMinutes") },
    { id: "hours", label: t("routineModeHours") },
    { id: "days", label: t("routineModeDays") },
    { id: "weeks", label: t("routineModeWeeks") },
    { id: "months", label: t("routineModeMonths") },
  ];

  const [am, pm] = dayPeriods(locale);
  const field = (label: string, value: string, min: number, max: number, valid: boolean, onChange: (value: string) => void) => (
    <input
      aria-label={label}
      type="number"
      min={min}
      max={max}
      value={value}
      aria-invalid={!valid}
      onChange={(event) => onChange(event.target.value)}
      className={NUMBER_FIELD}
    />
  );
  const steps = (mode: "minutes" | "hours", values: number[], value: number, onChange: (value: number) => void) => (
    <SegmentedControl
      ariaLabel={t("routineInterval")}
      size="dense"
      value={value}
      options={values.map((every) => ({ value: every, label: String(every), title: describeFrequency({ mode, every }, t, locale) }))}
      onChange={onChange}
    />
  );

  const time = (
    <Line label={t("routineAtTime")}>
      {field(t("routineHour"), choice.hour, twelve ? 1 : 0, twelve ? 12 : 23, hourOf(choice, twelve) !== null, (hour) => set({ hour }))}
      <span aria-hidden="true" className="text-text-secondary">:</span>
      {field(t("routineMinute"), choice.minute, 0, 59, whole(choice.minute, 0, 59) !== null, (minute) => set({ minute }))}
      {twelve && (
        <SegmentedControl
          ariaLabel={t("routineDayPeriod")}
          size="dense"
          value={choice.pm ? "pm" : "am"}
          options={[
            { value: "am", label: am },
            { value: "pm", label: pm },
          ]}
          onChange={(period) => set({ pm: period === "pm" })}
        />
      )}
    </Line>
  );

  return (
    <Dialog
      open
      onClose={onClose}
      title={t("routineSetFrequency")}
      closeLabel={t("closeDialog")}
      width={520}
      actions={
        <>
          <Button variant="secondary" onClick={onClose}>
            {t("routineCancel")}
          </Button>
          <Button variant="primary" onClick={save} disabled={!frequency}>
            {t("routineSave")}
          </Button>
        </>
      }
    >
      <div
        className="space-y-4"
        onKeyDown={(event) => {
          if (event.key === "Enter" && (event.target as HTMLElement).tagName === "INPUT") {
            event.preventDefault();
            save();
          }
        }}
      >
        {!known && (
          <div className="rounded-md bg-surface-raised px-3 py-2.5 text-[0.8125rem] leading-5">
            <p className="text-text-secondary">{t("routineCurrentSchedule")}</p>
            <p className="break-words text-text-primary">{current}</p>
            <p className="mt-1 text-text-tertiary">{t("routineReplaceNote")}</p>
          </div>
        )}

        <Line label={t("routineRepeat")}>
          <Segmented label={t("routineRepeat")} value={choice.mode} options={modes} onChange={(mode) => set({ mode })} />
        </Line>

        {choice.mode === "minutes" && <Line label={t("routineEvery")}>{steps("minutes", MINUTE_STEPS, choice.minutes, (minutes) => set({ minutes }))}</Line>}
        {choice.mode === "hours" && <Line label={t("routineEvery")}>{steps("hours", HOUR_STEPS, choice.hours, (hours) => set({ hours }))}</Line>}
        {choice.mode === "weeks" && (
          <Line label={t("routineOnDays")}>
            {weekOrder(locale).map((weekday) => {
              const on = choice.days.includes(weekday);
              return (
                <Chip
                  key={weekday}
                  label={weekdayName(weekday, locale, "short")}
                  title={weekdayName(weekday, locale, "long")}
                  size="dense"
                  selected={on}
                  aria-pressed={on}
                  onClick={() => set({ days: on ? choice.days.filter((one) => one !== weekday) : [...choice.days, weekday] })}
                />
              );
            })}
          </Line>
        )}
        {choice.mode === "months" && (
          <Line label={t("routineOnDayOfMonth")}>
            {field(t("routineOnDayOfMonth"), choice.day, 1, 31, day !== null, (value) => set({ day: value }))}
          </Line>
        )}
        {(choice.mode === "days" || choice.mode === "weeks" || choice.mode === "months") && time}

        <div aria-live="polite" className="rounded-md bg-surface-raised px-3 py-2.5 text-[0.8125rem] leading-5">
          <p className="font-medium text-text-primary">
            {frequency ? describeFrequency(frequency, t, locale) : problem}
          </p>
          {next && <p className="text-text-secondary">{next}</p>}
          {choice.mode === "months" && day !== null && day > 28 && (
            <p className="text-text-secondary">{t("routineShortMonths").replace("{day}", String(day))}</p>
          )}
          <p className="mt-1 text-[0.75rem] leading-4 text-text-tertiary">{t("routineClockNote").replace("{zone}", zone)}</p>
        </div>
      </div>
    </Dialog>
  );
}
