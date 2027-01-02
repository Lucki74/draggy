import { useEffect, useEffectEvent, useMemo, useState, type ReactNode } from "react";
import type { AppMode } from "../../app/modes";
import { Sidebar } from "../../app/Sidebar";
import { TitleBar } from "../../app/TitleBar";
import { forgetOpenEdits } from "../../chat/openEdits";
import type { ChatSession, GitChangeKind, Workspace } from "../../types";
import { modHeld, shortcutKey } from "../../ui/shortcuts";
import type { RemoteChatSummary } from "../protocol";
import { useRemoteTools } from "./remoteContext";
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
  children: (git: ProjectGit, dock: { open: boolean; show: () => void }) => ReactNode;
}

const nothing = () => undefined;

/** A wide page: the app's own title bar and sidebar around the chat. */
export function Desk({ mode, chats, open, page, running, onMode, onOpen, onNew, onPage, onGone, children }: DeskProps) {
  const { connection, state, t, fail } = useRemoteTools();
  const [sidebarOpen, setSidebarOpen] = useState(true);
  const [dockOpen, setDockOpen] = useState(false);
  const project = page ? undefined : state.projects.find((one) => one.id === open?.workspaceId);
  const git = useGit(project?.id ?? null, running);

  const onKey = useEffectEvent((event: KeyboardEvent) => {
    if (!modHeld(event) || event.altKey || event.shiftKey) return;
    const key = shortcutKey(event);
    if (key !== "b" && (key !== "j" || !project)) return;
    event.preventDefault();
    if (key === "b") setSidebarOpen(!sidebarOpen);
    else setDockOpen(!dockOpen);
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
        onToggleDock={project && (() => setDockOpen(!dockOpen))}
        title={title}
        diffStats={project && git.status ? { added: count("added", "untracked"), modified: count("modified", "renamed"), removed: count("deleted") } : null}
        onOpenDiff={() => setDockOpen(true)}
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
        {children(git, { open: dockOpen, show: () => setDockOpen(true) })}
      </div>
    </>
  );
}
