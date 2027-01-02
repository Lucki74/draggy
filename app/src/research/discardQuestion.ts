import type { Question } from "../settings/useConfirm";

/** What the chat and Settings both ask before an interrupted research run is given up. */
export const discardResearchQuestion = (onConfirm: () => void, t: (key: string) => string): Question => ({
  title: t("researchDiscardTitle"),
  body: t("researchDiscardBody"),
  confirmLabel: t("researchDiscard"),
  onConfirm,
});
