import { useEffect, useMemo, useRef, useState, type ReactNode } from "react";
import type { GitFileChange } from "../types";
import { uiLocale } from "../i18n";
import { changedLines, DRAWN_LINES, firstLines, lineCount, LONG_FILE_LINES, patchOf } from "./changes";
import { SplitDiffView } from "./SplitDiffView";
import { UnifiedDiffView } from "./UnifiedDiffView";

interface FileChangesProps {
  change: GitFileChange;
  split: boolean;
  /** Reads this file by itself. Resolves to null when even then there is no text to show. */
  load: (change: GitFileChange) => Promise<string | null>;
  t: (key: string) => string;
}

const inWords = (count: number) => count.toLocaleString(uiLocale());

/** What one read of a change gave. It counts only for the change it was made for. */
interface Loaded {
  change: GitFileChange;
  diff: string | null;
}

/** True once the element has come near the visible part of its list, and from then on. */
function useNear() {
  const ref = useRef<HTMLDivElement>(null);
  const [near, setNear] = useState(() => typeof IntersectionObserver === "undefined");
  useEffect(() => {
    const node = ref.current;
    if (near || !node) return;
    const observer = new IntersectionObserver((entries) => entries.some((entry) => entry.isIntersecting) && setNear(true), {
      rootMargin: "600px",
    });
    observer.observe(node);
    return () => observer.disconnect();
  }, [near]);
  return { ref, near };
}

function Note({ children }: { children: ReactNode }) {
  return <div className="px-4 py-3 flex flex-wrap items-center gap-x-3 gap-y-1 text-xs text-text-tertiary">{children}</div>;
}

const LINK = "text-text-secondary underline underline-offset-2 hover:text-text-primary";

/** One file's changed lines. A text that did not come with the list is read when it comes into view, a long one when asked. */
export function FileChanges({ change, split, load, t }: FileChangesProps) {
  const { ref, near } = useNear();
  const [asked, setAsked] = useState(false);
  const [loaded, setLoaded] = useState<Loaded | null>(null);
  const [drawn, setDrawn] = useState(DRAWN_LINES);

  const missing = change.diff === undefined && !change.binary;
  const waits = missing && !asked && changedLines(change) > LONG_FILE_LINES;
  const reads = near && missing && !waits;
  useEffect(() => {
    if (!reads) return;
    let live = true;
    void load(change).then((diff) => live && setLoaded({ change, diff }));
    return () => {
      live = false;
    };
  }, [reads, change, load]);

  const own = loaded?.change === change ? loaded : null;
  const diff = change.diff ?? own?.diff;
  const whole = useMemo(() => (near && diff ? patchOf(change, diff) : null), [near, change, diff]);
  const shown = useMemo(() => whole && firstLines(whole, drawn), [whole, drawn]);
  const rest = whole ? lineCount(whole) - drawn : 0;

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
    if (missing && !own) return <Note>{t("loading")}</Note>;
    if (own?.diff === null) return <Note>{t("reviewTooLong")}</Note>;
    if (!shown || shown.hunks.length === 0) {
      const [before, after] = change.modes ?? [];
      return <Note>{after ? t("reviewModes").replace("{before}", before ?? "").replace("{after}", after) : t("gitNoDiff")}</Note>;
    }
    // A file with one side has nothing to put beside it.
    const View = split && !shown.created && !shown.deleted ? SplitDiffView : UnifiedDiffView;
    return (
      <>
        <View fileDiff={shown} />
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

  return (
    <div ref={ref} className="border-t border-rule bg-surface-canvas">
      {near ? body() : <Note>{t("loading")}</Note>}
    </div>
  );
}
