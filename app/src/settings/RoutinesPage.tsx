import { Fragment, useState } from "react";
import { Block, Button, ConfirmDialog, FIELD, Group, Page, Row, Select, Toggle } from "./Controls";
import { ListRow } from "./ListRow";
import { whenText as pastText } from "./updatesState";
import { Icon } from "../ui";
import { FrequencyDialog } from "./FrequencyDialog";
import { RecipeImportDialog } from "./RecipeImportDialog";
import DescribeRoutine from "./DescribeRoutine";
import PermissionChoice from "./PermissionChoice";
import { RoutineHistory } from "./RoutineHistory";
import { describeFrequency, readFrequency, whenText } from "../routines/frequency";
import { nextRun, parseSchedule } from "../routines/schedule";
import { recipeFromRoutine } from "../routines/recipes";
import { DEFAULT_ROUTINE_MODE, type CatchUp, type Routine } from "../routines/store";
import { swallowed } from "../logger";
import { workspaceLabel } from "../workspaces";
import { generateId } from "../utils";
import type { AppSettings, ChatSession, PermissionMode, Recipe, Workspace } from "../types";
import { backendError } from "../backendErrors";
import { useUnfinished } from "../reload/unfinished";

type Translate = (key: string) => string;

interface RoutinesPageProps {
  settings: AppSettings;
  onUpdate: (patch: Partial<AppSettings>) => void;
  /** Every workspace a routine can run in: the default chat one and the projects. */
  workspaces: Workspace[];
  /** The chat model, which drafts a routine from a description. */
  model: string;
  onRunNow: (id: string) => void;
  onOpenChat: (chatId: string) => void;
  /** The chats there are, so a deleted run's chat is not offered. */
  sessions?: ChatSession[];
  t: Translate;
}

const appLanguage = () => document.documentElement.lang || "en";

/** The sentence a schedule reads as: the Set frequency wording when the dialog can show it. */
function meaningText(schedule: string, t: Translate): string | null {
  const locale = appLanguage();
  const parsed = parseSchedule(schedule, locale);
  if (!parsed.ok) return null;
  const frequency = readFrequency(parsed.cron);
  if (frequency) return describeFrequency(frequency, t, locale);
  let text = t(parsed.meaning.key);
  for (const [name, value] of Object.entries(parsed.meaning.vars)) text = text.replace(`{${name}}`, value);
  return text;
}

interface Draft {
  id: string | null;
  name: string;
  prompt: string;
  schedule: string;
  workspaceId: string;
  permissionMode: PermissionMode;
  enabled: boolean;
  catchUp: CatchUp;
  /** When the scheduler counts the next run from; a new routine counts from its save. */
  since: number | null;
  /** The recipe the routine came from, kept so it exports again; dropped once its prompt is rewritten. */
  recipe?: Recipe;
  /** The prompt the recipe gave, to tell whether the user rewrote it. */
  recipePrompt?: string;
}

const blank = (workspaceId: string): Draft => ({
  id: null,
  name: "",
  prompt: "",
  schedule: "every day at 9",
  workspaceId,
  permissionMode: DEFAULT_ROUTINE_MODE,
  enabled: true,
  catchUp: "once",
  since: null,
});

/** A routine without the recipe it came from, for when an edit rewrites its prompt. */
function withoutRecipe(routine: Routine): Routine {
  const { recipe: _recipe, ...rest } = routine;
  return rest;
}

