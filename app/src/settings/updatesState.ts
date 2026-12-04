import { uiLocale } from "../i18n";
import type { UpdaterState } from "../types";

type Translate = (key: string) => string;

/** What the status row shows. "available" covers the download and install that follow it. */
export type UpdatesKind = "disabled" | "offline" | "checking" | "current" | "available" | "failed";

export function updatesKind(state: UpdaterState | null, online: boolean): UpdatesKind {
  const status = state?.status ?? "checking";
  if (status === "disabled") return "disabled";
  if (["available", "downloading", "installing"].includes(status)) return "available";
  if (!online) return "offline";
  if (status === "current") return "current";
  if (status === "error") return "failed";
  return "checking";
}

/** "today at 14:32", "yesterday at 22:40" or "on 28 Nov at 09:05", in the reader's clock. */
export function whenText(ms: number, t: Translate, now = new Date()): string {
  return t("updatesAtTime").replace("{day}", dayText(ms, t, now)).replace("{time}", timeText(ms));
}

export function dayText(ms: number, t: Translate, now: Date): string {
  const when = new Date(ms);
  const yesterday = new Date(now);
  yesterday.setDate(now.getDate() - 1);
  if (when.toDateString() === now.toDateString()) return t("updatesToday");
  if (when.toDateString() === yesterday.toDateString()) return t("updatesYesterday");
  const year = when.getFullYear() === now.getFullYear() ? undefined : "numeric";
  const date = new Intl.DateTimeFormat(uiLocale(), { day: "numeric", month: "short", year }).format(when);
  return t("updatesOnDate").replace("{date}", date);
}

function timeText(ms: number): string {
  return new Date(ms).toLocaleTimeString(uiLocale(), { hour: "numeric", minute: "2-digit" });
}
