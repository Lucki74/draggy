import { useEffect, useEffectEvent, useMemo, useState, type ReactNode } from "react";
import { createDefaultDockLayout, isDockOpen, openPane, type DockLayout } from "../../app/dockLayout";
import type { AppMode } from "../../app/modes";
import { Sidebar } from "../../app/Sidebar";
import { TitleBar } from "../../app/TitleBar";
import { useShellLayout } from "../../app/useShellLayout";
import { forgetOpenEdits } from "../../chat/openEdits";
import { focusChatBox } from "../../chat/typeAnywhere";
import { allSessions, closeSession, setShellBridge } from "../../terminal/terminalSessions";
import type { ChatSession, GitChangeKind, Workspace } from "../../types";
import { topModal } from "../../ui/overlays";
import { modHeld, shortcutKey } from "../../ui/shortcuts";
import type { RemoteChatSummary } from "../protocol";
import { type ChangeLayout, RemoteDock } from "./RemoteDock";
import { useRemoteTools } from "./remoteContext";
import { shellsOf } from "./sources";
import { type ProjectGit, useGit } from "./useGit";

interface DeskProps {
  mode: AppMode;
  chats: RemoteChatSummary[];
  open: { chatId: string | null; workspaceId: string } | null;
  /** The page with all models or extensions, when one stands in place of a chat. */
  page: "models" | "extensions" | null;
  running: boolean;
  onMode: (mode: AppMode) => void;
  onOpen: (chat: RemoteChatSummary) => void;
  onNew: (workspaceId: string) => void;
  onPage: (page: "models" | "extensions") => void;
  /** The open chat was deleted. */
  onGone: () => void;
  children: (git: ProjectGit, showFiles: () => void) => ReactNode;
}

const nothing = () => undefined;
const EMPTY_DOCK = createDefaultDockLayout();

