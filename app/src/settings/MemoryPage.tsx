import { useEffect, useState } from "react";
import { Button as UiButton } from "../ui/Button";
import { Dialog } from "../ui/Dialog";
import { uiLocale } from "../i18n";
import { workspaceLabel } from "../workspaces";
import { Block, Button, ConfirmDialog, FIELD, Group, Page, Row, Toggle } from "./Controls";
import {
  MAX_BODY_CHARS,
  MAX_TITLE_CHARS,
  changeMemories,
  groupByTopic,
  loadMemories,
  type Memory,
  type MemoryChange,
  type MemoryScope,
} from "../project/autoMemory";
import type { AppSettings, Workspace } from "../types";

type Translate = (key: string) => string;

interface Editing {
  scope: MemoryScope;
  workspaceId?: string;
  /** Missing while adding a new memory. */
  memory?: Memory;
}

/** What the model remembers about the user and each project, with the two switches that govern it. */
export default function MemoryPage({
  settings,
  onUpdate,
  projects,
  t,
}: {
  settings: AppSettings;
  onUpdate: (patch: Partial<AppSettings>) => void;
  projects: Workspace[];
  t: Translate;
}) {
  const [user, setUser] = useState<Memory[] | null>(null);
  const [byProject, setByProject] = useState<Record<string, Memory[]>>({});
  const [editing, setEditing] = useState<Editing | null>(null);

  // Bumped after every save, so the lists read the database again.
  const [version, setVersion] = useState(0);

  useEffect(() => {
    let live = true;
    const withFolder = projects.filter((project) => project.rootPath);
    void Promise.all([
      loadMemories("user", undefined),
      Promise.all(withFolder.map((project) => loadMemories("project", project.id))),
    ]).then(([mine, perProject]) => {
      if (!live) return;
      setUser(mine);
      setByProject(Object.fromEntries(withFolder.map((project, index) => [project.id, perProject[index]])));
    });
    return () => {
      live = false;
    };
  }, [projects, version]);

  const enabled = settings.memoryEnabled !== false;
  const groups = groupByTopic(user ?? []);
  const loose = groups.find((group) => !group.topic)?.memories ?? [];
  const topics = groups.filter((group) => group.topic);
  const withMemories = projects.filter((project) => byProject[project.id]?.length);

  const rows = (memories: Memory[], scope: MemoryScope, workspaceId?: string) =>
    memories.map((memory) => (
      <MemoryRow key={memory.id} memory={memory} t={t} onOpen={() => setEditing({ scope, workspaceId, memory })} />
    ));

  return (
    <Page title={t("memoryPage")} description={t("memoryPageHint")}>
      <Group>
        <Row label={t("memoryEnabled")} description={t("memoryEnabledHint")}>
          <Toggle checked={enabled} onChange={(value) => onUpdate({ memoryEnabled: value })} />
        </Row>
        <Row label={t("memoryProactive")} description={t("memoryProactiveHint")}>
          <Toggle
            checked={settings.memoryProactive !== false}
            disabled={!enabled}
            onChange={(value) => onUpdate({ memoryProactive: value })}
          />
        </Row>
      </Group>

      <Group title={t("memoryAboutYou")}>
        {user !== null && user.length === 0 && (
          <Block>
            <p className="text-[0.8125rem] leading-5 text-text-secondary">{t("autoMemoryEmpty")}</p>
          </Block>
        )}
        {rows(loose, "user")}
        <Block>
          <Button onClick={() => setEditing({ scope: "user" })}>{t("memoryAdd")}</Button>
        </Block>
      </Group>

      {topics.map((group) => (
        <Group key={group.topic} title={t("memoryTopic").replace("{topic}", group.topic ?? "")}>
          {rows(group.memories, "user")}
        </Group>
      ))}

      {withMemories.map((project) => (
        <Group key={project.id} title={workspaceLabel(project, t)}>
          {rows(byProject[project.id], "project", project.id)}
        </Group>
      ))}

      <p className="text-[0.75rem] leading-4 text-text-tertiary">{t("memoryInstructionsHint")}</p>

      {editing && (
        <MemoryDialog
          editing={editing}
          t={t}
          onClose={() => setEditing(null)}
          onSaved={() => {
            setEditing(null);
            setVersion((current) => current + 1);
          }}
        />
      )}
    </Page>
  );
}

