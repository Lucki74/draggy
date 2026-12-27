import { useRef, useState } from "react";
import type { Attachment } from "../types";
import { modHeld, onMac } from "../ui/shortcuts";
import { cardText, pastedFile, pastedLabel } from "./pastedText";
import { replaceSelection } from "./replaceSelection";

/** A paste that became a card, with the message box before and after it. They differ when it replaced a selection. */
interface PasteStep {
  file: Attachment;
  before: string;
  after: string;
}

interface PasteHistory {
  chatId: string;
  field: HTMLTextAreaElement | null;
  done: PasteStep[];
  undone: PasteStep[];
}

/** A paste comes with its key press or right after it, never this much later. */
const PLAIN_PASTE_MS = 1000;

const KEY_V = 86;
const KEY_Y = 89;
const KEY_Z = 90;

const emptyHistory = (chatId: string): PasteHistory => ({ chatId, field: null, done: [], undone: [] });

/** Turns a long paste into a card. The browser's undo knows nothing of the card, so undo and redo are followed here. */
export function usePastedText({
  chatId,
  files,
  addFile,
  removeFile,
  expandCommands,
  t,
}: {
  chatId: string;
  files: Attachment[];
  addFile: (file: Attachment) => void;
  removeFile: (index: number) => void;
  expandCommands: (text: string) => string;
  t: (key: string) => string;
}) {
  const history = useRef<PasteHistory>(emptyHistory(chatId));
  const plainPasteAt = useRef(-Infinity);
  const [announcement, setAnnouncement] = useState("");

  const historyHere = () => {
    if (history.current.chatId !== chatId) history.current = emptyHistory(chatId);
    return history.current;
  };

  const onPaste = (event: React.ClipboardEvent) => {
    const plain = performance.now() - plainPasteAt.current < PLAIN_PASTE_MS;
    plainPasteAt.current = -Infinity;
    const field = event.currentTarget;
    if (plain || !(field instanceof HTMLTextAreaElement)) return;

    const { value: before, selectionStart, selectionEnd } = field;
    const place = { before: before.slice(0, selectionStart), after: before.slice(selectionEnd) };
    const text = cardText(event.clipboardData.getData("text/plain"), place, expandCommands);
    if (text === null) return;

    event.preventDefault();
    if (selectionStart !== selectionEnd) replaceSelection(field, "");
    const file = pastedFile(text, t);
    addFile(file);
    setAnnouncement(pastedLabel(file, t));
    const past = historyHere();
    past.field = field;
    past.done.push({ file, before, after: field.value });
    past.undone = [];
  };

  const undo = (past: PasteHistory, text: string): PasteStep | null => {
    // Cards that were sent or removed by hand are no longer there to undo.
    while (past.done.length > 0 && !files.includes(past.done.at(-1)!.file)) past.done.pop();
    if (past.done.at(-1)?.after !== text) return null;
    const step = past.done.pop()!;
    past.undone.push(step);
    removeFile(files.indexOf(step.file));
    setAnnouncement(t("pastedRemoved"));
    return step;
  };

  const redo = (past: PasteHistory, text: string): PasteStep | null => {
    if (past.undone.at(-1)?.before !== text) return null;
    const step = past.undone.pop()!;
    past.done.push(step);
    addFile(step.file);
    setAnnouncement(pastedLabel(step.file, t));
    return step;
  };

  // By key code, since a Cyrillic layout names these keys "м", "я" and "н".
  const onKeyDown = (event: React.KeyboardEvent) => {
    if (!modHeld(event)) return;
    if (event.keyCode === KEY_V) plainPasteAt.current = event.shiftKey ? performance.now() : -Infinity;
    const past = historyHere();
    if (event.altKey || !past.field || event.target !== past.field) return;

    const undoes = event.keyCode === KEY_Z && !event.shiftKey;
    const redoes = (event.keyCode === KEY_Z && event.shiftKey) || (event.keyCode === KEY_Y && !event.shiftKey && !onMac());
    const step = undoes ? undo(past, past.field.value) : redoes ? redo(past, past.field.value) : null;
    if (!step) return;
    event.preventDefault();
    // The selection the paste replaced is in the browser's own history. The Linux app has no undo key, so it is asked by command.
    if (step.before !== step.after) document.execCommand?.(undoes ? "undo" : "redo");
  };

  return { onPaste, onKeyDown, announcement };
}
