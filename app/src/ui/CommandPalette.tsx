import React, { useEffect, useId, useMemo, useRef, useState, type ReactNode } from "react";
import { Icon, type IconName } from "./icons/Icon";
import Logo from "../Logo";
import { Kbd } from "./Kbd";
import { useModal } from "./modal";
import { composing } from "./shortcuts";
import { matchItems } from "./paletteSearch";

export interface PaletteItem {
  id: string;
  label: string;
  category: string;
  hint?: string;
  /** Quiet text at the end of the row: such as the project a chat is in. */
  meta?: string;
  /** Drawn in place of the icon. */
  mark?: ReactNode;
  /** A second, quieter line under the label. With a preview beside the list it is only read out. */
  detail?: ReactNode;
  /** "logo" is the Draggy mark, for what runs on Draggy's own engine. */
  icon?: IconName | "logo";
  shortcut?: string;
  /** Other names it is found by, not shown. */
  words?: string;
  onSelect: () => void;
}

export interface CommandPaletteProps {
  open: boolean;
  onClose: () => void;
  items: PaletteItem[];
  /** Shown in place of `items` until something is typed. */
  recent?: PaletteItem[];
  /** Draws what the highlighted entry holds beside the list, where the window has room for it. */
  preview?: (item: PaletteItem) => ReactNode;
  initialQuery?: string;
  /** Items found elsewhere for the current query, such as chats whose messages match. Shown last. */
  extraItems?: PaletteItem[];
  onQueryChange?: (query: string) => void;
  t: (key: string) => string;
}

/** Tall enough for the recent chats under four headings, and never past a small window's edge. Beside a preview the
 * height stays, so nothing jumps while the highlight moves. */
const LIST_HEIGHT = "max-h-[min(432px,calc(88vh-90px))]";
const LIST_HEIGHT_BESIDE = "min-[800px]:h-[min(432px,calc(88vh-90px))]";

/** Rows drawn at first, a few screens of them. Drawing every match made the first letter lag with hundreds of chats. */
const ROWS = 60;

/** Floating command palette with fuzzy search across sessions, panes, and actions.
 * Traps navigation keys, uses level 1 elevation, and registers window overlay. */
