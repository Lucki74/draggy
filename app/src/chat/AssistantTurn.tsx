import { useEffect, useState } from "react";
import { withImageTokens } from "./AnswerImage";
import ReactMarkdown from "react-markdown";
import { SettledMarkdown } from "./SettledMarkdown";
import StreamingMarkdown from "./StreamingMarkdown";
import { copyAsMarkdown } from "./copyMarkdown";
import BrowserConsentCard from "./BrowserConsentCard";
import ThinkingRow from "./ThinkingRow";
import { showsTailMark } from "./indicator";
import WorkingStatus from "./WorkingStatus";
import WorkBlock from "./WorkBlock";
import Rail, { type RailEntry } from "./Rail";
import { TaskChip } from "./TaskChip";
import { isWorkStep, processFoldLength } from "./workSummary";
import ProcessFold from "./ProcessFold";
import { CitationContext, runOf } from "./citationContext";
import { OpenSubagentContext, TurnSettingsContext } from "./turnSettings";
import SubagentChat from "./SubagentChat";
import { useTranscriptView } from "./transcriptView";
import ResearchReadRow from "./ResearchReadRow";
import TurnActions from "./TurnActions";
import SkillDraftCard from "./SkillDraftCard";
import { Button, Icon, Lightbox, Spark } from "../ui";
import { formatTokenCount } from "../agent/contextBreakdown";
import { withoutControlChars } from "../utils";
import { continuesBody } from "./continuation";
import { logSwallow } from "../logger";
import {
  MARKDOWN_COMPONENTS,
  REMARK_PLUGINS,
} from "./markdown";
import type {
  AppSettings,
  ApprovalAnswer,
  Attachment,
  FoldMarker,
  Message,
  MessageVersion,
  ReplyEnding,
  SearchStep,
  TurnErrorKind,
} from "../types";

// Friendly line per failure kind; unknown failures show only the raw error.
/** Tools a research run reports in its own row; their live calls would only repeat it. */
const RUN_TOOLS = new Set(["add_note", "search_web", "read_url"]);

const ENDING_KEYS: Record<ReplyEnding, string> = {
  outputLimit: "replyOutputLimit",
  contextFull: "replyContextFull",
  nothing: "replyNothing",
};

const ERROR_KIND_KEYS: Record<Exclude<TurnErrorKind, "unknown">, string> = {
  engine: "errorKindEngine",
  memory: "errorKindMemory",
  network: "errorKindNetwork",
  "rate-limit": "errorKindRateLimit",
  context: "errorKindContext",
  budget: "errorKindBudget",
};

// Summarizes compacted history tokens so the user knows where earlier context was saved.
export function FoldLine({
  fold,
  t,
}: {
  fold: FoldMarker;
  t: (key: string) => string;
}) {
  const running = fold.status === "running";

  return (
    <div role="status" className="flex items-center gap-3 mt-4 mb-1">
      <div className="h-px flex-1 bg-rule" />
      <span className="flex items-center gap-1.5 text-[0.75rem] whitespace-nowrap text-text-secondary">
        {running ? <Spark /> : <Icon name="arrows-in-simple" size={14} />}
        {running
          ? t("compactingConversation")
          : t("compactedTokens").replace(
              "{count}",
              formatTokenCount(fold.tokens),
            )}
      </span>
      <div className="h-px flex-1 bg-rule" />
    </div>
  );
}

export interface AssistantTurnProps {
  msg: Message;
  displayMsg: Message | MessageVersion;
  idx: number;
  text: string;
  steps: SearchStep[];
  live: boolean;
  isGenerating: boolean;
  isLast: boolean;
  skillOffer?: Message;
  onRegenerate: (index: number) => void;
  onResume?: () => void;
  onSwitchVersion: (messageIndex: number, versionIndex: number) => void;
  copiedIndex: number | null;
  copyToClipboard: (text: string, idx: number) => void;
  settings: AppSettings;
  onApproval?: (approvalId: string, answer: ApprovalAnswer) => void;
  onRevert?: (checkpointId: number) => Promise<boolean>;
  chatId?: string;
  totalVersions: number;
  currentVersionIndex: number;
  onFork?: (index: number) => void;
  forkDisabled?: boolean;
  t: (key: string) => string;
}

