import { useCallback, useEffect, useRef, useState } from "react";
import { isChatProject } from "./modes";
import {
  DEFAULT_WORKSPACE_ID,
  createChatProject,
  createProject,
  fallbackWorkspace,
} from "../workspaces";
import {
  addGrant as withGrant,
  widenCommandGrants,
} from "../agent/permissions";
import type { Grant } from "../agent/permissions";
import { writeLocalStorage } from "../utils";
import type { PermissionMode, Workspace } from "../types";
import { backendError } from "../backendErrors";
import { logSwallow } from "../logger";
import { uiText } from "../i18n";
import { projectMoved } from "./smartMove";

export const ACTIVE_WORKSPACE_KEY = "draggy_workspace";

/** The saved projects could not be read, or the last change was not saved. */
export type ProjectsProblem = { unread: true } | { unread: false; reason: string };

export function projectsProblemText(problem: ProjectsProblem, t: (key: string) => string): string {
  return problem.unread ? t("projectsNotRead") : t("projectsNotSaved").replace("{reason}", () => backendError(problem.reason));
}

/** The database may be busy for a moment while the computer starts. */
const READ_AGAIN_AFTER_MS = 5000;

export interface WorkspaceStore {
  /** Whether the saved projects are known. Until then there is only a stand-in, which is never saved. */
  ready: boolean;
  problem: ProjectsProblem | null;
  dismissProblem: () => void;
  workspaces: Workspace[];
  active: Workspace;
  /** Whether the first read of the list is over, even if it failed. Until then `active` is a stand-in for the open project. */
  listed: boolean;
  /** The project that opens, known before the list is read. `active` stands in for it until then. */
  activeId: string;
  select: (id: string) => void;
  /** Asks for a folder, makes a project of it at the given permission mode, and switches to it. */
  addProject: (permissionMode?: PermissionMode) => Promise<Workspace | null>;
  /** Makes a project in Chat, and switches to it unless `stay` is set. */
  addChatProject: (name: string, stay?: boolean) => Promise<{ workspace?: Workspace; error?: string }>;
  /** Removes a project and the sessions in it. The folder is left alone. */
  remove: (id: string) => Promise<{ removed: boolean; error?: string }>;
  /** Makes a task project in a new git worktree of a project, and switches to it. */
  addTask: (parentId: string) => Promise<{ workspace?: Workspace; error?: string }>;
  rename: (id: string, name: string) => Promise<void>;
  /** Saves what a Chat project tells the model. */
  setInstructions: (id: string, instructions: string) => void;
  /** Changes a workspace's permission mode, and saves it with the mode to go back to, if any. */
  setPermissionMode: (id: string, mode: PermissionMode, planReturn?: PermissionMode) => void;
  /** Moves every project on Accept edits to the given mode. False while the projects are not read, or when one was not saved. */
  moveAcceptEdits: (to: PermissionMode) => Promise<boolean>;
  /** Takes back something the user had always allowed in a workspace. */
  revokeGrant: (id: string, grant: Grant) => void;
  /** Keeps a permission the user granted for good, on the open workspace. */
  addGrant: (grant: Grant) => void;
}

/** Drops keys from features that were removed, such as the old checks-after-edits `lintLoop`, so the next save leaves them behind. */
export function withoutRetiredSettings<T extends object | undefined>(settings: T): T {
  if (!settings || !("lintLoop" in settings)) return settings;
  const { lintLoop: _retired, ...rest } = settings as T & { lintLoop?: unknown };
  return rest as T;
}

const asSaved = (one: Workspace): Workspace => ({
  ...one,
  settings: withoutRetiredSettings(one.settings),
  grants: widenCommandGrants(one.grants),
});

/** The known workspaces and the one in front. The list is in the database; the last open one is a
 * local preference, read synchronously to reopen there. */
