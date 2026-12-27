import { useEffect, useState } from "react";
import { swallowed } from "../logger";
import type { AskedChange } from "../types";
import { visibly } from "./approvalDisplay";

/** What stands in the file now: its text, that there is no such file, or that it cannot be shown as text. */
export type OnDisk = { text: string } | "missing" | "unread";

export interface ShownChange {
  /** The translation key of what would happen, with the file's name in `{name}`. */
  title: "askChangeFile" | "askCreateFile" | "askReplaceFile" | "askWriteFile";
  before: string;
  after: string;
  /** Whether the lines are the file's own, so that their numbers are right. */
  numbered: boolean;
}

export const fileName = (path: string) => path.split(/[\\/]/).pop() || path;

/** The change as lines before and after, with the rest of the file around it where the file could be read. */
export function shownChange(change: AskedChange, onDisk: OnDisk): ShownChange {
  const text = visibly(change.text);
  const now = typeof onDisk === "object" ? visibly(onDisk.text) : null;
  if (change.find === undefined) {
    if (now !== null) return { title: "askReplaceFile", before: now, after: text, numbered: true };
    return { title: onDisk === "missing" ? "askCreateFile" : "askWriteFile", before: "", after: text, numbered: true };
  }
  const find = visibly(change.find);
  const around = now === null || find === "" ? [] : now.split(find);
  if (now !== null && around.length === (change.times ?? 1) + 1) return { title: "askChangeFile", before: now, after: around.join(text), numbered: true };
  return { title: "askChangeFile", before: find, after: text, numbered: false };
}

/** The change a card asks about, once the file was looked at. A phone cannot read it and shows what was asked for. */
export function useShownChange(change: AskedChange | undefined, path: string): ShownChange | null {
  const workspaceId = change?.workspaceId;
  const [read, setRead] = useState<{ workspaceId: string; path: string; onDisk: OnDisk } | null>(null);
  useEffect(() => {
    const files = window.draggy?.files;
    if (workspaceId === undefined || !files) return;
    let current = true;
    void files
      .read(workspaceId, path)
      .catch(swallowed("approval", "the card then shows the lines without the file around them", null))
      .then((file) => {
        if (!current) return;
        const isText = file?.success && !file.dataUrl && file.text !== undefined;
        const missing = file?.success === false && file.error === `There is no ${fileName(path)}.`;
        setRead({ workspaceId, path, onDisk: isText ? { text: file.text! } : missing ? "missing" : "unread" });
      });
    return () => {
      current = false;
    };
  }, [workspaceId, path]);

  if (!change) return null;
  if (!window.draggy?.files) return shownChange(change, "unread");
  return read?.workspaceId === workspaceId && read?.path === path ? shownChange(change, read.onDisk) : null;
}
