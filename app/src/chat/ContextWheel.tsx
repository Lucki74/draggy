import { useEffect, useRef, useState } from "react";
import { AnimatePresence, motion } from "framer-motion";
import { Icon } from "../ui";
import { formatTokenCount } from "../agent/contextBreakdown";
import type { ContextRow, ContextWindowView } from "../agent/contextBreakdown";
import { CONTEXT_COLORS, formatPercent, toneFor } from "./contextView";

interface ContextWheelProps {
  view: ContextWindowView;
  t: (key: string) => string;
  /** Folds the older conversation into notes now. Absent when there is nothing to fold. */
  onCompact?: () => void;
  /** A fold is running in this conversation. */
  compacting?: boolean;
  /** Opens this chat's usage in the side pane. */
  onOpenUsage?: () => void;
}

const LABEL_KEYS: Record<ContextRow["id"], string> = {
  messages: "contextMessages",
  system: "contextSystem",
  tools: "contextTools",
  memory: "contextMemory",
  skills: "contextSkills",
  loadedSkills: "contextLoadedSkills",
  summary: "contextSummary",
  draft: "contextDraft",
  free: "contextFree",
};

/** The skills whose instructions are in the window, each with what it costs when that was measured. */
function LoadedSkillList({ skills }: { skills: ContextWindowView["details"]["loadedSkills"] }) {
  return (
    <ul className="mt-1 ms-[18px] space-y-1 border-s border-rule ps-2">
      {skills.map((skill) => (
        <li key={skill.id} className="flex items-center gap-2 text-[0.75rem]">
          <span className="flex-1 truncate font-mono">{skill.name}</span>
          {skill.tokens !== null && (
            <span className="tabular-nums text-text-secondary">{formatTokenCount(skill.tokens)}</span>
          )}
        </li>
      ))}
    </ul>
  );
}

const SIZE = 20;
const STROKE = 2.5;
const RADIUS = (SIZE - STROKE) / 2;
const CIRCUMFERENCE = 2 * Math.PI * RADIUS;

/** Context use as a ring beside the model picker. Opened, it breaks the window down: conversation,
 * instructions, tools, memory, and what is left. */
