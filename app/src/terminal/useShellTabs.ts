import { useCallback, useEffect, useRef } from "react";
import { openPane, terminalPane, type DockLayout } from "../app/dockLayout";
import { onPrefill, onShowTasks, takePrefill, type PrefillRequest } from "./terminalBus";
import type { ShellId } from "./shells";
import { swallowed } from "../logger";
import { activeSessionId, openSession, prefillSession, selectSession, sessionsFor, shellName } from "./terminalSessions";
import { backendError } from "../backendErrors";

interface ShellTabsOptions {
  workspaceId: string;
  /** The Default shell setting; "auto" lets the main process choose. */
  defaultShell?: string;
  layout: DockLayout;
  onLayoutChange: (next: DockLayout) => void;
  /** Said to the person when a shell cannot start or starts as another shell. */
  onMessage: (text: string) => void;
  /** The Default shell is not installed (WSL's bash once counted as bash): it goes back to Automatic. */
  onDefaultShellGone?: () => void;
  t: (key: string) => string;
}

/** Each shell is a tab in the dock. This opens them: from the start page, from its shortcut, and
 * for a command a code block sends (which lands on a prompt and is never run). */
export function useShellTabs({ workspaceId, defaultShell, layout, onLayoutChange, onMessage, onDefaultShellGone, t }: ShellTabsOptions) {
  const latest = useRef({ workspaceId, layout, defaultShell, onLayoutChange, onMessage, onDefaultShellGone, t });
  useEffect(() => {
    latest.current = { workspaceId, layout, defaultShell, onLayoutChange, onMessage, onDefaultShellGone, t };
  });

  const showTab = useCallback(
    (id: string, restoring?: { inFront: boolean }) => {
      const { workspaceId: onScreen, layout: current, onLayoutChange: change } = latest.current;
      // A shell can take a moment to start, and the project on screen may be another one by then.
      if (onScreen !== workspaceId) return;
      const opened = openPane(current, terminalPane(id));
      const kept = restoring?.inFront === false && current.active ? { active: current.active, split: current.split } : {};
      // A restored shell is not a reason to show a sidebar that was hidden while it started.
      const next = restoring ? { ...opened, ...kept, hidden: current.hidden } : opened;
      latest.current.layout = next;
      change(next);
    },
    [workspaceId],
  );

  // Opens run one at a time so a second open reads the Default shell the first one may have reset.
  const opening = useRef<Promise<unknown>>(Promise.resolve());
  const openShell = useCallback(
    (shell?: ShellId, restoring?: { inFront: boolean }): Promise<string | null> => {
      const open = async () => {
        const running = restoring && sessionsFor(workspaceId).findLast((session) => !session.exited);
        if (running) {
          showTab(running.id, restoring);
          return running.id;
        }
        const { defaultShell: setting, onMessage: say, onDefaultShellGone: reset, t: text } = latest.current;
        const preferred = setting === "auto" ? undefined : setting;
        const outcome = await openSession(workspaceId, shell, preferred);
        if (!outcome.success || !outcome.id) {
          say(outcome.unavailable ? text("terminalUnavailable") : backendError(outcome.error) || text("terminalFailed"));
          return null;
        }
        if (!shell && preferred && outcome.shell !== preferred) {
          say(text("defaultShellGone").replace("{shell}", shellName(preferred)).replace("{fallback}", shellName(outcome.shell ?? "")));
          latest.current.defaultShell = undefined;
          reset?.();
        } else if (outcome.notice) say(outcome.notice);
        showTab(outcome.id, restoring);
        return outcome.id;
      };
      const next = opening.current.then(open);
      opening.current = next.catch(swallowed("terminal", "the caller of openShell gets this rejection"));
      return next;
    },
    [workspaceId, showTab],
  );

  /** A remembered terminal in a chat that has none: shows the project's shell, or starts its first one. */
  const restoreShell = useCallback((inFront: boolean) => openShell(undefined, { inFront }), [openShell]);

  /** What the "N running" chip opens: the last shell's tab, ended or not, since its Tasks view is what counts. */
  const showTerminal = useCallback(() => {
    const id = activeSessionId(workspaceId);
    if (id && sessionsFor(workspaceId).some((session) => session.id === id)) {
      selectSession(workspaceId, id);
      showTab(id);
    } else {
      void openShell();
    }
  }, [workspaceId, openShell, showTab]);

  useEffect(() => onShowTasks(showTerminal), [showTerminal]);

  useEffect(() => {
    const handle = async (request: PrefillRequest) => {
      const wanted = request.shell ? shellName(request.shell) : null;
      const match = sessionsFor(workspaceId).find((session) => !session.exited && (!wanted || shellName(session.shell) === wanted));
      const id = match?.id ?? (await openShell(request.shell));
      if (!id) return;
      selectSession(workspaceId, id);
      if (match) showTab(id);
      setTimeout(() => prefillSession(id, request.command), match ? 0 : 400);
    };
    const waiting = takePrefill();
    if (waiting) void handle(waiting);
    return onPrefill((request) => {
      takePrefill();
      void handle(request);
    });
  }, [workspaceId, openShell, showTab]);

  return { openShell, restoreShell, showTerminal };
}
