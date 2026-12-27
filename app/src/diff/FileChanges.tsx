import { useCallback, useEffect, useMemo, useState, type ReactNode } from "react";
import InView from "../chat/InView";
import { uiLocale } from "../i18n";
import type { GitFileChange } from "../types";
import { changedLines, DRAWN_LINES, firstLines, lineCount, LONG_FILE_LINES, patchOf } from "./changes";
import type { ParsedFileDiff } from "./diffParser";

interface FileChangesProps {
  change: GitFileChange;
  /** Reads this file by itself. Resolves to null when even then there is no text to show. */
  load: (change: GitFileChange) => Promise<string | null>;
  /** Draws the lines, or the first of them when there are very many. */
  children: (file: ParsedFileDiff) => ReactNode;
  t: (key: string) => string;
}

/** What reading a change by itself gave. It counts only for the change it was read for. */
interface Loaded {
  change: GitFileChange;
  diff: string | null;
}

const LINE_HEIGHT = 20;
const LINK = "text-text-secondary underline underline-offset-2 hover:text-text-primary";
const inWords = (count: number) => count.toLocaleString(uiLocale());

function Note({ children }: { children: ReactNode }) {
  return <div className="px-4 py-3 flex flex-wrap items-center gap-x-3 gap-y-1 text-xs text-text-tertiary">{children}</div>;
}

/** Stands where the lines will be, and asks for them once it is drawn. */
function Waiting({ onDrawn, t }: { onDrawn: () => void; t: (key: string) => string }) {
  useEffect(onDrawn, [onDrawn]);
  return <Note>{t("loading")}</Note>;
}

/** One file's changed lines. A text that did not come with the list is read when it comes into view, a long one when asked. */
export function FileChanges({ change, load, children, t }: FileChangesProps) {
  const [asked, setAsked] = useState(false);
  const [loaded, setLoaded] = useState<Loaded | null>(null);
  const [drawn, setDrawn] = useState(DRAWN_LINES);

  const read = useCallback(() => void load(change).then((text) => setLoaded({ change, diff: text })), [change, load]);
  const diff = change.binary ? "" : (change.diff ?? (loaded?.change === change ? loaded.diff : undefined));
  const whole = useMemo(() => (diff ? patchOf(change, diff) : null), [change, diff]);
  const shown = useMemo(() => whole && firstLines(whole, drawn), [whole, drawn]);

  const waits = diff === undefined && !asked && changedLines(change) > LONG_FILE_LINES;

  const body = () => {
    if (waits) {
      return (
        <Note>
          {t("reviewLongFile").replace("{count}", inWords(changedLines(change)))}
          <button type="button" className={LINK} onClick={() => setAsked(true)}>
            {t("reviewShowLines")}
          </button>
        </Note>
      );
    }
    if (diff === undefined) return <Waiting onDrawn={read} t={t} />;
    if (diff === null) return <Note>{t("reviewTooLong")}</Note>;
    if (!whole || !shown || shown.hunks.length === 0) {
      const [before, after] = change.modes ?? [];
      return <Note>{before && after ? t("reviewModes").replace("{before}", before).replace("{after}", after) : t("gitNoDiff")}</Note>;
    }
    const rest = lineCount(whole) - drawn;
    return (
      <>
        {children(shown)}
        {rest > 0 && (
          <Note>
            <button type="button" className={LINK} onClick={() => setDrawn(drawn + DRAWN_LINES)}>
              {t("reviewMoreLines").replace("{count}", inWords(Math.min(rest, DRAWN_LINES)))}
            </button>
          </Note>
        )}
      </>
    );
  };

  const lines = waits ? 2 : Math.min(changedLines(change), DRAWN_LINES);
  return <InView estimatedHeight={lines * LINE_HEIGHT}>{body()}</InView>;
}
