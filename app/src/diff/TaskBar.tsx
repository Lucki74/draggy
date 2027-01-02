import { useState } from "react";
import { Icon } from "../ui/icons/Icon";
import { Button } from "../ui/Button";
import { ConfirmDialog } from "../settings/Controls";
import { logRendererError } from "../logger";
import type { TaskWorktree } from "../types";
import { backendError } from "../backendErrors";

interface TaskBarProps {
  workspaceId: string;
  task: TaskWorktree;
  t: (key: string) => string;
  /** The task was merged back or thrown away: its worktree is gone. */
  onDone: () => void;
  /** Shows the project the task came from, where a conflicted merge left its markers. */
  onOpenParent: () => void;
  /** Sends a message in the chat, so a command still asks for permission. */
  onSendMessage?: (prompt: string) => void;
}

/** The head of a task worktree's review: where it branched from, and how to land it or drop it. */
export function TaskBar({ workspaceId, task, t, onDone, onOpenParent, onSendMessage }: TaskBarProps) {
  const [busy, setBusy] = useState(false);
  const [problem, setProblem] = useState<string | null>(null);
  const [conflicts, setConflicts] = useState<string[]>([]);
  /** What the discard question says is lost, one sentence each. Null while nothing is asked. */
  const [losses, setLosses] = useState<string[] | null>(null);

  const settle = async (run: () => Promise<{ success: boolean; error?: string } | undefined>, onSuccess: () => void) => {
    setBusy(true);
    setProblem(null);
    try {
      const reply = await run();
      if (reply?.success) onSuccess();
      else setProblem(backendError(reply?.error) || t("worktreeFailed"));
    } catch (error) {
      logRendererError("diff", "task worktree action failed", error);
      setProblem(backendError(error));
    } finally {
      setBusy(false);
    }
  };

  const merge = (mode: "squash" | "fastForward") => {
    let result: Awaited<ReturnType<NonNullable<typeof window.draggy>["worktree"]["merge"]>> | undefined;
    void settle(
      async () => (result = await window.draggy?.worktree.merge(workspaceId, mode, task.id)),
      () => {
        if (result?.result?.outcome === "conflicts") setConflicts(result.result.files);
        else onDone();
      },
    );
  };

  const askToDiscard = async () => {
    setBusy(true);
    setProblem(null);
    const reply = await window.draggy?.worktree.pending(workspaceId).catch((error: unknown) => {
      logRendererError("diff", "task worktree check failed", error);
      return undefined;
    });
    setBusy(false);
    const pending = reply?.success ? reply.pending : undefined;
    const lost = pending
      ? [pending.uncommitted && t("worktreeUncommitted"), pending.unmerged && t("worktreeUnmerged")]
      : [t("worktreeUnchecked")];
    setLosses(lost.filter((line) => line !== false));
  };

  const discard = () => {
    setLosses(null);
    void settle(async () => window.draggy?.worktree.discard(workspaceId), onDone);
  };

  return (
    <div data-testid="task-bar" className="px-2 py-1.5 flex flex-col gap-1.5 border-b border-rule bg-surface-base flex-shrink-0 text-xs">
      <div className="flex items-center gap-1.5 min-w-0">
        <Icon name="git-branch" size={14} className="text-text-secondary flex-shrink-0" />
        <span className="truncate text-text-primary" title={task.path}>
          {t("worktreeFrom").replace("{branch}", task.branch).replace("{base}", task.baseBranch)}
        </span>
      </div>
      <div className="flex flex-wrap items-center gap-1">
        <Button size="dense" disabled={busy} onClick={() => merge("squash")}>
          {t("worktreeSquash")}
        </Button>
        <Button size="dense" variant="secondary" disabled={busy} onClick={() => merge("fastForward")}>
          {t("worktreeFastForward")}
        </Button>
        <Button size="dense" variant="ghost" disabled={busy} onClick={() => void askToDiscard()}>
          <Icon name="trash" size={14} />
          {t("worktreeDiscard")}
        </Button>
        {task.install && onSendMessage && (
          <Button size="dense" variant="ghost" disabled={busy} onClick={() => onSendMessage(t("worktreeInstallPrompt").replace("{command}", task.install ?? ""))}>
            <Icon name="download-simple" size={14} />
            {t("worktreeInstall")}
          </Button>
        )}
      </div>
      {losses && (
        <ConfirmDialog
          title={t("worktreeDiscardTitle")}
          body={[...losses, t("worktreeDiscardBody")]
            .join(" ")
            .replaceAll("{branch}", () => task.branch)
            .replaceAll("{base}", () => task.baseBranch)}
          confirmLabel={t("worktreeDiscard")}
          cancelLabel={t("cancel")}
          onConfirm={discard}
          onCancel={() => setLosses(null)}
        />
      )}
      {problem && <div className="text-danger">{problem}</div>}
      {conflicts.length > 0 && (
        <div className="flex flex-wrap items-center gap-1.5 text-text-secondary">
          <Icon name="warning" size={14} className="text-danger flex-shrink-0" />
          <span className="min-w-0">{t("worktreeConflicts").replace("{files}", conflicts.join(", "))}</span>
          <Button size="dense" variant="secondary" onClick={onOpenParent}>
            {t("worktreeOpenParent")}
          </Button>
        </div>
      )}
    </div>
  );
}
