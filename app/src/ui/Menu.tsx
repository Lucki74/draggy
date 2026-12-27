import React, { useCallback, useEffect, useId, useLayoutEffect, useRef, useState } from "react";
import { Icon } from "./icons/Icon";
import { Kbd } from "./Kbd";
import { FLOAT_CLASSES, floatPosition, placeInWindow, useDismiss, type PopoverAlign, type PopoverSide } from "./float";
import type { TriggerProps } from "./Popover";

/** A small button at the end of a row, shown on hover or focus, beside the row's own action. */
export interface MenuAction {
    id: string;
    label: string;
    onSelect: () => void;
}

export type MenuEntry =
    | {
          type?: "item";
          id: string;
          label: React.ReactNode;
          /** One line under the label, for choices that need explaining (permission modes). */
          description?: React.ReactNode;
          icon?: React.ReactNode;
          shortcut?: string;
          /** Set for a choice in a group: renders a check and `menuitemradio`. */
          checked?: boolean;
          /** An on/off setting rather than a choice in a group: `menuitemcheckbox`. */
          toggle?: boolean;
          danger?: boolean;
          disabled?: boolean;
          /** Why the item is disabled, or extra detail on hover. */
          title?: string;
          onSelect: () => void;
          /** Shown at the row's end on hover or focus; clicking the rest of the row still runs `onSelect`. */
          hoverActions?: MenuAction[];
      }
    | { type: "separator"; id: string }
    | { type: "heading"; id: string; label: React.ReactNode };

export interface MenuProps {
    trigger: (props: TriggerProps) => React.ReactNode;
    items: MenuEntry[];
    label: string;
    align?: PopoverAlign;
    side?: PopoverSide;
    className?: string;
    /** Lets a keyboard shortcut elsewhere open the menu. */
    open?: boolean;
    onOpenChange?: (open: boolean) => void;
    /** Place the menu in the window rather than under the trigger's box, for triggers inside a
     * scrolling or clipped area: it opens upward when the room is above. */
    fitWindow?: boolean;
}

type Item = Extract<MenuEntry, { onSelect: () => void }>;
const isItem = (entry: MenuEntry): entry is Item => entry.type === undefined || entry.type === "item";

/** A list of actions or choices anchored to a trigger. Arrow keys move, Enter picks, digits 1 to 9
 * pick by position as in Claude Code's menus, Escape closes and returns focus to the trigger. */
