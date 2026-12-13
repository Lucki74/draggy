import { useEffect, useMemo, useState } from "react";
import { Icon } from "../ui";
import SiteBadge from "./SiteBadge";
import { StepLine, linkClass } from "./StepLine";
import { useViewOverride } from "./transcriptView";
import { fillComposer } from "./mentions";
import { hostnameOf } from "../utils";
import { swallowed } from "../logger";
import type { Depth, SourceStatus } from "../research/run";
import type { ResearchRunView, RunViewSource } from "../research/runView";
import type { SearchStep } from "../types";

const DEPTH_KEY: Record<Depth, string> = {
  quick: "researchDepthQuick",
  standard: "researchDepthStandard",
  deep: "researchDepthDeep",
};

const STATUS_KEY: Record<SourceStatus, string> = {
  reading: "researchStatusReading",
  read: "researchStatusRead",
  skipped: "researchStatusSkipped",
  blocked: "researchStatusBlocked",
  failed: "researchStatusFailed",
};

/** 125000 ms as 2:05. */
/** A count in its label, singular when it is one. */
const count = (t: (key: string) => string, n: number, one: string, other: string) =>
  t(n === 1 ? one : other).replace("{n}", String(n));

function clock(ms: number): string {
  const seconds = Math.max(0, Math.floor(ms / 1000));
  return `${Math.floor(seconds / 60)}:${String(seconds % 60).padStart(2, "0")}`;
}

const isBad = (source: RunViewSource) => source.status === "failed" || source.status === "blocked";

/** Each source once, under the first question a note of it answers; the rest go last. */
function groupSources(run: ResearchRunView) {
  const groups = run.questions.map(() => [] as RunViewSource[]);
  const placed = new Set<string>();
  for (const note of run.notes) {
    const group = groups[(note.subQuestion ?? 0) - 1];
    const source = run.sources.find((entry) => entry.id === note.sourceId);
    if (!group || !source || placed.has(source.id)) continue;
    group.push(source);
    placed.add(source.id);
  }
  return { groups, other: run.sources.filter((source) => !placed.has(source.id)) };
}

function SourceRow({ source, t }: { source: RunViewSource; t: (key: string) => string }) {
  const host = hostnameOf(source.url).replace(/^www\./i, "");
  const title = source.title === source.url ? host || source.url : source.title;
  const bad = isBad(source);
  return (
    <div role="listitem" className="group flex min-w-0 items-center gap-3">
      <button
        type="button"
        title={source.url}
        onClick={() => window.open(source.url, "_blank")}
        className={`-ms-1.5 flex min-h-[26px] min-w-0 flex-1 items-center gap-2 rounded-xs px-1.5 text-start text-[0.8125rem] outline-none hover:bg-surface-tint focus-visible:ring-2 focus-visible:ring-focus ${bad ? "text-text-tertiary" : "text-text-secondary hover:text-text-primary"}`}
      >
        <SiteBadge hostname={host} small />
        <span className="min-w-0 truncate">{title}</span>
        {source.oaProvider && (
          <span title={source.rescuedUrl} className="flex-none rounded-xs bg-surface-tint px-1 text-[0.6875rem] text-text-tertiary">
            {t("researchOaRescued").replace("{provider}", source.oaProvider)}
          </span>
        )}
        <span className="ms-auto max-w-[40%] flex-none truncate ps-2 text-[0.75rem] text-text-tertiary">{host}</span>
        {source.status === "reading" && <span className="live-sweep flex-none text-[0.75rem]">{t(STATUS_KEY.reading)}</span>}
        {source.status === "skipped" && <span className="flex-none text-[0.75rem] text-text-tertiary">{t(STATUS_KEY.skipped)}</span>}
        {bad && (
          <span className="flex-none text-danger" title={t(STATUS_KEY[source.status])}>
            <Icon name="x" size={11} />
            <span className="sr-only">{t(STATUS_KEY[source.status])}</span>
          </span>
        )}
      </button>
      {bad && (
        <button
          type="button"
          onClick={() => fillComposer(t("researchRetryPrompt").replace("{url}", source.url))}
          className={`${linkClass} flex-none opacity-0 group-hover:opacity-100 focus-visible:opacity-100`}
        >
          {t("researchRetry")}
        </button>
      )}
    </div>
  );
}

