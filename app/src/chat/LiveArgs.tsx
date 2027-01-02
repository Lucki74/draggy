import { useContext, useEffect, useLayoutEffect, useRef, useState } from "react";
import { hostnameOf } from "../utils";
import type { SearchStep } from "../types";
import { AnswerAwaitedContext } from "./askPlace";
import { StepLine } from "./StepLine";
import { advanceReveal, type RevealState } from "./streamReveal";
import { useRow } from "./transcriptView";

/** A value longer than this, or with a line break, goes in the box under the line. */
const SHORT_VALUE = 80;
/** A burst that has not finished showing after this long is shown whole. */
const REPLAY_CAP_MS = 600;

/** The text of a streamed value as it should read now: revealed word by word, whole once it is done. */
function useRevealed(text: string, live: boolean): string {
  const [position, setPosition] = useState(live ? 0 : text.length);
  const state = useRef<RevealState>({ position: live ? 0 : text.length, budget: 0 });

  useEffect(() => {
    if (!live) return;
    let frame = 0;
    let last = performance.now();
    const startedAt = last;
    const tick = (now: number) => {
      const elapsed = Math.min(64, now - last);
      last = now;
      const next: RevealState =
        now - startedAt > REPLAY_CAP_MS
          ? { position: text.length, budget: 0 }
          : advanceReveal(text, state.current, elapsed, true);
      state.current = next;
      setPosition(next.position);
      if (next.position < text.length) frame = requestAnimationFrame(tick);
    };
    frame = requestAnimationFrame(tick);
    return () => cancelAnimationFrame(frame);
  }, [text, live]);

  // A value that is no longer live is shown whole at once.
  if (!live) return text;
  return text.slice(0, Math.min(position, text.length));
}

/** A long value in a fixed-height box that follows its newest line, unless the reader scrolled up. */
/** `full` sizes a finished file like its preview: up to 320px, no shorter than its text. `fromTop` is for text to read
 * from its start, not to follow. */
export function TailBox({ text, open, full = false, fromTop = false }: { text: string; open: boolean; full?: boolean; fromTop?: boolean }) {
  const box = useRef<HTMLDivElement>(null);
  const pinned = useRef(true);

  useLayoutEffect(() => {
    const el = box.current;
    if (el && pinned.current) el.scrollTop = fromTop ? 0 : el.scrollHeight;
  }, [text, fromTop]);

  return (
    <div
      ref={box}
      data-testid="live-args-tail"
      data-open={open ? "true" : "false"}
      onScroll={(event) => {
        const el = event.currentTarget;
        pinned.current = el.scrollHeight - el.scrollTop - el.clientHeight < 8;
      }}
      className={`live-args-tail mt-1.5 ${full ? "max-h-[320px]" : "h-[164px]"} overflow-y-auto overflow-x-hidden rounded-[8px] border border-rule bg-surface-base px-3 py-2.5 font-mono text-[0.78125rem] leading-[1.6] text-text-secondary whitespace-pre-wrap break-words ${open ? "live-args-fade" : ""}`}
    >
      {text}
    </div>
  );
}

/** The words each tool's own step opens with while it runs, so the line reads the same once the call starts. */
const RUNNING_VERB = new Map([
  ["search_web", "searchingFor"],
  ["search_library", "searchingLibrary"],
  ["read_url", "readingSite"],
  ["read_file", "readingFile"],
  ["write_file", "savingFile"],
  ["edit_file", "savingFile"],
  ["create_file", "creatingFile"],
  ["run_command", "runningCommand"],
  ["use_skill", "usingSkill"],
  ["save_memory", "savingMemory"],
  ["git_diff", "gitReadingDiff"],
  ["browser_navigate", "navigatingTo"],
  ["browser_click", "bsClicking"],
  ["browser_type", "bsTyping"],
]);

type Entry = NonNullable<SearchStep["liveArgs"]>["entries"][number];

const isLong = (entry: Entry) => entry.value.length > SHORT_VALUE || entry.value.includes("\n");

function ShortValue({ entry, live }: { entry: Entry; live: boolean }) {
  return <>{useRevealed(entry.value, live && entry.open)}</>;
}

function LongValue({ entry, live }: { entry: Entry; live: boolean }) {
  return <div className="whitespace-pre-wrap break-words font-mono text-[0.75rem] leading-[1.6] text-text-secondary">{useRevealed(entry.value, live && entry.open)}</div>;
}

/** A tool call the model is still writing, as one line: the verb, then its arguments so far. */
export default function LiveArgs({ step, t }: { step: SearchStep; t: (key: string) => string }) {
  const row = useRow("step");
  const args = step.liveArgs;
  const live = !args?.complete;
  const waits = useContext(AnswerAwaitedContext) && !live;
  // A page address is not a file: it reads as the site, the way the finished step does.
  const address = args?.entries.find((entry) => entry.key === "url" && entry.kind === "string");
  const site = address && (hostnameOf(address.value).replace(/^www\./i, "") || address.value);
  const short = address ? [] : (args?.entries ?? []).filter((entry) => !isLong(entry));
  const long = address ? [] : (args?.entries ?? []).filter(isLong);
  const verb = RUNNING_VERB.get(step.tool ?? "");
  const written = site ?? (args?.invalid ? "…" : short.map((entry, index) => (
    <span key={`${index}:${entry.key}`} className="step-fade" data-kind={entry.kind}>
      {index > 0 && "  "}
      <ShortValue entry={entry} live={live} />
    </span>
  )));
  return (
    <div data-testid="live-args">
      <StepLine
        row={row}
        verb={waits ? t("askInLine") : step.tool ? t(verb ?? "callingTool") : "…"}
        target={step.tool && !verb ? <>{step.tool}{"  "}{written}</> : written}
        mono
        active={!waits}
        details={long.length > 0 ? long.map((entry, index) => <LongValue key={`${index}:${entry.key}`} entry={entry} live={live} />) : undefined}
        t={t}
      />
    </div>
  );
}
