import { useContext, useEffect, useMemo, useState } from "react";
import { onSecond, useNow } from "../clock";
import { Icon, Spark } from "../ui";
import ResearchRunCard from "./ResearchRunCard";
import SiteBadge from "./SiteBadge";
import { fillComposer } from "./mentions";
import { SettledMarkdown } from "./SettledMarkdown";
import { hostnameOf } from "../utils";
import { INLINE_COMPONENTS } from "./markdown";
import AppFrame from "./AppFrame";
import { displayModelName, engineFileName } from "../llama";
import UnifiedDiff from "./UnifiedDiff";
import { diffStats } from "../project/gitView";
import ApprovalCard from "./ApprovalCard";
import { AskedHere } from "./AtMessageBox";
import LiveArgs from "./LiveArgs";
import QuestionCard from "./QuestionCard";
import ResearchPlanCard from "./ResearchPlanCard";
import { useRow, useTranscriptView, useViewOverride } from "./transcriptView";
import { ApprovalCardContext } from "./approvalCardContext";
import { OpenFileContext, OpenOutsideContext, ProjectRootContext } from "./openFileContext";
import { relativePath } from "../files/tree";
import DiffBlock from "./DiffBlock";
import { RailContext, leadingSpaces } from "./railContext";
import { FilePreview } from "./FilePreview";
import { HtmlBlock } from "./HtmlBlock";
import { drawHtml } from "./htmlDrawing";
import { useStartsDrawn } from "./drawing/scripts";
import ImageCard from "./ImageCard";
import SubagentCard from "./SubagentCard";
import { VideoStepFrames } from "./VideoAttachment";
import { createTimeLeft, timeLeftText, type TimeLeft } from "../timeLeft";
import { waitPhase } from "./loadLabel";
import { useModelLoad } from "./modelLoad";
import { stepTotals } from "./workSummary";
import { stepView } from "./stepView";
import { TailBox } from "./LiveArgs";
import { StepLine, linkClass, timeClass } from "./StepLine";
import { mediaKindOf } from "../media/mediaItem";
import { useMedia } from "../media/openMedia";
import type { ApprovalAnswer, LibraryPassage, SearchStep } from "../types";
import { keyLabel } from "../ui/shortcuts";

/** A written file off the rail draws its own mark: the spark while it is written. */
function StepMark({ active }: { active: boolean }) {
  if (useContext(RailContext)) return null;
  return (
    <span className="flex w-3 flex-shrink-0 items-center justify-center">
      {active ? <Spark /> : <span aria-hidden="true" className="size-[5px] rounded-full bg-text-secondary/60" />}
    </span>
  );
}

type CitedPassage = { success: boolean; error?: string } & Partial<LibraryPassage>;

/** The cited passage at its line in the file, read back from the library index. */
function PassageView({ id, t }: { id: number; t: (key: string) => string }) {
  const [passage, setPassage] = useState<CitedPassage | null>(null);
  useEffect(() => {
    let live = true;
    // A paired device has no library of its own to read from.
    Promise.resolve<CitedPassage>(window.draggy?.library.passage(id) ?? { success: false })
      .then((found) => live && setPassage(found))
      .catch(() => live && setPassage({ success: false }));
    return () => {
      live = false;
    };
  }, [id]);

  if (!passage) return <div className="px-2 py-1 text-[0.75rem] text-text-secondary">…</div>;
  if (!passage.success || !passage.lines) {
    return <div className="px-2 py-1 text-[0.75rem] text-text-secondary">{t("passageUnavailable")}</div>;
  }
  const { line = 0, end = 0 } = passage;
  return (
    <div className="ms-6 me-2 mb-1 rounded-xs border border-rule bg-surface-raised">
      <div className="flex items-center gap-2 px-2 h-7 border-b border-rule">
        <span className="font-mono text-[0.7rem] text-text-secondary truncate flex-1 min-w-0" title={passage.path}>
          {passage.path}
          {line > 0 ? `:${line}` : ""}
        </span>
        <button
          onClick={() => void window.draggy?.library.open(id)}
          className="flex items-center gap-1 text-[0.75rem] text-text-secondary hover:text-text-primary"
        >
          <Icon name="arrow-square-out" size={12} />
          {t("openFile")}
        </button>
      </div>
      <pre className="max-h-64 overflow-auto px-2 py-1 font-mono text-[0.72rem] leading-5 whitespace-pre-wrap">
        {passage.lines.map((row, index) => {
          const cited = line > 0 && row.n >= line && row.n <= end;
          return (
            <div key={index} className={`flex gap-3 ${cited ? "bg-accent-soft text-text-primary" : "text-text-secondary"}`}>
              {row.n > 0 && <span className="w-8 flex-shrink-0 text-end tabular-nums select-none opacity-60">{row.n}</span>}
              <span className="min-w-0">{row.text}</span>
            </div>
          );
        })}
      </pre>
    </div>
  );
}