// Assistant reply containing thoughts, tool steps, streamed markdown, actions and fold status.
export function AssistantTurn({
  msg,
  displayMsg,
  idx,
  text,
  steps,
  live,
  isGenerating,
  isLast,
  skillOffer,
  onRegenerate,
  onResume,
  onSwitchVersion,
  copiedIndex,
  copyToClipboard,
  settings,
  onApproval,
  onRevert,
  chatId,
  totalVersions,
  currentVersionIndex,
  onFork,
  forkDisabled,
  t,
}: AssistantTurnProps) {
  const [previewFile, setPreviewFile] = useState<Attachment | null>(null);
  const [draftingSkill, setDraftingSkill] = useState(false);
  const [viewedSubagent, setViewedSubagent] = useState<string | null>(null);
  const isFailed = Boolean(displayMsg.failed) && !isGenerating;
  const errorMessage = displayMsg.error || (isFailed ? text : "");
  // Content keeps only model text on failure; the error sits in `error`.
  const hasGeneratedText = isFailed
    ? Boolean(text.trim()) && text.trim() !== errorMessage.trim()
    : Boolean(text.trim());
  const friendlyError =
    isFailed && displayMsg.errorKind && displayMsg.errorKind !== "unknown"
      ? t(ERROR_KIND_KEYS[displayMsg.errorKind])
      : null;
  const view = useTranscriptView();
  // Changes put back, leaving message text as the historical record.
  const [reverted, setReverted] = useState<ReadonlySet<number>>(new Set());
  const canUndo = Boolean(onRevert);
  const checkpoints = steps.flatMap((step) => (step.checkpointId === undefined ? [] : [step.checkpointId])).join(",");
  // Only an undo deletes a change's checkpoint, so one the store no longer holds was undone before, in an earlier run too.
  useEffect(() => {
    const held = window.draggy?.files?.checkpointsHeld;
    if (isGenerating || !canUndo || !checkpoints || !held) return;
    const ids = checkpoints.split(",").map(Number);
    let current = true;
    held(ids)
      .then((result) => {
        if (!current || !result?.success || !result.held) return;
        const kept = new Set(result.held);
        const undone = ids.filter((id) => !kept.has(id));
        if (undone.length) setReverted((prev) => new Set([...prev, ...undone]));
      })
      .catch((error: unknown) => logSwallow("chat", error, "the rows keep offering Undo"));
    return () => {
      current = false;
    };
  }, [isGenerating, canUndo, checkpoints]);

  const revert = async (checkpointId: number) => {
    if (!onRevert || reverted.has(checkpointId)) return;
    const undone = await onRevert(checkpointId);
    if (undone) setReverted((prev) => new Set(prev).add(checkpointId));
  };

  // Prose being written stays in the timeline until complete, then becomes reply body.
  const lastStep = steps[steps.length - 1];
  const writingId =
    live && lastStep?.type === "text" && !lastStep.isComplete
      ? lastStep.id
      : null;
  // A continued reply streams as one block in the timeline, so the old body would show twice.
  const bodyInStep = Boolean(writingId) && continuesBody(text, lastStep?.content ?? "");
  // The text being written keeps one key as it goes from a step to the body, and back when a stopped reply is continued.
  const [writtenTexts, setWrittenTexts] = useState<{ id: string; key: string }[]>([]);
  const latest = writtenTexts.at(-1);
  const bodyKey = !latest ? "prose-body" : steps.some((step) => step.id === latest.id) ? `prose-after-${latest.id}` : latest.key;
  if (writingId && writingId !== latest?.id && lastStep?.type === "text" && lastStep.content.trim()) {
    setWrittenTexts([...writtenTexts, { id: writingId, key: bodyInStep ? bodyKey : `prose-${writingId}` }]);
  }

  const renderStep = (step: SearchStep, inChain = false) => {
    // Prose the model wrote before a tool call, rendered exactly like reply body.
    if (step.type === "text") {
      if (!step.content.trim()) return null;

      return (
        <div key={writtenTexts.find((written) => written.id === step.id)?.key ?? `prose-${step.id}`} className="mb-4">
          {live ? (
            <StreamingMarkdown
              source={withImageTokens(withoutControlChars(step.content), isGenerating && !step.isComplete)}
              streaming={isGenerating && !step.isComplete}
              animateOnMount={isGenerating && !step.isComplete}
              components={MARKDOWN_COMPONENTS}
            />
          ) : (
            <SettledMarkdown source={withImageTokens(withoutControlChars(step.content))} components={MARKDOWN_COMPONENTS} />
          )}
        </div>
      );
    }

    if (step.type === "thinking") {
      return (
        <ThinkingRow
          key={step.id}
          inline={inChain}
          step={step}
          live={live}
          isGenerating={isGenerating}
          t={t}
        />
      );
    }

    // A note the user added mid-reply, shown where it was added.
    if (step.type === "steer") {
      return (
        <div key={step.id} className="flex items-start gap-2 mb-3 text-[0.875rem] text-text-secondary">
          <Icon name="user" size={14} className="mt-1 flex-shrink-0" />
          <span className="min-w-0 whitespace-pre-wrap wrap-anywhere">
            <span className="text-text-tertiary me-1.5">{t("steerNote")}</span>
            {step.content}
          </span>
        </div>
      );
    }

    return (
      <WorkBlock
        key={step.id}
        step={step}
        live={live}
        isGenerating={isGenerating}
        isLast={isLast}
        onApproval={onApproval}
        onRevert={revert}
        isReverted={
          step.checkpointId !== undefined
            ? reverted.has(step.checkpointId)
            : false
        }
        t={t}
      />
    );
  };

  // Steps that draw nothing never split a group.
  const invisible = (step: SearchStep) =>
    (step.type === "text" && !step.content.trim()) || (step.type === "thinking" && !step.content);

  // Consecutive tool steps fold into one work block; prose, reasoning, notes and questions stand alone.
  const isWork = (step: SearchStep) => isWorkStep(step) && step.type !== "steer";
  const segments: SearchStep[][] = [];
  // In a research reply the run block lists what was searched and read, so those rows stay out of the chain.
  const run = runOf(steps);
  const inRunBlock = (step: SearchStep) =>
    Boolean(run) &&
    (step.type === "searching" ||
      step.type === "results" ||
      // A failed search turns into an error row but keeps its tool, so it stays in the run block too.
      step.tool === "search_web" ||
      ((step.type === "reading" || step.type === "error") && Boolean(step.retryUrl)) ||
      (step.type === "tool_call" && RUN_TOOLS.has(step.tool ?? "")));
  // After the run block only the report's file and the reply count, so finished asides in between draw nothing.
  const runAt = run ? steps.findIndex((step) => step.type === "research_run") : -1;
  const asideAfterRun = (step: SearchStep, index: number) =>
    runAt !== -1 && index > runAt && view === "normal" && step.isComplete !== false &&
    (step.type === "text" || step.type === "thinking");
  // The run's own timeline: every search, read and thought between the card and finish_research.
  const runningNow = live && isGenerating && isLast;
  const runEnd = runAt === -1 ? -1 : steps.findIndex((step, index) => index > runAt && step.type === "tool_call" && step.tool === "finish_research");
  const runLive = runAt !== -1 && runningNow && !steps[runAt].isComplete;
  const runEvent = (step: SearchStep, index: number) => {
    if (runAt === -1 || index <= runAt || (runEnd !== -1 && index >= runEnd) || invisible(step)) return false;
    if (step.type === "thinking") return view !== "normal" || (runningNow && !step.isComplete);
    // Once the run is over the normal view keeps only the card.
    if (view === "normal" && !runLive) return false;
    if (step.type === "searching") return !step.isComplete;
    if (step.type === "results") return true;
    const failed = step.type === "error" || Boolean(step.failed);
    // Skipped pages and failed searches, with their reasons, are for the verbose view.
    if (failed && (step.retryUrl || step.tool === "search_web")) return view === "verbose";
    return step.type === "reading" && Boolean(step.retryUrl);
  };
  const runEvents = steps.filter((step, index) => runEvent(step, index));
  const eventIds = new Set(runEvents.map((step) => step.id));
  for (const [index, entry] of steps.entries()) {
    if (index === runAt) {
      segments.push([entry, ...runEvents]);
      continue;
    }
    if (eventIds.has(entry.id) || invisible(entry) || inRunBlock(entry) || asideAfterRun(entry, index)) continue;
    // A finished search shows only its results row; "Searched for" is shown while it runs.
    if (entry.type === "searching" && entry.isComplete) continue;
    const before = steps[index - 1];
    // The results row stands for the whole search, so it takes the search's time.
    const step = entry.type === "results" && before?.type === "searching" && before.tookMs !== undefined && entry.tookMs === undefined
      ? { ...entry, tookMs: before.tookMs }
      : entry;
    const last = segments[segments.length - 1];
    if (isWork(step) && last && isWork(last[0])) last.push(step);
    else segments.push([step]);
  }

  // Reasoning and tool calls from the start of the turn go in one chain: open while it runs, folded under a summary after.
  const candidate = processFoldLength(segments);
  const foldedSegments = segments.slice(0, candidate);
  const foldLength = foldedSegments.some((segment) => isWork(segment[0])) ? candidate : 0;
  const foldedSteps = foldedSegments.flat();
  // Outside the chain, finished reasoning draws nothing in the normal view.
  const rest = segments
    .slice(foldLength)
    .filter((segment) => !(segment[0].type === "thinking" && segment[0].isComplete && view === "normal"))
    // Reasoning that drew nothing must not leave the rail in pieces, so the work on either side joins up again.
    .reduce<SearchStep[][]>((joined, segment) => {
      const last = joined[joined.length - 1];
      if (last && isWork(last[0]) && isWork(segment[0])) joined[joined.length - 1] = [...last, ...segment];
      else joined.push(segment);
      return joined;
    }, []);

  // A yes to an approval shows as the call it allowed, so only the verbose view keeps the card.
  const drawsNothing = (step: SearchStep) =>
    step.type === "approval" && Boolean(step.answer) && step.answer !== "no" && view !== "verbose";
  const toEntries = (chain: SearchStep[], inChain: boolean): RailEntry[] =>
    chain
      .filter((step) => !drawsNothing(step))
      .map((step) => ({
        key: step.id,
        state: step.type === "error" || step.failed || step.image?.status === "error" ? "failed" : runningNow && !step.isComplete ? "live" : "done",
        kind:
          step.type === "thinking"
            ? "think"
            : step.type === "text" || step.type === "steer"
              ? "prose"
              : step.type === "edit_file" && step.before !== undefined && step.after !== undefined && !step.failed
                ? "card"
                : "step",
        node:
          run && step.type === "reading" && step.retryUrl && !step.failed ? (
            <ResearchReadRow key={step.id} step={step} run={run} verbose={view === "verbose"} t={t} />
          ) : (
            renderStep(step, inChain)
          ),
      }));

  const drawsRail = (segment: SearchStep[]) =>
    isWork(segment[0]) || segment[0].type === "create_file" || segment[0].type === "research_run";
  const renderSegment = (segment: SearchStep[]) =>
    segment[0].type === "research_run" ? (
      <Rail key={segment[0].id} entries={toEntries(segment, true)} focus={view === "normal" && runLive} pinFirst running={runningNow} t={t} />
    ) : drawsRail(segment) ? (
      <Rail key={segment[0].id} entries={toEntries(segment, false)} running={runningNow} t={t} />
    ) : (
      renderStep(segment[0])
    );

  return (
    <CitationContext.Provider value={run}>
    <TurnSettingsContext.Provider value={settings}>
    <OpenSubagentContext.Provider value={setViewedSubagent}>
      {msg.attachments && msg.attachments.length > 0 && (
        <div className="flex flex-wrap gap-2 mb-3">
          {msg.attachments.map((file, fIdx) =>
            file.type.startsWith("image/") ? (
              <button
                key={fIdx}
                type="button"
                onClick={() => setPreviewFile(file)}
                disabled={!file.content}
                title={file.name}
                className="rounded-sm overflow-hidden border border-rule hover:border-rule-strong cursor-pointer"
              >
                {file.content ? (
                  <img
                    src={file.content}
                    alt={file.name}
                    className="block w-32 h-32 object-cover"
                  />
                ) : (
                  <span className="block w-32 h-32 bg-surface-raised" />
                )}
              </button>
            ) : (
              <span
                key={fIdx}
                title={file.name}
                className="inline-flex items-center gap-1.5 h-7 px-2.5 rounded-pill border border-rule text-[0.8125rem] text-text-secondary"
              >
                <Icon
                  name={
                    file.type.startsWith("video/") ? "film-strip" : "file-text"
                  }
                  size={14}
                />
                <span className="truncate max-w-[180px] text-text-primary">
                  {file.name}
                </span>
              </span>
            ),
          )}
        </div>
      )}

      {/* wrap-anywhere, not break-words: only anywhere reduces min-content for long words. */}
      <div
        className="leading-6 text-text-primary wrap-anywhere max-w-full markdown-body"
        style={{ fontSize: "var(--chat-font-size)" }}
        dir="auto"
        onCopy={copyAsMarkdown}
      >
        {[
          ...(foldLength > 0
            ? [
                <ProcessFold
                  key="process"
                  steps={foldedSteps}
                  entries={toEntries(foldedSteps, true)}
                  live={runningNow}
                  durationMs={displayMsg.metrics?.totalMs}
                  turnId={msg.id}
                  view={view}
                  language={settings.language}
                  joinsNext={rest.length > 0 && drawsRail(rest[0])}
                  t={t}
                />,
              ]
            : []),
          ...rest.map(renderSegment),
          isLast && isGenerating ? <BrowserConsentCard key="consent" t={t} /> : null,
          (!isFailed || hasGeneratedText) && !bodyInStep ? (
            <div key={bodyKey} className={isFailed ? "mb-3" : undefined}>
              {live ? (
                <StreamingMarkdown
                  source={withImageTokens(withoutControlChars(text), isGenerating)}
                  streaming={isGenerating}
                  animateOnMount={false}
                  components={MARKDOWN_COMPONENTS}
                />
              ) : (
                <SettledMarkdown source={withImageTokens(withoutControlChars(text))} components={MARKDOWN_COMPONENTS} />
              )}
            </div>
          ) : null,
          isFailed ? (
            <div
              key="failure"
              role="alert"
              className="flex flex-wrap items-start gap-x-3 gap-y-2 rounded-sm border border-rule bg-surface-base px-3 py-2.5"
            >
              <Icon
                name="warning-circle"
                size={20}
                className="text-danger flex-shrink-0 mt-0.5"
              />
              <div className="min-w-0 flex-1 text-[0.875rem] [&_p]:mb-1">
                {friendlyError ? (
                  <>
                    <p className="mb-1">{friendlyError}</p>
                    {/* The detail carries the help link as markdown, so it is rendered, not printed. A budget stop's has no
                        link, and its dollar amounts would read as math. */}
                    <div className="text-[0.75rem] text-text-tertiary wrap-anywhere">
                      {displayMsg.errorKind === "budget" ? (
                        <p>{errorMessage}</p>
                      ) : (
                        <ReactMarkdown remarkPlugins={REMARK_PLUGINS} components={MARKDOWN_COMPONENTS}>
                          {errorMessage}
                        </ReactMarkdown>
                      )}
                    </div>
                  </>
                ) : (
                  <ReactMarkdown
                    remarkPlugins={REMARK_PLUGINS}
                    components={MARKDOWN_COMPONENTS}
                  >
                    {errorMessage}
                  </ReactMarkdown>
                )}
              </div>
              {isLast && !isGenerating && (
                <>
                  <Button
                    variant="secondary"
                    size="dense"
                    icon={<Icon name="arrow-clockwise" size={16} />}
                    onClick={() => onRegenerate(idx)}
                  >
                    {t(displayMsg.errorKind === "budget" ? "budgetContinue" : "regenerateResponse")}
                  </Button>
                  {hasGeneratedText && onResume && (
                    <Button variant="ghost" size="dense" onClick={onResume}>
                      {t("resumeReply")}
                    </Button>
                  )}
                </>
              )}
            </div>
          ) : null,
        ]}

        {showsTailMark(steps, isGenerating, isLast) && <WorkingStatus language={settings.language} />}
      </div>

      {isLast && !isFailed && <TaskChip chatId={chatId} t={t} />}

      {!isFailed && (displayMsg.stopped || msg.interrupted || displayMsg.cut || displayMsg.ending) && (
        <div role="status" className="mt-2 flex flex-wrap items-center gap-2 text-[0.75rem] text-text-secondary">
          <span>{t(msg.interrupted ? "replyInterrupted" : displayMsg.ending ? ENDING_KEYS[displayMsg.ending] : displayMsg.cut ? "replyCutOff" : "replyStopped")}</span>
          {isLast && !isGenerating && onResume && displayMsg.ending !== "nothing" && (
            <Button variant="ghost" size="dense" onClick={onResume}>
              {msg.interrupted ? t("resumeReply") : t("continueGenerating")}
            </Button>
          )}
        </div>
      )}

      {(!isFailed || totalVersions > 1 || hasGeneratedText) && (
        <TurnActions
          idx={idx}
          text={text}
          isGenerating={isGenerating}
          isLast={isLast}
          copiedIndex={copiedIndex}
          copyToClipboard={copyToClipboard}
          onRegenerate={onRegenerate}
          onSwitchVersion={onSwitchVersion}
          totalVersions={totalVersions}
          currentVersionIndex={currentVersionIndex}
          onFork={onFork}
          forkDisabled={forkDisabled}
          metrics={displayMsg.metrics}
          showMetrics={settings.showMetrics}
          chatId={chatId}
          isFailed={isFailed}
          onDraftSkill={skillOffer && !draftingSkill ? () => setDraftingSkill(true) : undefined}
          t={t}
        />
      )}

      {skillOffer && draftingSkill && <SkillDraftCard msg={skillOffer} t={t} onClose={() => setDraftingSkill(false)} />}

      {msg.fold && <FoldLine fold={msg.fold} t={t} />}

      <Lightbox
        open={Boolean(previewFile)}
        src={previewFile?.content}
        alt={previewFile?.name}
        onClose={() => setPreviewFile(null)}
      />
      {steps.filter((step) => step.id === viewedSubagent).map((step) => (
        <SubagentChat key={step.id} step={step} onClose={() => setViewedSubagent(null)} onApproval={onApproval} onRevert={onRevert} t={t} />
      ))}
    </OpenSubagentContext.Provider>
    </TurnSettingsContext.Provider>
    </CitationContext.Provider>
  );
}
export default AssistantTurn;
