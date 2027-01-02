import { uiLocale } from "../../i18n";
import type { ChatStatus } from "../protocol";

const REFUSALS: Record<string, string> = {
  not_read: "remoteChatNotRead",
  stopped: "remoteChatStopped",
  busy: "remoteErrorBusy",
  starting: "remoteErrorStarting",
  settings_unread: "settingsUnreadRefusal",
  no_model: "remoteErrorNoModel",
  not_found: "remoteErrorNotFound",
  too_many: "remoteErrorTooMany",
  offline: "remoteErrorOffline",
  timeout: "remoteErrorTimeout",
};

/** A refusal in the person's words. Git and file errors arrive as sentences and pass through. */
export function refusalText(error: unknown, t: (key: string) => string): string {
  const code = error instanceof Error ? error.message : "";
  if (REFUSALS[code]) return t(REFUSALS[code]);
  return /\s/.test(code) ? code : t("remoteErrorFailed");
}

export const STATUS_WORD: Record<ChatStatus, string> = {
  waiting: "remoteNeedsAnswer",
  running: "stateRunning",
  failed: "stepFailed",
  done: "taskFinished",
};

const MINUTE = 60_000;
const UNITS = [
  { unit: "day", length: 1440 * MINUTE },
  { unit: "hour", length: 60 * MINUTE },
  { unit: "minute", length: MINUTE },
] as const;

/** How long ago, short enough for the end of a row: 5m, 3h, 2d. */
export function shortAge(then: number, now: number): string {
  const elapsed = Math.max(0, now - then);
  const step = UNITS.find(({ length }) => elapsed >= length);
  if (!step) return new Intl.RelativeTimeFormat(uiLocale(), { numeric: "auto", style: "narrow" }).format(0, "second");
  const format = new Intl.NumberFormat(uiLocale(), { style: "unit", unit: step.unit, unitDisplay: "narrow" });
  return format.format(Math.floor(elapsed / step.length));
}