function MemoryRow({ memory, t, onOpen }: { memory: Memory; t: Translate; onOpen: () => void }) {
  return (
    <button
      type="button"
      onClick={onOpen}
      className="flex w-full items-center gap-4 px-4 py-3 text-start outline-none hover:bg-surface-raised focus-visible:bg-surface-raised"
    >
      <span className="min-w-0 flex-1">
        <span className="block truncate text-[0.875rem] leading-5 text-text-primary">{memory.title}</span>
        <span className="block truncate text-[0.8125rem] leading-5 text-text-secondary">{memory.body}</span>
      </span>
      {memory.updated > 0 && (
        <span className="flex-shrink-0 text-[0.75rem] text-text-tertiary">
          {new Date(memory.updated).toLocaleDateString(uiLocale())}
        </span>
      )}
      <span className="sr-only">{t("memoryEdit")}</span>
    </button>
  );
}

function MemoryDialog({
  editing,
  t,
  onClose,
  onSaved,
}: {
  editing: Editing;
  t: Translate;
  onClose: () => void;
  onSaved: () => void;
}) {
  const { scope, workspaceId, memory } = editing;
  const [title, setTitle] = useState(memory?.title ?? "");
  const [body, setBody] = useState(memory?.body ?? "");
  const [topic, setTopic] = useState(memory?.topic ?? "");
  const [error, setError] = useState("");
  const [confirming, setConfirming] = useState(false);

  const apply = async (change: MemoryChange) => {
    const result = await changeMemories(scope, workspaceId, change);
    if (result.refusal) return setError(t(result.refusal));
    if (!result.saved) return setError(t("memorySaveFailed"));
    onSaved();
  };

  const save = () => {
    const topicValue = scope === "user" ? topic : undefined;
    void apply(
      memory
        ? { action: "replace", id: memory.id, title, body, topic: topicValue }
        : { action: "add", title, body, topic: topicValue },
    );
  };

  if (confirming && memory) {
    return (
      <ConfirmDialog
        title={t("memoryDelete")}
        body={t("memoryDeleteConfirm").replace("{title}", memory.title)}
        confirmLabel={t("memoryDelete")}
        cancelLabel={t("cancel")}
        onCancel={() => setConfirming(false)}
        onConfirm={() => void apply({ action: "remove", id: memory.id })}
      />
    );
  }

  const label = "block text-[0.8125rem] font-medium leading-5 text-text-secondary";
  const box = `${FIELD} sm:w-full`;
  return (
    <Dialog
      open
      onClose={onClose}
      title={memory ? t("memoryEdit") : t("memoryAdd")}
      closeLabel={t("cancel")}
      width={520}
      scrimCloses={false}
      actions={
        <>
          {memory && (
            <span className="me-auto">
              <UiButton variant="danger" onClick={() => setConfirming(true)}>
                {t("memoryDelete")}
              </UiButton>
            </span>
          )}
          <UiButton variant="secondary" onClick={onClose}>
            {t("cancel")}
          </UiButton>
          <UiButton variant="primary" onClick={save}>
            {t("save")}
          </UiButton>
        </>
      }
    >
      <div className="space-y-4">
        <label className="block space-y-1.5">
          <span className={label}>{t("memoryTitle")}</span>
          <input
            data-autofocus
            value={title}
            maxLength={MAX_TITLE_CHARS}
            onChange={(event) => setTitle(event.target.value)}
            className={box}
          />
        </label>
        <label className="block space-y-1.5">
          <span className={label}>{t("memoryBody")}</span>
          <textarea
            rows={6}
            value={body}
            maxLength={MAX_BODY_CHARS}
            onChange={(event) => setBody(event.target.value)}
            className={`${box} h-auto py-1.5`}
          />
        </label>
        {scope === "user" && (
          <label className="block space-y-1.5">
            <span className={label}>{t("memoryTopicField")}</span>
            <input
              value={topic}
              placeholder={t("memoryTopicPlaceholder")}
              onChange={(event) => setTopic(event.target.value)}
              className={box}
            />
          </label>
        )}
        {error && (
          <p role="alert" className="text-[0.8125rem] leading-5 text-danger">
            {error}
          </p>
        )}
      </div>
    </Dialog>
  );
}