function LibraryHits({
  hits,
  t,
}: {
  hits: NonNullable<SearchStep["libraryHits"]>;
  t: (key: string) => string;
}) {
  const openOutside = useContext(OpenOutsideContext);
  const [shown, setShown] = useState<number | null>(null);
  return (
    <div className="-ms-2 flex flex-col">
      {hits.map((hit, index) => {
        const cited = typeof hit.id === "number";
        return (
          <div key={index} className="flex flex-col">
            <button
              onClick={() => (cited ? setShown(shown === index ? null : index) : openOutside(hit.path))}
              title={hit.path}
              aria-expanded={cited ? shown === index : undefined}
              className="flex items-center gap-2 h-8 px-2 rounded-xs hover:bg-surface-raised text-start"
            >
              <span className="w-5 flex-shrink-0 font-mono text-[0.7rem] tabular-nums text-text-secondary">[{index + 1}]</span>
              <Icon name="file-text" size={14} className="flex-shrink-0 text-text-secondary" />
              <span className="font-mono text-[0.75rem] text-text-primary truncate flex-1 min-w-0">
                {hit.name}
                {hit.line ? <span className="text-text-secondary">:{hit.line}</span> : null}
              </span>
              <span className="text-[0.75rem] tabular-nums text-text-secondary flex-shrink-0">
                {(hit.score * 100).toFixed(0)}% {t("match")}
              </span>
            </button>
            {cited && shown === index && <PassageView id={hit.id as number} t={t} />}
          </div>
        );
      })}
    </div>
  );
}

// A diff git printed, folded until the user wants it.
function GitDiffOutput({ diff, t }: { diff: string; t: (key: string) => string }) {
  const verbose = useTranscriptView() === "verbose";
  const [clicked, setClicked] = useViewOverride();
  const open = clicked ?? verbose;
  const { added, removed } = diffStats(diff);

  return (
    <details
      open={open}
      onToggle={(event) => {
        if (event.currentTarget.open !== open) setClicked(event.currentTarget.open);
      }}
    >
      <summary
        className="cursor-pointer text-[0.75rem] text-text-secondary hover:text-text-primary"
        onClick={(event) => {
          event.preventDefault();
          setClicked(!open);
        }}
      >
        {t("gitShowDiff")}{" "}
        <span className="text-ok tabular-nums">+{added}</span>{" "}
        <span className="text-danger tabular-nums">-{removed}</span>
      </summary>
      <div className="mt-2">
        <UnifiedDiff diff={diff} />
      </div>
    </details>
  );
}

// Lines that read as a pass or a failure get the matching tone.
const lineTone = (line: string) =>
  /✓|√/.test(line) ? "text-ok" : /×|✗|\bFAIL\b|Error\b|exit code [1-9]/.test(line) ? "text-danger" : undefined;

