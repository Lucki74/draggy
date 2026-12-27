import React, { useEffect, useRef, useState } from "react";
import { Button, Icon, IconButton, Kbd } from "../ui";
import type { QueuedMessage } from "../types";
import { typedLine } from "./composerQueue";
import { fileNames } from "./pastedText";
import { composing, keyLabel } from "../ui/shortcuts";

/** How a message written during a reply goes out: read before the next model step, after the reply, or in its place. */
export type SendMode = "steer" | "queue" | "now";

/** What each key does, with the action spelled out for its tooltip and for screen readers. */
const SEND_KEYS: { mode: SendMode; keys: string; label: string; action: string }[] = [
    { mode: "steer", keys: "Enter", label: "queueKeyNext", action: "queueSendNext" },
    { mode: "queue", keys: "Mod+Enter", label: "queueKeyQueue", action: "queueAdd" },
    { mode: "now", keys: "Mod+Shift+Enter", label: "queueKeyInterrupt", action: "queueSendNow" },
];

/** What a waiting message brings along. After a restart its files are named once they are read. */
const filesOf = (item: QueuedMessage, t: (key: string) => string): string =>
    item.filesUnread ? t("attachedFiles") : fileNames(item.attachments ?? [], t);

/** A press leaves the focus in the message field, so typing goes on where it was. */
const keepFocus = (event: React.MouseEvent) => event.preventDefault();

export interface QueueCardProps {
    queue: QueuedMessage[];
    editing: { id: string; text: string } | null;
    setEditing: (editing: { id: string; text: string } | null) => void;
    saveEdit: () => void;
    onMove: (id: string, offset: number) => void;
    onSendNow: (id: string) => void;
    onRemove: (id: string) => void;
    onClear: () => void;
    /** Notes the running turn has not read yet, shown above the queue. */
    steers?: string[];
    /** Takes a note back into the field. */
    onUnsteer?: (index: number) => void;
    onSendSteerNow?: (index: number) => void;
    onRemoveSteer?: (index: number) => void;
    /** Sends what the field holds. Given while a reply runs, when there is more than one way to send. */
    onSend?: (mode: SendMode) => void;
    canSend?: boolean;
    t: (key: string) => string;
}

