import { useState } from "react";
import { Block, Button, ConfirmDialog, FIELD, Group } from "./Controls";
import { ListRow } from "./ListRow";
import { promptName } from "../chat/savedPrompts";
import { takenCommandIds } from "../chat/slashCommands";
import type { SavedPrompt } from "../types";

export function SavedPromptsGroup({
  prompts,
  onChange,
  t,
}: {
  prompts: SavedPrompt[];
  onChange: (prompts: SavedPrompt[]) => void;
  t: (key: string) => string;
}) {
  const [editing, setEditing] = useState<string | null>(null);
  const [name, setName] = useState("");
  const [body, setBody] = useState("");
  const [removing, setRemoving] = useState<string | null>(null);

  const id = promptName(name);
  const taken = takenCommandIds().has(id) || prompts.some((prompt) => prompt.name === id && prompt.name !== editing);
  const canSave = Boolean(id && body.trim()) && !taken;

  const reset = () => {
    setEditing(null);
    setName("");
    setBody("");
  };
  const save = () => {
    const entry = { name: id, body };
    onChange(
      prompts.some((prompt) => prompt.name === editing)
        ? prompts.map((prompt) => (prompt.name === editing ? entry : prompt))
        : [...prompts, entry],
    );
    reset();
  };

  return (
    <Group title={t("savedPrompts")} description={t("savedPromptsHint")}>
      {removing !== null && (
        <ConfirmDialog
          title={t("deleteFileTitle").replace("{name}", `/${removing}`)}
          body={t("promptRemoveBody")}
          confirmLabel={t("remove")}
          cancelLabel={t("cancel")}
          onCancel={() => setRemoving(null)}
          onConfirm={() => {
            onChange(prompts.filter((prompt) => prompt.name !== removing));
            if (editing === removing) reset();
            setRemoving(null);
          }}
        />
      )}
      {prompts.map((prompt) => (
        <ListRow
          key={prompt.name}
          title={`/${prompt.name}`}
          actions={[
            {
              id: "edit",
              label: t("promptEdit"),
              onSelect: () => {
                setEditing(prompt.name);
                setName(prompt.name);
                setBody(prompt.body);
              },
            },
            {
              id: "remove",
              label: t("remove"),
              danger: true,
              onSelect: () => setRemoving(prompt.name),
            },
          ]}
          t={t}
        >
          <span className="line-clamp-1">{prompt.body}</span>
        </ListRow>
      ))}
      <Block>
        <div className="space-y-2">
          <input aria-label={t("promptNameLabel")} placeholder={t("promptNameLabel")} value={name} onChange={(event) => setName(event.target.value)} className={FIELD} />
          <textarea
            aria-label={t("promptBodyLabel")}
            placeholder={t("promptBodyLabel")}
            value={body}
            rows={4}
            onChange={(event) => setBody(event.target.value)}
            className={`${FIELD} !h-auto !w-full resize-y py-2`}
          />
          {taken && <p className="text-[0.75rem] text-danger">{t("promptNameTaken")}</p>}
          <div className="flex gap-2">
            <Button tone="primary" onClick={save} disabled={!canSave}>
              {t("promptSave")}
            </Button>
            {editing !== null && <Button onClick={reset}>{t("cancel")}</Button>}
          </div>
        </div>
      </Block>
    </Group>
  );
}
