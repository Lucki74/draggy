import { useEffect, useRef, useState } from "react";
import { logSwallow } from "../logger";
import { filePane, filePathOf, type DockLayout } from "./dockLayout";

const KEY = "draggy_open_files";

/** The file tabs that were on screen last, which a restart brings back. */
interface OpenFiles {
  /** The folder they are in: a project, or `chat:<id>` for a chat's own. */
  workspaceId: string;
  files: string[];
  /** The one in front, when the front tab was a file. */
  front: string | null;
}

function readOpenFiles(): OpenFiles | null {
  try {
    const saved = JSON.parse(localStorage.getItem(KEY) ?? "null") as Partial<OpenFiles> | null;
    const files = Array.isArray(saved?.files) ? saved.files.filter((file) => typeof file === "string") : [];
    return typeof saved?.workspaceId === "string" && files.length ? { workspaceId: saved.workspaceId, files, front: saved.front ?? null } : null;
  } catch (error) {
    logSwallow("app", error, "the files of last time stay closed");
    return null;
  }
}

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
  /** The projects and chats are read, so what is on screen is what stays there. */
  ready: boolean;
  /** False after a reload, which keeps its own place, and true after a start. */
  started: boolean;
  /** A temporary chat leaves nothing behind. */
  temporary: boolean;
  layout: DockLayout;
  onRestore: (files: string[], front: string | null) => void;
}

/** Keeps the open file tabs over a restart. A file that is gone or cannot be read by then gets no tab.
 * `waitsFor` is the chat whose own folder has to be found first; `restored` turns true once the tabs are back. */
export function useFileTabs({ workspaceId, chatId, ready, started, temporary, layout, onRestore }: FileTabsOptions) {
  const [saved, setSaved] = useState(() => (started ? readOpenFiles() : null));
  const restore = useRef(onRestore);
  useEffect(() => {
    restore.current = onRestore;
  });

  const here = ready && saved?.workspaceId === workspaceId;
  const waitsFor = ready && !here && saved?.workspaceId === `chat:${chatId}` ? chatId : null;
  useEffect(() => {
    if (!here || !saved) return;
    let live = true;
    const canRead = async (file: string) => {
      const found = await window.draggy?.files.read(workspaceId, file).catch((error) => logSwallow("files", error, "its tab stays closed"));
      return found?.success === true;
    };
    void Promise.all(saved.files.map(canRead)).then((readable) => {
      if (!live) return;
      const files = saved.files.filter((_, at) => readable[at]);
      if (files.length) restore.current(files, saved.front !== null && files.includes(saved.front) ? saved.front : null);
      setSaved(null);
    });
    return () => {
      live = false;
    };
  }, [here, saved, workspaceId]);

  const restored = ready && !here && !waitsFor;
  const files = layout.panes.map(filePathOf).filter((file) => file !== null);
  const now = JSON.stringify({ workspaceId, files, front: layout.active && filePathOf(layout.active) } satisfies OpenFiles);
  useEffect(() => {
    if (!restored || temporary) return;
    try {
      localStorage.setItem(KEY, now);
    } catch (error) {
      logSwallow("app", error, "a restart opens without these files");
    }
  }, [restored, temporary, now]);

  return { restored, waitsFor };
}
