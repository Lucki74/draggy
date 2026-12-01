import { useEffect, useState } from "react";
import { Button, Dialog } from "../ui";
import { logSwallow } from "../logger";
import { applyRewind, buildRewindPlan, rewindCheckpointIds, rewindFiles, type RewindPlan } from "./rewind";
import type { CheckpointState, Message } from "../types";

export interface RewindRequest {
  messages: Message[];
  index: number;
}

interface RewindDialogProps {
  request: RewindRequest;
  /** Called once every change in the plan is undone, to cut the chat. */
  onRewound: (cutAt: number) => void;
  onClose: () => void;
  t: (key: string) => string;
}

async function loadStates(ids: number[]): Promise<CheckpointState[]> {
  if (ids.length === 0) return [];
  const result = await window.draggy?.files?.checkpointStatus(ids);
  if (!result?.success) throw new Error(result?.error ?? "checkpoint status unavailable");
  return result.states ?? [];
}

/** The rewind preview: the files it would put back, which were edited outside the chat, and the button that applies exactly that plan. */
export function RewindDialog({ request, onRewound, onClose, t }: RewindDialogProps) {
  const [plan, setPlan] = useState<RewindPlan | null>(null);
  const [failed, setFailed] = useState<"check" | "apply" | null>(null);
  const [busy, setBusy] = useState(false);

  useEffect(() => {
    let live = true;
    loadStates(rewindCheckpointIds(request.messages, request.index))
      .then((states) => {
        if (live) setPlan(buildRewindPlan(request.messages, request.index, states));
      })
      .catch((error: unknown) => {
        logSwallow("chat", error, "the rewind preview shows a failure instead of a plan");
        if (live) setFailed("check");
      });
    return () => {
      live = false;
    };
  }, [request]);

  const files = plan ? rewindFiles(plan) : [];
  const overwrites = files.some((file) => file.changedOutside);

  const apply = async () => {
    if (!plan) return;
    setBusy(true);
    const outcome = await applyRewind(plan, async (id) => window.draggy?.files?.revert(id));
    setBusy(false);
    if (outcome.success) onRewound(plan.cutAt);
    else setFailed("apply");
  };

  return (
    <Dialog
      open
      onClose={onClose}
      title={t("rewindChat")}
      description={t("rewindDescription")}
      closeLabel={t("closeDialog")}
      width={520}
      actions={
        <>
          <Button variant="secondary" onClick={onClose}>
            {t("cancel")}
          </Button>
          <Button variant={overwrites ? "danger" : "primary"} disabled={!plan || busy || failed !== null} onClick={() => void apply()}>
            {overwrites ? t("rewindOverwrite") : t("rewindApply")}
          </Button>
        </>
      }
    >
      <div className="flex flex-col gap-2 text-[13px]">
        {!plan && !failed && <p className="m-0 text-text-tertiary">{t("rewindLoading")}</p>}
        {plan && files.length === 0 && <p className="m-0 text-text-secondary">{t("rewindNoFiles")}</p>}
        {files.length > 0 && (
          <ul aria-label={t("rewindChat")} className="m-0 flex flex-col gap-1 ps-0 list-none">
            {files.map((file) => (
              <li key={file.path} className="flex items-baseline gap-2 min-w-0">
                <span className="min-w-0 truncate font-mono text-[12px] text-text-primary" title={file.path}>
                  {file.path}
                </span>
                {file.changedOutside && <span className="flex-none text-[12px] text-warning">{t("rewindChangedOutside")}</span>}
              </li>
            ))}
          </ul>
        )}
        {overwrites && <p role="alert" className="m-0 text-warning">{t("rewindOverwriteWarning")}</p>}
        {failed && <p role="alert" className="m-0 text-danger">{t(failed === "check" ? "rewindCheckFailed" : "rewindFailed")}</p>}
      </div>
    </Dialog>
  );
}
export default RewindDialog;
