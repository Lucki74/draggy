import type { Rater } from "./smart";

/** Rates one part of a command with the local risk model over IPC. Throws when the model is missing, slow or broken,
 * so the command is asked about. */
export const rateCommand: Rater = async (segment, shell) => {
  const risk = typeof window === "undefined" ? undefined : window.draggy?.risk;
  if (!risk) throw new Error("The risk model is not available");
  const result = await risk.rate(segment, shell);
  if (!result.success || !result.band) throw new Error(result.error ?? "The risk model could not rate this command");
  return result.band;
};
