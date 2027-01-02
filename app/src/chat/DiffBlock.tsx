import { useContext, useMemo, useState } from "react";
import { describeDiff, diffLines } from "./diff";
import type { DiffLine } from "./diff";
import { leadingSpaces } from "./railContext";
import { OpenDiffContext } from "./openDiffContext";
import InView from "./InView";
import { createViewWatcher, ViewWatcherContext } from "./viewWatcher";

interface DiffBlockProps {
  before: string;
  after: string;
  filePath?: string;
  /** Inside a card that already names the file: no frame and no header of its own. */
  bare?: boolean;
  /** On the card that asks before the change is made: fewer lines at first, but every line on request. `numbered` is
   * false when the lines were not found in the file, so nobody knows their numbers. */
  asked?: { numbered: boolean };
  t: (key: string) => string;
}

/** How many lines are shown before the block asks to be opened up. */
const PREVIEW_LINES = 14;
const ASKED_LINES = 8;
/** Lines of an asked change that come on the page together, and how tall one is before it was measured, in pixels. */
const CHUNK_LINES = 50;
const LINE_HEIGHT = 20;

const TINTS: Record<DiffLine["kind"], string> = {
  added: "bg-[color-mix(in_srgb,var(--ok)_10%,transparent)] text-text-primary [&>span:nth-child(3)]:text-ok",
  removed: "bg-[color-mix(in_srgb,var(--danger)_10%,transparent)] text-text-primary [&>span:nth-child(3)]:text-danger",
  context: "text-text-secondary",
};

const MARKS: Record<DiffLine["kind"], string> = {
  added: "+",
  removed: "-",
  context: " ",
};

type Row = DiffLine | { gap: number };

function DiffRow({ row, numbered }: { row: Row; numbered: boolean }) {
  if ("gap" in row) {
    return <div className="px-3 py-0.5 font-mono text-[0.75rem] text-text-tertiary border-y border-rule">{row.gap > 0 ? `… ${row.gap}` : "…"}</div>;
  }
  const numberAt = (line: number | null) => (line === null || !numbered ? "" : line + 1);
  const numberClass = numbered ? "w-10 flex-shrink-0 select-none pe-2 text-end text-text-tertiary" : null;
  return (
    <div className={`flex font-mono text-[0.75rem] leading-5 ${TINTS[row.kind]}`}>
      <span className={numberClass ?? "hidden"}>{numberAt(row.before)}</span>
      <span className={numberClass ?? "w-3 flex-shrink-0"}>{numberAt(row.after)}</span>
      <span className="flex-shrink-0 select-none pe-2">{MARKS[row.kind]}</span>
      <span className="code-line min-w-0 flex-1 pe-3" style={{ "--ind": leadingSpaces(row.text) } as React.CSSProperties}>
        {row.text || " "}
      </span>
    </div>
  );
}

/** Every line of a change, however long, with only those near the view on the page: 20,000 at once stopped the window. */
function EveryRow({ rows, numbered }: { rows: Row[]; numbered: boolean }) {
  const [watcher] = useState(() => createViewWatcher({ root: "[data-asked-lines]", margin: 600 }));
  const chunks = Array.from({ length: Math.ceil(rows.length / CHUNK_LINES) }, (_, chunk) => rows.slice(chunk * CHUNK_LINES, (chunk + 1) * CHUNK_LINES));
  return (
    <ViewWatcherContext.Provider value={watcher}>
      {chunks.map((chunk, index) => (
        <InView key={index} startsInView={index === 0} estimatedHeight={chunk.length * LINE_HEIGHT}>
          {chunk.map((row, at) => (
            <DiffRow key={at} row={row} numbered={numbered} />
          ))}
        </InView>
      ))}
    </ViewWatcherContext.Provider>
  );
}

/** What an edit did, in the usual diff shape. Never the whole file: the change should be checkable
 * at a glance, and larger ones can be opened. */
