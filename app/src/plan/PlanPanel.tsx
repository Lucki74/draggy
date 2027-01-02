import { useState } from "react";
import { Button } from "../ui/Button";
import { IconButton } from "../ui/IconButton";
import { Icon, type IconName } from "../ui/icons/Icon";
import {
  addItem,
  editItem,
  followStep,
  isFinished,
  MAX_PLAN_ITEMS,
  moveItem,
  planProgress,
  removeItem,
  toggleItem,
} from "./plan";
import type { PlanItem, PlanStatus } from "./plan";
import { composing, modHeld } from "../ui/shortcuts";

interface PlanPanelProps {
  /** The chat the plan belongs to. */
  chatId: string | null;
  items: PlanItem[];
  onChange: (items: PlanItem[]) => void;
  /** Sends the model back to work on a plan it did not finish. */
  onContinue?: () => void;
  running: boolean;
  t: (key: string) => string;
  hideHeader?: boolean;
  /** Plan mode: the model wrote a plan and stopped, so the user reviews it before anything changes. */
  awaitingReview?: boolean;
  onProceed?: () => void;
  onComment?: (text: string) => void;
}

const STATUS: Record<PlanStatus, { icon: IconName; label: string; tone: string }> = {
  todo: { icon: "circle", label: "planStatusTodo", tone: "text-text-tertiary" },
  doing: { icon: "circle-half", label: "planStatusDoing", tone: "text-text-primary" },
  done: { icon: "check-circle", label: "planStatusDone", tone: "text-ok" },
};

/** The plan on show. Each step keeps its key while the model writes the plan again, so its field stays. */
interface Shown {
  chatId: string | null;
  items: PlanItem[];
  keys: number[];
  nextKey: number;
}

/** The words typed over a step and not saved yet. `at` is where the step stands, or last stood. */
interface Edit {
  key: number;
  at: number;
  text: string;
}

function follow(shown: Shown, chatId: string | null, items: PlanItem[]): Shown {
  const kept = new Map<number, number>();
  if (shown.chatId === chatId) {
    shown.items.forEach((_, index) => {
      const at = followStep(shown.items, items, index);
      if (at !== null) kept.set(at, shown.keys[index]);
    });
  }
  let { nextKey } = shown;
  return { chatId, items, keys: items.map((_, at) => kept.get(at) ?? nextKey++), nextKey };
}

/** One step's text. Reads as plain text and only looks like a field while it has focus. */
function StepText({
  value,
  status,
  onType,
  onCommit,
  onCancel,
  label,
}: {
  value: string;
  status?: PlanStatus;
  onType: (text: string) => void;
  onCommit: () => void;
  onCancel: () => void;
  label: string;
}) {
  return (
    <input
      value={value}
      onChange={(event) => onType(event.target.value)}
      onBlur={onCommit}
      onKeyDown={(event) => {
        if (composing(event)) return;
        if (event.key === "Enter") event.currentTarget.blur();
        if (event.key === "Escape") {
          // Taken here, or it would stop the running answer too.
          event.preventDefault();
          event.stopPropagation();
          onCancel();
          requestAnimationFrame(() => (event.target as HTMLInputElement).blur());
        }
      }}
      aria-label={label}
      className={`min-w-0 flex-1 rounded-md border border-transparent bg-transparent px-1.5 py-0.5 text-[0.8125rem] leading-5 outline-none transition-colors focus:border-rule-control focus:bg-surface-base ${
        status === "done"
          ? "text-text-tertiary line-through focus:no-underline"
          : status === "doing"
            ? "font-medium text-text-primary"
            : "text-text-secondary"
      }`}
    />
  );
}

/** The model's plan and progress. The user can tick, reword, add, remove and reorder while it
 * works, and the loop is told on its next pass. */