export function CommandPalette({ open, onClose, items, recent, preview, initialQuery = "", extraItems, onQueryChange, t }: CommandPaletteProps) {
  const [query, setQuery] = useState(initialQuery);
  const [selectedIndex, setSelectedIndex] = useState(0);
  const [prevOpen, setPrevOpen] = useState(open);
  const [prevQuery, setPrevQuery] = useState(query);
  const [drawn, setDrawn] = useState(ROWS);
  const listRef = useRef<HTMLDivElement>(null);
  const boxRef = useRef<HTMLDivElement>(null);
  const titleId = useId();
  const listId = useId();

  // Reset query and selected index on visibility change during render.
  if (open !== prevOpen) {
    setPrevOpen(open);
    if (open) {
      setQuery(initialQuery);
      setSelectedIndex(0);
      setDrawn(ROWS);
    }
  }

  // Reset selection index when search query changes during render.
  if (query !== prevQuery) {
    setPrevQuery(query);
    setSelectedIndex(0);
    setDrawn(ROWS);
  }

  // The arrow keys can go past what is drawn, and Up on the first row lands on the last.
  if (selectedIndex >= drawn) setDrawn(selectedIndex + ROWS);

  useEffect(() => {
    onQueryChange?.(open ? query : "");
  }, [open, query, onQueryChange]);

  useModal(open, boxRef, onClose);

  const filtered = useMemo(() => {
    if (!query.trim()) return recent?.length ? recent : items;
    const matched = matchItems(items, query);
    const shown = new Set(matched.map((item) => item.id));
    return [...matched, ...(extraItems ?? []).filter((item) => !shown.has(item.id))];
  }, [items, recent, extraItems, query]);

  useEffect(() => {
    if (!open) return;
    const onKey = (e: KeyboardEvent) => {
      if (composing(e)) return;
      if (e.key === "ArrowDown") {
        e.preventDefault();
        setSelectedIndex((prev) => (filtered.length ? (prev + 1) % filtered.length : 0));
      } else if (e.key === "ArrowUp") {
        e.preventDefault();
        setSelectedIndex((prev) => (filtered.length ? (prev - 1 + filtered.length) % filtered.length : 0));
      } else if (e.key === "Enter") {
        e.preventDefault();
        const active = filtered[selectedIndex];
        if (active) {
          active.onSelect();
          onClose();
        }
      }
    };
    window.addEventListener("keydown", onKey, true);
    return () => window.removeEventListener("keydown", onKey, true);
  }, [open, filtered, selectedIndex, onClose]);

  // Scroll active item into view.
  useEffect(() => {
    const list = listRef.current;
    if (!list) return;
    const active = list.querySelector<HTMLElement>(`[data-index="${selectedIndex}"]`);
    active?.scrollIntoView({ block: "nearest" });
  }, [selectedIndex, query]);

  if (!open) return null;

  const highlighted = filtered[selectedIndex];
  const optionId = (index: number) => `${listId}-${index}`;

  return (
    <div className="fixed inset-0 z-[100] flex items-start justify-center p-4 pt-[12vh]">
      <div className="absolute inset-0 bg-[var(--scrim)] fade-in" onClick={onClose} aria-hidden="true" />
      <div
        ref={boxRef}
        role="dialog"
        aria-modal="true"
        aria-labelledby={titleId}
        tabIndex={-1}
        className={`relative w-full max-w-[560px] ${preview ? "min-[800px]:max-w-[880px]" : ""} rounded-lg bg-surface-base shadow-elev-1 border border-rule overflow-hidden outline-none float-in`}
      >
        <span id={titleId} className="sr-only">
          {t("commandPalette")}
        </span>
        <div className="flex items-center gap-2.5 px-3.5 py-3 border-b border-rule">
          <Icon name="magnifying-glass" size={16} className="text-text-tertiary flex-shrink-0" />
          <input
            type="text"
            role="combobox"
            aria-autocomplete="list"
            aria-expanded={filtered.length > 0}
            aria-controls={filtered.length > 0 ? listId : undefined}
            aria-activedescendant={highlighted ? optionId(selectedIndex) : undefined}
            value={query}
            onChange={(e) => setQuery(e.target.value)}
            placeholder={t("commandPalettePlaceholder")}
            aria-label={t("commandPalettePlaceholder")}
            className="w-full bg-transparent text-[0.875rem] leading-5 text-text-primary placeholder:text-text-tertiary outline-none"
          />
          <Kbd>Esc</Kbd>
        </div>

        <div className="flex">
          <div
            ref={listRef}
            id={listId}
            role={filtered.length > 0 ? "listbox" : undefined}
            aria-label={filtered.length > 0 ? t("commandPalette") : undefined}
            onScroll={({ currentTarget: list }) => {
              if (drawn < filtered.length && list.scrollHeight - list.scrollTop < 3 * list.clientHeight) setDrawn(drawn + ROWS);
            }}
            className={`flex-1 min-w-0 ${LIST_HEIGHT} ${preview ? LIST_HEIGHT_BESIDE : ""} overflow-y-auto p-1.5`}
          >
            {filtered.length === 0 ? (
              <p className="px-3 py-6 text-center text-[0.8125rem] text-text-secondary">{t("noCommandsFound")}</p>
            ) : (
              filtered.slice(0, drawn).map((item, index) => {
                const isSelected = index === selectedIndex;
                const prev = filtered[index - 1];
                const showCategory = !prev || prev.category !== item.category;

                return (
                  <div key={item.id} role="presentation">
                    {showCategory && (
                      <div className="px-2.5 pt-2 pb-1 text-[0.6875rem] font-medium text-text-tertiary">
                        {item.category}
                      </div>
                    )}
                    <div
                      id={optionId(index)}
                      data-index={index}
                      role="option"
                      aria-selected={isSelected}
                      aria-setsize={filtered.length}
                      aria-posinset={index + 1}
                      onClick={() => {
                        item.onSelect();
                        onClose();
                      }}
                      // Not on enter: a list that opens under a resting mouse would move the highlight away from the first entry.
                      onMouseMove={() => setSelectedIndex(index)}
                      className={`flex items-center justify-between gap-3 px-2.5 py-2 rounded-sm cursor-pointer text-[0.8125rem] leading-5 transition-colors ${
                        isSelected ? "bg-surface-raised text-text-primary" : "text-text-secondary hover:text-text-primary"
                      }`}
                    >
                      <div className="flex items-center gap-2.5 min-w-0">
                        {item.mark ? (
                          <span className="grid size-4 flex-shrink-0 place-items-center">{item.mark}</span>
                        ) : item.icon === "logo" ? (
                          <Logo className="w-4 h-4 text-text-tertiary flex-shrink-0" />
                        ) : (
                          item.icon && <Icon name={item.icon} size={16} className="text-text-tertiary flex-shrink-0" />
                        )}
                        {item.detail ? (
                          <span className="flex min-w-0 flex-col gap-0.5">
                            <span className="truncate font-medium">{item.label}</span>
                            <span className={`flex min-w-0 ${preview ? "min-[800px]:sr-only" : ""}`}>{item.detail}</span>
                          </span>
                        ) : (
                          <span className="truncate font-medium">{item.label}</span>
                        )}
                        {item.hint && <span className="truncate text-[0.75rem] text-text-tertiary">{item.hint}</span>}
                      </div>
                      {item.meta && <span className="flex-shrink-0 max-w-[40%] truncate text-[0.75rem] text-text-tertiary">{item.meta}</span>}
                      {item.shortcut && <Kbd>{item.shortcut}</Kbd>}
                    </div>
                  </div>
                );
              })
            )}
          </div>
          {preview && highlighted && (
            <div className={`hidden min-[800px]:block w-[55%] ${LIST_HEIGHT_BESIDE} flex-shrink-0 border-s border-rule overflow-hidden`}>{preview(highlighted)}</div>
          )}
        </div>
      </div>
    </div>
  );
}