function SourceList({ sources, t }: { sources: RunViewSource[]; t: (key: string) => string }) {
  return (
    <div role="list" className="grid grid-cols-[minmax(0,1fr)] ps-4">
      {sources.map((source) => <SourceRow key={source.id} source={source} t={t} />)}
    </div>
  );
}

/** The questions with the sources that answer them, then sources not tied to one yet. */
function RunTree({ run, t }: { run: ResearchRunView; t: (key: string) => string }) {
  const { groups, other } = groupSources(run);
  return (
    <div className="flex flex-col gap-1">
      <div role="list" className="flex flex-col gap-1">
        {run.questions.map((question, index) => (
          <div role="listitem" key={index}>
            <div className="flex min-h-6 items-start gap-2 text-[0.8125rem] text-text-secondary">
              <span
                aria-hidden="true"
                className={`mt-[9px] size-[6px] flex-none rounded-full ${question.notes > 0 ? "bg-text-tertiary" : "border border-rule-strong"}`}
              />
              <span className="min-w-0 flex-1 break-words pt-0.5">{question.text}</span>
              <span className="flex-none pt-0.5 text-[0.75rem] tabular-nums text-text-tertiary">
                {count(t, question.notes, "researchRunNotesOne", "researchRunNotes")}
              </span>
            </div>
            {groups[index].length > 0 && <SourceList sources={groups[index]} t={t} />}
          </div>
        ))}
      </div>
      {other.length > 0 && (
        <div>
          <div className="min-h-6 pt-0.5 text-[0.75rem] text-text-tertiary">{t("researchRunSourceList")}</div>
          <SourceList sources={other} t={t} />
        </div>
      )}
      {(run.contradictions?.length ?? 0) > 0 && <Contradictions run={run} t={t} />}
      {run.endedAt !== undefined && !run.notes.some((note) => note.verified !== false) && (
        <p role="note" className="m-0 flex items-start gap-2 pt-1 text-[0.75rem] leading-[1.125rem] text-text-tertiary">
          <span className="flex h-[18px] flex-shrink-0 items-center">
            <Icon name="warning" size={13} className="text-danger" />
          </span>
          <span>{t("researchRunNoNotes")}</span>
        </p>
      )}
    </div>
  );
}

/** Notes the model recorded as disagreeing, each pair with what they disagree about. */
function Contradictions({ run, t }: { run: ResearchRunView; t: (key: string) => string }) {
  const list = run.contradictions ?? [];
  return (
    <div>
      <div className="min-h-6 pt-0.5 text-[0.75rem] text-text-tertiary">
        {count(t, list.length, "researchContradictionsOne", "researchContradictions")}
      </div>
      <ul className="m-0 flex list-none flex-col gap-0.5 p-0 ps-4">
        {list.map((entry) => (
          <li key={entry.id} className="flex min-w-0 items-start gap-2 text-[0.78125rem] leading-[1.125rem] text-text-secondary">
            <Icon name="warning" size={12} className="mt-[3px] flex-none text-text-tertiary" />
            <span className="min-w-0 break-words">
              <span className="tabular-nums text-text-tertiary">{entry.noteIds.join(" / ")}</span> {entry.summary}
            </span>
          </li>
        ))}
      </ul>
    </div>
  );
}

/** The Stop button: Rust ends gathering and pushes the run back, so the block redraws from that. */
const stopGathering = (runId: string) => {
  void window.draggy?.research?.session
    .stop(runId)
    .catch(swallowed("research", "the run keeps gathering until its budget ends"));
};

const TICKS = 3;