/** A wide page: the app's own title bar and sidebar around the chat, and its dock beside it. */
export function Desk({ mode, chats, open, page, running, onMode, onOpen, onNew, onPage, onGone, children }: DeskProps) {
  const { connection, state, t, fail } = useRemoteTools();
  const [sidebarOpen, setSidebarOpen] = useState(true);
  // Each project keeps its own tabs, since its files and shells are in them.
  const [docks, setDocks] = useState<Record<string, DockLayout>>({});
  const { rightPaneWidth, dockAbove, observeWorkArea, paneResize } = useShellLayout({ canvasPath: null });
  const project = page ? undefined : state.projects.find((one) => one.id === open?.workspaceId);
  const git = useGit(project?.id ?? null, running);
  const dock = (project && docks[project.id]) || EMPTY_DOCK;
  const dockOpen = project !== undefined && isDockOpen(dock);
  const changeDock: ChangeLayout = (change) => {
    if (project) setDocks((all) => ({ ...all, [project.id]: change(all[project.id] ?? EMPTY_DOCK) }));
  };
  const toggleDock = () =>
    changeDock((now) => {
      if (now.panes.length) return { ...now, hidden: isDockOpen(now) };
      return openPane(now, git.status && !git.status.repo ? "files" : "diff");
    });

  useEffect(() => {
    setShellBridge(shellsOf(connection, fail));
    // Without this page nobody could close them, and the computer allows a device only a few.
    return () => allSessions().forEach(({ id }) => closeSession(id));
  }, [connection, fail]);

  const onKey = useEffectEvent((event: KeyboardEvent) => {
    if (!modHeld(event) || event.altKey || event.shiftKey) return;
    const key = shortcutKey(event);
    if (key !== "b" && key !== "j") return;
    // Taken even where there is nothing to show, since a browser has a use of its own for both, such as its downloads.
    event.preventDefault();
    if (event.repeat || topModal()) return;
    if (key === "b") return setSidebarOpen(!sidebarOpen);
    if (!project) return;
    const wasInside = document.activeElement?.closest("[data-region=dock]");
    toggleDock();
    // The focused control goes with the dock, and the keys would be left with nothing.
    if (wasInside) focusChatBox();
  });
  useEffect(() => {
    const listen = (event: KeyboardEvent) => onKey(event);
    window.addEventListener("keydown", listen);
    return () => window.removeEventListener("keydown", listen);
  }, []);

  const inMode = useMemo(() => chats.filter((one) => (one.workspaceId === state.defaultWorkspaceId) === (mode === "chat")), [chats, mode, state.defaultWorkspaceId]);
  const sessions = useMemo(
    () => inMode.map((one): ChatSession => ({ id: one.id, title: one.title, messages: [], unloaded: true, isGenerating: false, updatedAt: one.updatedAt, workspaceId: one.workspaceId, pinned: one.pinned, unread: one.unread })),
    [inMode],
  );
  const projects = useMemo(() => state.projects.map((one): Workspace => ({ id: one.id, name: one.name, rootPath: null, settings: {} }) as Workspace), [state.projects]);
  const idsThat = (status: RemoteChatSummary["status"]) => inMode.filter((one) => one.status === status).map((one) => one.id);

  const home = mode === "chat" ? state.defaultWorkspaceId : state.projects[0]?.id;
  const startNew = () => {
    const workspaceId = mode === "code" && project ? project.id : home;
    if (workspaceId) onNew(workspaceId);
  };
  const title = page ? t(page) : open?.chatId ? chats.find((one) => one.id === open.chatId)?.title : undefined;
  const files = git.status?.files ?? [];
  const count = (...kinds: GitChangeKind[]) => files.filter((file) => kinds.includes(file.kind)).length;

  return (
    <>
      <TitleBar
        t={t}
        sidebarOpen={sidebarOpen}
        onToggleSidebar={() => setSidebarOpen(!sidebarOpen)}
        dockOpen={dockOpen}
        onToggleDock={project && toggleDock}
        title={title}
        diffStats={project && git.status ? { added: count("added", "untracked"), modified: count("modified", "renamed"), removed: count("deleted") } : null}
        onOpenDiff={() => changeDock((now) => openPane(now, "diff"))}
      />
      <div className="relative flex min-h-0 w-full flex-1 overflow-hidden">
        <Sidebar
          mode={mode}
          codeHome={false}
          activeWorkspaceId={open?.workspaceId ?? ""}
          projects={projects}
          runningSessionIds={idsThat("running")}
          sessions={sessions}
          currentChatId={page ? null : open?.chatId}
          t={t}
          onSwitchMode={onMode}
          onNewChat={startNew}
          onNewProject={nothing}
          onSelectChat={(id) => {
            const chosen = chats.find((one) => one.id === id);
            if (chosen) onOpen(chosen);
          }}
          onDeleteChat={(_, chatId) => {
            connection
              .call("chats.delete", { chatId })
              .then(() => {
                forgetOpenEdits(chatId);
                if (chatId === open?.chatId) onGone();
              })
              .catch(fail);
          }}
          onRenameChat={(chatId, renamed) => void connection.call("chats.rename", { chatId, title: renamed }).catch(fail)}
          onPinChat={(chatId) => void connection.call("chats.pin", { chatId, pinned: !chats.find((one) => one.id === chatId)?.pinned }).catch(fail)}
          onOpenSettings={nothing}
          onSelectWorkspace={nothing}
          onRemoveWorkspace={nothing}
          open={sidebarOpen}
          onToggleOpen={() => setSidebarOpen(!sidebarOpen)}
          remote={{
            waitingIds: idsThat("waiting"),
            onNewIn: onNew,
            pages: [
              { id: "models", icon: "cpu", label: t("models"), current: page === "models", onOpen: () => onPage("models") },
              { id: "extensions", icon: "puzzle-piece", label: t("extensions"), current: page === "extensions", onOpen: () => onPage("extensions") },
            ],
          }}
        />
        <div ref={observeWorkArea} className={`relative flex min-h-0 min-w-0 flex-1 ${dockAbove ? "flex-col-reverse" : ""}`}>
          <div className="flex min-h-0 min-w-[min(340px,100%)] flex-1">{children(git, () => changeDock((now) => openPane(now, "files")))}</div>
          {project && <RemoteDock project={project} git={git} layout={dock} onLayout={changeDock} width={rightPaneWidth} isAbove={dockAbove} resize={paneResize} />}
        </div>
      </div>
    </>
  );
}
