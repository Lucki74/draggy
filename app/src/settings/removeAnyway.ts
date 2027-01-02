import { backendError } from "../backendErrors";
import { fill } from "../onboarding/text";
import type { Question } from "./useConfirm";

/** The way out when an entry's saved key could not be removed: says why, and offers to let the entry go without it. */
export function removeAnyway(t: (key: string) => string, name: string, error: string | undefined, onConfirm: () => void): Question {
  return {
    title: fill(t("removeAnywayTitle"), { name }),
    body: [backendError(error), t("removeAnywayBody")].filter(Boolean).join(" "),
    confirmLabel: t("removeAnyway"),
    onConfirm,
  };
}
