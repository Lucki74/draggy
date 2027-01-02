import { useState } from "react";
import { useNow } from "../clock";
import { StepLine, timeClass } from "./StepLine";
import { firstWords, newestWords } from "./thoughtLine";
import { formatSpan } from "./workSummary";
import { useRow } from "./transcriptView";
import type { SearchStep } from "../types";

export interface ThinkingRowProps {
  step: SearchStep;
  isGenerating: boolean;
  t: (key: string) => string;
}

/** A thought as one line: its newest words while it streams, its first words and how long it took after.
 * The words are the model's raw notes, so they show as typed and nothing in them is formatted, drawn or loaded. */
export function ThinkingRow({ step, isGenerating, t }: ThinkingRowProps) {
  const row = useRow("thought");
  const thinking = !step.isComplete && isGenerating;
  const [mountedAt] = useState(() => step.startedAt ?? Date.now());
  const elapsed = Math.floor((useNow(thinking, mountedAt) - mountedAt) / 1000);
  const seconds = Math.round(thinking ? elapsed : (step.thoughtTime ?? 0));
  const time = seconds >= 1 ? formatSpan(seconds * 1000) : "";
  const label = thinking ? t("thinking") : time ? `${t("thoughtFor")} ${time}` : t("thoughtForAMoment");
  // The label already says how long an open thought took.
  const clock = (from: boolean) => (from && time ? <span aria-hidden="true" className={timeClass}>{time}</span> : undefined);

  if (!step.content) {
    if (!step.hiddenTokens) return null;
    return <StepLine row={row} verb={t("thoughtNotShared")} active={false} time={clock(true)} t={t} />;
  }

  const open = row.depth !== "line";
  const words = open ? undefined : thinking ? (
    // Never read out: a screen reader hears that it is thinking, not every word.
    <span aria-hidden="true" dir="auto">{newestWords(step.content)}</span>
  ) : null;

  return (
    <>
      {thinking && <span role="status" className="sr-only">{label}</span>}
      <StepLine
        row={row}
        verb={open || thinking ? label : <><span className="sr-only">{label}: </span><span dir="auto">{firstWords(step.content)}</span></>}
        target={words}
        active={thinking}
        time={clock(thinking || !open)}
        details={<div dir="auto" className="thought whitespace-pre-wrap wrap-anywhere">{step.content.trim()}</div>}
        t={t}
      />
    </>
  );
}
export default ThinkingRow;
