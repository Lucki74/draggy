import React, { useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import { SegmentedControl } from "../ui/SegmentedControl";
import { StatusDot } from "../ui/StatusDot";
import { Spark } from "../ui/signature/Spark";
import { Icon, type IconName } from "../ui/icons/Icon";
import { Menu, type MenuEntry } from "../ui/Menu";
import { Dialog } from "../ui/Dialog";
import { Button } from "../ui/Button";
import { Kbd } from "../ui/Kbd";
import { ResizeHandle } from "../ui/ResizeHandle";
import { ConfirmDialog } from "../settings/Controls";
import { ChatProjects, DROP_MARK } from "./ChatProjects";
import { SessionViewMenu } from "./SessionViewMenu";
import { IconButton } from "../ui/IconButton";
import { Chip } from "../ui/Chip";
import { ExportDialog, type ChatExportFormat, type ExportChoices } from "./ExportDialog";
import { arrangeSessions, filterSessions, isFiltering, sortSessions, useSessionView } from "./sessionView";
import { SessionFilterMenu } from "./SessionFilterMenu";
import { TagsDialog } from "./TagsDialog";
import { displayModelName } from "../llama";
import { isDefault, workspaceLabel } from "../workspaces";
import type { AppMode } from "./modes";
import type { ChatSession, Workspace } from "../types";
import { awaitsApproval } from "../agent/allSteps";
import { TRANSCRIPT_VIEWS, TRANSCRIPT_VIEW_LABEL, viewOf, type TranscriptView } from "../chat/transcriptView";
import type { SettingsTab } from "../settings/pages";
import { focusChatBox, isChatBox } from "../chat/typeAnywhere";
import { topModal } from "../ui/overlays";
import { composing, keyLabel } from "../ui/shortcuts";
import { SIDEBAR_EDGE, SIDEBAR_SURFACE } from "./windowChrome";
import { writeLocalStorage } from "../utils";

type ExportFormat = ChatExportFormat;
/** The exports that are text, so they can go to the clipboard as well as to a file. */
type CopyFormat = Exclude<ExportFormat, "pdf" | "recipe">;

/** The list on the page of a paired device, which can open, rename, pin and delete, and has no settings. */
export interface SidebarRemote {
  /** Chats that wait for an answer. Their steps stay on the computer until one is opened. */
  waitingIds: string[];
  onNewIn: (projectId: string) => void;
  /** Stand where the app has Settings. */
  pages: { id: string; icon: IconName; label: string; current: boolean; onOpen: () => void }[];
}

export interface SidebarProps {
  mode: AppMode;
  codeHome: boolean;
  activeWorkspaceId: string;
  projects: Workspace[];
  /** The projects in Chat, which hold chats and no folder. */
  chatProjects?: Workspace[];
  /** Makes a project in Chat, for the chats named second if there are any. Resolves to its id, or null when it failed. */
  onNewChatProject?: (name: string, chats?: string[]) => Promise<string | null>;
  /** Moves a chat into a project in Chat, or with null out of its own. */
  onMoveChat?: (chatId: string, projectId: string | null) => void;
  onDeleteChatProject?: (id: string, withChats: boolean) => void;
  onRenameProject?: (id: string, name: string) => void;
  runningSessionIds: string[];
  sessions: ChatSession[];
  /** The chats are still being read, so an empty list says nothing yet. */
  loading?: boolean;
  currentChatId?: string | null;
  t: (key: string) => string;
  onSwitchMode: (next: AppMode) => void;
  onNewChat: () => void;
  onNewProject: () => void;
  onSelectChat: (id: string) => void;
  onDeleteChat: (e: React.MouseEvent, id: string) => void;
  onRenameChat?: (id: string, newTitle: string) => void;
  onPinChat?: (id: string) => void;
  /** The view picked for every chat, unset until someone picks one. */
  transcriptView?: TranscriptView;
  /** Sets how much of a chat's work the transcripts show. */
  onChangeChatView?: (view: TranscriptView) => void;
  onExportChat?: (id: string, format: ExportFormat, choices?: ExportChoices) => void;
  onCopyChat?: (id: string, format: CopyFormat, choices?: ExportChoices) => void;
  onImportSession?: () => void;
  onViewTalk?: () => void;
  onOpenSettings: (tab: SettingsTab) => void;
  onSelectWorkspace: (id: string) => void;
  onRemoveWorkspace: (id: string) => void;
  /** Starts a task in a git worktree of the project. */
  onNewTask?: (id: string) => void;
  open: boolean;
  /** Settings lies over the sidebar, so nothing in it can be reached. */
  covered?: boolean;
  onToggleOpen: () => void;
  onOpenPalette?: () => void;
  className?: string;
  remote?: SidebarRemote;
}

const NO_PROJECTS: Workspace[] = [];
const MIN_SIDEBAR_WIDTH = 220;
const MAX_SIDEBAR_WIDTH = 360;
const DEFAULT_SIDEBAR_WIDTH = 264;

function NavRow({
  icon,
  label,
  shortcut,
  badge,
  current = false,
  onClick,
}: {
  icon: IconName;
  label: string;
  shortcut?: string;
  /** A small tag after the label, with a longer explanation on hover. */
  badge?: { text: string; title: string };
  /** The page this row opens is on screen. */
  current?: boolean;
  onClick: () => void;
}) {
  return (
    <button
      type="button"
      onClick={onClick}
      aria-current={current ? "page" : undefined}
      className={`w-full flex items-center justify-between h-8 px-2 rounded-sm text-[0.8125rem] text-text-primary hover:bg-surface-raised transition-colors cursor-pointer outline-none focus-visible:ring-1 focus-visible:ring-focus ${current ? "bg-surface-raised" : ""}`}
    >
      <span className="flex items-center gap-2.5 min-w-0">
        <Icon name={icon} size={16} className="shrink-0 text-text-secondary" />
        <span className="truncate">{label}</span>
        {badge && (
          <>
            <span
              aria-hidden="true"
              title={badge.title}
              className="shrink-0 rounded-pill px-1.5 text-[0.625rem] font-medium leading-4 text-text-tertiary shadow-[inset_0_0_0_1px_var(--rule-control)]"
            >
              {badge.text}
            </span>
            <span className="sr-only">{badge.title}</span>
          </>
        )}
      </span>
      {shortcut && <span className="text-[0.6875rem] text-text-tertiary shrink-0">{shortcut}</span>}
    </button>
  );
}

/** A chat's name in its row. One that changes while the row is on screen fades in, in the same place. */
function ChatTitle({ title, className }: { title: string; className: string }) {
  const [first] = useState(title);
  return (
    <span key={title} className={`truncate flex-1 min-w-0 ${title === first ? "" : "step-fade"} ${className}`}>
      {title}
    </span>
  );
}

const WIDTH_KEY = "draggy_sidebar_width";

/** The page of a paired device runs in a frame without storage, where a read throws. */
function savedWidth(): number {
  try {
    const saved = Number(localStorage.getItem(WIDTH_KEY)) || DEFAULT_SIDEBAR_WIDTH;
    return Math.min(MAX_SIDEBAR_WIDTH, Math.max(MIN_SIDEBAR_WIDTH, saved));
  } catch {
    return DEFAULT_SIDEBAR_WIDTH;
  }
}

// Session navigation sidebar hosting mode switcher, project/time grouping and settings.
export function Sidebar({
  mode,
  codeHome,
  activeWorkspaceId,
  projects,
  chatProjects = NO_PROJECTS,
  onNewChatProject,
  onMoveChat,
  onDeleteChatProject,
  onRenameProject,
  runningSessionIds,
  sessions,
  loading = false,
  currentChatId,
  t,
  onSwitchMode,
  onNewChat,
  onNewProject,
  onSelectChat,
  onDeleteChat,
  onRenameChat,
  onPinChat,
  transcriptView,
  onChangeChatView,
  onExportChat,
  onCopyChat,
  onImportSession,
  onViewTalk,
  onOpenSettings,
  onSelectWorkspace,
  onRemoveWorkspace,
  onNewTask,
  open,
  covered = false,
  onOpenPalette,
  className = "",
  remote,
}: SidebarProps) {
  const [width, setWidth] = useState(savedWidth);

  const view = useSessionView(mode);
  const emptyText = t(loading ? "loading" : "noSessionsYet");
  const [newGroupFor, setNewGroupFor] = useState<string | null>(null);
  const [newGroupName, setNewGroupName] = useState("");
  const [collapsedProjects, setCollapsedProjects] = useState<Record<string, boolean>>({});
  /** The Chat projects the user folded or unfolded, kept apart for each filter. The others show their chats while they are open, or with a filter on. */
  const [unfolded, setUnfolded] = useState<Record<string, boolean>>({});
  const [editingChatId, setEditingChatId] = useState<string | null>(null);
  const [renameDraft, setRenameDraft] = useState("");
  const renameInputRef = useRef<HTMLInputElement>(null);
  // Escape unmounts the field, and the blur that follows must not save what was cancelled.
  const renameCancelled = useRef(false);
  /** The row that takes the focus once the field, dialog, chat or group that had it is gone. */
  const nextRow = useRef<string | null>(null);
  const [focusedId, setFocusedId] = useState<string | null>(null);
  const [menuFor, setMenuFor] = useState<string | null>(null);
  const [confirmDeleteId, setConfirmDeleteId] = useState<string | null>(null);
  const [exportFor, setExportFor] = useState<string | null>(null);
  const [moveFor, setMoveFor] = useState<string | null>(null);
  const [tagsFor, setTagsFor] = useState<string | null>(null);
  const [namingFolder, setNamingFolder] = useState(false);
  const [folderName, setFolderName] = useState("");
  /** The chat a project is being picked for. */
  const [projectFor, setProjectFor] = useState<string | null>(null);
  /** The chat being dragged, and where it would land: a project, or null for the list below. */
  const [dragged, setDragged] = useState<string | null>(null);
  const [dropPlace, setDropPlace] = useState<string | null | undefined>(undefined);
  const [deletingGroup, setDeletingGroup] = useState<{ id: string; name: string } | null>(null);
  const listRef = useRef<HTMLDivElement>(null);

  const focusRow = (id: string) => {
    const rows = [...(listRef.current?.querySelectorAll<HTMLElement>("[data-session-row]") ?? [])];
    (rows.find((node) => node.dataset.sessionRow === id) ?? listRef.current?.querySelector("button"))?.focus();
  };

  useEffect(() => {
    if (editingChatId) {
      renameInputRef.current?.focus();
      renameInputRef.current?.select();
    }
  }, [editingChatId]);

  // After every render, since a closing dialog first gives the focus back to a button that may be gone.
  useEffect(() => {
    if (nextRow.current === null || editingChatId) return;
    focusRow(nextRow.current);
    nextRow.current = null;
  });

  // On the root, since the title bar above follows the sidebar's edge on macOS.
  useLayoutEffect(() => {
    document.documentElement.style.setProperty("--sidebar-width", `${width}px`);
  }, [width]);

  const resizeTo = useCallback((next: number) => {
    setWidth(next);
    writeLocalStorage(WIDTH_KEY, String(next));
  }, []);

  const handleStartResize = useCallback(
    (e: React.MouseEvent) => {
      e.preventDefault();
      const startX = e.clientX;
      const startWidth = width;

      const onMouseMove = (moveEvent: MouseEvent) => {
        const delta = moveEvent.clientX - startX;
        const nextWidth = Math.min(MAX_SIDEBAR_WIDTH, Math.max(MIN_SIDEBAR_WIDTH, startWidth + delta));
        resizeTo(nextWidth);
      };

      const onMouseUp = () => {
        document.removeEventListener("mousemove", onMouseMove);
        document.removeEventListener("mouseup", onMouseUp);
      };

      document.addEventListener("mousemove", onMouseMove);
      document.addEventListener("mouseup", onMouseUp);
    },
    [width, resizeTo],
  );

  const toggleProject = (projectId: string) => {
    setCollapsedProjects((prev) => ({
      ...prev,
      [projectId]: !prev[projectId],
    }));
  };

  const matching = useMemo(
    () => new Set(filterSessions(sessions, view.filter, view.tags, projects[0]?.id)),
    [sessions, view.filter, view.tags, projects],
  );
  const filtering = isFiltering(view.filter);

  // Only what a session here carries, so the menu offers no filter that empties the list on its own.
  const knownTags = [...new Set(sessions.flatMap((session) => view.tags[session.id] ?? []))].sort((a, b) => a.localeCompare(b));
  const knownModels = [...new Set(sessions.flatMap((session) => session.generation?.model || []))].sort();
  const tagOptions = knownTags.map((tag) => ({ value: tag, label: tag }));
  const modelOptions = knownModels.map((model) => ({ value: model, label: displayModelName(model) }));
  const projectOptions = mode === "code" ? projects.map((project) => ({ value: project.id, label: workspaceLabel(project, t) })) : [];

  /** Each Chat project's chats, newest first. They are listed there and in no group below. */
  const chatsByProject = useMemo(() => {
    const byProject = new Map(chatProjects.map((project) => [project.id, [] as ChatSession[]]));
    for (const session of sessions) byProject.get(session.workspaceId ?? "")?.push(session);
    for (const [id, list] of byProject) byProject.set(id, sortSessions(list, "activity"));
    return byProject;
  }, [chatProjects, sessions]);
  /** The project's chats that the filter lets through, and with a filter only the projects that have some. */
  const chatsShownIn = (id: string) => (chatsByProject.get(id) ?? []).filter((session) => matching.has(session));
  const shownChatProjects = filtering ? chatProjects.filter((project) => chatsShownIn(project.id).length) : chatProjects;
  const foldKey = (id: string) => (filtering ? `${id} ${JSON.stringify(view.filter)}` : id);
  const isUnfolded = (id: string) => unfolded[foldKey(id)] ?? (filtering || id === activeWorkspaceId);

  const projectOf = (chatId: string) => chatProjects.find((project) => chatsByProject.get(project.id)?.some((chat) => chat.id === chatId))?.id ?? null;

  /** Moves a chat and unfolds the project it went to, so it can be seen where it now is. */
  const moveChat = (chatId: string, projectId: string | null) => {
    if (projectOf(chatId) === projectId) return;
    if (projectId) setUnfolded((before) => ({ ...before, [projectId]: true }));
    onMoveChat?.(chatId, projectId);
  };

  const endDrag = () => {
    setDragged(null);
    setDropPlace(undefined);
  };

  /** Lets the dragged chat land in a project, or with null in the list of the other chats. */
  const dropTarget = (projectId: string | null) => ({
    onDragOver: (event: React.DragEvent) => {
      if (!dragged || projectOf(dragged) === projectId) return;
      event.preventDefault();
      event.dataTransfer.dropEffect = "move";
      setDropPlace(projectId);
    },
    onDragLeave: (event: React.DragEvent) => {
      if (!event.currentTarget.contains(event.relatedTarget as Node | null)) setDropPlace(undefined);
    },
    onDrop: (event: React.DragEvent) => {
      if (!dragged) return;
      event.preventDefault();
      moveChat(dragged, projectId);
      endDrag();
    },
  });

  const filteredSessions = useMemo(
    () => sessions.filter((session) => matching.has(session) && !chatsByProject.has(session.workspaceId ?? "")),
    [sessions, matching, chatsByProject],
  );

  const codeSessionsByProject = useMemo(() => {
    const map = new Map<string, ChatSession[]>();
    for (const project of projects) {
      map.set(project.id, []);
    }
    for (const session of filteredSessions) {
      const wsId = session.workspaceId || projects[0]?.id;
      if (wsId && map.has(wsId)) {
        map.get(wsId)!.push(session);
      }
    }
    for (const [id, list] of map) map.set(id, sortSessions(list, view.sortBy));
    return map;
  }, [projects, filteredSessions, view.sortBy]);

  // A group made into a project shows as that project alone.
  const groups = useMemo(() => view.groups.filter((group) => !chatProjects.some((project) => project.id === group.projectId)), [view.groups, chatProjects]);

  const sections = useMemo(
    () =>
      view.groupBy !== "folder"
        ? arrangeSessions({
            sessions: filteredSessions,
            groupBy: view.groupBy,
            sortBy: view.sortBy,
            groups,
            assignments: view.assignments,
            runningIds: runningSessionIds,
            t,
          })
        : null,
    [view.groupBy, view.sortBy, groups, view.assignments, filteredSessions, runningSessionIds, t],
  );

  const viewMenu = !remote && (
    <span className="inline-flex items-center">
      {onImportSession && <IconButton name="tray-arrow-down" label={t("importSession")} size="sm" onClick={onImportSession} />}
      <SessionFilterMenu
        filter={view.filter}
        folders={view.folders}
        tags={tagOptions}
        models={modelOptions}
        projects={projectOptions}
        onFilter={view.setFilter}
        onSaveFolder={() => {
          setFolderName("");
          setNamingFolder(true);
        }}
        onRemoveFolder={view.removeFolder}
        t={t}
      />
      <SessionViewMenu
        groupBy={view.groupBy}
        sortBy={view.sortBy}
        onGroupBy={view.setGroupBy}
        onSortBy={view.setSortBy}
        byFolder={mode === "code"}
        t={t}
      />
    </span>
  );

  const saveRename = (id: string) => {
    if (renameCancelled.current) {
      renameCancelled.current = false;
      return;
    }
    const trimmed = renameDraft.trim();
    if (trimmed && onRenameChat) {
      onRenameChat(id, trimmed);
    }
    setEditingChatId(null);
  };

  const needsApprovalOf = (session: ChatSession) =>
    remote?.waitingIds.includes(session.id) ||
    session.messages?.some((m) => awaitsApproval(m.steps));

  // Rows in the order they show, for arrow keys and the one row Tab lands on.
  // A filter hides the projects it leaves empty.
  const shownProjects = filtering ? projects.filter((project) => codeSessionsByProject.get(project.id)?.length) : projects;

  const visibleIds =
    sections
      ? [
          ...shownChatProjects.flatMap((project) => (isUnfolded(project.id) ? chatsShownIn(project.id) : [])),
          ...sections.flatMap((section) => section.sessions),
        ].map((session) => session.id)
      : shownProjects.flatMap((project) =>
          collapsedProjects[project.id] ? [] : (codeSessionsByProject.get(project.id) ?? []).map((s) => s.id),
        );
  const tabStop = [focusedId, currentChatId].find((id) => id && visibleIds.includes(id)) ?? visibleIds[0];

  const moveFocus = (from: string, step: number | "first" | "last") => {
    const index = visibleIds.indexOf(from);
    const next =
      step === "first" ? 0 : step === "last" ? visibleIds.length - 1 : Math.min(visibleIds.length - 1, Math.max(0, index + step));
    const id = visibleIds[next];
    if (!id) return;
    setFocusedId(id);
    focusRow(id);
  };

  const startRename = (session: ChatSession) => {
    renameCancelled.current = false;
    setEditingChatId(session.id);
    setRenameDraft(session.title || "");
  };

  // Alt (Option on macOS) with Up or Down opens the chat above or below, also from the message box, which keeps its draft.
  // Any other field with text in it, a terminal, a dialog and the settings keep the keys.
  useEffect(() => {
    const handleKeyDown = (e: KeyboardEvent) => {
      if (!e.altKey || e.ctrlKey || e.metaKey || e.shiftKey || e.defaultPrevented) return;
      if (e.key !== "ArrowUp" && e.key !== "ArrowDown") return;
      if (covered || topModal() || composing(e)) return;
      const target = e.target as Element;
      const isWriting = isChatBox(target);
      const text = target instanceof HTMLInputElement || target instanceof HTMLTextAreaElement ? target.value : target.closest("[contenteditable]")?.textContent;
      if ((text && !isWriting) || target.closest('.xterm, [role="dialog"], [role="menu"], [role="listbox"]')) return;
      const index = visibleIds.indexOf(currentChatId ?? "");
      const next = visibleIds[index < 0 ? 0 : index + (e.key === "ArrowUp" ? -1 : 1)];
      // At either end of the list the caret would jump in the text instead.
      if (next || isWriting) e.preventDefault();
      if (!next) return;
      onSelectChat(next);
      if (isWriting) focusChatBox();
    };
    window.addEventListener("keydown", handleKeyDown);
    return () => window.removeEventListener("keydown", handleKeyDown);
  });

  const rowKeys = (session: ChatSession) => (e: React.KeyboardEvent) => {
    const moves: Record<string, number | "first" | "last"> = {
      ArrowDown: 1,
      ArrowUp: -1,
      Home: "first",
      End: "last",
    };
    if (e.altKey) return;
    if (e.key in moves) moveFocus(session.id, moves[e.key]);
    else if (e.key === "F2" && onRenameChat) startRename(session);
    else if (e.key === "Delete") setConfirmDeleteId(session.id);
    else if (e.key === "ContextMenu" || (e.key === "F10" && e.shiftKey)) setMenuFor(session.id);
    else return;
    e.preventDefault();
  };

  const transcriptEntries = (session: ChatSession, onChange: (view: TranscriptView) => void): MenuEntry[] => [
    { type: "separator", id: "sep-transcript" },
    {
      type: "heading",
      id: "transcript",
      label: (
        <span className="flex items-center justify-between gap-3">
          {t("transcript")}
          <Kbd>{keyLabel("Mod+O")}</Kbd>
        </span>
      ),
    },
    ...TRANSCRIPT_VIEWS.map((view) => ({
      id: `transcript-${view}`,
      label: t(TRANSCRIPT_VIEW_LABEL[view]),
      checked: viewOf(transcriptView, session) === view,
      onSelect: () => onChange(view),
    })),
  ];

  /** What a chat has to tell in the list: it waits for an answer, works, or has news. */
  const statusOf = (session: ChatSession) => {
    if (needsApprovalOf(session)) return { label: t("approvalNeeded"), mark: <StatusDot status="warn" /> };
    if (runningSessionIds.includes(session.id)) return { label: t("working"), mark: <Spark /> };
    if (session.unread) return { label: t("unread"), mark: <span className="w-2 h-2 rounded-full border border-text-secondary" /> };
    return null;
  };

  const statusMark = (status: ReturnType<typeof statusOf>, className: string) => (
    <span
      className={`w-4 h-4 shrink-0 flex items-center justify-center ${className}`}
      title={status?.label}
      role={status ? "img" : undefined}
      aria-label={status?.label}
    >
      {status?.mark}
    </span>
  );

  const renderSessionRow = (session: ChatSession) => {
    const isSelected = session.id === currentChatId;
    const isEditing = editingChatId === session.id;

    const items: MenuEntry[] = [
      ...(onRenameChat
        ? [
            {
              id: "rename",
              label: t("rename"),
              icon: <Icon name="pencil-simple" size={16} />,
              shortcut: "F2",
              onSelect: () => startRename(session),
            },
          ]
        : []),
      ...(onPinChat
        ? [
            {
              id: "pin",
              label: session.pinned ? t("unpinSession") : t("pinSession"),
              icon: <Icon name="push-pin" size={16} />,
              onSelect: () => onPinChat(session.id),
            },
          ]
        : []),
      ...(onExportChat
        ? [{ id: "export", label: t("exportEllipsis"), icon: <Icon name="download-simple" size={16} />, onSelect: () => setExportFor(session.id) }]
        : []),
      ...(remote
        ? []
        : [
            {
              id: "tags",
              label: t("sessionTagsEllipsis"),
              icon: <Icon name="pencil-simple" size={16} />,
              onSelect: () => setTagsFor(session.id),
            },
          ]),
      ...(onMoveChat && mode === "chat"
        ? [
            {
              id: "move-to-project",
              label: `${t("moveToProject")}…`,
              icon: <Icon name="folder-simple" size={16} />,
              onSelect: () => setProjectFor(session.id),
            },
          ]
        : []),
      // Groups sort the list below the projects, so a chat in a project has nothing to gain from one.
      ...(chatsByProject.has(session.workspaceId ?? "")
        ? [
            {
              id: "remove-from-project",
              label: t("removeFromProject"),
              icon: <Icon name="sign-out" size={16} />,
              onSelect: () => {
                nextRow.current = session.id;
                moveChat(session.id, null);
              },
            },
          ]
        : remote
          ? []
          : [
              {
                id: "move-to-group",
                label: t("moveToGroupEllipsis"),
                icon: <Icon name="folder-simple" size={16} />,
                onSelect: () => setMoveFor(session.id),
              },
            ]),
      ...(onChangeChatView ? transcriptEntries(session, onChangeChatView) : []),
      { type: "separator", id: "sep" },
      {
        id: "delete",
        label: t("delete"),
        icon: <Icon name="trash" size={16} />,
        shortcut: keyLabel("Del"),
        danger: true,
        onSelect: () => setConfirmDeleteId(session.id),
      },
    ];

    return (
      <div
        key={session.id}
        draggable={mode === "chat" && Boolean(onMoveChat) && !isEditing}
        onDragStart={(e) => {
          e.dataTransfer.setData("text/plain", session.title);
          e.dataTransfer.effectAllowed = "move";
          setDragged(session.id);
        }}
        onDragEnd={endDrag}
        onContextMenu={(e) => {
          e.preventDefault();
          setMenuFor(session.id);
        }}
        className={`group relative flex items-center h-8 rounded-sm text-[0.8125rem] select-none transition-colors duration-120 ${
          isSelected ? "bg-surface-raised text-text-primary" : "text-text-primary hover:bg-surface-raised/60"
        }`}
      >
        {isEditing ? (
          <input
            ref={renameInputRef}
            value={renameDraft}
            aria-label={t("rename")}
            onChange={(e) => setRenameDraft(e.target.value)}
            onKeyDown={(e) => {
              if (composing(e)) return;
              if (e.key !== "Enter" && e.key !== "Escape") return;
              // The focus moves to the row during this press, and Enter would then click it.
              e.preventDefault();
              nextRow.current = session.id;
              if (e.key === "Enter") saveRename(session.id);
              else {
                renameCancelled.current = true;
                setEditingChatId(null);
              }
            }}
            onBlur={() => saveRename(session.id)}
            className="flex-1 min-w-0 ms-1.5 me-8 bg-surface-base border border-rule-control rounded-xs px-1 text-xs text-text-primary outline-none"
          />
        ) : (
          <button
            type="button"
            data-session-row={session.id}
            tabIndex={session.id === tabStop ? 0 : -1}
            aria-current={isSelected ? "page" : undefined}
            onClick={() => onSelectChat(session.id)}
            onFocus={() => setFocusedId(session.id)}
            onKeyDown={rowKeys(session)}
            className="flex-1 min-w-0 h-full flex items-center ps-2 pe-1 rounded-sm text-start cursor-pointer outline-none focus-visible:ring-1 focus-visible:ring-focus"
          >
            {statusMark(statusOf(session), "me-2.5")}
            <ChatTitle title={session.title || t("newDiscussion")} className={menuFor === session.id ? "me-6" : "group-hover:me-6 group-has-[[aria-haspopup]:focus-visible]:me-6"} />
          </button>
        )}

        {/* Over the end of the title, which steps aside only while the button shows. */}
        <div className="absolute inset-y-0 end-0 flex items-center">
          <Menu
            label={t("sessionActions")}
            align="end"
            fitWindow
            items={items}
            open={menuFor === session.id}
            onOpenChange={(next) => setMenuFor(next ? session.id : null)}
            trigger={(props) => (
              <button
                {...props}
                type="button"
                tabIndex={-1}
                onKeyDown={rowKeys(session)}
                aria-label={t("sessionActions")}
                title={t("sessionActions")}
                className={`grid size-6 place-items-center me-1 shrink-0 rounded-xs hover:text-text-primary cursor-pointer outline-none focus-visible:ring-1 focus-visible:ring-focus ${
                  menuFor === session.id ? "opacity-100" : "opacity-0 group-hover:opacity-100 focus-visible:opacity-100"
                }`}
              >
                <Icon name="dots-three" size={14} />
              </button>
            )}
          />
        </div>
      </div>
    );
  };

  const deleteChat = (e: React.MouseEvent, id: string) => {
    const index = visibleIds.indexOf(id);
    nextRow.current = visibleIds[index + 1] ?? visibleIds[index - 1] ?? "";
    onDeleteChat(e, id);
  };

  const makeProject = async (group: string, name: string) => {
    const projectId = await onNewChatProject?.(name, sessions.filter((session) => view.assignments[session.id] === group && !projectOf(session.id)).map((session) => session.id));
    if (projectId) view.linkGroup(group, projectId);
  };

  const removeGroup = (id: string) => {
    nextRow.current = sections?.find((section) => section.customId === id)?.sessions[0]?.id ?? tabStop ?? "";
    view.removeGroup(id);
  };

  const closeNewGroup = () => {
    nextRow.current = newGroupFor;
    setNewGroupFor(null);
  };

  const createGroup = () => {
    const name = newGroupName.trim();
    if (name && newGroupFor) view.assign(newGroupFor, view.addGroup(name));
    closeNewGroup();
  };

  const saveFolder = () => {
    const name = folderName.trim();
    if (name) view.addFolder(name, view.filter);
    setNamingFolder(false);
  };

  const confirmDelete = sessions.find((s) => s.id === confirmDeleteId);

  return (
    <>
      <aside
        data-region="sidebar"
        style={{ width: open ? `${width}px` : "0px" }}
        // Closed or under Settings, it leaves the tab order and the accessibility tree as well as the screen.
        inert={!open || covered}
        className={`relative h-full flex flex-col flex-shrink-0 border-rule ${SIDEBAR_SURFACE} transition-[width] duration-240 ease-out motion-reduce:transition-none overflow-hidden z-20 ${
          open ? SIDEBAR_EDGE : "pointer-events-none"
        } ${className}`}
      >
        <div style={{ width: `${width}px` }} className="h-full flex flex-col min-w-0">
          {/* Mode switch, then flat navigation rows */}
          <div className="px-2 pt-2 pb-1 space-y-2 shrink-0">
            <SegmentedControl
              fill
              options={[
                {
                  value: "chat",
                  label: t("chatMode"),
                  icon: <Icon name="chat-circle" size={14} />,
                },
                {
                  value: "code",
                  label: t("codeMode"),
                  icon: <Icon name="code" size={14} />,
                },
              ]}
              value={mode}
              onChange={(v) => onSwitchMode(v as AppMode)}
            />

            <div className="space-y-0.5">
              {/* A paired device adds no project, so without one a session has no place. */}
              {(!remote || mode === "chat" || projects.length > 0) && (
                <NavRow
                  icon="plus"
                  label={mode === "code" ? (codeHome ? t("newProject") : t("newSession")) : t("newDiscussion")}
                  // A browser keeps this key for a window of its own.
                  shortcut={remote ? undefined : keyLabel("Mod+N")}
                  onClick={mode === "code" && codeHome ? onNewProject : onNewChat}
                />
              )}
              {onOpenPalette && <NavRow icon="magnifying-glass" label={t("search")} shortcut={keyLabel("Mod+K")} onClick={onOpenPalette} />}
              {mode === "chat" && onViewTalk && <NavRow icon="waveform" label={t("talk")} badge={{ text: t("wipShort"), title: t("workInProgress") }} onClick={onViewTalk} />}
            </div>
          </div>

          {/* Sessions list area */}
          <div ref={listRef} className="flex flex-1 flex-col overflow-y-auto px-2 py-2 space-y-3 min-h-0">
            {filtering && (
              <div className="space-y-1 px-2">
                <Chip
                  selected
                  icon={<Icon name="funnel" size={16} />}
                  label={[view.filter.tag, view.filter.model && displayModelName(view.filter.model), projectOptions.find((option) => option.value === view.filter.project)?.label]
                    .filter(Boolean)
                    .join(" · ")}
                  title={t("filterClear")}
                  onClick={() => view.setFilter({})}
                />
                {matching.size === 0 && <p className="text-xs text-text-secondary">{t("noMatchingSessions")}</p>}
              </div>
            )}
            {mode === "chat" && onNewChatProject && (
              <ChatProjects
                projects={chatProjects}
                listed={shownChatProjects}
                shownId={sessions.some((session) => session.id === currentChatId) ? null : activeWorkspaceId}
                isOpen={isUnfolded}
                onToggle={(id) => setUnfolded((before) => ({ ...before, [foldKey(id)]: !isUnfolded(id) }))}
                rowsOf={(id) => {
                  const chats = chatsShownIn(id);
                  if (chats.length === 0) return <div className="ps-[34px] pe-2 py-1 text-[0.6875rem] text-text-tertiary">{emptyText}</div>;
                  return chats.map(renderSessionRow);
                }}
                markOf={(id) => {
                  const status = (chatsByProject.get(id) ?? []).map(statusOf).find(Boolean);
                  return status ? statusMark(status, "") : null;
                }}
                onShow={onSelectWorkspace}
                dropTarget={dropTarget}
                dropId={dropPlace ?? null}
                moving={projectFor === null ? null : { from: projectOf(projectFor) }}
                onMove={(projectId) => {
                  nextRow.current = projectFor;
                  if (projectFor) moveChat(projectFor, projectId);
                  setProjectFor(null);
                }}
                onMoveCancelled={() => setProjectFor(null)}
                chatCount={(id) => chatsByProject.get(id)?.length ?? 0}
                onDelete={
                  onDeleteChatProject &&
                  ((id, withChats) => {
                    nextRow.current = "";
                    onDeleteChatProject(id, withChats);
                  })
                }
                onCreate={(name) => {
                  void onNewChatProject(name, projectFor ? [projectFor] : undefined);
                  setProjectFor(null);
                }}
                onRename={(id, name) => onRenameProject?.(id, name)}
                t={t}
              />
            )}
            {sections ? (
              <div {...(mode === "chat" ? dropTarget(null) : {})} className={`grow space-y-3 min-h-16 rounded-sm ${dropPlace === null ? DROP_MARK : ""}`}>
                {sections.length === 0 && <div className="flex justify-end">{viewMenu}</div>}
                {sections.map((section, index) => (
                  <div key={section.id} className="space-y-1">
                    {(section.label || index === 0) && (
                      <div className="group flex items-center justify-between gap-1 ps-2 text-xs font-medium text-text-tertiary">
                        <span className="flex-1 min-w-0 truncate">{section.label}</span>
                        {index === 0 && viewMenu}
                        {section.customId && mode === "chat" && onNewChatProject && (
                          <button
                            type="button"
                            onClick={() => void makeProject(section.customId!, section.label)}
                            title={t("makeProject")}
                            aria-label={`${t("makeProject")} ${section.label}`}
                            className="grid size-6 place-items-center opacity-0 group-hover:opacity-100 focus-visible:opacity-100 hover:text-text-primary cursor-pointer"
                          >
                            <Icon name="folder-simple-plus" size={14} />
                          </button>
                        )}
                        {section.customId && (
                          <button
                            type="button"
                            onClick={() =>
                              // An empty group is quickly made again, so only one that holds chats asks first.
                              sessions.some((session) => view.assignments[session.id] === section.customId) ? setDeletingGroup({ id: section.customId!, name: section.label }) : removeGroup(section.customId!)
                            }
                            title={t("deleteGroup")}
                            aria-label={`${t("deleteGroup")} ${section.label}`}
                            className="grid size-6 place-items-center opacity-0 group-hover:opacity-100 focus-visible:opacity-100 hover:text-text-primary cursor-pointer"
                          >
                            <Icon name="x" size={12} />
                          </button>
                        )}
                      </div>
                    )}
                    {section.sessions.length === 0 ? (
                      <div className="ps-[34px] pe-2 py-1 text-[0.6875rem] text-text-tertiary">{emptyText}</div>
                    ) : (
                      section.sessions.map(renderSessionRow)
                    )}
                  </div>
                ))}
                {sessions.length === 0 &&
                  (mode === "chat" ? (
                    <div className="p-4 text-center text-xs text-text-secondary space-y-2">
                      <p>{emptyText}</p>
                      <button
                        onClick={onNewChat}
                        className="inline-flex items-center gap-1 text-xs font-medium text-text-primary hover:underline cursor-pointer"
                      >
                        <Icon name="plus" size={12} />
                        <span>{t("newDiscussion")}</span>
                      </button>
                    </div>
                  ) : (
                    <p className="p-4 text-center text-xs text-text-secondary">{emptyText}</p>
                  ))}
              </div>
            ) : (
              <>
                <div className="flex items-center justify-between gap-1 ps-2 text-xs font-medium text-text-tertiary">
                  <span className="flex-1 min-w-0 truncate">{t("projects")}</span>
                  {viewMenu}
                </div>
                {shownProjects.map((project) => {
                  const projectSessions = codeSessionsByProject.get(project.id) || [];
                  const isCollapsed = collapsedProjects[project.id];

                  return (
                    <div key={project.id} className="space-y-1">
                      <div
                        className={`group relative flex items-center h-7 rounded-sm text-xs font-semibold hover:text-text-primary hover:bg-surface-raised/40 select-none ${
                          project.id === activeWorkspaceId ? "text-text-primary" : "text-text-secondary"
                        }`}
                      >
                        <button
                          type="button"
                          aria-expanded={!isCollapsed}
                          onClick={() => toggleProject(project.id)}
                          className={`flex-1 h-full flex items-center gap-1.5 min-w-0 px-2 rounded-sm text-start cursor-pointer outline-none focus-visible:ring-1 focus-visible:ring-focus ${
                            isDefault(project) ? "group-hover:pe-7 group-has-[div_:focus-visible]:pe-7" : "group-hover:pe-[52px] group-has-[div_:focus-visible]:pe-[52px]"
                          }`}
                        >
                          <Icon
                            name={isCollapsed ? "caret-right" : "caret-down"}
                            size={12}
                            className="text-text-tertiary shrink-0"
                          />
                          <Icon name="folder-simple" size={14} className="shrink-0" />
                          <span className="truncate">{workspaceLabel(project, t)}</span>
                        </button>

                        <div className="absolute inset-y-0 end-0 flex items-center pe-1 opacity-0 group-hover:opacity-100 focus-within:opacity-100">
                          <button
                            onClick={(e) => {
                              e.stopPropagation();
                              if (remote) return remote.onNewIn(project.id);
                              onSelectWorkspace(project.id);
                              onNewChat();
                            }}
                            title={t("newSessionInProject")}
                            aria-label={t("newSessionInProject")}
                            className="grid size-6 place-items-center rounded-xs hover:text-text-primary cursor-pointer outline-none focus-visible:ring-1 focus-visible:ring-focus"
                          >
                            <Icon name="plus" size={12} />
                          </button>
                          {!isDefault(project) && !remote && (
                            <Menu
                              label={t("projectActions")}
                              align="end"
                              items={[
                                {
                                  id: "new",
                                  label: t("newSessionInProject"),
                                  icon: <Icon name="plus" size={16} />,
                                  onSelect: () => {
                                    onSelectWorkspace(project.id);
                                    onNewChat();
                                  },
                                },
                                ...(onNewTask && project.rootPath && !project.settings.worktree
                                  ? [
                                      {
                                        id: "task",
                                        label: t("newTaskWorktree"),
                                        icon: <Icon name="git-branch" size={16} />,
                                        onSelect: () => onNewTask(project.id),
                                      },
                                    ]
                                  : []),
                                {
                                  id: "settings",
                                  label: t("projectSettings"),
                                  icon: <Icon name="gear-six" size={16} />,
                                  onSelect: () => {
                                    onSelectWorkspace(project.id);
                                    onOpenSettings("projects");
                                  },
                                },
                                { type: "separator", id: "sep" },
                                {
                                  id: "remove",
                                  label: t("removeProject"),
                                  icon: <Icon name="x" size={16} />,
                                  danger: true,
                                  onSelect: () => onRemoveWorkspace(project.id),
                                },
                              ]}
                              trigger={(props) => (
                                <button
                                  {...props}
                                  type="button"
                                  title={t("projectActions")}
                                  aria-label={t("projectActions")}
                                  className="grid size-6 place-items-center rounded-xs hover:text-text-primary cursor-pointer outline-none focus-visible:ring-1 focus-visible:ring-focus"
                                >
                                  <Icon name="dots-three" size={12} />
                                </button>
                              )}
                            />
                          )}
                        </div>
                      </div>

                      {!isCollapsed && (
                        <div className="ps-1.5 space-y-0.5 border-s border-rule ms-3.5">
                          {projectSessions.length === 0 ? (
                            <div className="ps-[34px] pe-2 py-1 text-[0.6875rem] text-text-tertiary">{emptyText}</div>
                          ) : (
                            projectSessions.map(renderSessionRow)
                          )}
                        </div>
                      )}
                    </div>
                  );
                })}
              </>
            )}
          </div>

          {/* Footer: Settings */}
          <div className={`p-2 border-t border-rule space-y-1 shrink-0 ${SIDEBAR_SURFACE}`}>
            {remote?.pages.map((page) => <NavRow key={page.id} icon={page.icon} label={page.label} current={page.current} onClick={page.onOpen} />)}
            {/* Settings Row */}
            {!remote && (
              <button
                onClick={() => onOpenSettings("general")}
                aria-label={t("settings")}
                title={`${t("settings")} (${keyLabel("Mod+,")})`}
                className="w-full flex items-center justify-between h-8 px-2 rounded-sm text-[0.8125rem] text-text-primary hover:bg-surface-raised transition-colors cursor-pointer outline-none focus-visible:ring-1 focus-visible:ring-focus"
              >
                <div className="flex items-center gap-2.5">
                  <Icon name="gear-six" size={16} className="text-text-secondary" />
                  <span>{t("settings")}</span>
                </div>
                <span className="text-[0.6875rem] text-text-tertiary">{keyLabel("Mod+,")}</span>
              </button>
            )}
          </div>
        </div>

        {/* Resize Handle */}
        {open && (
          <ResizeHandle
            label={t("resizePane")}
            width={width}
            min={MIN_SIDEBAR_WIDTH}
            max={MAX_SIDEBAR_WIDTH}
            side="end"
            onResize={resizeTo}
            onMouseDown={handleStartResize}
            className="absolute end-0 top-0 bottom-0 w-1 z-30"
          />
        )}
      </aside>
      <Dialog
        open={Boolean(confirmDelete)}
        onClose={() => setConfirmDeleteId(null)}
        title={t("deleteSessionTitle")}
        description={t("deleteSessionBody").replace("{title}", confirmDelete?.title || t("newDiscussion"))}
        closeLabel={t("closeDialog")}
        actions={
          <>
            <Button variant="secondary" onClick={() => setConfirmDeleteId(null)} data-autofocus>
              {t("cancel")}
            </Button>
            <Button
              variant="danger"
              onClick={(e) => {
                if (confirmDelete) deleteChat(e, confirmDelete.id);
                setConfirmDeleteId(null);
              }}
            >
              {t("delete")}
            </Button>
          </>
        }
      />
      {deletingGroup && (
        <ConfirmDialog
          title={t("deleteServerTitle").replace("{name}", () => deletingGroup.name)}
          body={t("deleteGroupBody")}
          confirmLabel={t("delete")}
          cancelLabel={t("cancel")}
          onCancel={() => setDeletingGroup(null)}
          onConfirm={() => {
            removeGroup(deletingGroup.id);
            setDeletingGroup(null);
          }}
        />
      )}
      {onExportChat && (
        <ExportDialog
          open={exportFor !== null}
          onClose={() => setExportFor(null)}
          t={t}
          onExport={(format, choices) => exportFor && onExportChat(exportFor, format, choices)}
          onCopy={onCopyChat ? (format, choices) => exportFor && onCopyChat(exportFor, format, choices) : undefined}
        />
      )}
      {tagsFor !== null && (
        <TagsDialog
          initial={view.tags[tagsFor] ?? []}
          known={knownTags}
          onSave={(tags) => view.setTags(tagsFor, tags)}
          onClose={() => setTagsFor(null)}
          t={t}
        />
      )}
      <Dialog
        open={namingFolder}
        onClose={() => setNamingFolder(false)}
        title={t("smartFolderSave")}
        closeLabel={t("closeDialog")}
        width={380}
        actions={
          <>
            <Button variant="secondary" onClick={() => setNamingFolder(false)}>
              {t("cancel")}
            </Button>
            <Button onClick={saveFolder} disabled={!folderName.trim()}>
              {t("save")}
            </Button>
          </>
        }
      >
        <input
          data-autofocus
          value={folderName}
          aria-label={t("smartFolderName")}
          placeholder={t("smartFolderName")}
          onChange={(event) => setFolderName(event.target.value)}
          onKeyDown={(event) => {
            if (event.key !== "Enter" || composing(event)) return;
            event.preventDefault();
            saveFolder();
          }}
          className="w-full h-9 px-3 rounded-sm bg-surface-tint border border-rule text-[0.875rem] text-text-primary placeholder:text-text-tertiary outline-none focus:border-rule-control"
        />
      </Dialog>
      <Dialog
        open={moveFor !== null}
        onClose={() => setMoveFor(null)}
        title={t("moveToGroup")}
        closeLabel={t("closeDialog")}
        width={320}
        actions={
          <Button
            variant="secondary"
            onClick={() => {
              setNewGroupName("");
              setNewGroupFor(moveFor);
              setMoveFor(null);
            }}
          >
            {t("newGroup")}
          </Button>
        }
      >
        {groups.length === 0 ? (
          <p className="text-[0.8125rem] text-text-secondary">{t("noGroupsYet")}</p>
        ) : (
          <div role="group" aria-label={t("moveToGroup")} className="flex flex-col gap-0.5">
            {groups.map((group) => {
              const current = moveFor !== null && view.assignments[moveFor] === group.id;
              return (
                <button
                  key={group.id}
                  type="button"
                  aria-pressed={current}
                  onClick={() => {
                    if (moveFor) view.assign(moveFor, current ? null : group.id);
                    nextRow.current = moveFor;
                    setMoveFor(null);
                  }}
                  className="flex items-center gap-2 h-8 px-2 rounded-sm text-start text-[0.8125rem] text-text-primary hover:bg-surface-raised cursor-pointer"
                >
                  <span className="flex-1 min-w-0 truncate">{group.name}</span>
                  {current && <Icon name="check" size={14} />}
                </button>
              );
            })}
          </div>
        )}
      </Dialog>
      <Dialog
        open={newGroupFor !== null}
        onClose={closeNewGroup}
        title={t("newGroup")}
        closeLabel={t("closeDialog")}
        width={380}
        actions={
          <>
            <Button variant="secondary" onClick={closeNewGroup}>
              {t("cancel")}
            </Button>
            <Button onClick={createGroup} disabled={!newGroupName.trim()}>
              {t("save")}
            </Button>
          </>
        }
      >
        <input
          data-autofocus
          value={newGroupName}
          aria-label={t("groupName")}
          placeholder={t("groupName")}
          onChange={(e) => setNewGroupName(e.target.value)}
          onKeyDown={(e) => {
            if (e.key !== "Enter" || composing(e)) return;
            // The focus moves to a row during this press, and Enter would then click it.
            e.preventDefault();
            createGroup();
          }}
          className="w-full h-9 px-3 rounded-sm bg-surface-tint border border-rule text-[0.875rem] text-text-primary placeholder:text-text-tertiary outline-none focus:border-rule-control"
        />
      </Dialog>
    </>
  );
}
export default Sidebar;
