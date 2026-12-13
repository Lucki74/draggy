import { useEffect, useEffectEvent, useState } from "react";
import { Button, Dialog } from "../ui";
import { logSwallow } from "../logger";
import { applyRewind, buildRewindPlan, rewindCheckpointIds, rewindCut, rewindFiles, samePlan, type RewindPlan } from "./rewind";
import type { CheckpointState, Message } from "../types";

export interface RewindRequest {
  /** The chat as it is now. A turn can still change it while the dialog is open, by a background task waking it. */
  messages: () => Message[];
  index: number;
  /** Set when saving an edit: the new wording, sent once the files are back. */
  edit?: string;
}

interface RewindDialogProps {
  request: RewindRequest;
  /** Whether a turn runs in the chat now. The rewind will not start, or go on, while one does. */
  busy: () => boolean;
  /** Cuts the chat once every change is undone. False when a turn got there first and the chat stays as it was. */
  onRewound: (cutAt: number) => boolean | Promise<boolean>;
  onClose: () => void;
  t: (key: string) => string;
}

type Failure =
  | { kind: "check" | "changed" | "busy" }
  | { kind: "apply"; error?: string; restored: string[] };

/** Longest path shown whole. Longer ones lose their start, so the file name stays readable. */
const SHOWN_PATH = 56;

function shownPath(path: string): string {
  return path.length <= SHOWN_PATH ? path : `…${path.slice(path.length - SHOWN_PATH + 1)}`;
}

async function loadStates(ids: number[]): Promise<CheckpointState[]> {
  if (ids.length === 0) return [];
  const result = await window.draggy?.files?.checkpointStatus(ids);
  if (!result?.success) throw new Error(result?.error ?? "checkpoint status unavailable");
  return result.states ?? [];
}

interface Preview {
  messages: Message[];
  plan: RewindPlan | null;
}

async function loadPreview(request: RewindRequest, movedAway: string): Promise<Preview> {
  const messages = request.messages();
  const states = await loadStates(rewindCheckpointIds(messages, request.index));
  return { messages, plan: buildRewindPlan(messages, request.index, states, movedAway) };
}

