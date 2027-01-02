import { useRef, useState } from "react";
import type { Attachment } from "../types";
import { isTyping, underLayer } from "../ui/overlays";
import { letterKey, modHeld, onMac } from "../ui/shortcuts";
import { cardText, isPasted, pastedFile, pastedLabel } from "./pastedText";
import { replaceSelection } from "./replaceSelection";

/** A card that came by a paste or was removed by hand, with the message box before and after it. They differ when
 * the paste replaced a selection. */
interface CardStep {
  file: Attachment;
  adds: boolean;
  /** Its place among the attached files. */
  at: number;
  before: string;
  after: string;
}

interface PasteHistory {
  chatId: string;
  field: HTMLTextAreaElement | null;
  done: CardStep[];
  undone: CardStep[];
}

/** A paste comes with its key press or right after it, never this much later. */
const PLAIN_PASTE_MS = 1000;

const emptyHistory = (chatId: string): PasteHistory => ({ chatId, field: null, done: [], undone: [] });

/** Whether a key pressed here is meant for the message box: it is on a button beside it, not in another field or a menu. */
const besideField = (field: HTMLTextAreaElement, target: Element): boolean =>
  Boolean(field.closest("[data-region]")?.contains(target)) && !isTyping(target) && !underLayer(field);

/** Turns a long paste into a card. The browser's undo knows nothing of the card, so undo and redo are followed here. */
export function usePastedText({
  chatId,
  files,
  addFile,
  removeFile,
  clearFiles,
  expandCommands,
  t,
}: {
  chatId: string;
  files: Attachment[];
  addFile: (file: Attachment, at: number) => void;
  removeFile: (index: number) => void;
  clearFiles: () => void;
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

  const record = (field: HTMLTextAreaElement, step: CardStep) => {
    const past = historyHere();
    past.field = field;
    past.done.push(step);
    past.undone = [];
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
    addFile(file, files.length);
    setAnnouncement(pastedLabel(file, t));
    record(field, { file, adds: true, at: files.length, before, after: field.value });
  };

  const removeByHand = (index: number, field?: HTMLTextAreaElement | null) => {
    const file = files[index];
    removeFile(index);
    if (!field || !isPasted(file)) return;
    record(field, { file, adds: false, at: index, before: field.value, after: field.value });
    setAnnouncement("");
  };

  /** A sent card must not come back with the next message. */
  const clear = () => {
    history.current = emptyHistory(chatId);
    clearFiles();
  };

  const change = ({ file, at }: CardStep, adds: boolean) => {
    if (adds) addFile(file, at);
    else removeFile(files.indexOf(file));
    setAnnouncement(adds ? pastedLabel(file, t) : t("pastedRemoved"));
  };

  const undo = (past: PasteHistory, text: string): CardStep | null => {
    if (past.done.at(-1)?.after !== text) return null;
    const step = past.done.pop()!;
    past.undone.push(step);
    change(step, !step.adds);
    return step;
  };

  const redo = (past: PasteHistory, text: string): CardStep | null => {
    if (past.undone.at(-1)?.before !== text) return null;
    const step = past.undone.pop()!;
    past.done.push(step);
    change(step, step.adds);
    return step;
  };

  const onKeyDown = (event: React.KeyboardEvent) => {
    if (!modHeld(event)) return;
    const letter = letterKey(event);
    if (letter === "v") plainPasteAt.current = event.shiftKey ? performance.now() : -Infinity;
    const past = historyHere();
    const undoes = letter === "z" && !event.shiftKey;
    const redoes = (letter === "z" && event.shiftKey) || (letter === "y" && !event.shiftKey && !onMac());
    if (event.altKey || !past.field || (!undoes && !redoes)) return;
    if (event.target !== past.field) {
      if (!besideField(past.field, event.target as Element)) return;
      past.field.focus();
    }

    const step = undoes ? undo(past, past.field.value) : redo(past, past.field.value);
    // The selection the paste replaced is in the browser's own history, so that key goes on to it.
    if (step && step.before === step.after) event.preventDefault();
  };

  return { onPaste, onKeyDown, removeFile: removeByHand, clearFiles: clear, announcement };
}
