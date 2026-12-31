import { useState } from "react";
import { Block, Button, FIELD, Group, Row } from "./Controls";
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
      {prompts.map((prompt) => (
        <Row key={prompt.name} label={`/${prompt.name}`} description={<span className="line-clamp-1">{prompt.body}</span>}>
          <div className="flex items-center gap-2">
            <Button
              onClick={() => {
                setEditing(prompt.name);
                setName(prompt.name);
                setBody(prompt.body);
              }}
            >
              {t("promptEdit")}
            </Button>
            <Button
              onClick={() => {
                onChange(prompts.filter((other) => other.name !== prompt.name));
                if (editing === prompt.name) reset();
              }}
            >
              {t("remove")}
            </Button>
          </div>
        </Row>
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