export default function PlanPanel({
  chatId,
  items,
  onChange,
  onContinue,
  running,
  t,
  hideHeader = false,
  awaitingReview = false,
  onProceed,
  onComment,
}: PlanPanelProps) {
  const [draft, setDraft] = useState("");
  const [comment, setComment] = useState("");

  const [stored, setShown] = useState<Shown>(() => ({ chatId, items, keys: items.map((_, at) => at), nextKey: items.length }));
  const [storedEdit, setEdit] = useState<Edit | null>(null);
  let shown = stored;
  let edit = storedEdit;
  if (stored.items !== items || stored.chatId !== chatId) {
    shown = follow(stored, chatId, items);
    setShown(shown);
    if (edit) {
      const at = shown.keys.indexOf(edit.key);
      edit = stored.chatId !== chatId ? null : at === -1 ? edit : { ...edit, at };
      setEdit(edit);
    }
  }

  const rows: { key: number; item: PlanItem | null }[] = items.map((item, at) => ({ key: shown.keys[at], item }));
  // The model removed the step being changed. Its field stays until the user is done with it.
  if (edit && !shown.keys.includes(edit.key)) rows.splice(edit.at, 0, { key: edit.key, item: null });

  const commitEdit = (key: number, item: PlanItem | null) => {
    if (edit?.key !== key) return;
    const { text } = edit;
    setEdit(null);
    if (item) {
      const next = editItem(items, item.id, text);
      if (next !== items) onChange(next);
    } else if (text.trim()) {
      // Only the user puts a removed step back, so its words wait in the field for a new one.
      setDraft((waiting) => (waiting.trim() ? `${waiting} ${text}` : text));
    }
  };

  const finished = isFinished(items);
  const full = items.length >= MAX_PLAN_ITEMS;
  const reviewing = awaitingReview && !running && items.length > 0 && !finished;

  const submit = () => {
    const next = addItem(items, draft);
    if (next !== items) {
      onChange(next);
      setDraft("");
    }
  };

  const sendComment = () => {
    if (!comment.trim()) return;
    onComment?.(comment.trim());
    setComment("");
  };

  return (
    <div className="flex h-full flex-col bg-surface-canvas">
      {!hideHeader && (
        <div className="flex h-9 items-center justify-between gap-2 border-b border-rule px-3">
          <span className="text-[0.75rem] font-medium text-text-secondary">{t("plan")}</span>
          <span className="text-[0.75rem] tabular-nums text-text-tertiary">{planProgress(items, t)}</span>
        </div>
      )}

      <ul className="flex-1 overflow-y-auto px-2 py-1.5">
        {rows.map(({ key, item }, index) => {
          const words = (
            <StepText
              value={edit?.key === key ? edit.text : (item?.text ?? "")}
              status={item?.status}
              label={t("editStep")}
              onType={(text) => setEdit({ key, at: index, text })}
              onCommit={() => commitEdit(key, item)}
              onCancel={() => setEdit(null)}
            />
          );
          if (!item) {
            return (
              <li key={key} className="flex min-h-8 items-center gap-1 rounded-md">
                <span className="size-7 flex-shrink-0" />
                {words}
                <span role="status" className="flex-shrink-0 pe-1 text-[0.6875rem] text-text-tertiary">
                  {t("planStepGone")}
                </span>
              </li>
            );
          }
          const status = STATUS[item.status];
          return (
            <li key={key} className="group/step flex min-h-8 items-center gap-1 rounded-md hover:bg-surface-raised/60">
              <button
                type="button"
                onClick={() => onChange(toggleItem(items, item.id))}
                aria-label={`${item.text}, ${t(status.label)}`}
                aria-pressed={item.status === "done"}
                title={t(status.label)}
                className={`flex size-7 flex-shrink-0 items-center justify-center rounded-md ${status.tone} hover:text-text-primary focus-visible:outline focus-visible:outline-2 focus-visible:outline-focus`}
              >
                <Icon name={status.icon} size={16} filled={item.status === "done"} />
              </button>

              {words}

              {item.status === "doing" && (
                <span className="flex-shrink-0 pe-1 text-[0.6875rem] text-text-tertiary group-hover/step:hidden group-focus-within/step:hidden">
                  {t(status.label)}
                </span>
              )}

              <span className="hidden flex-shrink-0 group-hover/step:flex group-focus-within/step:flex">
                <IconButton
                  name="arrow-up"
                  size="sm"
                  label={t("moveUp")}
                  disabled={index === 0}
                  onClick={() => onChange(moveItem(items, item.id, -1))}
                />
                <IconButton
                  name="arrow-down"
                  size="sm"
                  label={t("moveDown")}
                  disabled={index === items.length - 1}
                  onClick={() => onChange(moveItem(items, item.id, 1))}
                />
                <IconButton name="x" size="sm" label={t("removeStep")} onClick={() => onChange(removeItem(items, item.id))} />
              </span>
            </li>
          );
        })}
      </ul>

      <div className="flex items-center gap-1 border-t border-rule px-2 py-1.5">
        <input
          value={full ? "" : draft}
          disabled={full}
          onChange={(event) => setDraft(event.target.value)}
          onKeyDown={(event) => {
            if (composing(event)) return;
            if (event.key === "Enter") submit();
          }}
          placeholder={full ? t("planFull").replace("{count}", String(MAX_PLAN_ITEMS)) : t("addStep")}
          aria-label={t("addStep")}
          className="min-w-0 flex-1 rounded-md border border-transparent bg-transparent px-1.5 py-1 text-[0.8125rem] text-text-primary outline-none placeholder:text-text-tertiary focus:border-rule-control focus:bg-surface-base"
        />
        <IconButton name="plus" size="dense" label={t("addStep")} disabled={full} onClick={submit} />
      </div>

      {reviewing && (
        <div className="flex flex-col gap-2 border-t border-rule bg-surface-base p-3">
          <p className="text-[0.75rem] leading-5 text-text-secondary">{t("planReviewHint")}</p>
          <textarea
            value={comment}
            onChange={(event) => setComment(event.target.value)}
            onKeyDown={(event) => {
              if (event.key === "Enter" && modHeld(event)) sendComment();
            }}
            rows={2}
            placeholder={t("planComment")}
            aria-label={t("planComment")}
            className="w-full resize-none rounded-md border border-rule-control bg-surface-canvas px-2 py-1.5 text-[0.8125rem] text-text-primary outline-none placeholder:text-text-tertiary focus:border-focus"
          />
          <div className="flex justify-end gap-2">
            <Button variant="secondary" size="dense" disabled={!comment.trim()} onClick={sendComment}>
              {t("planSendComment")}
            </Button>
            <Button size="dense" icon={<Icon name="play" size={16} />} onClick={onProceed}>
              {t("planProceed")}
            </Button>
          </div>
        </div>
      )}

      {!reviewing && !running && !finished && onContinue && (
        <div className="border-t border-rule p-2">
          <Button variant="ghost" size="dense" className="w-full" icon={<Icon name="play" size={16} />} onClick={onContinue}>
            {t("continuePlan")}
          </Button>
        </div>
      )}
    </div>
  );
}