/** Command output one line per row, where a long line wraps under itself. */
function OutputLines({ text, tone, label }: { text: string; tone: string; label?: string }) {
  const lines = text.replace(/\r?\n$/, "").split(/\r?\n/);
  return (
    <div
      data-testid="command-output"
      className={`rounded-xs bg-surface-tint px-3 py-2 font-mono text-[0.75rem] leading-[1.1875rem] ${tone}`}
    >
      {label && <div className="mb-1 font-sans text-text-secondary">{label}</div>}
      <div className="code-wrap">
        {lines.map((line, index) => (
          <div key={index} className={lineTone(line)} style={{ "--ind": leadingSpaces(line) } as React.CSSProperties}>
            {line || " "}
          </div>
        ))}
      </div>
    </div>
  );
}

function CodeRunOutput({ step, t }: { step: SearchStep; t: (key: string) => string }) {
  return (
    <div className="space-y-2">
      {step.stdout && <OutputLines text={step.stdout} tone="text-text-secondary" />}
      {step.stderr && <OutputLines text={step.stderr} tone="text-danger" label={t("stderr")} />}
    </div>
  );
}

/** Whole seconds since `from`, ticking once a second while `running`. */
function useSeconds(from: number | undefined, running: boolean) {
  const now = useNow(running);
  return from === undefined ? 0 : Math.max(0, Math.floor((now - from) / 1000));
}

/** The seconds a live step has run, or in the verbose view how long a finished one took. */
function StepTime({ step }: { step: SearchStep }) {
  const verbose = useTranscriptView() === "verbose";
  const live = !step.isComplete;
  const seconds = useSeconds(step.startedAt, live);
  const text = live ? (seconds >= 1 ? `${seconds}s` : "") : verbose && step.tookMs !== undefined ? `${(step.tookMs / 1000).toFixed(1)}s` : "";
  if (!text) return null;
  return <span className={timeClass}>{text}</span>;
}

/** A file edit as a folded card: the file and counts on one line, the diff inside. */
function EditCard({
  step,
  verb,
  active,
  onRevert,
  isReverted,
  t,
}: {
  step: SearchStep;
  verb: string;
  active: boolean;
  onRevert?: (checkpointId: number) => void;
  isReverted: boolean;
  t: (key: string) => string;
}) {
  const verbose = useTranscriptView() === "verbose";
  const [clicked, setClicked] = useViewOverride();
  const expanded = clicked ?? verbose;
  const totals = active ? null : stepTotals(step);
  const root = useContext(ProjectRootContext);
  const path = root && step.filepath ? relativePath(root, step.filepath) : (step.filepath ?? "");
  const name = step.filename || path.split(/[\\/]/).pop() || t("untitledFile");
  const folder = path.endsWith(name) ? path.slice(0, path.length - name.length) : "";

  return (
    <div
      className={`step-rise overflow-hidden rounded-sm border bg-surface-base transition-colors duration-300 ${active ? "border-[color-mix(in_srgb,var(--accent)_35%,var(--rule))]" : "border-rule"}`}
      data-testid="edit-card"
    >
      <div className="flex items-center">
      <button
        type="button"
        data-testid="step-details-toggle"
        aria-expanded={expanded}
        aria-label={expanded ? t("hideStepDetails") : t("showStepDetails")}
        onClick={() => setClicked(!expanded)}
        className="step-line flex min-h-[34px] min-w-0 flex-1 items-center gap-2 px-2.5 text-start text-[0.8125rem] text-text-secondary hover:text-text-primary"
      >
        <Icon name="file-code" size={14} className="flex-shrink-0 text-text-tertiary" />
        {active && <span className="flex-shrink-0 live-sweep">{verb}</span>}
        <span className="min-w-0 flex-none truncate font-mono text-[0.75rem] text-text-primary" title={path || undefined}>{name}</span>
        {folder && <span className="min-w-0 truncate font-mono text-[0.75rem] text-text-tertiary">{folder}</span>}
        {totals && (
          <span className="ms-auto flex-none whitespace-nowrap font-mono text-[0.75rem] tabular-nums">
            <span className="text-ok">+{totals.added}</span> <span className="text-danger">−{totals.removed}</span>
          </span>
        )}
        <span className={`step-caret flex-none text-text-tertiary${totals ? "" : " ms-auto"}`}>
          <Icon name="caret-right" size={11} mirrored className={`transition-transform duration-[250ms] ${expanded ? "rotate-90" : ""}`} />
        </span>
      </button>
      {step.checkpointId !== undefined && onRevert && !active && (
        <button
          type="button"
          disabled={isReverted}
          onClick={() => onRevert(step.checkpointId as number)}
          className="flex-none pe-2.5 text-[0.75rem] text-text-secondary underline-offset-2 hover:text-text-primary hover:underline disabled:text-text-tertiary disabled:no-underline"
        >
          {isReverted ? t("changeUndone") : t("undoChange")}
        </button>
      )}
      </div>
      {expanded && (
        <div className="border-t border-rule">
          <DiffBlock before={step.before!} after={step.after!} filePath={step.filepath} bare t={t} />
        </div>
      )}
    </div>
  );
}