export function Menu({ trigger, items, label, align = "start", side = "bottom", className = "", open: controlled, onOpenChange, fitWindow = false }: MenuProps) {
    const [own, setOwn] = useState(false);
    const open = controlled ?? own;
    const id = useId();
    const anchorRef = useRef<HTMLButtonElement>(null);
    const listRef = useRef<HTMLDivElement>(null);
    const [active, setActive] = useState(0);
    const [place, setPlace] = useState<ReturnType<typeof placeInWindow> | null>(null);

    const enabled = items.filter(isItem).filter((item) => !item.disabled);

    const setOpen = useCallback(
        (next: boolean) => {
            if (controlled === undefined) setOwn(next);
            onOpenChange?.(next);
        },
        [controlled, onOpenChange],
    );

    useDismiss(open, [anchorRef, listRef], (reason) => {
        setOpen(false);
        if (reason === "escape") anchorRef.current?.focus();
    });

    // Opening lands on the checked choice when there is one, otherwise the first item. A ticked
    // setting is not a choice, so it does not pull focus.
    const [seenOpen, setSeenOpen] = useState(open);
    if (open !== seenOpen) {
        setSeenOpen(open);
        if (open) setActive(Math.max(0, enabled.findIndex((item) => item.checked && !item.toggle)));
    }

    useLayoutEffect(() => {
        if (!open || !fitWindow) return;
        const measure = (event?: Event) => {
            const anchor = anchorRef.current;
            const list = listRef.current;
            if (!anchor || !list || (event?.target instanceof Node && list.contains(event.target))) return;
            setPlace(placeInWindow(anchor.getBoundingClientRect(), { width: list.offsetWidth, height: list.scrollHeight }, { width: window.innerWidth, height: window.innerHeight }, align));
        };
        measure();
        window.addEventListener("resize", measure);
        // A phone's keyboard moves the trigger without resizing the window.
        window.visualViewport?.addEventListener("resize", measure);
        window.addEventListener("scroll", measure, true);
        return () => {
            setPlace(null);
            window.removeEventListener("resize", measure);
            window.visualViewport?.removeEventListener("resize", measure);
            window.removeEventListener("scroll", measure, true);
        };
    }, [open, fitWindow, align]);

    useEffect(() => {
        if (!open) return;
        const node = listRef.current?.querySelector<HTMLElement>(`[data-index="${active}"]`);
        node?.focus();
    }, [open, active]);

    const pick = (onSelect: () => void) => {
        setOpen(false);
        anchorRef.current?.focus();
        onSelect();
    };

    const onKeyDown = (event: React.KeyboardEvent) => {
        const count = enabled.length;
        if (!count) return;
        if (event.key === "ArrowDown") setActive((i) => (i + 1) % count);
        else if (event.key === "ArrowUp") setActive((i) => (i - 1 + count) % count);
        else if (event.key === "Home") setActive(0);
        else if (event.key === "End") setActive(count - 1);
        else if (event.key === "Tab") {
            setOpen(false);
            return;
        } else if (/^[1-9]$/.test(event.key) && Number(event.key) <= count) pick(enabled[Number(event.key) - 1].onSelect);
        else return;
        event.preventDefault();
    };

    let index = -1;

    return (
        <div className="relative inline-flex min-w-0">
            {trigger({
                ref: anchorRef,
                onClick: () => setOpen(!open),
                "aria-expanded": open,
                "aria-haspopup": "menu",
                "aria-controls": open ? id : undefined,
            })}
            {open && (
                <div
                    ref={listRef}
                    id={id}
                    role="menu"
                    aria-label={label}
                    onKeyDown={onKeyDown}
                    style={fitWindow ? (place ?? { top: 0, left: 0 }) : undefined}
                    className={`${FLOAT_CLASSES} ${fitWindow ? "!fixed max-w-[calc(100vw-16px)]" : `${floatPosition(align, side)} max-h-96`} py-1 overflow-y-auto ${className}`}
                >
                    {items.map((entry) => {
                        if (entry.type === "separator") return <div key={entry.id} role="separator" className="my-1 border-t border-rule" />;
                        if (entry.type === "heading")
                            return (
                                <div key={entry.id} role="presentation" className="px-3 pt-2 pb-1 text-[0.75rem] font-medium text-text-secondary">
                                    {entry.label}
                                </div>
                            );
                        const item = entry as Item;
                        const position = item.disabled ? -1 : ++index;
                        const radio = item.checked !== undefined;
                        const rowClass = `w-full flex items-start gap-2.5 px-3 py-1.5 text-start outline-none focus-visible:bg-surface-raised hover:bg-surface-raised ${
                            item.disabled ? "text-text-tertiary cursor-default" : item.danger ? "text-danger" : "text-text-primary"
                        }`;
                        const content = (
                            <>
                                {item.icon && <span className="mt-0.5 flex-shrink-0 text-text-secondary">{item.icon}</span>}
                                <span id={item.hoverActions ? `${id}-${item.id}` : undefined} className={`min-w-0 flex-1 ${item.hoverActions ? "menu-actions-label" : ""}`}>
                                    {/* A fixed menu grows to its longest label and wraps only in a narrower window; an
                                        absolute one takes its width from its labels on one line. */}
                                    <span className={fitWindow ? "block" : "block truncate"}>{item.label}</span>
                                    {item.description && (
                                        <span className="block text-[0.75rem] leading-4 text-text-secondary">{item.description}</span>
                                    )}
                                </span>
                                {item.shortcut && <Kbd className="mt-0.5">{item.shortcut}</Kbd>}
                                {radio && (
                                    <span className="mt-0.5 w-4 flex-shrink-0">{item.checked && <Icon name="check" size={16} />}</span>
                                )}
                            </>
                        );
                        if (item.hoverActions?.length && !item.disabled) {
                            // A div, since the actions are buttons and a button cannot hold one. Arrow keys step
                            // between the row and its actions; Enter and Space run the row like a button.
                            const onRowKeyDown = (event: React.KeyboardEvent<HTMLDivElement>) => {
                                const stops: HTMLElement[] = [event.currentTarget, ...event.currentTarget.querySelectorAll("button")];
                                const at = stops.indexOf(event.target as HTMLElement);
                                if (event.key === "ArrowRight" || event.key === "ArrowLeft") {
                                    const next = at + (event.key === "ArrowRight" ? 1 : -1);
                                    stops[Math.min(Math.max(next, 0), stops.length - 1)].focus();
                                } else if (at === 0 && (event.key === "Enter" || event.key === " ")) pick(item.onSelect);
                                else return;
                                event.preventDefault();
                            };
                            return (
                                <div
                                    key={item.id}
                                    role="menuitem"
                                    aria-labelledby={`${id}-${item.id}`}
                                    title={item.title}
                                    data-index={position}
                                    tabIndex={position === active ? 0 : -1}
                                    onClick={() => pick(item.onSelect)}
                                    onKeyDown={onRowKeyDown}
                                    onMouseEnter={() => setActive(position)}
                                    className={`${rowClass} menu-actions-row group/menuitem relative cursor-default has-[:focus-visible]:bg-surface-raised`}
                                >
                                    {content}
                                    <span
                                        ref={(node) => node?.parentElement?.style.setProperty("--menu-actions", `${node.offsetWidth}px`)}
                                        className="pointer-events-none absolute end-2 top-1/2 flex -translate-y-1/2 scale-95 gap-1.5 opacity-0 motion-safe:transition-[opacity,scale] motion-safe:duration-150 motion-safe:ease-out group-hover/menuitem:pointer-events-auto group-hover/menuitem:scale-100 group-hover/menuitem:opacity-100 group-focus-visible/menuitem:pointer-events-auto group-focus-visible/menuitem:scale-100 group-focus-visible/menuitem:opacity-100 group-has-[:focus-visible]/menuitem:pointer-events-auto group-has-[:focus-visible]/menuitem:scale-100 group-has-[:focus-visible]/menuitem:opacity-100"
                                    >
                                        {item.hoverActions.map((action) => (
                                            <button
                                                key={action.id}
                                                type="button"
                                                tabIndex={-1}
                                                onClick={(event) => {
                                                    event.stopPropagation();
                                                    pick(action.onSelect);
                                                }}
                                                className="h-6 cursor-pointer whitespace-nowrap rounded-xs border border-rule-control bg-surface-base px-2 text-[0.75rem] font-medium text-text-primary shadow-xs outline-none hover:bg-surface-raised focus-visible:ring-2 focus-visible:ring-focus"
                                            >
                                                {action.label}
                                            </button>
                                        ))}
                                    </span>
                                </div>
                            );
                        }
                        return (
                            <button
                                key={item.id}
                                type="button"
                                role={radio ? (item.toggle ? "menuitemcheckbox" : "menuitemradio") : "menuitem"}
                                aria-checked={radio ? item.checked : undefined}
                                aria-disabled={item.disabled || undefined}
                                title={item.title}
                                data-index={position}
                                tabIndex={position === active ? 0 : -1}
                                onClick={() => !item.disabled && pick(item.onSelect)}
                                onMouseEnter={() => position >= 0 && setActive(position)}
                                className={rowClass}
                            >
                                {content}
                            </button>
                        );
                    })}
                </div>
            )}
        </div>
    );
}
