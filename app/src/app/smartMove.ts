import { useEffect } from "react";
import { swallowed } from "../logger";
import type { AppSettings, PermissionMode, Workspace } from "../types";

/** Smart replaced the mode Accept edits, and before that it was a switch beside the modes, saved as `smartApprovals`.
 * Whatever still says Accept edits moves over at the start, without a question or a download. */

type WithSwitch = AppSettings & { smartApprovals?: unknown };

/** Without its model Smart asks before the same commands as Accept edits did. With the model here and the switch off,
 * it would run some of them unasked, which nobody chose, so that goes to Ask first. */
export const acceptEditsBecomes = (switchOn: boolean, modelHere: boolean): PermissionMode => (modelHere && !switchOn ? "ask" : "smart");

const smartSwitchOn = (settings: AppSettings): boolean => (settings as WithSwitch).smartApprovals === true;

const moved = <T extends { permissionMode: PermissionMode }>(one: T, to: PermissionMode): T =>
  one.permissionMode === "acceptEdits" ? { ...one, permissionMode: to } : one;

/** The settings without the switch, with new projects and routines moved over. */
export function settingsMoved(settings: AppSettings, to: PermissionMode): AppSettings {
  const { smartApprovals: _switch, ...rest } = settings as WithSwitch;
  return {
    ...rest,
    codePermissionMode: rest.codePermissionMode === "acceptEdits" ? to : rest.codePermissionMode,
    routines: rest.routines.map((one) => moved(one, to)),
  };
}

/** A project moved over, with the mode Plan only goes back to. Chats have no mode of their own. */
export function projectMoved(workspace: Workspace, to: PermissionMode): Workspace {
  if (workspace.kind !== "project") return workspace;
  const next = moved(workspace, to);
  if (next.settings?.planReturn !== "acceptEdits") return next;
  return { ...next, settings: { ...next.settings, planReturn: to } };
}

/** Moves the projects first: the switch goes only once they are saved, so an interrupted move runs again. A paired
 * phone on an older page can still send Accept edits, which then moves too. Settings not read can't tell the switch. */
export function useSmartMove(
  settings: AppSettings,
  settingsUnread: boolean,
  update: (change: (current: AppSettings) => AppSettings) => void,
  workspaces: Workspace[],
  moveProjects: (to: PermissionMode) => Promise<boolean>,
): void {
  const switchOn = smartSwitchOn(settings);
  const waiting =
    !settingsUnread &&
    (switchOn ||
      settings.codePermissionMode === "acceptEdits" ||
      settings.routines.some((one) => one.permissionMode === "acceptEdits") ||
      workspaces.some((one) => projectMoved(one, "ask") !== one));
  useEffect(() => {
    if (!waiting) return;
    void (async () => {
      const model = await window.draggy?.risk?.status().catch(swallowed("app", "Accept edits moves on the next start", null));
      if (!model) return;
      const to = acceptEditsBecomes(switchOn, model.installed);
      if (await moveProjects(to)) update((current) => settingsMoved(current, to));
    })();
  }, [waiting, switchOn, update, moveProjects]);
}