// Offers document vs source view only when format has meaningful markup rendering.
const PREVIEWABLE_EXTENSIONS = new Set([
  "docx", "doc", "pdf",
  "pptx", "ppt",
  "xlsx", "xls", "csv",
  "md", "markdown", "mdx",
  "html", "htm",
]);

// Matches typing speed across file sizes so large cards reveal at a readable pace.
const FILE_REVEAL_MS = 1600;
const FILE_FRAME_MS = 1000 / 60;

function FileCard({
  step,
  animate,
  onRevert,
  isReverted,
  t,
}: {
  step: SearchStep;
  animate: boolean;
  onRevert?: (checkpointId: number) => void;
  isReverted: boolean;
  t: (key: string) => string;
}) {
  const openOutside = useContext(OpenOutsideContext);
  const { openPath } = useMedia();
  const content = step.fileContent || "";
  const extension = step.filename?.split(".").pop()?.toLowerCase() || "";
  const canToggle = PREVIEWABLE_EXTENSIONS.has(extension);
  const [picked, setPicked] = useState<"preview" | "source" | null>(null);

  const [revealed, setRevealed] = useState(0);

  useEffect(() => {
    // A file already on screen from an earlier reply is shown whole.
    if (!animate || content.length === 0) return;

    const perFrame = Math.max(
      1,
      Math.ceil(content.length / (FILE_REVEAL_MS / FILE_FRAME_MS)),
    );

    let shown = 0;
    let frame = 0;

    const tick = () => {
      shown = Math.min(content.length, shown + perFrame);
      setRevealed(shown);
      if (shown < content.length) frame = requestAnimationFrame(tick);
    };

    frame = requestAnimationFrame(tick);
    return () => cancelAnimationFrame(frame);
  }, [animate, content]);

  // Status follows the step only; the typewriter reveal must not keep the card "Writing…".
  const writing = !step.isComplete;
  const isInProject = useContext(ProjectRootContext) !== null;
  const page = useMemo(
    () => (!writing && !isInProject && /^html?$/.test(extension) ? drawHtml(content) : null),
    [writing, isInProject, extension, content],
  );
  const hasScripts = page?.hasScripts ?? false;
  // Outside a project, a page is there to be looked at, so it is drawn like one in the reply. The file stays.
  const isDrawing = useStartsDrawn()(page);
  const viewMode = picked ?? (hasScripts ? "source" : "preview");
  // A finished document opens as its rendered preview; everything else is the raw text in the tail box.
  const showingPreview = canToggle && !writing && viewMode === "preview";
  const shown = writing || !animate
    ? content
    : content.slice(0, Math.min(revealed, content.length));
  const lineCount = content ? content.split("\n").length : 0;
  const actionClass = "text-[0.75rem] text-text-secondary hover:text-text-primary underline-offset-2 hover:underline disabled:no-underline disabled:text-text-tertiary";

  return (
    <div className="step-rise mb-3.5 w-full" data-testid="file-step">
      <div className="flex min-h-6 items-center gap-2 text-[0.8125rem] text-text-secondary">
        <StepMark active={writing} />
        <span className="min-w-0">{writing ? t("writingFile") : t("fileCreated")}</span>
        {isDrawing && <span className="min-w-0 truncate font-mono text-[0.78125rem] text-text-primary">{step.filename}</span>}
        <span className="ms-auto flex flex-shrink-0 items-center gap-3 ps-2">
          {canToggle && !writing && !isDrawing && (
            <button type="button" onClick={() => setPicked(viewMode === "preview" ? "source" : "preview")} className={actionClass}>
              {t(viewMode === "preview" ? "source" : "preview")}
            </button>
          )}
          {step.filepath && !writing && (
            <button type="button" onClick={(event) => (mediaKindOf(step.filepath!) ? void openPath(step.filepath!, event.currentTarget) : openOutside(step.filepath!))} className={actionClass}>
              {t("openFile")}
            </button>
          )}
          {step.checkpointId !== undefined && onRevert && !writing && (
            <button type="button" disabled={isReverted} onClick={() => onRevert(step.checkpointId as number)} className={actionClass}>
              {isReverted ? t("changeUndone") : t("undoChange")}
            </button>
          )}
        </span>
      </div>
      {isDrawing ? (
        <HtmlBlock key={content} language="html" value={content} />
      ) : (
        <dl className="ms-5 mt-0.5 grid grid-cols-[max-content_minmax(0,1fr)] gap-x-3.5 gap-y-0.5 font-mono text-[0.78125rem] leading-[1.6]">
          <dt className="text-text-tertiary">file</dt>
          <dd className="m-0 break-words text-text-primary">{step.filename || t("untitledFile")}</dd>
          <dt className="col-span-2 text-text-tertiary">content</dt>
          <dd className="col-span-2 m-0">
            {showingPreview ? (
              <div className="mt-1.5 max-h-[320px] overflow-y-auto rounded-[8px] border border-rule bg-surface-base">
                <FilePreview filename={step.filename || "file.txt"} content={shown} t={t} isWriting={false} />
                {hasScripts && <p className="m-0 border-t border-rule px-4 py-2 font-sans text-[0.75rem] text-text-secondary">{t("htmlScriptsOff")}</p>}
              </div>
            ) : (
              <TailBox text={shown} open={writing} full={canToggle && !writing} fromTop={!writing} />
            )}
          </dd>
        </dl>
      )}
      {!writing && !isDrawing && lineCount > 0 && (
        <div className="step-rise ms-5 mt-1 text-[0.8125rem] text-text-tertiary">
          {t(lineCount === 1 ? "createdWithLines_one" : "createdWithLines_other").replace("{n}", String(lineCount))}
        </div>
      )}
    </div>
  );
}

