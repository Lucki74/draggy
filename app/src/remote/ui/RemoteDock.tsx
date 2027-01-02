import { useMemo, useState, useSyncExternalStore } from "react";
import { closePane, filePathOf, isDockOpen, isPaneMaximized, movePane, openFilePane, openPane, selectPane, splitPane, terminalIdOf, terminalPane, togglePaneMaximized, unsplit, type DockLayout, type PaneId } from "../../app/dockLayout";
import { titlesOf } from "../../app/paneTitles";
import { StartPage } from "../../app/StartPage";
import Canvas from "../../canvas/Canvas";
import { mentionFile } from "../../chat/mentions";
import DiffPane from "../../diff/DiffPane";
import FileTree from "../../files/FileTree";
import { uiFill } from "../../i18n";
import TerminalPane from "../../terminal/TerminalPane";
import { allSessions, closeSession, openSession, subscribeSessions } from "../../terminal/terminalSessions";
import { Button } from "../../ui";
import { Dock, type PaneResize } from "../../ui/dock/Dock";
import type { RemoteProject } from "../protocol";
import { CommitDialog } from "./Changes";
import { useRemoteTools } from "./remoteContext";
import { filesOf, gitOf } from "./sources";
import { TouchKeys } from "./TouchKeys";
import type { ProjectGit } from "./useGit";
import { MOUSE, useMedia } from "./useScreen";

export type ChangeLayout = (change: (layout: DockLayout) => DockLayout) => void;

interface RemoteDockProps {
  project: RemoteProject;
  git: ProjectGit;
  layout: DockLayout;
  onLayout: ChangeLayout;
  width: number;
  isAbove: boolean;
  resize: PaneResize;
}

const nobodyActs = async () => false;

function DiffColumn({ project, git, onOpenFile, width }: { project: RemoteProject; git: ProjectGit; onOpenFile: (path: string) => void; width: number }) {
  const { connection, t, fail } = useRemoteTools();
  const [committing, setCommitting] = useState(false);
  const source = useMemo(() => gitOf(connection, git, t, fail), [connection, git, t, fail]);
  const { status } = git;
  if (!status?.repo) {
    const failed = !status && git.failed;
    return (
      <div className="flex h-full flex-col items-center justify-center gap-3 p-6 text-center text-[0.8125rem] text-text-tertiary">
        <p>{t(failed ? "remoteErrorFailed" : status ? "remoteNoGit" : "loading")}</p>
        {failed && (
          <Button variant="secondary" size="dense" onClick={git.refresh}>
            {t("retry")}
          </Button>
        )}
      </div>
    );
  }
  return (
    <>
      <DiffPane
        workspaceId={project.id}
        gitStatus={{ success: true, available: true, isRepo: true, detached: !status.branch, ...status }}
        source={source}
        onOpenFile={onOpenFile}
        width={width}
        t={t}
        footer={
          status.files.length > 0 && (
            <div className="flex flex-none justify-end border-t border-rule bg-surface-base px-3 py-2">
              <Button onClick={() => setCommitting(true)}>{uiFill("remoteCommitFiles", { count: String(status.files.length) })}</Button>
            </div>
          )
        }
      />
      {committing && <CommitDialog workspaceId={project.id} files={status.files} onClose={() => setCommitting(false)} onDone={git.refresh} />}
    </>
  );
}

/** The app's own dock beside the chat on a wide page: what changed in the project, its files and shells. */
export function RemoteDock({ project, git, layout, onLayout, width, isAbove, resize }: RemoteDockProps) {
  const { connection, t, fail } = useRemoteTools();
  const touch = !useMedia(MOUSE);
  const sessions = useSyncExternalStore(subscribeSessions, allSessions);
  const { revision } = git;
  // A new one after each look at the folder, so open folders and files are read again.
  const files = useMemo(() => ({ ...filesOf(connection, t), revision }), [connection, t, revision]);

  const openFile = (path: string) => onLayout((now) => openFilePane(now, path));
  const openTerminal = async () => {
    try {
      const { id } = await openSession(project.id, undefined, undefined);
      if (id) onLayout((now) => openPane(now, terminalPane(id)));
    } catch (error) {
      fail(error);
    }
  };
  const close = (pane: PaneId) => {
    const shellId = terminalIdOf(pane);
    if (shellId) closeSession(shellId);
    onLayout((now) => closePane(now, pane));
  };

  const paneOf = (pane: PaneId) => {
    const path = filePathOf(pane);
    const shellId = terminalIdOf(pane);
    if (path) return <Canvas key={path} workspaceId={project.id} path={path} source={files} onClose={() => close(pane)} t={t} />;
    if (shellId) {
      const live = sessions.some((session) => session.id === shellId && !session.exited);
      return (
        <div className="flex h-full flex-col">
          <div className="min-h-0 flex-1">
            <TerminalPane key={shellId} sessionId={shellId} shellOnly t={t} />
          </div>
          {touch && live && <TouchKeys onType={(data) => void connection.call("terminal.write", { terminalId: shellId, data }).catch(fail)} />}
        </div>
      );
    }
    if (pane === "diff") return <DiffColumn key={project.id} project={project} git={git} onOpenFile={openFile} width={width} />;
    if (pane === "files") {
      return (
        <FileTree
          key={project.id}
          workspaceId={project.id}
          root=""
          rootName={project.name}
          source={files}
          selected={layout.file ?? null}
          onSelect={(entry) => openFile(entry.path)}
          gitStatus={{ success: true, available: true, isRepo: true, files: git.status?.files }}
          onAttachContext={mentionFile}
          act={nobodyActs}
          t={t}
        />
      );
    }
    return (
      <StartPage
        t={t}
        showKeys={false}
        hasPlan={false}
        onOpenFiles={() => onLayout((now) => openPane(now, "files"))}
        onOpenDiff={() => onLayout((now) => openPane(now, "diff"))}
        onOpenTerminal={() => void openTerminal()}
      />
    );
  };

  if (!isDockOpen(layout)) return null;
  return (
    <Dock
      layout={layout}
      width={width}
      isAbove={isAbove}
      resize={resize}
      paneTitles={titlesOf(layout.panes, sessions, t)}
      renderPane={paneOf}
      onSelectPane={(pane) => onLayout((now) => selectPane(now, pane))}
      onClosePane={close}
      onMovePane={(from, to) => onLayout((now) => movePane(now, from, to))}
      onSplitPane={(pane) => onLayout((now) => splitPane(now, pane))}
      onUnsplit={() => onLayout(unsplit)}
      isMaximized={layout.active !== null && isPaneMaximized(layout, layout.active)}
      onToggleMaximize={(pane) => onLayout((now) => togglePaneMaximized(now, pane))}
      onNewPane={() => onLayout((now) => openPane(now, "start"))}
      t={t}
    />
  );
}
