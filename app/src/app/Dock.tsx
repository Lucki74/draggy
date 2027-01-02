import React, { useCallback, useEffect, useMemo, useSyncExternalStore } from "react";
import { Dock as UiDock, type PaneResize } from "../ui/dock/Dock";
import Canvas from "../canvas/Canvas";
import PlanPanel from "../plan/PlanPanel";
import DiffPane from "../diff/DiffPane";
import FilesPane from "../files/FilesPane";
import BrowserPane from "../browser/BrowserPane";
import { useBrowserAgent } from "../browser/browserAgent";
import TerminalPane from "../terminal/TerminalPane";
import { StartPage, type StartPageProps } from "./StartPage";
import { baseName, isInsideRoot, relativePath } from "../files/tree";
import { allSessions, closeSession, subscribeSessions } from "../terminal/terminalSessions";
import { mentionFile } from "../chat/mentions";
import {
  closePane,
  movePane,
  filePathOf,
  terminalIdOf,
  isDockOpen,
  isPaneMaximized,
  openFilePane,
  togglePaneMaximized,
  renameFilePane,
  selectPane,
  splitPane,
  unsplit,
  type DockLayout,
  type PaneId,
} from "./dockLayout";
import type { PlanItem } from "../plan/plan";
import type { GitStatus, TaskWorktree } from "../types";

export interface DockProps {
  layout: DockLayout;
  onLayoutChange: (next: DockLayout) => void;
  /** The layout without the tabs whose shell is gone. Nobody closed them, so a remembered terminal stays remembered. */
  onShellsGone: (next: DockLayout) => void;
  onNewPane: () => void;
  /** What the start page can open. */
  start: Omit<StartPageProps, "t">;
  canvasPath: string | null;
  hasPlan: boolean;
  chatId: string | null;
  planItems?: PlanItem[] | null;
  isRunning: boolean;
  width: number;
  workspaceId: string;
  rootPath?: string | null;
  gitStatus?: GitStatus | null;
  /** The title of a chat that is not the one on screen, for the terminal's list of commands. */
  otherChatTitle?: (chatId: string) => string | undefined;
  t: (key: string) => string;
  resize: PaneResize;
  onPlanChange: (items: PlanItem[]) => void;
  onContinuePlan: () => void;
  /** Plan mode with a plan written: the plan pane asks the user to proceed or comment. */
  awaitingPlanReview?: boolean;
  onProceedPlan?: () => void;
  onCloseCanvas: () => void;
  onFollowCanvas: (path: string) => void;
  onOpenFile?: (path: string) => void;
  onSendReviewComment?: (prompt: string) => void;
  isAbove?: boolean;
  /** Set when the project is a task worktree. */
  task?: TaskWorktree | null;
  onTaskDone?: () => void;
  onOpenParent?: () => void;
}

