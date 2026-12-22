import { useEffect, useRef, useState } from "react";
import { Icon } from "../ui/icons/Icon";
import { Button } from "../ui/Button";
import { SkillEditor } from "../extensions/SkillEditor";
import { SKILL_DRAFT_DONE_EVENT, requestSkillDraft, type SkillDraft } from "../agent/skillDraft";
import type { Message } from "../types";
import { logRendererError, logRendererEvent } from "../logger";

type Phase = "drafting" | "failed" | "editing" | "saved";

/** Opened from the lightbulb under a long Code task's reply: writes a skill draft at once and saves only when the user clicks Save. */
export function SkillDraftCard({ msg, t, onClose }: { msg: Message; t: (key: string) => string; onClose: () => void }) {
  const source = msg.skillDraft;
  const [phase, setPhase] = useState<Phase>("drafting");
  const [draft, setDraft] = useState<SkillDraft | null>(null);
  const [savedId, setSavedId] = useState("");
  const abort = useRef<AbortController | null>(null);

  useEffect(() => {
    void write();
    return () => abort.current?.abort();
    // eslint-disable-next-line react-hooks/exhaustive-deps -- drafts once when opened
  }, []);

  const finish = () => {
    if (!source) return;
    window.dispatchEvent(new CustomEvent(SKILL_DRAFT_DONE_EVENT, { detail: { chatId: source.chatId, messageId: msg.id } }));
  };

  async function write() {
    if (!source) return;
    abort.current?.abort();
    const controller = new AbortController();
    abort.current = controller;
    setPhase("drafting");
    try {
      const result = await requestSkillDraft(source.model, source, controller.signal);
      if (controller.signal.aborted) return;
      if (result) {
        setDraft(result);
        setPhase("editing");
      } else {
        logRendererEvent("chat", "WARN", "skill draft came back empty");
        setPhase("failed");
      }
    } catch (error) {
      if (!controller.signal.aborted) {
        logRendererError("chat", "skill draft failed", error);
        setPhase("failed");
      }
    }
  }

  if (!source) return null;

  return (
    <div data-testid="skill-draft" className="w-full space-y-2 rounded-md bg-surface-raised/60 px-3 py-2 text-[0.8125rem] text-text-secondary">
      <div className="flex items-center gap-2">
        <Icon name="lightbulb" size={14} className="flex-shrink-0 text-text-tertiary" />
        <span className="min-w-0 flex-1">
          {phase === "drafting"
            ? t("skillDrafting")
            : phase === "failed"
              ? t("skillDraftFailed")
              : phase === "saved"
                ? `${t("skillSaved")} ${savedId}`
                : phase === "editing"
                  ? t("skillDraftReview")
                  : null}
        </span>
        {phase === "failed" && (
          <>
            <Button size="dense" onClick={() => void write()}>
              {t("retry")}
            </Button>
            <Button size="dense" variant="ghost" onClick={finish}>
              {t("dismiss")}
            </Button>
          </>
        )}
        {phase === "drafting" && (
          <Button
            size="dense"
            variant="ghost"
            onClick={() => {
              abort.current?.abort();
              onClose();
            }}
          >
            {t("cancel")}
          </Button>
        )}
        {phase === "saved" && (
          <Button size="dense" variant="ghost" onClick={finish}>
            {t("dismiss")}
          </Button>
        )}
      </div>
      {phase === "editing" && draft && (
        <SkillEditor
          initial={draft}
          t={t}
          cancelLabel={t("skillDiscard")}
          onCancel={finish}
          onSaved={(id) => {
            setSavedId(id);
            setPhase("saved");
          }}
        />
      )}
    </div>
  );
}

export default SkillDraftCard;
