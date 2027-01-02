import { useEffect, useRef, useState } from "react";
import { logSwallow } from "../logger";
import { filePane, filePathOf, type DockLayout } from "./dockLayout";

const KEY = "draggy_open_files";

/** The file tabs that were on screen last in one folder: a project, or `chat:<id>` for a chat's own. */
interface OpenFiles {
  files: string[];
  /** The one in front, when the front tab was a file. */
  front: string | null;
}

/** Each folder's tabs, the one seen last at the end. */
type Folders = ReadonlyMap<string, OpenFiles>;

/** More folders than anyone goes back to. The oldest go first, so the list stays short. */
const MAX_FOLDERS = 20;

function readFolders(): Folders {
  try {
    const saved: unknown = JSON.parse(localStorage.getItem(KEY) ?? "[]");
    return new Map(
      (Array.isArray(saved) ? saved : []).flatMap((entry): [string, OpenFiles][] => {
        const [folder, open] = Array.isArray(entry) ? (entry as [unknown, Partial<OpenFiles> | null]) : [];
        const files = Array.isArray(open?.files) ? open.files.filter((file) => typeof file === "string") : [];
        return typeof folder === "string" && files.length ? [[folder, { files, front: open?.front ?? null }]] : [];
      }),
    );
  } catch (error) {
    logSwallow("app", error, "the files of last time stay closed");
    return new Map();
  }
}

function saveFolder(folder: string, open: OpenFiles): void {
  const folders = new Map(readFolders());
  folders.delete(folder);
  if (open.files.length) folders.set(folder, open);
  try {
    localStorage.setItem(KEY, JSON.stringify([...folders].slice(-MAX_FOLDERS)));
  } catch (error) {
    logSwallow("app", error, "a restart opens without these files");
  }
}

/** A deleted chat's or project's file names go with it. */
export const forgetFileTabs = (folder: string): void => saveFolder(folder, { files: [], front: null });

/** A dock with these files' tabs before its others, and the one that was in front there again. */
export function withFileTabs(layout: DockLayout, files: readonly string[], front: string | null): DockLayout {
  const added = files.map(filePane).filter((pane) => !layout.panes.includes(pane));
  const active = front !== null && files.includes(front) ? filePane(front) : (layout.active ?? added.at(-1) ?? null);
  return { ...layout, panes: [...added, ...layout.panes], active, split: layout.split === active ? null : layout.split, file: front ?? layout.file };
}

interface FileTabsOptions {
  /** The folder whose files the dock shows now. */
  workspaceId: string;
  chatId: string | null;
  /** False while a chat's own folder is being looked up, when `workspaceId` names none. */
  hasFolder: boolean;
  /** The projects and chats are read, so what is on screen is what stays there. */
  ready: boolean;
  /** False after a reload, which keeps its own place, and true after a start. */
  started: boolean;
  /** A temporary chat leaves nothing behind. */
  temporary: boolean;
  layout: DockLayout;
  onRestore: (files: string[], front: string | null) => void;
}

/** Keeps the open file tabs of each folder over a restart, until that folder is on screen again. A file that is gone or
 * cannot be read by then gets no tab.
 * `waitsFor` is the chat whose own folder has to be found first; `restored` turns true once the tabs are back. */
export function useFileTabs({ workspaceId, chatId, hasFolder, ready, started, temporary, layout, onRestore }: FileTabsOptions) {
  const [waiting, setWaiting] = useState<Folders>(() => (started ? readFolders() : new Map()));
  const restore = useRef(onRestore);
  useEffect(() => {
    restore.current = onRestore;
  });

  const saved = ready ? waiting.get(workspaceId) : undefined;
  const waitsFor = ready && !saved && waiting.has(`chat:${chatId}`) ? chatId : null;
  useEffect(() => {
    if (!saved) return;
    let live = true;
    const canRead = async (file: string) => {
      const found = await window.draggy?.files.read(workspaceId, file).catch((error) => logSwallow("files", error, "its tab stays closed"));
      return found?.success === true;
    };
    void Promise.all(saved.files.map(canRead)).then((readable) => {
      if (!live) return;
      const files = saved.files.filter((_, at) => readable[at]);
      if (files.length) restore.current(files, saved.front !== null && files.includes(saved.front) ? saved.front : null);
      setWaiting((folders) => new Map([...folders].filter(([folder]) => folder !== workspaceId)));
    });
    return () => {
      live = false;
    };
  }, [saved, workspaceId]);

  const restored = ready && !saved && !waitsFor;
  const files = layout.panes.map(filePathOf).filter((file) => file !== null);
  const now = JSON.stringify({ files, front: layout.active && filePathOf(layout.active) } satisfies OpenFiles);
  useEffect(() => {
    if (restored && hasFolder && !temporary) saveFolder(workspaceId, JSON.parse(now) as OpenFiles);
  }, [restored, hasFolder, temporary, workspaceId, now]);

  return { restored, waitsFor };
}