/** The seconds a phase still takes and the speed it runs at, read again each second and whenever `progress` moves on. */
function useSecondsLeft(timeLeft: TimeLeft | undefined, progress: unknown): { seconds: number | null; speed: number | null } {
  const [reading, setReading] = useState<{ seconds: number | null; speed: number | null }>({ seconds: null, speed: null });
  useEffect(() => {
    const read = () => setReading({ seconds: timeLeft?.secondsLeft() ?? null, speed: timeLeft?.speed() ?? null });
    read();
    return onSecond(read);
  }, [timeLeft, progress]);
  return reading;
}

function useReadingTime(prompt: SearchStep["prompt"]): TimeLeft {
  const [timeLeft] = useState(createTimeLeft);
  // On the numbers, not the object: a chat written again hands over equal progress in a new object.
  const { total = 0, cache = 0, processed = 0, time_ms: elapsed = 0 } = prompt ?? {};
  useEffect(() => {
    if (total <= cache) return;
    const now = Date.now();
    // The engine says how long it has been reading, so a chat opened halfway can tell the speed.
    if (processed > cache) timeLeft.sample(0, total - cache, now - elapsed);
    timeLeft.sample(processed - cache, total - cache, now);
  }, [timeLeft, total, cache, processed, elapsed]);
  return timeLeft;
}

