import { useEffect, useState } from "react";
import type { SearchStep } from "../types";

/** One place decides which "working" mark shows, so two never run at once. */

/** An empty thinking step is only a placeholder and shows nothing of its own. */
function showsItself(step: SearchStep): boolean {
  return !step.isComplete && !(step.type === "thinking" && !step.content);
}

/** The mark under a busy reply when no running step shows its own. */
export function showsTailMark(steps: SearchStep[], isGenerating: boolean, isLast: boolean): boolean {
  return isGenerating && isLast && !steps.some(showsItself);
}

/** How long the text above the mark has to stand still first. Between the last word and the end of the turn there
 * are a few frames, and a mark in them would only flash. */
const QUIET_MS = 500;

/** The text that stands right above the mark: the last step's, or the reply's own. Empty when a tool or a thought does. */
export function textAboveMark(steps: SearchStep[], reply: string): string {
  const last = steps.findLast((step) => step.content || (step.type !== "thinking" && step.type !== "text"));
  return last?.type === "text" ? last.content : reply;
}

/** Whether `text` has not changed for a moment. It has not when it was there from the start, or when there is none. */
export function useQuiet(text: string): boolean {
  const [quiet, setQuiet] = useState(text);
  useEffect(() => {
    if (quiet === text) return;
    const timer = setTimeout(() => setQuiet(text), QUIET_MS);
    return () => clearTimeout(timer);
  }, [text, quiet]);
  return !text || quiet === text;
}