/** The rewind preview: the files it would put back, which were edited outside the chat, and the button that applies exactly that plan. */
export function RewindDialog({ request, busy: turnRunning, onRewound, onClose, t }: RewindDialogProps) {
  const [preview, setPreview] = useState<Preview | null>(null);
  const [failed, setFailed] = useState<Failure | null>(null);
  const [busy, setBusy] = useState(false);
  const plan = preview?.plan ?? null;
  const shown = preview?.messages ?? request.messages();
  const editing = request.edit !== undefined;
  // An edit keeps what followed behind the message's own version arrows, so the reply needs no room.
  const uncuttable =
    editing || rewindCut(shown, request.index) !== null ? null : shown[request.index + 1]?.role === "assistant" ? "rewindTooManyVersions" : "rewindNoReply";

  const movedAway = t("rewindMovedAway");
  // An edit with nothing to undo is sent without asking, as every edit was before.
  const sendQuietly = useEffectEvent((loaded: Preview) => {
    if (editing && loaded.plan?.operations.length === 0) void apply(loaded);
  });
  useEffect(() => {
    let live = true;
    loadPreview(request, movedAway)
      .then((loaded) => {
        if (!live) return;
        setPreview(loaded);
        sendQuietly(loaded);
      })
      .catch((error: unknown) => {
        logSwallow("chat", error, "the rewind preview shows a failure instead of a plan");
        if (live) setFailed({ kind: "check" });
      });
    return () => {
      live = false;
    };
  }, [request, movedAway]);

  const files = plan ? rewindFiles(plan) : [];
  const overwrites = files.some((file) => file.changedOutside);
  const blocked = files.some((file) => file.blocked !== null);

  async function apply(confirmed: Preview) {
    const plan = confirmed.plan;
    if (!plan) return;
    setBusy(true);
    setFailed(null);
    try {
      if (turnRunning()) {
        setFailed({ kind: "busy" });
        return;
      }
      // The disk may have changed since the preview; the user confirms the plan that will actually run.
      // A turn that ran meanwhile is behind the cut too, so the user sees the chat that will actually be cut.
      const fresh = await loadPreview(request, movedAway);
      if (fresh.messages !== confirmed.messages || !samePlan(plan, fresh.plan)) {
        setPreview(fresh);
        setFailed({ kind: "changed" });
        return;
      }
      const outcome = await applyRewind(plan, async (id) => window.draggy?.files?.revert(id), turnRunning);
      if (outcome.success && (await onRewound(plan.cutAt))) return;
      setFailed(
        outcome.success
          ? { kind: "apply", error: t("rewindBusy"), restored: rewindFiles(plan).map((file) => file.path) }
          : { kind: "apply", error: outcome.busy ? t("rewindBusy") : outcome.error, restored: outcome.restored },
      );
    } catch (error: unknown) {
      logSwallow("chat", error, "the rewind stops before touching files and says the check failed");
      setFailed({ kind: "check" });
    } finally {
      setBusy(false);
    }
  }

  const message = failed && {
    check: "rewindCheckFailed",
    changed: "rewindChanged",
    busy: "rewindBusy",
    apply: "rewindFailed",
  }[failed.kind];
  const done = failed?.kind === "apply" || failed?.kind === "check";
  if (editing && !failed && (!preview || plan?.operations.length === 0)) return null;

  return (
    <Dialog
      open
      onClose={busy ? () => {} : onClose}
      title={t("rewindChat")}
      description={t(editing ? "rewindEditDescription" : "rewindDescription")}
      closeLabel={t("closeDialog")}
      width={520}
      actions={
        <>
          <Button variant="secondary" disabled={busy} onClick={onClose}>
            {t("cancel")}
          </Button>
          <Button
            variant={overwrites ? "danger" : "primary"}
            disabled={!plan || uncuttable !== null || blocked || busy || done}
            onClick={() => {
              if (preview) void apply(preview);
            }}
          >
            {overwrites ? t("rewindOverwrite") : t("rewindApply")}
          </Button>
        </>
      }
    >
      <div className="flex flex-col gap-2 text-[0.8125rem]">
        <p className="m-0 text-text-secondary">{t("rewindToolsOnly")}</p>
        {!plan && !failed && <p className="m-0 text-text-tertiary">{t("rewindLoading")}</p>}
        {plan && files.length === 0 && <p className="m-0 text-text-secondary">{t("rewindNoFiles")}</p>}
        {files.length > 0 && (
          <ul aria-label={t("rewindChat")} className="m-0 flex flex-col gap-1 ps-0 list-none">
            {files.map((file) => (
              <li key={file.path} className="flex items-baseline gap-2 min-w-0">
                <span className="min-w-0 break-all font-mono text-[0.75rem] text-text-primary" title={file.path}>
                  {shownPath(file.path)}
                </span>
                {file.blocked !== null ? (
                  <span className="flex-none text-[0.75rem] text-danger" title={file.blocked}>
                    {t("rewindBlocked")}
                  </span>
                ) : (
                  file.changedOutside && <span className="flex-none text-[0.75rem] text-warning">{t("rewindChangedOutside")}</span>
                )}
              </li>
            ))}
          </ul>
        )}
        {overwrites && !blocked && <p role="alert" className="m-0 text-warning">{t("rewindOverwriteWarning")}</p>}
        {blocked && <p role="alert" className="m-0 text-danger">{t("rewindBlockedWarning")}</p>}
        {uncuttable && <p role="alert" className="m-0 text-danger">{t(uncuttable)}</p>}
        {failed && message && (
          <div role="alert" className="flex flex-col gap-1 text-danger">
            <p className="m-0">{t(message)}</p>
            {failed.kind === "apply" && failed.error && <p className="m-0 break-all">{failed.error}</p>}
            {failed.kind === "apply" && failed.restored.length > 0 && (
              <p className="m-0 break-all">
                {t("rewindRestored")} {failed.restored.map(shownPath).join(", ")}
              </p>
            )}
          </div>
        )}
      </div>
    </Dialog>
  );
}
export default RewindDialog;