function LoadingStep({ step, t }: { step: SearchStep; t: (key: string) => string }) {
  const row = useRow("quiet");
  const onRail = useContext(RailContext);
  const load = useModelLoad(step.model);
  const reading = useReadingTime(step.prompt);
  const phase = waitPhase(step, load, { t, displayName: (model) => displayModelName(engineFileName(model)) });
  const { seconds, speed } = useSecondsLeft(step.prompt ? reading : load?.timeLeft, phase.percent);
  // Only the prompt's speed is tokens a second; a load's would be bytes.
  const rate = step.prompt && phase.percent && speed ? Math.round(speed) : 0;
  const figures = [
    phase.percent ? t("percentDone").replace("{percent}", String(phase.percent)) : "",
    rate > 0 ? `${rate} ${t("tokensPerSecondShort")}` : "",
    phase.percent ? timeLeftText(seconds, t) : "",
  ].filter(Boolean);

  if (onRail) {
    return (
      <>
        <span role="status" className="sr-only">{phase.name}</span>
        <StepLine row={row} verb={phase.name} target={figures.length > 0 && <span aria-hidden="true" className="tabular-nums">{figures.join(" · ")}</span>} active t={t} />
      </>
    );
  }
  return (
    <div className="flex items-center gap-2 min-h-7 mb-2 text-[0.8125rem] text-text-secondary">
      <Spark />
      <div className="min-w-0 flex flex-wrap gap-x-2">
        {/* Only a new phase is announced; the figures change too often to be read out. */}
        <span role="status">{phase.name}</span>
        {figures.length > 0 && (
          <span aria-hidden="true" className="tabular-nums text-text-tertiary">
            {figures.join(" · ")}
          </span>
        )}
      </div>
    </div>
  );
}

function RetryStep({ retry, t }: { retry: NonNullable<SearchStep["retry"]>; t: (key: string) => string }) {
  const row = useRow("quiet");
  const onRail = useContext(RailContext);
  const [now, setNow] = useState(() => Date.now());
  // On the time, not the object: a chat written again hands over an equal retry in a new object.
  const { until } = retry;
  useEffect(() => {
    const timer = setInterval(() => setNow(Date.now()), 250);
    return () => clearInterval(timer);
  }, [until]);

  const text = t("providerRetrying")
    .replace("{seconds}", String(Math.max(0, Math.ceil((until - now) / 1000))))
    .replace("{attempt}", String(retry.attempt))
    .replace("{of}", String(retry.of));
  if (onRail) return <StepLine row={row} verb={text} active t={t} />;
  return (
    <div className="flex items-center gap-2 h-7 mb-2 text-[0.8125rem] text-text-secondary">
      <Spark />
      <span className="tabular-nums">{text}</span>
    </div>
  );
}

export interface WorkBlockProps {
  step: SearchStep;
  live?: boolean;
  isGenerating?: boolean;
  isLast?: boolean;
  onApproval?: (approvalId: string, answer: ApprovalAnswer) => void;
  onRevert?: (checkpointId: number) => void;
  isReverted?: boolean;
  t: (key: string) => string;
}