export default function ContextWheel({ view, t, onCompact, compacting, onOpenUsage }: ContextWheelProps) {
  const [open, setOpen] = useState(false);
  const [expanded, setExpanded] = useState(false);
  const rootRef = useRef<HTMLDivElement>(null);

  useEffect(() => {
    if (!open) return;

    const close = (event: MouseEvent) => {
      if (rootRef.current && !rootRef.current.contains(event.target as Node)) {
        setOpen(false);
      }
    };

    document.addEventListener("mousedown", close);
    return () => document.removeEventListener("mousedown", close);
  }, [open]);

  const filled = Math.max(0, Math.min(100, view.percent));
  const tone = toneFor(view.percent);
  // "~" marks the estimate between two counts while a reply streams; a dash, nothing counted yet.
  const summary = view.measured
    ? `${view.exact ? "" : "~"}${formatTokenCount(view.usedTokens)} / ${formatTokenCount(view.windowTokens)} (${formatPercent(view.percent)})`
    : `- / ${formatTokenCount(view.windowTokens)}`;

  const parts = view.rows.filter((row) => row.id !== "free");
  const { toolCount, skillCount, loadedSkills } = view.details;

  // Tools and skills are easy to confuse in a list of parts, so each says how many it holds.
  const countFor = (id: ContextRow["id"]) =>
    id === "tools" ? toolCount : id === "skills" ? skillCount : id === "loadedSkills" ? loadedSkills.length : null;

  return (
    <div className="relative" ref={rootRef}>
      <button
        type="button"
        onClick={() => setOpen((value) => !value)}
        aria-label={`${t("contextWindow")}: ${summary}`}
        aria-expanded={open}
        title={`${t("contextWindow")}: ${summary}`}
        className="w-9 h-9 rounded-full flex items-center justify-center flex-shrink-0 hover:bg-surface-raised transition-colors"
      >
        {compacting ? (
          <Icon name="circle-notch" size={16} className="animate-spin text-text-secondary" />
        ) : (
          <svg width={SIZE} height={SIZE} viewBox={`0 0 ${SIZE} ${SIZE}`} aria-hidden="true">
            <circle
              cx={SIZE / 2}
              cy={SIZE / 2}
              r={RADIUS}
              fill="none"
              stroke="var(--rule-strong)"
              strokeWidth={STROKE}
            />
            <circle
              data-testid="context-wheel-fill"
              cx={SIZE / 2}
              cy={SIZE / 2}
              r={RADIUS}
              fill="none"
              stroke={tone}
              strokeWidth={STROKE}
              strokeLinecap="round"
              strokeDasharray={CIRCUMFERENCE}
              strokeDashoffset={CIRCUMFERENCE * (1 - filled / 100)}
              transform={`rotate(-90 ${SIZE / 2} ${SIZE / 2})`}
            />
          </svg>
        )}
      </button>

      <AnimatePresence>
        {open && (
          <motion.div
            key="context-panel"
            role="dialog"
            aria-label={t("contextWindow")}
            initial={{ opacity: 0, y: 8, scale: 0.97 }}
            animate={{ opacity: 1, y: 0, scale: 1 }}
            exit={{ opacity: 0, y: 8, scale: 0.97 }}
            transition={{ duration: 0.15 }}
            className="absolute bottom-full end-0 mb-2 w-72 rounded-md border border-rule bg-surface-base p-3 shadow-lg z-50 space-y-3"
          >
            <button
              type="button"
              onClick={() => setExpanded((value) => !value)}
              aria-expanded={expanded}
              className="w-full flex items-center gap-2 text-start"
            >
              <span className="flex-1 text-[0.8125rem] font-medium text-text-primary">{t("contextWindow")}</span>
              <span className="text-[0.75rem] tabular-nums text-text-secondary">
                {summary}
              </span>
              <Icon
                name="caret-right"
                size={12}
                mirrored
                className={`flex-shrink-0 text-text-tertiary transition-transform ${
                  expanded ? "rotate-90" : ""
                }`}
              />
            </button>

            <div
              className="flex h-1.5 w-full overflow-hidden rounded-full bg-surface-raised"
              aria-hidden="true"
            >
              {parts.map((row) => (
                <div
                  key={row.id}
                  className="h-full"
                  style={{
                    width: `${Math.max(row.percent, row.tokens > 0 ? 0.6 : 0)}%`,
                    backgroundColor: CONTEXT_COLORS[row.id],
                  }}
                />
              ))}
            </div>

            {!expanded && loadedSkills.length > 0 && (
              <p className="flex items-center gap-1.5 text-[0.75rem] text-text-secondary">
                <span
                  className="w-2 h-2 rounded-[2px] flex-shrink-0"
                  style={{ backgroundColor: CONTEXT_COLORS.loadedSkills }}
                />
                <span className="truncate">
                  <span className="font-medium">{t("contextLoadedSkills")}:</span>{" "}
                  {loadedSkills.map((skill) => skill.name).join(", ")}
                </span>
              </p>
            )}

            {expanded && (
              <ul className="space-y-1.5 pt-0.5">
                {view.rows.map((row) => {
                  const count = countFor(row.id);

                  return (
                    <li key={row.id}>
                      <div className="flex items-center gap-2 text-[0.75rem] text-text-primary">
                        <span
                          className="w-2.5 h-2.5 rounded-[3px] flex-shrink-0"
                          style={
                            row.id === "free"
                              ? { border: "1px solid var(--rule-strong)" }
                              : { backgroundColor: CONTEXT_COLORS[row.id] }
                          }
                        />
                        <span className="flex-1">
                          {t(LABEL_KEYS[row.id])}
                          {count !== null && (
                            <span className="ms-1 font-normal tabular-nums text-text-secondary">
                              · {count}
                            </span>
                          )}
                        </span>
                        <span className="tabular-nums text-text-secondary">
                          {formatTokenCount(row.tokens)}
                        </span>
                        <span className="w-11 text-end tabular-nums font-medium">
                          {formatPercent(row.percent)}
                        </span>
                      </div>

                      {row.id === "loadedSkills" && loadedSkills.length > 0 && (
                        <LoadedSkillList skills={loadedSkills} />
                      )}
                    </li>
                  );
                })}

                {/* Loaded skills with no measured row yet are still named, so a load never goes unseen. */}
                {loadedSkills.length > 0 && !view.rows.some((row) => row.id === "loadedSkills") && (
                  <li>
                    <div className="flex items-center gap-2 text-[0.75rem] text-text-primary">
                      <span
                        className="w-2.5 h-2.5 rounded-[3px] flex-shrink-0"
                        style={{ backgroundColor: CONTEXT_COLORS.loadedSkills }}
                      />
                      <span className="flex-1">
                        {t("contextLoadedSkills")}
                        <span className="ms-1 font-normal tabular-nums text-text-secondary">
                          · {loadedSkills.length}
                        </span>
                      </span>
                    </div>
                    <LoadedSkillList skills={loadedSkills} />
                  </li>
                )}
              </ul>
            )}

            <div className="h-px w-full bg-rule" />

            <div className="flex items-center gap-2">
              <p className="flex-1 text-[0.75rem] leading-snug text-text-secondary">
                {view.compactAtTokens === null
                  ? t("compactsWindowUnknown")
                  : (view.compactSource === "limit"
                      ? t("compactsAtLimit")
                      : view.compactSource === "paid"
                      ? t("compactsAtPaidCap")
                      : t("compactsAutomatically")
                    ).replace("{count}", formatTokenCount(view.compactAtTokens))}
              </p>

              {onCompact && (
                <button
                  type="button"
                  onClick={() => {
                    setOpen(false);
                    onCompact();
                  }}
                  disabled={compacting}
                  className="flex items-center gap-1.5 h-7 px-2.5 rounded-pill text-[0.75rem] font-medium text-text-primary hover:bg-surface-raised disabled:opacity-40 transition-colors"
                >
                  <Icon name="arrows-in-simple" size={14} />
                  {t("compactNow")}
                </button>
              )}
            </div>

            {onOpenUsage && (
              <button
                type="button"
                onClick={() => {
                  setOpen(false);
                  onOpenUsage();
                }}
                className="flex w-full items-center gap-2 rounded-xs py-1 text-start text-[0.75rem] font-medium text-text-secondary transition-colors hover:text-text-primary"
              >
                <Icon name="chart-bar" size={14} />
                <span className="flex-1">{t("usageDetails")}</span>
                <Icon name="caret-right" size={12} mirrored className="text-text-tertiary" />
              </button>
            )}
          </motion.div>
        )}
      </AnimatePresence>
    </div>
  );
}