export default function DiffBlock({ before, after, filePath, bare = false, asked, t }: DiffBlockProps) {
  const openDiff = useContext(OpenDiffContext);
  // The diff pane shows changes that were made, so an asked one has nothing to open there.
  const onOpenDiff = asked ? null : openDiff;
  const every = asked !== undefined;
  const diff = useMemo(() => diffLines(before, after, every), [before, after, every]);
  const [open, setOpen] = useState(false);

  if (diff.tooBig) {
    return (
      <p className="mt-1 text-[0.75rem] text-text-secondary">
        {t("diffTooBig").replace("{before}", String(diff.removed)).replace("{after}", String(diff.added))}
      </p>
    );
  }

  if (diff.hunks.length === 0) return null;

  // In a card: a sign column and the text, each hunk under its own @@ line.
  if (bare) {
    const start = (lines: DiffLine[], side: "before" | "after") => (lines.find((line) => line[side] !== null)?.[side] ?? 0) + 1;
    return (
      <div dir="ltr" className="max-h-[420px] overflow-y-auto overflow-x-hidden py-1.5 font-mono text-[0.75rem] leading-[1.1875rem]">
        {diff.hunks.map((hunk, index) => (
          <div key={index}>
            <div className="grid grid-cols-[2ch_1fr] px-3 text-text-tertiary">
              <span />
              <span>{`@@ -${start(hunk.lines, "before")} +${start(hunk.lines, "after")} @@`}</span>
            </div>
            {hunk.lines.map((row, rowIndex) => (
              <div
                key={rowIndex}
                className={`grid grid-cols-[2ch_1fr] px-3 ${row.kind === "added" ? "bg-[color-mix(in_srgb,var(--ok)_12%,transparent)] text-text-primary" : row.kind === "removed" ? "bg-[color-mix(in_srgb,var(--danger)_11%,transparent)] text-text-secondary" : "text-text-secondary"}`}
              >
                <span className="select-none">{MARKS[row.kind]}</span>
                <span className="code-line min-w-0" style={{ "--ind": leadingSpaces(row.text) } as React.CSSProperties}>
                  {row.text || " "}
                </span>
              </div>
            ))}
          </div>
        ))}
      </div>
    );
  }

  const rows: Row[] = diff.hunks.flatMap<Row>((hunk, index) =>
    hunk.skipped > 0 || index > 0
      ? [{ gap: hunk.skipped }, ...hunk.lines]
      : hunk.lines,
  );

  const preview = asked ? ASKED_LINES : PREVIEW_LINES;
  const shown = open ? rows : rows.slice(0, preview);
  const more = rows.length > preview;
  const numbered = asked?.numbered ?? true;

  return (
    <div dir="ltr" className={bare ? "" : "mt-1 overflow-hidden rounded-sm border border-rule bg-surface-base"}>
      {!bare && <div className="flex items-center justify-between h-8 px-3 border-b border-rule">
        <span className="text-[0.75rem] text-text-secondary">
          {describeDiff(diff)}
        </span>
        {onOpenDiff && (
          <button
            type="button"
            onClick={() => onOpenDiff(filePath)}
            className="text-[0.6875rem] text-text-secondary hover:text-text-primary hover:underline underline-offset-2"
          >
            {t("openInDiff")}
          </button>
        )}
      </div>}

      <div data-asked-lines={asked && ""} tabIndex={asked && open ? 0 : undefined} className={`overflow-y-auto overflow-x-hidden py-1 ${asked ? "max-h-60 outline-none focus-visible:ring-2 focus-visible:ring-inset focus-visible:ring-focus" : "max-h-[420px]"}`}>
        {asked && open ? <EveryRow rows={rows} numbered={numbered} /> : shown.map((row, index) => <DiffRow key={index} row={row} numbered={numbered} />)}
      </div>

      {(more || (bare && onOpenDiff)) && (
        <div className="flex h-8 items-center border-t border-rule">
          {more && (
            <button
              type="button"
              onClick={() => setOpen((cur) => !cur)}
              className="h-full flex-1 px-3 text-start text-[0.75rem] text-text-secondary hover:text-text-primary hover:bg-surface-raised cursor-pointer"
            >
              {open ? t("showFewerLines") : t("showMoreLines")}
            </button>
          )}
          {bare && onOpenDiff && (
            <button
              type="button"
              onClick={() => onOpenDiff(filePath)}
              className="ms-auto h-full px-3 text-[0.75rem] text-text-secondary hover:text-text-primary hover:underline underline-offset-2"
            >
              {t("openInDiff")}
            </button>
          )}
        </div>
      )}
    </div>
  );
}