/** Messages waiting for their turn, one line each inside the composer card, above the field. */
export function QueueCard({ queue, editing, setEditing, saveEdit, onMove, onSendNow, onRemove, onClear, steers = [], onUnsteer, onSendSteerNow, onRemoveSteer, onSend, canSend = false, t }: QueueCardProps) {
    const [dragId, setDragId] = useState<string | null>(null);
    const [announce, setAnnounce] = useState("");
    const previous = useRef(queue.length);

    useEffect(() => {
        if (queue.length > previous.current) {
            setAnnounce(t("queueAnnounce").replace("{count}", String(queue.length)));
        }
        previous.current = queue.length;
    }, [queue.length, t]);

    const drop = (targetId: string) => {
        const from = queue.findIndex((item) => item.id === dragId);
        const to = queue.findIndex((item) => item.id === targetId);
        setDragId(null);
        if (from === -1 || to === -1 || from === to) return;
        onMove(queue[from].id, to - from);
    };

    const sendNow = (send: () => void) => (
        <Button
            variant="ghost"
            size="dense"
            className="shrink-0 text-text-primary"
            onMouseDown={keepFocus}
            // The next row slides up under the pointer, so a double-click's second click would send it too.
            onClick={(event) => event.detail < 2 && send()}
        >
            {t("queueSendNow")}
        </Button>
    );

    return (
        <section aria-label={t("queuedMessages")} className="border-b border-rule">
            {queue.length > 0 && (
            <header className="flex items-center gap-2 ps-3 pe-1 pt-1 text-[0.75rem] text-text-secondary">
                <Icon name="clock" size={14} className="shrink-0" />
                <span className="min-w-0 flex-1 truncate">{t("queuedMessages")} · {queue.length}</span>
                <button
                    type="button"
                    onClick={onClear}
                    className="rounded-pill px-2 py-0.5 text-[0.75rem] text-text-secondary transition-colors duration-120 hover:bg-surface-raised hover:text-text-primary focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-text-primary"
                >
                    {t("queueClear")}
                </button>
            </header>
            )}
            {/* A burst of queued messages scrolls here instead of pushing the transcript away. */}
            <ul className="flex max-h-[min(30vh,14rem)] flex-col overflow-y-auto">
                {steers.map((note, index) => (
                    <li
                        key={`steer-${index}`}
                        data-steer="true"
                        className="flex shrink-0 items-center gap-2 ps-3 pe-1 text-[0.8125rem] text-text-secondary"
                    >
                        <span className="shrink-0 rounded-xs bg-[var(--accent-soft)] px-1 text-[0.6875rem] text-[var(--accent-ink)]">{t("queueSteer")}</span>
                        <span className="min-w-0 flex-1 truncate py-1.5">{note}</span>
                        <span className="flex shrink-0 items-center">
                            {onSendSteerNow && sendNow(() => onSendSteerNow(index))}
                            {onUnsteer && <IconButton name="pencil-simple" label={t("steerCancel")} size="dense" onClick={() => onUnsteer(index)} />}
                            {onRemoveSteer && <IconButton name="trash" label={t("queueRemove")} size="dense" onClick={() => onRemoveSteer(index)} />}
                        </span>
                    </li>
                ))}
                {queue.map((item, index) => (
                    <li
                        key={item.id}
                        draggable={editing?.id !== item.id}
                        onDragStart={() => setDragId(item.id)}
                        onDragOver={(e) => {
                            if (dragId) e.preventDefault();
                        }}
                        onDrop={(e) => {
                            e.preventDefault();
                            drop(item.id);
                        }}
                        onDragEnd={() => setDragId(null)}
                        tabIndex={0}
                        aria-label={`${index + 1}. ${[typedLine(item), filesOf(item, t)].filter(Boolean).join(", ")}`}
                        onKeyDown={(e) => {
                            if (e.target !== e.currentTarget || !e.altKey) return;
                            const offset = e.key === "ArrowUp" ? -1 : e.key === "ArrowDown" ? 1 : 0;
                            if (!offset) return;
                            e.preventDefault();
                            onMove(item.id, offset);
                        }}
                        className={`flex shrink-0 items-center gap-2 ps-3 pe-1 text-[0.8125rem] text-text-primary transition-colors duration-120 hover:bg-surface-tint focus-visible:bg-surface-tint focus-visible:outline-none ${
                            dragId === item.id ? "opacity-50" : ""
                        }`}
                    >
                        <span className="w-4 shrink-0 text-end text-[0.6875rem] text-text-tertiary">{index + 1}</span>
                        {editing?.id === item.id ? (
                            <textarea
                                autoFocus
                                aria-label={t("edit")}
                                value={editing.text}
                                rows={1}
                                onChange={(e) => setEditing({ id: item.id, text: e.target.value })}
                                onKeyDown={(e) => {
                                    if (composing(e)) return;
                                    if (e.key === "Escape") {
                                        e.preventDefault();
                                        e.stopPropagation();
                                        setEditing(null);
                                    } else if (e.key === "Enter" && !e.shiftKey) {
                                        e.preventDefault();
                                        saveEdit();
                                    }
                                }}
                                className="min-w-0 flex-1 resize-none bg-transparent py-1.5 focus:outline-none"
                            />
                        ) : (
                            <span className="flex min-w-0 flex-1 items-center gap-2 py-1.5">
                                {typedLine(item) && <span className="min-w-0 truncate">{typedLine(item)}</span>}
                                {filesOf(item, t) && (
                                    <span className="flex min-w-16 items-center gap-1 text-text-secondary">
                                        <Icon name="file-text" size={14} className="shrink-0" />
                                        <span className="truncate">{filesOf(item, t)}</span>
                                    </span>
                                )}
                            </span>
                        )}
                        {editing?.id !== item.id && (
                            <span className="flex shrink-0 items-center">
                                {sendNow(() => onSendNow(item.id))}
                                {index > 0 && (
                                    <IconButton name="caret-up" label={t("queueMoveUp")} size="dense" onClick={() => onMove(item.id, -1)} />
                                )}
                                <IconButton
                                    name="pencil-simple"
                                    label={t("edit")}
                                    size="dense"
                                    onClick={() => setEditing({ id: item.id, text: typedLine(item) })}
                                />
                                <IconButton
                                    name="trash"
                                    label={t("queueRemove")}
                                    size="dense"
                                    onClick={() => onRemove(item.id)}
                                />
                            </span>
                        )}
                    </li>
                ))}
            </ul>
            {onSend && (
                <div className="flex flex-wrap items-center gap-2 px-3 py-1.5">
                    {SEND_KEYS.map(({ mode, keys, label, action }) => {
                        const name = `${t(action)} (${keyLabel(keys)})`;
                        return (
                            <Button key={mode} variant="secondary" size="dense" disabled={!canSend} aria-label={name} title={name} onMouseDown={keepFocus} onClick={() => onSend(mode)}>
                                <Kbd>{keyLabel(keys)}</Kbd>
                                {t(label)}
                            </Button>
                        );
                    })}
                </div>
            )}
            <p role="status" className="sr-only">{announce}</p>
        </section>
    );
}
