import { Icon, type IconName } from "../ui";
import { RailContext } from "./railContext";
import { useViewOverride } from "./transcriptView";

export type RailState = "live" | "done" | "failed";

export interface RailEntry {
  key: string;
  state: RailState;
  /** Stands in the space before the line. A card has its own inside and takes the whole width. */
  icon?: IconName;
  /** Waits for an answer from the user, so a folded stretch keeps showing it. */
  waits?: boolean;
  node: React.ReactNode;
}

// While a research run goes on in the normal view, only its newest step stays on screen.
const FOCUS_KEEP = 1;

interface RailProps {
  entries: RailEntry[];
  /** Hide all but the newest steps behind a counter row. */
  focus?: boolean;
  /** The first entry stays in view above the counter row, as a research run's card does. */
  pinFirst?: boolean;
  t: (key: string) => string;
}

/** Steps one under another, each with its icon before the line. */
export function Rail({ entries, focus = false, pinFirst = false, t }: RailProps) {
  // A click on the counter shows every step until the view or focus changes.
  const [showAllOverride, setShowAllOverride] = useViewOverride(focus);
  const showAll = showAllOverride ?? false;
  const pinned = pinFirst ? 1 : 0;
  const hidden = focus && !showAll ? Math.max(0, entries.length - pinned - FOCUS_KEEP) : 0;
  if (entries.length === 0) return null;
  const gone = (index: number) => index >= pinned && index < pinned + hidden;
  const counter = (
    <div key="rail-counter" className="rail-item k-counter">
      <div className="rail-body">
        <div className="rail-pad">
          <button
            type="button"
            aria-expanded={false}
            onClick={() => setShowAllOverride(true)}
            className="flex min-h-6 items-center rounded-xs px-2 -ms-2 text-[0.8125rem] text-text-tertiary hover:bg-surface-raised hover:text-text-secondary"
          >
            {t(hidden === 1 ? "earlierSteps_one" : "earlierSteps_other").replace("{n}", String(hidden))}
          </button>
        </div>
      </div>
    </div>
  );

  return (
    <RailContext.Provider value={true}>
      <div className="rail mb-4" data-testid="work-rail">
        {entries.flatMap((entry, index) => [
          ...(hidden > 0 && index === pinned ? [counter] : []),
          <div
            key={entry.key}
            className={`rail-item is-${entry.state}${entry.icon ? "" : " k-card"}${gone(index) ? " rail-gone" : ""}`}
            inert={gone(index)}
          >
            {entry.icon && (
              <span aria-hidden="true" className="rail-icon">
                <Icon name={entry.state === "failed" ? "x" : entry.icon} size={15} />
              </span>
            )}
            <div className="rail-body">
              <div className="rail-pad">{entry.node}</div>
            </div>
          </div>,
        ])}
      </div>
    </RailContext.Provider>
  );
}
export default Rail;
