import React, { useId, useRef, useState } from "react";
import { createPortal, flushSync } from "react-dom";
import { Icon } from "../ui/icons/Icon";
import { IconButton } from "../ui/IconButton";
import { FLOAT_CLASSES, useDismiss } from "../ui/float";
import type { GroupBy, SortBy } from "./sessionView";

interface Option<T extends string> {
  value: T;
  label: string;
}

interface Props {
  groupBy: GroupBy;
  sortBy: SortBy;
  onGroupBy: (next: GroupBy) => void;
  onSortBy: (next: SortBy) => void;
  /** False for chats, which sit in no folder. */
  byFolder?: boolean;
  t: (key: string) => string;
}

/** The sidebar's view options: one button opening Group by and Sort by, each with its choices in a
 * flyout beside the row. */
export function SessionViewMenu({ groupBy, sortBy, onGroupBy, onSortBy, byFolder = true, t }: Props) {
  const [open, setOpen] = useState(false);
  const [flyout, setFlyout] = useState<"group" | "sort" | null>(null);
  const [rect, setRect] = useState<DOMRect | null>(null);
  const id = useId();
  const anchorRef = useRef<HTMLButtonElement>(null);
  const panelRef = useRef<HTMLDivElement>(null);
  const flyoutRef = useRef<HTMLDivElement>(null);

  const close = () => {
    setOpen(false);
    setFlyout(null);
  };

  /** Puts the focus back on the row the flyout belongs to. */
  const leaveFlyout = () => panelRef.current?.querySelector<HTMLElement>("[aria-expanded=true]")?.focus();

  useDismiss(open, [anchorRef, panelRef, flyoutRef], (reason) => {
    if (reason === "escape" && flyoutRef.current?.contains(document.activeElement)) return leaveFlyout();
    close();
    if (reason === "escape") anchorRef.current?.focus();
  });

  const groupOptions: Option<GroupBy>[] = [
    { value: "date", label: t("groupDate") },
    ...(byFolder ? [{ value: "folder" as const, label: t("groupFolder") }] : []),
    { value: "status", label: t("groupStatus") },
    { value: "custom", label: t("groupCustom") },
    { value: "none", label: t("groupNone") },
  ];
  const sortOptions: Option<SortBy>[] = [
    { value: "activity", label: t("sortActivity") },
    { value: "title", label: t("sortTitle") },
  ];

  const show = (which: "group" | "sort", row: HTMLElement) => {
    setFlyout(which);
    setRect(row.getBoundingClientRect());
  };

  /** Shows a row's flyout and puts the focus on its current choice. */
  const enterFlyout = (which: "group" | "sort", row: HTMLElement) => {
    // Drawn at once: the mouse may have left the other row's flyout open.
    flushSync(() => show(which, row));
    const choice = flyoutRef.current?.querySelector<HTMLElement>("[aria-checked=true]") ?? flyoutRef.current?.querySelector("button");
    choice?.focus();
  };

  const rows = [
    { key: "group" as const, label: t("groupBy"), current: groupOptions.find((o) => o.value === groupBy)?.label },
    { key: "sort" as const, label: t("sortBy"), current: sortOptions.find((o) => o.value === sortBy)?.label },
  ];

  const onKeyDown = (event: React.KeyboardEvent<HTMLDivElement>) => {
    const inFlyout = event.currentTarget === flyoutRef.current;
    const items = [...event.currentTarget.querySelectorAll("button")];
    const at = items.indexOf(event.target as HTMLButtonElement);
    const rtl = getComputedStyle(event.currentTarget).direction === "rtl";
    if (event.key === "ArrowDown") items[(at + 1) % items.length].focus();
    else if (event.key === "ArrowUp") items[(at - 1 + items.length) % items.length].focus();
    else if (event.key === (rtl ? "ArrowRight" : "ArrowLeft") && inFlyout) leaveFlyout();
    else if (event.key === (rtl ? "ArrowLeft" : "ArrowRight") && !inFlyout) enterFlyout(rows[at].key, items[at]);
    else return;
    event.preventDefault();
  };

  return (
    <div className="relative inline-flex">
      <IconButton
        ref={anchorRef}
        name="sliders-horizontal"
        label={t("viewOptions")}
        size="sm"
        aria-expanded={open}
        aria-haspopup="menu"
        aria-controls={open ? id : undefined}
        onClick={() => (open ? close() : setOpen(true))}
      />
      {open && (
        <div
          ref={panelRef}
          onKeyDown={onKeyDown}
          id={id}
          role="menu"
          aria-label={t("viewOptions")}
          className={`${FLOAT_CLASSES} end-0 top-full mt-1.5 w-56 py-1`}
        >
          {rows.map((row) => (
            <button
              key={row.key}
              type="button"
              role="menuitem"
              aria-haspopup="menu"
              aria-expanded={flyout === row.key}
              onMouseEnter={(e) => show(row.key, e.currentTarget)}
              onFocus={(e) => show(row.key, e.currentTarget)}
              // Enter and Space arrive as a click without a press; a mouse needs no focus in the flyout.
              onClick={(e) => (e.detail === 0 ? enterFlyout : show)(row.key, e.currentTarget)}
              className={`w-full flex items-center gap-2 px-3 py-1.5 text-start outline-none hover:bg-surface-raised focus-visible:bg-surface-raised ${
                flyout === row.key ? "bg-surface-raised" : ""
              }`}
            >
              <span className="flex-1 min-w-0 truncate">{row.label}</span>
              <span className="text-text-secondary truncate max-w-24">{row.current}</span>
              <Icon name="caret-right" size={12} className="shrink-0 text-text-tertiary" />
            </button>
          ))}
        </div>
      )}
      {open &&
        flyout &&
        rect &&
        createPortal(
          <div
            ref={flyoutRef}
            onKeyDown={onKeyDown}
            role="menu"
            aria-label={flyout === "group" ? t("groupBy") : t("sortBy")}
            style={{ position: "fixed", top: rect.top - 4, left: rect.right + 6 }}
            className={`${FLOAT_CLASSES} !fixed w-48 py-1`}
          >
            {(flyout === "group" ? groupOptions : sortOptions).map((option, index) => {
              const checked = flyout === "group" ? option.value === groupBy : option.value === sortBy;
              return (
                <React.Fragment key={option.value}>
                  {flyout === "group" && index === groupOptions.length - 1 && (
                    <div role="separator" className="my-1 border-t border-rule" />
                  )}
                  <button
                    type="button"
                    role="menuitemradio"
                    aria-checked={checked}
                    onClick={() => {
                      if (flyout === "group") onGroupBy(option.value as GroupBy);
                      else onSortBy(option.value as SortBy);
                      close();
                      anchorRef.current?.focus();
                    }}
                    className="w-full flex items-center gap-2 px-3 py-1.5 text-start outline-none hover:bg-surface-raised focus-visible:bg-surface-raised"
                  >
                    <span className="flex-1 min-w-0 truncate">{option.label}</span>
                    <span className="w-4 shrink-0">{checked && <Icon name="check" size={16} />}</span>
                  </button>
                </React.Fragment>
              );
            })}
          </div>,
          document.body,
        )}
    </div>
  );
}
