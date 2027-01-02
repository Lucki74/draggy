import { useMemo, useRef } from "react";
import { flushSync } from "react-dom";
import { Icon } from "../ui";
import { editTotals, formatSpan, isWorkStep, stepIcon, stepTotals, summarizeWork } from "./workSummary";
import Rail, { type RailEntry } from "./Rail";
import { timeClass } from "./StepLine";
import { keepPlace } from "./keepPlace";
import { firstWords } from "./thoughtLine";
import { useViewOverride, type TranscriptView } from "./transcriptView";
import type { SearchStep } from "../types";

interface ProcessFoldProps {
  /** Thoughts and tool calls with no text between them, and the row each one draws. */
  steps: SearchStep[];
  entries: RailEntry[];
  /** The turn is still in this stretch, so its newest step keeps a line of its own. */
  live: boolean;
  view: TranscriptView;
  language: string;
  t: (key: string) => string;
}

/** What a stretch shows: one line, every step under that line, or every step because the reader opened one of them. */
type Shown = "line" | "list" | "rows";

const OPEN_ROW = '.rail-item [aria-expanded="true"]';

const hasFailed = (step: SearchStep) => step.type === "error" || Boolean(step.failed);

/** The work between two pieces of text. Its finished steps take one line, which a click opens into the list. */
export function ProcessFold({ steps, entries, live, view, language, t }: ProcessFoldProps) {
  const [clicked, setShown] = useViewOverride<Shown>(view);
  const shown = clicked ?? (view === "normal" ? "line" : "list");
  const body = useRef<HTMLDivElement>(null);
  const current = live ? entries.at(-1) : undefined;
  const finished = entries.filter((entry) => entry !== current && !entry.waits);
  // One finished step is a single line already.
  const folds = shown === "line" && finished.length > 1;
  const headed = folds || (shown === "list" && entries.length > 1);

  // An opened row is being read, so the steps around it stay as they are until it is closed.
  const onRowClick = (event: React.MouseEvent) => {
    const row = (event.target as Element).closest(".rail-item");
    const items = body.current?.querySelectorAll(".rail-item");
    if (!row || !items || shown === "list" || (headed && row === items[0])) return;
    // The row takes its own click first.
    flushSync(() => {});
    const next = body.current?.querySelector(OPEN_ROW) ? "rows" : "line";
    if (next === shown) return;
    const place = () => (row.isConnected ? row : body.current!.querySelector(".rail-item")!);
    keepPlace(row, () => setShown(next), place);
    if (!row.isConnected) place().querySelector("button")?.focus({ preventScroll: true });
  };

  const summed = current ? steps.filter((step) => step.id !== current.key) : steps;
  const lastWork = summed.findLast((step) => isWorkStep(step) && !hasFailed(step)) ?? summed.findLast(isWorkStep);
  const summary: RailEntry = {
    key: "summary",
    state: "done",
    icon: stepIcon(lastWork ?? steps[0]),
    node: (
      <SummaryLine
        steps={summed}
        open={!folds}
        onToggle={() => setShown(folds ? "list" : "line")}
        language={language}
        t={t}
      />
    ),
  };
  const rows = folds ? entries.filter((entry) => !finished.includes(entry)) : entries;

  return (
    <div ref={body} dir="auto" className="mb-4" data-testid="process-fold" onClick={onRowClick}>
      <Rail entries={headed ? [summary, ...rows] : rows} t={t} />
    </div>
  );
}

interface SummaryLineProps {
  steps: SearchStep[];
  open: boolean;
  onToggle: () => void;
  language: string;
  t: (key: string) => string;
}

/** What became of the last approval. A call still running is not summed up yet, so its approval can be all there is. */
function approvalLine(steps: SearchStep[], t: (key: string) => string) {
  const answer = steps.findLast((step) => step.type === "approval")?.answer;
  if (!answer) return t("approvalNeeded");
  return t(answer === "no" ? "approvalDeclined" : "approvalAllowed");
}

/** What a stretch of steps did, or the last thought when it only thought. */
function SummaryLine({ steps, open, onToggle, language, t }: SummaryLineProps) {
  const work = useMemo(() => steps.filter(isWorkStep), [steps]);
  const totals = useMemo(() => editTotals(steps), [steps]);
  const edited = useMemo(() => steps.some((step) => stepTotals(step)), [steps]);
  const failed = work.filter(hasFailed);
  const done = summarizeWork(work.filter((step) => !hasFailed(step)), language, t).text;
  const failure = failed.length > 0 ? summarizeWork(failed, language, t).text : "";
  const thoughts = done || failure ? [] : steps.filter((step) => step.type === "thinking");
  const seconds = thoughts.reduce((sum, step) => sum + (step.thoughtTime ?? 0), 0);
  const time = seconds >= 1 ? formatSpan(seconds * 1000) : "";
  const words = firstWords(thoughts.findLast((step) => step.content)?.content ?? "");
  const thought = open || !words ? (time ? `${t("thoughtFor")} ${time}` : t("thoughtForAMoment")) : words;

  return (
    <button
      type="button"
      aria-expanded={open}
      onClick={onToggle}
      className="step-line flex min-h-6 w-full items-center gap-1.5 rounded-xs text-start text-[0.8125rem] text-text-secondary hover:text-text-primary focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-focus"
    >
      {done && <span className="min-w-0 truncate">{done}</span>}
      {done && failure && <span aria-hidden="true" className="text-text-tertiary">·</span>}
      {failure && <span className="whitespace-nowrap text-danger">{failure}</span>}
      {!done && !failure && <span dir="auto" className="min-w-0 truncate">{thoughts.length > 0 ? thought : approvalLine(steps, t)}</span>}
      {!open && edited && (totals.added > 0 || totals.removed > 0) && (
        <span className="ms-1 whitespace-nowrap font-mono text-[0.75rem] tabular-nums">
          <span className="text-ok">+{totals.added}</span> <span className="text-danger">−{totals.removed}</span>
        </span>
      )}
      <Icon name="caret-right" size={11} mirrored className={`flex-none text-text-tertiary transition-transform duration-[250ms] ${open ? "rotate-90" : ""}`} />
      {!open && words && time && <span aria-hidden="true" className={timeClass}>{time}</span>}
    </button>
  );
}
export default ProcessFold;