/* Secondary column hosting active implementation plans, files and canvases. */
export function Dock({
  layout,
  onLayoutChange,
  onShellsGone,
  onNewPane,
  start,
  canvasPath,
  hasPlan: _hasPlan,
  chatId,
  planItems,
  isRunning,
  width,
  workspaceId,
  rootPath,
  gitStatus,
  otherChatTitle,
  t,
  resize,
  onPlanChange,
  onContinuePlan,
  awaitingPlanReview = false,
  onProceedPlan,
  onCloseCanvas,
  onFollowCanvas,
  onOpenFile,
  onSendReviewComment,
  isAbove = false,
  task,
  onTaskDone,
  onOpenParent,
}: DockProps) {
  const handleSelectPane = useCallback(
    (pane: PaneId) => {
      const path = filePathOf(pane);
      if (path) onOpenFile?.(path);
      onLayoutChange(selectPane(layout, pane));
    },
    [layout, onLayoutChange, onOpenFile],
  );

  /** A file picked in a pane comes forward, also when its tab is already open behind that pane. */
  const handleOpenFile = useCallback(
    (path: string) => {
      onOpenFile?.(path);
      onLayoutChange(openFilePane(layout, path));
    },
    [layout, onLayoutChange, onOpenFile],
  );

  const sessions = useSyncExternalStore(subscribeSessions, allSessions);

  // A shell closed in one chat leaves its tab in the others, where it goes once that chat is on screen.
  useEffect(() => {
    const stale = layout.panes.filter((pane) => {
      const id = terminalIdOf(pane);
      return id !== null && !sessions.some((session) => session.id === id);
    });
    if (stale.length) onShellsGone(stale.reduce(closePane, layout));
  }, [layout, sessions, onShellsGone]);

  const handleClosePane = useCallback(
    (pane: PaneId) => {
      const shellId = terminalIdOf(pane);
      if (shellId) closeSession(shellId);
      const next = closePane(layout, pane);
      if (filePathOf(pane)) {
        // The file area follows the tab that comes forward; with no file tab left it closes.
        const forward = next.active ? filePathOf(next.active) : null;
        if (forward) onOpenFile?.(forward);
        else if (!next.panes.some((one) => filePathOf(one))) onCloseCanvas();
      }
      onLayoutChange(next);
    },
    [layout, onLayoutChange, onCloseCanvas, onOpenFile],
  );

  const handleMovePane = useCallback(
    (from: number, to: number) => {
      onLayoutChange(movePane(layout, from, to));
    },
    [layout, onLayoutChange],
  );

  const handleSplitPane = useCallback(
    (pane: PaneId) => {
      onLayoutChange(splitPane(layout, pane));
    },
    [layout, onLayoutChange],
  );

  const handleUnsplit = useCallback(() => {
    onLayoutChange(unsplit(layout));
  }, [layout, onLayoutChange]);

  const handleToggleMaximize = useCallback(
    (pane: PaneId) => {
      onLayoutChange(togglePaneMaximized(layout, pane));
    },
    [layout, onLayoutChange],
  );

  const agent = useBrowserAgent();
  const paneBadges = useMemo<Partial<Record<PaneId, "ember" | "warn">>>(
    () => (agent.active ? { browser: agent.mode === "needs_user" ? "warn" : "ember" } : {}),
    [agent.active, agent.mode],
  );

  const paneTitles = useMemo(() => {
    const titles: Partial<Record<PaneId, string>> = {
      start: t("browserNewTab"),
      plan: t("plan"),
      diff: t("diffPane"),
      files: t("projectFiles"),
      browser: t("browser"),
    };
    let terminals = 0;
    for (const pane of layout.panes) {
      const path = filePathOf(pane);
      if (path) titles[pane] = baseName(path);
      const shellId = terminalIdOf(pane);
      if (shellId) {
        const exited = sessions.find((session) => session.id === shellId)?.exited;
        terminals += 1;
        titles[pane] = `${t("terminal")}${terminals > 1 ? ` ${terminals}` : ""}${exited ? ` (${t("terminalExited")})` : ""}`;
      }
    }
    return titles;
  }, [layout.panes, sessions, t]);

  const renderPane = useCallback(
    (pane: PaneId, isSplit = false) => {
      if (pane === "start") return <StartPage t={t} {...start} />;
      if (pane === "plan" && planItems) {
        return (
          <PlanPanel
            chatId={chatId}
            items={planItems}
            running={isRunning}
            onChange={onPlanChange}
            onContinue={onContinuePlan}
            awaitingReview={awaitingPlanReview}
            onProceed={onProceedPlan}
            onComment={onSendReviewComment}
            t={t}
            hideHeader={!isSplit}
          />
        );
      }
      if (pane === "files") {
        return (
          <FilesPane
            workspaceId={workspaceId}
            rootPath={rootPath ?? ""}
            gitStatus={gitStatus}
            selectedFile={canvasPath}
            t={t}
            onOpenFile={handleOpenFile}
            onAttachContext={(path) =>
              mentionFile(rootPath && isInsideRoot(rootPath, path) ? relativePath(rootPath, path) : path)
            }
          />
        );
      }
      const filePath = filePathOf(pane);
      if (filePath) {
        return (
          <Canvas
            key={filePath}
            workspaceId={workspaceId}
            path={filePath}
            t={t}
            onClose={() => handleClosePane(pane)}
            onMoved={(moved) => {
              onLayoutChange(renameFilePane(layout, filePath, moved));
              if (canvasPath === filePath) onFollowCanvas(moved);
            }}
          />
        );
      }
      if (pane === "diff") {
        return (
          <DiffPane
            workspaceId={workspaceId}
            rootPath={rootPath ?? ""}
            initialFile={layout.diffFile ?? layout.file}
            gitStatus={gitStatus}
            t={t}
            onOpenFile={handleOpenFile}
            width={width}
            task={task}
            onTaskDone={onTaskDone}
            onOpenParent={onOpenParent}
            onSendMessage={onSendReviewComment}
          />
        );
      }
      const shellId = terminalIdOf(pane);
      if (shellId) {
        return <TerminalPane key={shellId} sessionId={shellId} otherChatTitle={otherChatTitle} t={t} />;
      }
      if (pane === "browser") {
        return <BrowserPane t={t} />;
      }
      return null;
    },
    [
      start,
      task,
      onTaskDone,
      onOpenParent,
      chatId,
      planItems,
      isRunning,
      onPlanChange,
      onContinuePlan,
      awaitingPlanReview,
      onProceedPlan,
      otherChatTitle,
      t,
      canvasPath,
      layout,
      onLayoutChange,
      workspaceId,
      rootPath,
      gitStatus,
      handleOpenFile,
      onSendReviewComment,
      width,
      handleClosePane,
      onFollowCanvas,
    ],
  );

  if (!isDockOpen(layout)) return null;

  return (
    <UiDock
      layout={layout}
      width={width}
      t={t}
      paneTitles={paneTitles}
      paneBadges={paneBadges}
      renderPane={renderPane}
      onSelectPane={handleSelectPane}
      onClosePane={handleClosePane}
      onMovePane={handleMovePane}
      onSplitPane={handleSplitPane}
      onUnsplit={handleUnsplit}
      isMaximized={isPaneMaximized(layout, layout.active ?? "plan")}
      onToggleMaximize={handleToggleMaximize}
      onNewPane={onNewPane}
      resize={resize}
      isAbove={isAbove}
    />
  );
}
