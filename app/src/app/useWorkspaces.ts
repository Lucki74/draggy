import { useCallback, useEffect, useState } from "react";
import {
  DEFAULT_WORKSPACE_ID,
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
import { swallowed } from "../logger";

export const ACTIVE_WORKSPACE_KEY = "draggy_workspace";

export interface WorkspaceStore {
  workspaces: Workspace[];
  active: Workspace;
  /** Whether the list has arrived. Until then the projects are missing from `workspaces`, and `active` is a stand-in. */
  listed: boolean;
  /** The project that opens, known before the list is read. `active` stands in for it until then. */
  activeId: string;
  select: (id: string) => void;
  /** Asks for a folder, makes a project of it at the given permission mode, and switches to it. */
  addProject: (permissionMode?: PermissionMode) => Promise<Workspace | null>;
  /** Removes a project and the sessions in it. The folder is left alone. */
  remove: (id: string) => Promise<{ removed: boolean; error?: string }>;
  /** Makes a task project in a new git worktree of a project, and switches to it. */
  addTask: (parentId: string) => Promise<{ workspace?: Workspace; error?: string }>;
  rename: (id: string, name: string) => Promise<void>;
  /** Changes a workspace's permission mode, and saves it with the mode to go back to, if any. */
  setPermissionMode: (id: string, mode: PermissionMode, planReturn?: PermissionMode) => void;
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

/** The known workspaces and the one in front. The list is in the database; the last open one is a
 * local preference, read synchronously to reopen there. */
export function useWorkspaces(): WorkspaceStore {
  const [workspaces, setWorkspaces] = useState<Workspace[]>([
    fallbackWorkspace(),
  ]);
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

    api
      .list()
      .then((result) => {
        if (cancelled || !result?.success || !result.workspaces?.length) return;
        const found = result.workspaces;
        leaveIfGone((id) => !found.some((one) => one.id === id));
        setWorkspaces(
          found.map((one) => ({
            ...one,
            settings: withoutRetiredSettings(one.settings),
            grants: widenCommandGrants(one.grants),
          })),
        );
      })
      .catch(swallowed("app", "the main process already logged this call"))
      .finally(() => {
        if (!cancelled) setListed(true);
      });

    return () => {
      cancelled = true;
    };
  }, [leaveIfGone]);

  const select = useCallback((id: string) => {
    setActiveId(id);
    writeLocalStorage(ACTIVE_WORKSPACE_KEY, id);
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
      setWorkspaces((prev) => [...prev, workspace]);
      select(workspace.id);

      return workspace;
    },
    [select],
  );

  /** Makes a task project in a new worktree of a project and opens it. */
  const addTask = useCallback(
    async (parentId: string): Promise<{ workspace?: Workspace; error?: string }> => {
      const api = window.draggy?.worktree;
      if (!api) return {};
      const made = await api.create(parentId, "", "app");
      if (!made?.success || !made.workspace) return { error: made?.error };
      const workspace = made.workspace;
      setWorkspaces((prev) => [...prev, workspace]);
      select(workspace.id);
      return { workspace };
    },
    [select],
  );

  const remove = useCallback(async (id: string): Promise<{ removed: boolean; error?: string }> => {
    const api = window.draggy?.workspaces;
    if (!api || id === DEFAULT_WORKSPACE_ID) return { removed: false };

    const result = await api.remove(id);
    if (!result?.success) return { removed: false, error: result?.error };

    setWorkspaces((prev) => prev.filter((one) => one.id !== id));
    leaveIfGone((open) => open === id);

    return { removed: true };
  }, [leaveIfGone]);

  // Built from the list on screen, not inside a state updater: React may run an updater later, and
  // the save would then send nothing.
  const change = useCallback(
    async (id: string, patch: Partial<Workspace>) => {
      const current = workspaces.find((one) => one.id === id);
      if (!current) return;

      const updated: Workspace = {
        ...current,
        ...patch,
        updatedAt: Date.now(),
      };
      setWorkspaces((prev) =>
        prev.map((one) => (one.id === id ? updated : one)),
      );

      await window.draggy?.workspaces
        ?.save(updated)
        .catch(swallowed("app", "the main process already logged this call"));
    },
    [workspaces],
  );

  const rename = useCallback(
    async (id: string, name: string) => change(id, { name: name.trim() }),
    [change],
  );

  const setPermissionMode = useCallback(
    (id: string, mode: PermissionMode, planReturn?: PermissionMode) => {
      const current = workspaces.find((one) => one.id === id);
      if (!current) return;
      void change(id, { permissionMode: mode, settings: { ...current.settings, planReturn } });
    },
    [workspaces, change],
  );

  const revokeGrant = useCallback(
    (id: string, grant: Grant) => {
      const current = workspaces.find((one) => one.id === id);
      if (!current) return;

      const grants = current.grants.filter(
        (one) =>
          !(
            one.tool === grant.tool &&
            (one.target ?? "") === (grant.target ?? "")
          ),
      );
      void change(id, { grants });
    },
    [workspaces, change],
  );

  const active =
    workspaces.find((one) => one.id === activeId) ??
    workspaces[0] ??
    fallbackWorkspace();

  const addGrant = useCallback(
    (grant: Grant) => {
      const next: Workspace = {
        ...active,
        grants: withGrant(active.grants, grant),
      };

      setWorkspaces((prev) =>
        prev.map((one) => (one.id === next.id ? next : one)),
      );

      void window.draggy?.workspaces
        ?.save(next)
        .catch(swallowed("app", "the main process already logged this call"));
    },
    [active],
  );

  return {
    workspaces,
    active,
    listed,
    activeId,
    select,
    addProject,
    addTask,
    remove,
    rename,
    setPermissionMode,
    revokeGrant,
    addGrant,
  };
}