/** Each question with three ticks that fill green as notes come in. */
function Coverage({ run }: { run: ResearchRunView }) {
  if (run.questions.length === 0) return null;
  return (
    <div role="list" className="grid grid-cols-[repeat(auto-fill,minmax(150px,1fr))] gap-x-6 gap-y-1 pt-1 pb-0.5">
      {run.questions.map((question, index) => (
        <div role="listitem" key={index} title={question.text} className="flex min-w-0 items-center gap-2 text-[0.78125rem] text-text-secondary">
          <span className="min-w-0 truncate">{question.topic ?? question.text}</span>
          <span aria-hidden="true" className="flex flex-none gap-[3px]">
            {Array.from({ length: TICKS }, (_, tick) => (
              <i key={tick} className={`cov-tick${tick < question.notes ? " on" : ""}`} />
            ))}
          </span>
        </div>
      ))}
    </div>
  );
}

/** The run as the newest push for it says, until the step's own view changes. Each streamed chunk under the Rust
 * runtime brings the same view as a new object, so the step is compared by value. */
function usePushedRun(run: ResearchRunView | undefined, open: boolean): ResearchRunView | undefined {
  const shown = useMemo(() => (run ? JSON.stringify(run) : ""), [run]);
  const [pushed, setPushed] = useState<{ over: string; run: ResearchRunView }>();
  const id = run?.id;
  useEffect(() => {
    if (!open || !id) return;
    return window.draggy?.research?.onRunUpdated?.((update) => {
      if (update.runId === id) setPushed({ over: shown, run: update.run });
    });
  }, [open, id, shown]);
  return pushed && pushed.over === shown ? pushed.run : run;
}

/** A research run as one rail row: how far it got on the line, coverage under it, its questions and sources inside. */
export function ResearchRunCard({ step, t }: { step: SearchStep; t: (key: string) => string }) {
  const run = usePushedRun(step.researchRun, !step.isComplete);
  const [now, setNow] = useState(() => Date.now());
  const [clicked, setClicked] = useViewOverride();
  const live = Boolean(run) && !step.isComplete && run!.endedAt === undefined;

  useEffect(() => {
    if (!live) return;
    const timer = setInterval(() => setNow(Date.now()), 1000);
    return () => clearInterval(timer);
  }, [live]);

  if (!run) return null;
  const elapsed = (run.endedAt ?? now) - run.startedAt;
  const read = run.sources.filter((source) => source.status === "read").length;
  const failed = run.sources.filter(isBad).length;
  // The timeline under the card shows each step, so the question list opens only on a click.
  const open = clicked ?? false;
  const notes = run.notes.filter((note) => note.verified !== false).length;
  const parts = [t(DEPTH_KEY[run.depth])];
  if (live) parts.push(`${clock(elapsed)} / ${clock(run.wallMs)}`);
  else parts.push(count(t, run.questions.length, "researchRunQuestionsOne", "researchRunQuestions"));
  parts.push(count(t, read, "researchRunSourcesOne", "researchRunSources"));
  parts.push(count(t, notes, "researchRunNotesOne", "researchRunNotes"));
  if (failed > 0) parts.push(t("researchRunFailed").replace("{n}", String(failed)));
  const disputed = run.contradictions?.length ?? 0;
  if (disputed > 0) parts.push(count(t, disputed, "researchContradictionsOne", "researchContradictions"));

  return (
    <div role="group" aria-label={t("researchRunTitle")}>
      <StepLine
        verb={t(live ? "researchRunLive" : "researchRunDone")}
        target={parts.join(" · ")}
        active={live}
        open={open}
        onToggle={() => setClicked(!open)}
        hoverCaret
        actions={
          live && run.gathering ? (
            <button type="button" onClick={() => stopGathering(run.id)} className={linkClass}>
              {t("researchRunStop")}
            </button>
          ) : undefined
        }
        details={<RunTree run={run} t={t} />}
        t={t}
      />
      {!open && <Coverage run={run} />}
    </div>
  );
}
export default ResearchRunCard;