/** Code > Routines: prompts that run on a schedule, each in its own project and permission mode. */
export default function RoutinesPage({ settings, onUpdate, workspaces, model, onRunNow, onOpenChat, sessions, t }: RoutinesPageProps) {
  const routines = settings.routines;
  const [draft, setDraft] = useState<Draft | null>(null);
  useUnfinished("text", Boolean(draft && (draft.name.trim() || draft.prompt.trim())));
  const [historyOf, setHistoryOf] = useState<string | null>(null);
  const [picking, setPicking] = useState(false);
  const [importing, setImporting] = useState<Recipe | null>(null);
  const [notice, setNotice] = useState<{ text: string; error: boolean } | null>(null);
  const nameOf = (id: string) => workspaceLabel(workspaces.find((one) => one.id === id), t);

  const save = (next: Routine[]) => onUpdate({ routines: next });
  const [deleting, setDeleting] = useState<Routine | null>(null);

  const commit = () => {
    if (!draft) return;
    const parsed = parseSchedule(draft.schedule);
    if (!parsed.ok || !draft.prompt.trim() || !draft.workspaceId) return;
    const name = draft.name.trim() || t("routineUntitled");
    const recipe = draft.recipe && draft.prompt === draft.recipePrompt ? draft.recipe : undefined;
    if (draft.id) {
      save(
        routines.map((routine) =>
          routine.id === draft.id
            ? {
                ...withoutRecipe(routine),
                ...(recipe ? { recipe } : {}),
                name,
                prompt: draft.prompt,
                schedule: draft.schedule.trim(),
                cron: parsed.cron,
                workspaceId: draft.workspaceId,
                permissionMode: draft.permissionMode,
                enabled: draft.enabled,
                catchUp: draft.catchUp,
                // A new choice or schedule starts counting from now, so no old slot comes back.
                ...(draft.catchUp === "all" && (routine.catchUp !== "all" || routine.cron !== parsed.cron || (draft.enabled && !routine.enabled))
                  ? { caughtUpTo: Date.now() }
                  : {}),
              }
            : routine,
        ),
      );
    } else {
      save([
        ...routines,
        {
          id: generateId(),
          name,
          prompt: draft.prompt,
          schedule: draft.schedule.trim(),
          cron: parsed.cron,
          workspaceId: draft.workspaceId,
          permissionMode: draft.permissionMode,
          enabled: draft.enabled,
          catchUp: draft.catchUp,
          createdAt: Date.now(),
          lastRunAt: null,
          lastStatus: null,
          lastChatId: null,
          ...(recipe ? { recipe } : {}),
        },
      ]);
    }
    setDraft(null);
  };

  const importRecipe = async () => {
    setNotice(null);
    try {
      const opened = await window.draggy?.recipes?.open();
      if (!opened) return;
      if (opened.success && opened.recipe) setImporting(opened.recipe);
      else if (opened.error) setNotice({ text: backendError(opened.error), error: true });
    } catch (error) {
      setNotice({ text: swallowed("settings", "the recipe shows as unread", String(error))(error), error: true });
    }
  };

  const exportRecipe = async (routine: Routine) => {
    setNotice(null);
    try {
      const result = await window.draggy?.recipes?.export({ recipe: recipeFromRoutine(routine) });
      if (!result) return;
      if (result.success && result.saved) setNotice({ text: t("recipeExported"), error: false });
      else if (!result.success) setNotice({ text: backendError(result.error) || t("recipeExportFailed"), error: true });
    } catch (error) {
      setNotice({ text: swallowed("settings", "the export shows as failed", String(error))(error), error: true });
    }
  };

  const importButton = (
    <Button onClick={() => void importRecipe()}>{t("recipeImport")}</Button>
  );

  const [now] = useState(() => Date.now());
  const hasChat = (chatId: string) => !sessions || sessions.some((one) => one.id === chatId);
  const turn = (routine: Routine, enabled: boolean) => save(routines.map((one) => (one.id === routine.id ? { ...one, enabled, ...(enabled && one.catchUp === "all" ? { caughtUpTo: Date.now() } : {}) } : one)));
  const edit = (routine: Routine) =>
    setDraft({
      id: routine.id,
      name: routine.name,
      prompt: routine.prompt,
      schedule: routine.schedule,
      workspaceId: routine.workspaceId,
      permissionMode: routine.permissionMode,
      enabled: routine.enabled,
      catchUp: routine.catchUp ?? "once",
      since: routine.lastRunAt ?? routine.createdAt,
      recipe: routine.recipe,
      recipePrompt: routine.prompt,
    });
  /** How the last run went, and when the next one is due. A failure stands out; a click opens its chat. */
  const runs = (routine: Routine) => {
    const failed = routine.lastStatus === "failed";
    const state = routine.lastStatus === "running" ? t("routineRunning") : failed ? t("routineFailed") : t("routineDone");
    const last = (
      <>
        {failed && <Icon name="warning" size={14} className="me-1 inline align-[-0.1875rem]" />}
        {routine.lastRunAt ? `${state} ${pastText(routine.lastRunAt, t)}` : t("routineNeverRun")}
      </>
    );
    // A run while the page is open is later than `now`, and the next one comes after it.
    const next = routine.enabled && routine.cron ? nextRun(routine.cron, Math.max(now, routine.lastRunAt ?? 0)) : null;
    return (
      <>
        <span className={failed ? "text-danger" : ""}>
          {routine.lastChatId && hasChat(routine.lastChatId) ? (
            <button
              type="button"
              onClick={() => onOpenChat(routine.lastChatId as string)}
              className="rounded-xs text-start underline decoration-rule-control underline-offset-2 outline-none hover:decoration-current focus-visible:ring-2 focus-visible:ring-focus"
            >
              {last}
            </button>
          ) : (
            last
          )}
        </span>
        {next !== null && ` · ${t("routineNextRun").replace("{when}", whenText(next, appLanguage()))}`}
        {/* The one moment people want it at once; otherwise it waits in the row's menu. */}
        {failed && "\u00a0 "}
        {failed && (
          <button
            type="button"
            aria-label={`${t("routineRunAgain")}: ${routine.name}`}
            onClick={() => onRunNow(routine.id)}
            className="rounded-xs px-1.5 font-medium text-text-primary shadow-[inset_0_0_0_1px_var(--rule-control)] outline-none hover:bg-surface-raised focus-visible:ring-2 focus-visible:ring-focus"
          >
            {t("routineRunAgain")}
          </button>
        )}
      </>
    );
  };

  const defaultWorkspace = workspaces[0]?.id ?? "";
  const draftParsed = draft ? parseSchedule(draft.schedule) : null;
  const draftCron = draftParsed?.ok ? draftParsed.cron : "";

  return (
    <Page title={t("routinesPage")} description={t("routinesPageDescription")}>
      <Group title={t("routinesGroup")}>
        {routines.length === 0 ? (
          <Block>
            <p className="text-[0.8125rem] leading-5 text-text-tertiary">{t("routinesNone")}</p>
            {!draft && (
              <div className="mt-3 flex gap-2">
                <div data-setting={t("routineAdd")}>
                  <Button tone="primary" onClick={() => setDraft(blank(defaultWorkspace))}>
                    {t("routineAdd")}
                  </Button>
                </div>
                {importButton}
              </div>
            )}
          </Block>
        ) : (
          routines.map((routine) => (
            <Fragment key={routine.id}>
              <ListRow
                title={routine.name}
                toggle={{ label: t("routineEnabled"), checked: routine.enabled, disabled: !routine.cron, onChange: (enabled) => turn(routine, enabled) }}
                actions={[
                  { id: "run", label: t("routineRunNow"), disabled: routine.lastStatus === "running", onSelect: () => onRunNow(routine.id) },
                  { id: "edit", label: t("routineEdit"), onSelect: () => edit(routine) },
                  { id: "history", label: t("routineHistory"), toggle: true, checked: historyOf === routine.id, onSelect: () => setHistoryOf(historyOf === routine.id ? null : routine.id) },
                  { id: "export", label: t("recipeExport"), onSelect: () => void exportRecipe(routine) },
                  { id: "delete", label: t("routineDelete"), danger: true, onSelect: () => setDeleting(routine) },
                ]}
                t={t}
              >
                <span className="block">
                  {meaningText(routine.schedule, t) ?? t("routineBadSchedule")} · {nameOf(routine.workspaceId)}
                </span>
                <span className="mt-0.5 block">{runs(routine)}</span>
              </ListRow>
              {historyOf === routine.id && (
                <RoutineHistory routine={routine} onRetry={() => onRunNow(routine.id)} onOpenChat={onOpenChat} hasChat={hasChat} t={t} />
              )}
            </Fragment>
          ))
        )}
      </Group>

      {notice && (
        <p role="status" className={`text-[0.8125rem] leading-5 ${notice.error ? "text-danger" : "text-text-secondary"}`}>
          {notice.text}
        </p>
      )}

      {importing && (
        <RecipeImportDialog
          recipe={importing}
          onClose={() => setImporting(null)}
          onImported={(imported) => {
            setImporting(null);
            setNotice({ text: t("recipeImported"), error: false });
            setDraft({
              ...blank(defaultWorkspace),
              name: imported.name,
              prompt: imported.prompt,
              permissionMode: imported.permissionMode,
              recipe: imported.recipe,
              recipePrompt: imported.prompt,
            });
          }}
          t={t}
        />
      )}

      {deleting && (
        <ConfirmDialog
          title={t("deleteServerTitle").replace("{name}", () => deleting.name)}
          body={t("routineDeleteBody")}
          confirmLabel={t("routineDelete")}
          cancelLabel={t("cancel")}
          onCancel={() => setDeleting(null)}
          onConfirm={() => {
            save(routines.filter((one) => one.id !== deleting.id));
            setDeleting(null);
          }}
        />
      )}

      {draft ? (
        <Group title={draft.id ? t("routineEdit") : t("routineAdd")}>
          <Row label={t("routineName")}>
            <input
              aria-label={t("routineName")}
              value={draft.name}
              onChange={(e) => setDraft({ ...draft, name: e.target.value })}
              className={FIELD}
            />
          </Row>
          <Block>
            <label htmlFor="routine-prompt" className="mb-2 block text-[0.875rem] leading-5 text-text-primary">
              {t("routinePrompt")}
            </label>
            <textarea
              id="routine-prompt"
              value={draft.prompt}
              rows={5}
              ref={(el) => {
                if (!el) return;
                el.style.height = "auto";
                el.style.height = `${Math.min(el.scrollHeight, 192)}px`;
              }}
              onChange={(e) => setDraft({ ...draft, prompt: e.target.value })}
              className="max-h-48 w-full resize-none rounded-sm bg-surface-base px-3 py-2 text-[0.8125rem] leading-5 text-text-primary shadow-[inset_0_0_0_1px_var(--rule-control)] placeholder:text-text-tertiary outline-none focus-visible:ring-2 focus-visible:ring-focus"
            />
          </Block>
          <Row
            label={t("routineSchedule")}
            description={
              meaningText(draft.schedule, t) ?? (
                <span className="text-danger">
                  {t("routineBadSchedule")}: {draft.schedule}
                </span>
              )
            }
          >
            <Button onClick={() => setPicking(true)}>{t("routineSetFrequency")}</Button>
          </Row>
          {picking && (
            <FrequencyDialog
              cron={draftCron}
              current={meaningText(draft.schedule, t) ?? draft.schedule}
              since={draft.since}
              onSave={(cron) => {
                setDraft({ ...draft, schedule: cron });
                setPicking(false);
              }}
              onClose={() => setPicking(false)}
              t={t}
              locale={appLanguage()}
            />
          )}
          <Row label={t("routineCatchUp")} description={t("routineCatchUpHint")}>
            <Select
              label={t("routineCatchUp")}
              value={draft.catchUp}
              options={[
                { id: "skip", label: t("routineCatchUpSkip") },
                { id: "once", label: t("routineCatchUpOnce") },
                { id: "all", label: t("routineCatchUpAll") },
              ]}
              onChange={(catchUp) => setDraft({ ...draft, catchUp: catchUp as CatchUp })}
            />
          </Row>
          <Row label={t("routineProject")}>
            <Select
              label={t("routineProject")}
              value={draft.workspaceId}
              options={workspaces.map((one) => ({ id: one.id, label: workspaceLabel(one, t) }))}
              onChange={(workspaceId) => setDraft({ ...draft, workspaceId })}
            />
          </Row>
          <Block>
            <p className="mb-2 text-[0.8125rem] leading-5 text-text-secondary">{t("routineModeNote")}</p>
            <PermissionChoice
              value={draft.permissionMode}
              onChange={(permissionMode) => setDraft({ ...draft, permissionMode })}
              label={t("routineMode")}
              t={t}
            />
          </Block>
          <Row label={t("routineEnabled")}>
            <Toggle checked={draft.enabled} onChange={(enabled) => setDraft({ ...draft, enabled })} />
          </Row>
          <Block>
            <div className="flex gap-2">
              <Button
                tone="primary"
                onClick={commit}
                disabled={!draftCron || !draft.prompt.trim() || !draft.workspaceId}
              >
                {t("routineSave")}
              </Button>
              <Button onClick={() => setDraft(null)}>{t("routineCancel")}</Button>
            </div>
          </Block>
        </Group>
      ) : (
        routines.length > 0 && (
          <div className="flex gap-2">
            <div data-setting={t("routineAdd")}>
              <Button tone="primary" onClick={() => setDraft(blank(defaultWorkspace))}>
                {t("routineAdd")}
              </Button>
            </div>
            {importButton}
          </div>
        )
      )}

      {!draft && (
        <DescribeRoutine
          model={model}
          // A form opened while the model was writing is left alone.
          onDraft={(written) => setDraft((open) => open ?? { ...blank(defaultWorkspace), ...written })}
          t={t}
        />
      )}
    </Page>
  );
}
