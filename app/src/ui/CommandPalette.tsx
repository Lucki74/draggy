import React, { useEffect, useId, useMemo, useRef, useState } from "react";
import { Icon, type IconName } from "./icons/Icon";
import Logo from "../Logo";
import { Kbd } from "./Kbd";
import { useModal } from "./modal";
import { composing } from "./shortcuts";

export interface PaletteItem {
  id: string;
  label: string;
  category: string;
  hint?: string;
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
  initialQuery?: string;
  /** Items found elsewhere for the current query, such as chats whose messages match. Shown last. */
  extraItems?: PaletteItem[];
  onQueryChange?: (query: string) => void;
  t: (key: string) => string;
}

/** Floating command palette with fuzzy search across sessions, panes, and actions.
 * Traps navigation keys, uses level 1 elevation, and registers window overlay. */
export function CommandPalette({ open, onClose, items, initialQuery = "", extraItems, onQueryChange, t }: CommandPaletteProps) {
  const [query, setQuery] = useState(initialQuery);
  const [selectedIndex, setSelectedIndex] = useState(0);
  const [prevOpen, setPrevOpen] = useState(open);
  const [prevQuery, setPrevQuery] = useState(query);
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
    }
  }

  // Reset selection index when search query changes during render.
  if (query !== prevQuery) {
    setPrevQuery(query);
    setSelectedIndex(0);
  }

  useEffect(() => {
    onQueryChange?.(open ? query : "");
  }, [open, query, onQueryChange]);

  useModal(open, boxRef, onClose);

  const filtered = useMemo(() => {
    const q = query.trim().toLowerCase();
    if (!q) return items;
    const words = q.split(/\s+/);
    const matched = items.filter((item) => {
      const text = `${item.category} ${item.label} ${item.hint || ""} ${item.words || ""}`.toLowerCase();
      return words.every((word) => text.includes(word));
    });
    const shown = new Set(matched.map((item) => item.id));
    return [...matched, ...(extraItems ?? []).filter((item) => !shown.has(item.id))];
  }, [items, extraItems, query]);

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
  }, [selectedIndex]);

  if (!open) return null;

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
        className="relative w-full max-w-[560px] rounded-lg bg-surface-base shadow-elev-1 border border-rule overflow-hidden outline-none float-in"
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
            aria-activedescendant={filtered[selectedIndex] ? optionId(selectedIndex) : undefined}
            value={query}
            onChange={(e) => setQuery(e.target.value)}
            placeholder={t("commandPalettePlaceholder")}
            aria-label={t("commandPalettePlaceholder")}
            className="w-full bg-transparent text-[0.875rem] leading-5 text-text-primary placeholder:text-text-tertiary outline-none"
          />
          <Kbd>Esc</Kbd>
        </div>

        <div
          ref={listRef}
          id={listId}
          role={filtered.length > 0 ? "listbox" : undefined}
          aria-label={filtered.length > 0 ? t("commandPalette") : undefined}
          className="max-h-[380px] overflow-y-auto p-1.5 divide-y divide-rule/40"
        >
          {filtered.length === 0 ? (
            <p className="px-3 py-6 text-center text-[0.8125rem] text-text-secondary">{t("noCommandsFound")}</p>
          ) : (
            filtered.map((item, index) => {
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
                    onClick={() => {
                      item.onSelect();
                      onClose();
                    }}
                    onMouseEnter={() => setSelectedIndex(index)}
                    className={`flex items-center justify-between gap-3 px-2.5 py-2 rounded-sm cursor-pointer text-[0.8125rem] leading-5 transition-colors ${
                      isSelected ? "bg-surface-raised text-text-primary" : "text-text-secondary hover:text-text-primary"
                    }`}
                  >
                    <div className="flex items-center gap-2.5 min-w-0">
                      {item.icon === "logo" ? (
                        <Logo className="w-4 h-4 text-text-tertiary flex-shrink-0" />
                      ) : (
                        item.icon && <Icon name={item.icon} size={16} className="text-text-tertiary flex-shrink-0" />
                      )}
                      <span className="truncate font-medium">{item.label}</span>
                      {item.hint && <span className="truncate text-[0.75rem] text-text-tertiary">{item.hint}</span>}
                    </div>
                    {item.shortcut && <Kbd>{item.shortcut}</Kbd>}
                  </div>
                </div>
              );
            })
          )}
        </div>
      </div>
    </div>
  );
}