export function WorkBlock({
  step,
  isGenerating = false,
  isLast = false,
  onApproval,
  onRevert,
  isReverted = false,
  t,
}: WorkBlockProps) {
  const openInCanvas = useContext(OpenFileContext);
  const openOutside = useContext(OpenOutsideContext);
  const { openPath } = useMedia();
  const root = useContext(ProjectRootContext);
  const verbose = useTranscriptView() === "verbose";
  const drawApproval = useContext(ApprovalCardContext);
  const row = useRow("step");
  if (step.type === "results" && step.results && step.results.length > 0) {
    const resultsView = stepView(step, t);
    const query = resultsView?.args[0]?.[1];
    const list = (
      <div role="list" className="grid grid-cols-[minmax(0,1fr)] gap-0.5">
        {step.results.map((result, rIdx) => {
          const hostname = hostnameOf(result.url).replace(/^www\./i, "");
          return (
            <div role="listitem" key={rIdx}>
              <a
                href={result.url}
                target="_blank"
                rel="noopener noreferrer"
                title={result.snippet || result.title}
                className="-ms-1.5 flex min-h-[26px] items-center gap-2 rounded-xs px-1.5 text-[0.8125rem] !text-text-secondary !no-underline hover:bg-surface-tint hover:!text-text-primary"
                onClick={(e) => {
                  e.preventDefault();
                  window.open(result.url, "_blank");
                }}
              >
                <SiteBadge hostname={hostname} small />
                <span className="min-w-0 truncate">{result.title}</span>
                <span className="ms-auto max-w-[40%] flex-none truncate ps-2 text-[0.75rem] text-text-tertiary">{hostname}</span>
              </a>
            </div>
          );
        })}
      </div>
    );
    return (
      <StepLine
        row={row}
        verb={t("searchedFor")}
        target={query ? t("quotedQuery").replace("{q}", query) : undefined}
        repeatTarget
        meta={resultsView?.result}
        active={false}
        time={<StepTime step={step} />}
        details={list}
        t={t}
      />
    );
  }

  if (step.type === "question") {
    return (
      <AskedHere key={step.id} id={step.id} t={t}>
        <QuestionCard step={step} t={t} />
      </AskedHere>
    );
  }

  if (step.type === "research_plan") {
    return <ResearchPlanCard key={step.id} step={step} t={t} />;
  }

  if (step.type === "research_run") {
    return <ResearchRunCard key={step.id} step={step} t={t} />;
  }

  if (step.type === "approval") {
    // The call it allowed shows right after it, so only the verbose view repeats the yes.
    if (step.answer && step.answer !== "no" && !verbose) return null;
    if (drawApproval) return drawApproval({ step, t, onAnswer: onApproval });
    return (
      <AskedHere key={step.id} id={step.id} t={t}>
        <ApprovalCard step={step} t={t} onAnswer={onApproval} />
      </AskedHere>
    );
  }

  if (step.type === "app" && step.app) {
    return (
      <AppFrame
        key={step.id}
        serverId={step.app.serverId}
        html={step.app.html}
        t={t}
      />
    );
  }

  if (step.type === "image" && step.image) {
    return <ImageCard key={step.id} step={step} t={t} />;
  }

  if (step.type === "subagent" && step.subagent) {
    return <SubagentCard key={step.id} step={step} t={t} />;
  }

  if (step.type === "loading" && !step.isComplete) {
    // A new wait starts its count from now.
    if (step.retry) return <RetryStep key={`${step.id}:${step.retry.until}`} retry={step.retry} t={t} />;
    return <LoadingStep key={step.id} step={step} t={t} />;
  }

  if (step.type === "tool_call") {
    // A subagent has its own card; a plain row for the call would show first and then vanish.
    if (step.tool === "run_subagent") return null;
    return <LiveArgs key={step.id} step={step} t={t} />;
  }

  if (step.type === "create_file") {
    return (
      <FileCard
        key={step.id}
        step={step}
        animate={isGenerating && isLast}
        onRevert={onRevert}
        isReverted={isReverted}
        t={t}
      />
    );
  }

  const failed = step.type === "error" || Boolean(step.failed);
  const isActive = !step.isComplete;
  // A file read opens from its step; a folder listing has no file to open. File changes show only their diff.
  const openable = !isActive && step.filepath && step.type === "reading" && step.filename;
  const view = stepView(step, t);
  // An error step's result says why it failed; a failed command's "(exit 1)" stays a note on its line.
  const reason = step.type === "error" ? view?.result : undefined;
  const openStep = (event: React.MouseEvent<HTMLElement>) => {
    if (mediaKindOf(step.filepath!)) return void openPath(step.filepath!, event.currentTarget);
    return openInCanvas ? openInCanvas(step.filepath!) : openOutside(step.filepath!);
  };

  const payload =
    step.type === "library" && step.libraryHits?.length ? (
      <LibraryHits hits={step.libraryHits} t={t} />
    ) : step.stdout || step.stderr ? (
      <CodeRunOutput step={step} t={t} />
    ) : step.type === "git" && step.fileContent ? (
      <GitDiffOutput diff={step.fileContent} t={t} />
    ) : step.type === "video" && step.videoFrames?.times.length ? (
      <VideoStepFrames hash={step.videoFrames.hash} times={step.videoFrames.times} />
    ) : null;

  // A written file carries no before and after, so it falls through to the row below and keeps Undo there.
  const editCard = step.type === "edit_file" && step.before !== undefined && step.after !== undefined && !failed;
  // A deleted file's row stays free of actions.
  const rowUndo = !editCard && step.change !== "deleted";
  if (editCard) {
    return <EditCard step={step} verb={view?.name ?? step.content.split(/\*\*|`/)[0].trim()} active={isActive} onRevert={onRevert} isReverted={isReverted} t={t} />;
  }

  const target = view?.args[0]?.[1];
  const fileInfo = openable ? (
    <div className="flex items-center gap-3 font-mono text-[0.75rem] text-text-tertiary">
      <span className="min-w-0 break-all">{root ? relativePath(root, step.filepath!) : step.filepath}</span>
      <button type="button" onClick={openStep} title={step.filepath} className={`flex-none font-sans ${linkClass}`}>
        {t("openFile")}
      </button>
    </div>
  ) : null;
  const details = payload || fileInfo ? <div className="flex flex-col gap-2">{payload}{fileInfo}</div> : undefined;
  const mono = ["command", "run_code", "reading", "library", "error"].includes(step.type);
  const verb = view ? view.name : (
    <span className="markdown-inline">
      <SettledMarkdown source={step.content} components={INLINE_COMPONENTS} />
    </span>
  );

  const [beforeReason, afterReason] = t("adminReason").split("{reason}");
  const note = step.adminReason ? <>{beforeReason}<bdi>{step.adminReason}</bdi>{afterReason}</> : undefined;
  // Nothing can send an administrator command to the background.
  const canLeave = isActive && step.type === "command" && step.runId && step.adminReason === undefined;

  const actions = (
    <>
      {step.checkpointId !== undefined && onRevert && rowUndo && (
        <button
          type="button"
          onClick={() => onRevert(step.checkpointId as number)}
          disabled={isReverted}
          className={`${linkClass} disabled:no-underline disabled:text-text-tertiary`}
        >
          {isReverted ? t("changeUndone") : t("undoChange")}
        </button>
      )}
      {failed && step.retryUrl && (
        <>
          <button type="button" onClick={() => fillComposer(t("researchRetryPrompt").replace("{url}", step.retryUrl!))} className={linkClass}>
            {t("researchRetry")}
          </button>
          {/^https?:/i.test(step.retryUrl) && (
            <button type="button" onClick={() => window.open(step.retryUrl, "_blank")} className={linkClass}>
              {t("researchOpenInBrowser")}
            </button>
          )}
        </>
      )}
      {canLeave && (
        <button
          type="button"
          onClick={() => void window.draggy?.commands?.detach(step.runId as string)}
          title={`${t("sendToBackground")} (${keyLabel("Mod+Alt+B")})`}
          className={linkClass}
        >
          {t("sendToBackground")}
        </button>
      )}
    </>
  );
  const hasActions =
    (step.checkpointId !== undefined && onRevert && rowUndo) ||
    (failed && step.retryUrl) ||
    canLeave;

  return (
    <StepLine
      row={row}
      verb={verb}
      target={target}
      mono={mono}
      repeatTarget
      meta={reason ? undefined : failed ? (view?.result ?? t("stepFailed")) : view?.result}
      note={note}
      reason={reason}
      failed={failed}
      active={isActive}
      time={<StepTime step={step} />}
      actions={hasActions ? actions : undefined}
      details={details}
      t={t}
    />
  );
}
export default WorkBlock;
