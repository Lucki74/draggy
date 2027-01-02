import { useState } from "react";
import { Button } from "../ui/Button";
import { slugify, SKILL_NAME_MAX, type SkillDraft } from "../agent/skillDraft";
import { logRendererError } from "../logger";
import { backendError } from "../backendErrors";
import { useUnfinished } from "../reload/unfinished";

interface SkillEditorProps {
  initial: SkillDraft;
  /** The file of a skill that exists, as it was opened. Its name is its folder, so it is fixed. */
  opened?: string;
  t: (key: string) => string;
  /** Told of every change, for a draft that has to outlive this form. */
  onChange?: (draft: SkillDraft) => void;
  onSaved: (id: string) => void;
  onCancel: () => void;
  cancelLabel?: string;
}

const FIELD =
  "w-full rounded-sm bg-surface-base px-3 py-1.5 text-[0.8125rem] text-text-primary shadow-[inset_0_0_0_1px_var(--rule-control)] outline-none placeholder:text-text-tertiary focus-visible:ring-2 focus-visible:ring-focus";

/** One skill's name, description and instructions, as the SKILL.md it will become. Nothing is written until Save. */
export function SkillEditor({ initial, opened, t, onChange, onSaved, onCancel, cancelLabel }: SkillEditorProps) {
  const [draft, setDraft] = useState(initial);
  const { name, description, body } = draft;
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);

  useUnfinished("text", name !== initial.name || description !== initial.description || body !== initial.body);

  const change = (part: Partial<SkillDraft>) => {
    const next = { name, description, body, ...part };
    setDraft(next);
    onChange?.(next);
  };

  const existing = opened !== undefined;
  const slug = existing ? name : slugify(name);
  const ready = slug.length > 0 && description.trim().length > 0 && body.trim().length > 0 && !busy;

  const save = async () => {
    const api = window.draggy?.skills;
    if (!api) return;
    setBusy(true);
    setError(null);
    try {
      const result = await api.save({ name: slug, description, body, opened });
      if (result?.success) onSaved(result.id ?? slug);
      else setError(backendError(result?.error) || t("skillSaveFailed"));
    } catch (failure) {
      logRendererError("extensions", "skill save failed", failure, { existing });
      setError(t("skillSaveFailed"));
    } finally {
      setBusy(false);
    }
  };

  return (
    <div className="space-y-2" data-testid="skill-editor">
      <label className="block space-y-1">
        <span className="text-[0.75rem] font-medium text-text-secondary">{t("skillFieldName")}</span>
        <input
          value={name}
          readOnly={existing}
          maxLength={SKILL_NAME_MAX}
          onChange={(event) => change({ name: event.target.value })}
          className={`${FIELD} font-mono ${existing ? "opacity-70" : ""}`}
        />
        {!existing && name && slug !== name && (
          <span className="text-[0.75rem] text-text-tertiary">{`${t("skillSavedAs")} ${slug}`}</span>
        )}
      </label>
      <label className="block space-y-1">
        <span className="text-[0.75rem] font-medium text-text-secondary">{t("skillFieldDescription")}</span>
        <input value={description} onChange={(event) => change({ description: event.target.value })} className={FIELD} />
      </label>
      <label className="block space-y-1">
        <span className="text-[0.75rem] font-medium text-text-secondary">{t("skillFieldBody")}</span>
        <textarea
          value={body}
          rows={10}
          onChange={(event) => change({ body: event.target.value })}
          className={`${FIELD} resize-y font-mono text-[0.75rem] leading-[1.125rem]`}
        />
      </label>
      {error && (
        <p role="alert" className="text-[0.75rem] text-danger">
          {error}
        </p>
      )}
      <div className="flex justify-end gap-2">
        <Button variant="secondary" size="dense" onClick={onCancel} disabled={busy}>
          {cancelLabel ?? t("cancel")}
        </Button>
        <Button size="dense" onClick={() => void save()} disabled={!ready}>
          {t("save")}
        </Button>
      </div>
    </div>
  );
}
