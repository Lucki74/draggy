import { useCallback, useEffect, useState } from "react";
import { Icon } from "../ui/icons/Icon";
import CreatedFiles from "../CreatedFiles";
import Canvas from "../canvas/Canvas";
import { fileMoved } from "../canvas/unsaved";
import FileTree from "./FileTree";
import { baseName, joinPath, parentOf } from "./tree";
import { useFileAction } from "./useFileAction";
import { useTranslator } from "../i18n";
import type { AppSettings, DirectoryEntry, Workspace } from "../types";

interface ExplorerProps {
  settings: AppSettings;
  workspace: Workspace;
  /** A file picked somewhere else, which this screen should open on. */
  initialPath?: string | null;
}

/** The files screen: a gallery of what Draggy made in a plain chat, a tree and preview in a
 * project. One screen, since "where did that file go" is one question. */
export default function Explorer({
  settings,
  workspace,
  initialPath,
}: ExplorerProps) {
  const t = useTranslator(settings.language);

  if (!workspace.rootPath) return <CreatedFiles settings={settings} />;

  return (
    <ProjectFiles
      // A file chosen elsewhere opens a fresh screen rather than being pushed
      // into the one already showing something else.
      key={`${workspace.id}:${initialPath ?? ""}`}
      workspaceId={workspace.id}
      root={workspace.rootPath}
      initialPath={initialPath ?? null}
      t={t}
    />
  );
}

function ProjectFiles({
  workspaceId,
  root,
  initialPath,
  t,
}: {
  workspaceId: string;
  root: string;
  initialPath: string | null;
  t: (key: string) => string;
}) {
  const [selected, setSelected] = useState<DirectoryEntry | null>(
    initialPath
      ? {
          name: baseName(initialPath),
          path: initialPath,
          isDirectory: false,
          size: 0,
          modified: 0,
        }
      : null,
  );
  const [revision, setRevision] = useState(0);
  const { act, notice } = useFileAction(workspaceId, t);

  useEffect(() => {
    const api = window.draggy?.files;
    if (!api) return;

    const stop = api.onChanged?.((change: { workspaceId?: string }) => {
      if (change.workspaceId && change.workspaceId !== workspaceId) return;
      setRevision((count) => count + 1);
    });

    return () => {
      stop?.();
    };
  }, [workspaceId]);

  /** Shows what became of a file, unless the user has opened another one meanwhile. */
  const follow = useCallback((from: string, now: DirectoryEntry | null) => {
    setRevision((count) => count + 1);
    setSelected((open) => (open?.path === from ? now : open));
  }, []);

  const rename = useCallback(
    async (name: string) => {
      const api = window.draggy?.files;
      if (!api || !selected || !name.trim() || name === selected.name) {
        return;
      }

      const target = joinPath(parentOf(selected.path), name.trim());

      if (await act("fileNotRenamed", selected.path, () => api.move(workspaceId, selected.path, target))) {
        follow(selected.path, { ...selected, path: target, name: name.trim() });
        fileMoved(workspaceId, selected.path, target);
      }
    },
    [workspaceId, selected, follow, act],
  );

  const remove = useCallback(async () => {
    const api = window.draggy?.files;
    if (!api || !selected) return false;

    const gone = await act("fileNotDeleted", selected.path, () => api.remove(workspaceId, selected.path));
    if (gone) follow(selected.path, null);
    return gone;
  }, [workspaceId, selected, follow, act]);

  return (
    <div className="flex-1 flex min-h-0 bg-surface-canvas">
      {notice}
      <div className="w-64 flex-shrink-0 overflow-y-auto border-e border-rule bg-surface-canvas">
        <FileTree
          workspaceId={workspaceId}
          root={root}
          selected={selected?.path ?? null}
          onSelect={setSelected}
          t={t}
          act={act}
          revision={revision}
        />
      </div>

      <div className="flex-1 flex flex-col min-w-0">
        {!selected ? (
          <div className="flex-1 flex flex-col items-center justify-center gap-3 text-text-tertiary">
            <Icon name="folder-open" size={40} className="opacity-40" />
            <p className="text-sm font-semibold tracking-tight">{t("chooseFile")}</p>
          </div>
        ) : (
          <Canvas
            key={`${workspaceId}:${selected.path}`}
            workspaceId={workspaceId}
            path={selected.path}
            t={t}
            onClose={() => setSelected(null)}
            onMoved={(newPath) => follow(selected.path, { ...selected, path: newPath, name: baseName(newPath) })}
            onRename={rename}
            onDelete={remove}
            allowExternal
          />
        )}
      </div>
    </div>
  );
}

