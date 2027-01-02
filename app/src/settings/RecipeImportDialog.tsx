import { useEffect, useState } from "react";
import { FIELD } from "./Controls";
import { addServer } from "./addServer";
import { Button } from "../ui/Button";
import { Dialog } from "../ui/Dialog";
import { serverConfig, startingValues } from "../routines/recipes";
import { swallowed } from "../logger";
import type { PermissionMode, Recipe } from "../types";
import { backendError } from "../backendErrors";
import { plainly } from "../chat/approvalDisplay";
import { startLine } from "./startLine";

type Translate = (key: string) => string;

export interface ImportedRecipe {
  name: string;
  prompt: string;
  permissionMode: PermissionMode;
  recipe: Recipe;
}

function Section({ title, children }: { title: string; children: React.ReactNode }) {
  return (
    <section className="space-y-2">
      <h3 className="text-[0.75rem] font-medium uppercase tracking-wide text-text-tertiary">{title}</h3>
      {children}
    </section>
  );
}

/** Import recipe: lists everything the recipe adds before any of it is added. Skills it names are switched on when
 * installed; each MCP server is added only when the user ticks it, switched off until its variables are filled. */
export function RecipeImportDialog({
  recipe,
  onImported,
  onClose,
  t,
}: {
  recipe: Recipe;
  onImported: (imported: ImportedRecipe) => void;
  onClose: () => void;
  t: Translate;
}) {
  const [values, setValues] = useState<Record<string, string>>(() => startingValues(recipe));
  const [installed, setInstalled] = useState<Set<string> | null>(() => (window.draggy?.skills ? null : new Set()));
  const [servers, setServers] = useState<Set<string>>(() => new Set());
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);

  useEffect(() => {
    let cancelled = false;
    const list = window.draggy?.skills?.list();
    if (!list) return;
    list
      .then((result) => {
        if (!cancelled) setInstalled(new Set((result?.skills ?? []).map((skill) => skill.id)));
      })
      .catch(swallowed("settings", "the skills show as missing", undefined));
    return () => {
      cancelled = true;
    };
  }, []);

  const parameters = recipe.parameters ?? [];
  const skills = recipe.skills ?? [];
  const serverEntries = Object.entries(recipe.mcpServers ?? {});
  const missingValue = parameters.some((parameter) => !values[parameter.name]?.trim());

  const toggleServer = (id: string, on: boolean) =>
    setServers((before) => {
      const next = new Set(before);
      if (on) next.add(id);
      else next.delete(id);
      return next;
    });

  const confirm = async () => {
    const api = window.draggy;
    if (!api?.recipes) return;
    setBusy(true);
    setError(null);
    try {
      const rendered = await api.recipes.render(recipe, values);
      if (!rendered.success || rendered.prompt === undefined) {
        setError(backendError(rendered.error) || t("recipeImportFailed"));
        return;
      }
      for (const id of skills) {
        if (installed?.has(id)) await api.skills?.setEnabled(id, true);
      }
      for (const [id, server] of serverEntries) {
        if (!api.mcp || !servers.has(id)) continue;
        const saved = await addServer(api.mcp, id, serverConfig(server), { once: true });
        if (!saved.success) {
          setError(backendError(saved.error) || t("recipeImportFailed"));
          return;
        }
      }
      onImported({
        name: recipe.name,
        prompt: rendered.prompt,
        permissionMode: recipe.permissionMode ?? "ask",
        recipe,
      });
    } catch (caught) {
      setError(swallowed("settings", "the import shows as failed", String(caught))(caught));
    } finally {
      setBusy(false);
    }
  };

  const modeLabel: Record<NonNullable<Recipe["permissionMode"]>, string> = {
    plan: t("permissionPlan"),
    ask: t("permissionAsk"),
    acceptEdits: t("permissionAcceptEdits"),
  };
  const tierLabel: Record<NonNullable<Recipe["modelTier"]>, string> = {
    weak: t("recipeTierWeak"),
    medium: t("recipeTierMedium"),
    strong: t("recipeTierStrong"),
  };

  return (
    <Dialog
      open
      onClose={onClose}
      title={t("recipeImportTitle").replace("{name}", recipe.name)}
      description={recipe.description || t("recipeImportHint")}
      closeLabel={t("closeDialog")}
      width={560}
      scrimCloses={false}
      actions={
        <>
          <Button variant="secondary" onClick={onClose}>
            {t("routineCancel")}
          </Button>
          <Button variant="primary" onClick={() => void confirm()} disabled={busy || missingValue}>
            {t("recipeImportConfirm")}
          </Button>
        </>
      }
    >
      <div className="max-h-[60vh] space-y-5 overflow-y-auto pe-1">
        <Section title={t("routinePrompt")}>
          <pre className="whitespace-pre-wrap rounded-sm bg-surface-sunken px-3 py-2 font-mono text-[0.75rem] leading-5 text-text-secondary">
            {recipe.prompt}
          </pre>
        </Section>

        {parameters.length > 0 && (
          <Section title={t("recipeParameters")}>
            {parameters.map((parameter) => (
              <label key={parameter.name} className="flex flex-col gap-1">
                <span className="text-[0.8125rem] text-text-primary">
                  {parameter.name}
                  {parameter.description && <span className="text-text-tertiary"> · {parameter.description}</span>}
                </span>
                <input
                  aria-label={parameter.name}
                  value={values[parameter.name] ?? ""}
                  onChange={(event) => setValues({ ...values, [parameter.name]: event.target.value })}
                  className={FIELD}
                />
              </label>
            ))}
          </Section>
        )}

        {skills.length > 0 && (
          <Section title={t("recipeSkills")}>
            <ul className="space-y-1 text-[0.8125rem]">
              {skills.map((id) => (
                <li key={id} className="flex items-center justify-between gap-3">
                  <span className="font-mono text-text-primary">{id}</span>
                  <span className={installed?.has(id) ? "text-text-tertiary" : "text-danger"}>
                    {installed === null ? "" : installed.has(id) ? t("recipeSkillOn") : t("recipeSkillMissing")}
                  </span>
                </li>
              ))}
            </ul>
          </Section>
        )}

        {serverEntries.length > 0 && (
          <Section title={t("recipeServers")}>
            <p className="text-[0.8125rem] leading-5 text-text-secondary">{t("recipeServersHint")}</p>
            {serverEntries.map(([id, server]) => {
              // Read from what is saved, so that nothing is added unseen.
              const config = serverConfig(server);
              const { name, description, url } = config;
              const variables = Object.keys(config.env).join(", ");
              return (
                <label key={id} className="flex items-start gap-2 text-[0.8125rem]">
                  <input
                    type="checkbox"
                    className="mt-1"
                    checked={servers.has(id)}
                    onChange={(event) => toggleServer(id, event.target.checked)}
                  />
                  <span className="min-w-0">
                    <span className="text-text-primary">{plainly(name ?? id)}</span>
                    {name && name !== id && <span className="text-text-tertiary"> · {plainly(id)}</span>}
                    {description && <span className="block break-words text-[0.75rem] text-text-secondary">{plainly(description)}</span>}
                    <span className="block break-all font-mono text-[0.75rem] text-text-tertiary">{url ? plainly(url) : startLine(config)}</span>
                    {variables && (
                      <span className="block break-words text-[0.75rem] text-text-tertiary">
                        {t("recipeServerNeeds").replace("{names}", () => plainly(variables))}
                      </span>
                    )}
                  </span>
                </label>
              );
            })}
          </Section>
        )}

        <Section title={t("recipeSettings")}>
          <p className="text-[0.8125rem] leading-5 text-text-secondary">
            {t("routineMode")}: {modeLabel[recipe.permissionMode ?? "ask"]} · {t("recipeTier")}: {tierLabel[recipe.modelTier ?? "medium"]}
          </p>
        </Section>

        {error && <p className="text-[0.8125rem] text-danger">{error}</p>}
      </div>
    </Dialog>
  );
}