export function useWorkspaces(): WorkspaceStore {
  const [workspaces, showWorkspaces] = useState<Workspace[]>(() => [fallbackWorkspace()]);
  // The list as of the last change, for a second change before React has shown the first.
  const latest = useRef(workspaces);
  const setWorkspaces = useCallback((next: Workspace[]) => {
    latest.current = next;
    showWorkspaces(next);
  }, []);
  const [ready, setReady] = useState(() => !window.draggy?.workspaces);
  const [problem, setProblem] = useState<ProjectsProblem | null>(null);
  const dismissProblem = useCallback(() => setProblem(null), []);
  const [activeId, setActiveId] = useState<string>(
    () => localStorage.getItem(ACTIVE_WORKSPACE_KEY) || DEFAULT_WORKSPACE_ID,
  );
  const [listed, setListed] = useState(() => !window.draggy?.workspaces);

  /** Goes to the chats when the open project is gone, so its id is not kept as the open one. */
  const leaveIfGone = useCallback((gone: (id: string) => boolean) => {
    setActiveId((current) => {
      if (current === DEFAULT_WORKSPACE_ID || !gone(current)) return current;
      writeLocalStorage(ACTIVE_WORKSPACE_KEY, DEFAULT_WORKSPACE_ID);
      return DEFAULT_WORKSPACE_ID;
    });
  }, []);

  useEffect(() => {
    const api = window.draggy?.workspaces;
    if (!api) return;

    let cancelled = false;
    let again: ReturnType<typeof setTimeout> | undefined;

    const read = (first: boolean) =>
      api
        .list()
        .then((result) => {
          if (cancelled) return;
          if (!result?.success) throw new Error(result?.error ?? uiText("databaseNoResult"));
          const found = result.workspaces;
          if (found?.length) {
            leaveIfGone((id) => !found.some((one) => one.id === id));
            setWorkspaces(found.map(asSaved));
          }
          setProblem(null);
          setReady(true);
        })
        .catch((error: unknown) => {
          if (cancelled) return;
          logSwallow("app", error, "nothing is saved over the projects, and they are read again");
          if (first) setProblem({ unread: true });
          again = setTimeout(() => void read(false), READ_AGAIN_AFTER_MS);
        })
        .finally(() => {
          // A first read that failed lets the chats be used, without the projects.
          if (!cancelled) setListed(true);
        });
    void read(true);

    return () => {
      cancelled = true;
      clearTimeout(again);
    };
  }, [leaveIfGone, setWorkspaces]);

  /** The save still running. The next one waits for it, or an older list of permissions could come last. */
  const saving = useRef<Promise<boolean> | null>(null);
  const save = useCallback(
    (workspace: Workspace): Promise<boolean> => {
      const api = window.draggy?.workspaces;
      if (!api || !ready) return Promise.resolve(false);
      const send = async () => {
        try {
          const result = await api.save(workspace);
          if (!result?.success) throw new Error(result?.error ?? uiText("databaseNoResult"));
          setProblem(null);
          return true;
        } catch (error) {
          setProblem({ unread: false, reason: error instanceof Error ? error.message : String(error) });
          return false;
        }
      };
      const mine: Promise<boolean> = (saving.current ? saving.current.then(send) : send()).finally(() => {
        if (saving.current === mine) saving.current = null;
      });
      saving.current = mine;
      return mine;
    },
    [ready],
  );

  const select = useCallback((id: string) => {
    setActiveId(id);
    // Versions without Chat projects would start new chats inside a workspace they cannot show.
    const inChat = isChatProject(latest.current.find((one) => one.id === id));
    writeLocalStorage(ACTIVE_WORKSPACE_KEY, inChat ? DEFAULT_WORKSPACE_ID : id);
  }, []);

  const addProject = useCallback(
    async (permissionMode?: PermissionMode) => {
      const api = window.draggy?.workspaces;
      if (!api) return null;

      const picked = await api.pickFolder();
      if (!picked?.success || !picked.path) return null;

      const project = createProject("", picked.path);
      if (permissionMode) project.permissionMode = permissionMode;

      const saved = await api.save(project);
      if (!saved?.success || !saved.workspace) return null;

      const workspace = saved.workspace;
      setWorkspaces([...latest.current, workspace]);
      select(workspace.id);

      return workspace;
    },
    [select, setWorkspaces],
  );

  const addChatProject = useCallback(async (name: string, stay = false) => {
    const saved = await window.draggy?.workspaces?.save(createChatProject(name));
    const workspace = saved?.workspace;
    if (!saved?.success || !workspace) return { error: saved?.error };
    setWorkspaces([...latest.current, workspace]);
    if (!stay) select(workspace.id);
    return { workspace };
  }, [select, setWorkspaces]);

  /** Makes a task project in a new worktree of a project and opens it. */
  const addTask = useCallback(
    async (parentId: string): Promise<{ workspace?: Workspace; error?: string }> => {
      const api = window.draggy?.worktree;
      if (!api) return {};
      const made = await api.create(parentId, "", "app");
      if (!made?.success || !made.workspace) return { error: made?.error };
      const workspace = made.workspace;
      setWorkspaces([...latest.current, workspace]);
      select(workspace.id);
      return { workspace };
    },
    [select, setWorkspaces],
  );

  const remove = useCallback(async (id: string): Promise<{ removed: boolean; error?: string }> => {
    const api = window.draggy?.workspaces;
    if (!api || id === DEFAULT_WORKSPACE_ID) return { removed: false };

    const result = await api.remove(id);
    if (!result?.success) return { removed: false, error: result?.error };

    setWorkspaces(latest.current.filter((one) => one.id !== id));
    leaveIfGone((open) => open === id);

    return { removed: true };
  }, [leaveIfGone, setWorkspaces]);

  const change = useCallback(
    async (id: string, patch: (current: Workspace) => Partial<Workspace>) => {
      const current = latest.current.find((one) => one.id === id);
      if (!current) return true;
      const updated: Workspace = { ...current, ...patch(current), updatedAt: Date.now() };
      setWorkspaces(latest.current.map((one) => (one.id === id ? updated : one)));
      return save(updated);
    },
    [save, setWorkspaces],
  );

  const rename = useCallback(
    async (id: string, name: string) => void (await change(id, () => ({ name: name.trim() }))),
    [change],
  );

  const setInstructions = useCallback(
    (id: string, instructions: string) => {
      void change(id, (current) => ({ settings: { ...current.settings, instructions: instructions.trim() || undefined } }));
    },
    [change],
  );

  const setPermissionMode = useCallback(
    (id: string, mode: PermissionMode, planReturn?: PermissionMode) => {
      void change(id, (current) => ({ permissionMode: mode, settings: { ...current.settings, planReturn } }));
    },
    [change],
  );

  const moveAcceptEdits = useCallback(
    async (to: PermissionMode) => {
      if (!ready) return false;
      const waiting = latest.current.filter((one) => projectMoved(one, to) !== one);
      const saved = await Promise.all(waiting.map((one) => change(one.id, (current) => projectMoved(current, to))));
      return saved.every(Boolean);
    },
    [change, ready],
  );

  const revokeGrant = useCallback(
    (id: string, grant: Grant) => {
      const same = (one: Grant) => one.tool === grant.tool && (one.target ?? "") === (grant.target ?? "");
      void change(id, (current) => ({ grants: current.grants.filter((one) => !same(one)) }));
    },
    [change],
  );

  const active =
    workspaces.find((one) => one.id === activeId) ??
    workspaces[0] ??
    fallbackWorkspace();

  const activeNow = active.id;
  const addGrant = useCallback(
    (grant: Grant) => void change(activeNow, (current) => ({ grants: withGrant(current.grants, grant) })),
    [activeNow, change],
  );

  return {
    ready,
    problem,
    dismissProblem,
    workspaces,
    active,
    listed,
    activeId,
    select,
    addProject,
    addChatProject,
    addTask,
    remove,
    rename,
    setInstructions,
    setPermissionMode,
    moveAcceptEdits,
    revokeGrant,
    addGrant,
  };
}
