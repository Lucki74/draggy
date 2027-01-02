import Logo from "../Logo";
import { Fragment, useEffect, useRef, useState } from "react";
import { Icon } from "../ui/icons/Icon";
import { displayModelName, describeLoadedModels, listInstalledModels, quantizationOf } from "../llama";
import type { InstalledModel } from "../llama";
import { listAllModels } from "../ai/providers";
import type { ModelGroup } from "../ai/providers";
import { canSee, selectableModels } from "../modelKinds";
import { onProvidersChange } from "./useProviders";
import { ProviderIcon } from "./ProviderIcon";
import { ModelIcon } from "./ModelIcon";
import { logoFile, modelLogo } from "./modelLogo";
import { swallowed } from "../logger";
import { abilitiesOf } from "./abilities";
import { formatBytes } from "../formatBytes";
import { fill } from "../onboarding/text";
import { sanitizeFavoriteModels } from "./favoriteModels";

type Translate = (key: string) => string;

/** The last listing, shown the moment the menu opens while a fresh one is asked for: an account's
 * listing starts its vendor's runtime, which takes a second or two. */
let remembered: ModelGroup[] = [];

/** Models listed somewhere else, for a page that cannot ask the app itself. */
export interface GivenModels {
  installed: Pick<InstalledModel, "name" | "capabilities">[];
  groups: ModelGroup[];
}

interface Choice {
  name: string;
  label: string;
  detail?: string;
  capabilities?: string[];
  /** Bytes that are read into memory before it answers. */
  size?: number;
  cloud?: boolean;
  /** Where the model runs, named beside it in Favorites: the engine, or a provider and its logo. */
  providerLabel: string;
  providerType?: string;
}

interface Section {
  key: string;
  title: string | null;
  favorites?: boolean;
  choices: Choice[];
}

const FAVORITES = "favorites";

/** A row scrolled out of view is not laid out, so a list of hundreds opens at once. The height is a row's own;
 * the focused row is exempt, or its focus ring would be cut off. */
const SKIP_UNSEEN = "[content-visibility:auto] [contain-intrinsic-block-size:auto_1.71875rem] focus-within:[content-visibility:visible]";

/** The composer's model list: starred models, the engine's models, then each provider's ticked ones under its name.
 * With no provider on and nothing starred, it stays the flat list it always was. */
export default function ModelChoices({
  open,
  seeing = false,
  model,
  onPick,
  favorites,
  onToggleFavorite,
  given,
  t,
}: {
  open: boolean;
  /** Lists only the models known to see pictures, and takes the focus, since it opens from elsewhere. */
  seeing?: boolean;
  /** The ticked model, or several when comparing. */
  model: string | string[];
  onPick: (name: string, cloud: boolean) => void;
  favorites?: readonly string[];
  /** Without it the rows have no star. */
  onToggleFavorite?: (name: string) => void;
  given?: GivenModels;
  t: Translate;
}) {
  const [foundInstalled, setInstalled] = useState<InstalledModel[]>([]);
  const [foundGroups, setGroups] = useState<ModelGroup[]>(remembered);
  const allInstalled: (GivenModels["installed"][number] & { size?: number })[] = given?.installed ?? foundInstalled;
  const allGroups = given?.groups ?? foundGroups;
  const asks = open && !given;
  const installed = seeing ? allInstalled.filter((entry) => canSee(entry.capabilities)) : allInstalled;
  const groups = seeing
    ? allGroups
        .map((group) => ({ ...group, models: group.models.filter((entry) => canSee(entry.capabilities)) }))
        .filter((group) => group.models.length > 0)
    : allGroups;
  const [query, setQuery] = useState("");
  const [running, setRunning] = useState<string[]>([]);
  // The row under the pointer or the focus, which the line below the list tells about.
  const [looked, setLooked] = useState<string | null>(null);
  const listRef = useRef<HTMLDivElement>(null);
  const searchRef = useRef<HTMLInputElement>(null);
  // A star that removes its own Favorites row takes focus with it, so the row to land on waits here.
  const focusAfterToggle = useRef<{ section: string; name: string } | null>(null);
  const picked = (name: string) => (Array.isArray(model) ? model.includes(name) : name === model);

  useEffect(() => {
    if (!asks) return;
    let live = true;
    const load = () => {
      listInstalledModels()
        .then((models) => live && setInstalled(selectableModels(models)))
        .catch(swallowed("providers", "best effort, the screen works without it"));
      void describeLoadedModels().then((models) => live && setRunning(models.map((one) => one.name)));
      listAllModels()
        .then((found) => {
          remembered = found.filter((group) => group.models.length > 0);
          if (live) setGroups(remembered);
        })
        .catch(swallowed("providers", "best effort, the screen works without it"));
    };
    load();
    const stop = onProvidersChange(load);
    return () => {
      live = false;
      stop();
    };
  }, [asks]);

  useEffect(() => {
    if (open && seeing) listRef.current?.focus();
  }, [open, seeing]);

  useEffect(() => {
    const target = focusAfterToggle.current;
    if (!target) return;
    focusAfterToggle.current = null;
    if (document.activeElement && document.activeElement !== document.body) return;
    const toggles = listRef.current?.querySelectorAll<HTMLElement>("[data-favorite-toggle]") ?? [];
    const match = [...toggles].find(
      (toggle) => toggle.dataset.favoriteToggle === target.name && toggle.closest<HTMLElement>("[data-section]")?.dataset.section === target.section,
    );
    match?.focus();
  });

  const told = looked ?? (Array.isArray(model) ? (model[0] ?? "") : model);
  const starred = sanitizeFavoriteModels(favorites);
  const isFavorite = (name: string) => starred.includes(name);
  const engineLabel = t("draggyEngine");
  const sections: Section[] = [
    {
      key: "local",
      title: engineLabel,
      choices: installed.map((entry) => {
        const label = displayModelName(entry.name);
        // Two files with one name differ by quantization, so say which this is.
        const twin = installed.some((other) => other !== entry && displayModelName(other.name) === label);
        return {
          name: entry.name,
          label,
          detail: twin ? quantizationOf(entry.name) : undefined,
          capabilities: entry.capabilities,
          size: entry.size,
          providerLabel: engineLabel,
        };
      }),
    },
    ...groups.map((group) => ({
      key: `provider:${group.instanceId}`,
      title: group.label,
      choices: group.models.map((entry) => ({
        name: entry.ref,
        label: entry.name || entry.id,
        cloud: entry.cloud,
        capabilities: entry.capabilities,
        providerLabel: group.label,
        providerType: group.type,
      })),
    })),
  ];
  const sectionOf = new Map(sections.flatMap((section) => section.choices.map((choice) => [choice.name, section] as const)));
  const toldAbilities = abilitiesOf(sectionOf.get(told)?.choices.find((choice) => choice.name === told)?.capabilities, t);
  // A starred model that is gone (deleted, unpinned, provider off) keeps its star for when it comes back.
  const favoriteChoices = starred.flatMap((name) => sectionOf.get(name)?.choices.find((choice) => choice.name === name) ?? []);
  // The engine's models need their heading once anything sits above them.
  if (groups.length === 0 && favoriteChoices.length === 0) sections[0].title = null;
  const total = sectionOf.size;
  const needle = query.trim().toLowerCase();
  const matching = sections.map((section) => {
    const choices = section.choices.filter((choice) => !needle || choice.label.toLowerCase().includes(needle));
    // Searching hides Favorites, so starred matches lead their own section instead.
    if (needle) choices.sort((a, b) => Number(isFavorite(b.name)) - Number(isFavorite(a.name)));
    return { ...section, choices };
  });
  const favoritesSection: Section = { key: FAVORITES, title: t("favoriteModels"), favorites: true, choices: favoriteChoices };
  const shown = [...(needle ? [] : [favoritesSection]), ...matching].filter((section) => section.choices.length > 0);

  const toggleFavorite = (choice: Choice, section: Section) => {
    if (!onToggleFavorite) return;
    if (section.favorites) {
      const index = favoriteChoices.indexOf(choice);
      const remaining = favoriteChoices.filter((other) => other !== choice);
      const neighbour = remaining[index] ?? remaining[index - 1];
      focusAfterToggle.current = neighbour
        ? { section: FAVORITES, name: neighbour.name }
        : { section: sectionOf.get(choice.name)?.key ?? "", name: choice.name };
    }
    onToggleFavorite(choice.name);
  };

  const onListKeyDown = (event: React.KeyboardEvent<HTMLElement>) => {
    const list = listRef.current;
    if (!list) return;
    const target = event.target as HTMLElement;
    const rowPick = target.closest("[data-model-row]")?.querySelector<HTMLElement>("[data-model-choice]");
    const rowStar = target.closest("[data-model-row]")?.querySelector<HTMLElement>("[data-favorite-toggle]");
    const picks = [...list.querySelectorAll<HTMLElement>("[data-model-choice]")];
    const index = rowPick ? picks.indexOf(rowPick) : -1;
    let next: HTMLElement | null | undefined;
    if (event.key === "ArrowDown") next = picks[index + 1];
    else if (event.key === "ArrowUp" && rowPick) next = index === 0 ? searchRef.current : picks[index - 1];
    else if (event.key === "ArrowRight" && target === rowPick) next = rowStar;
    else if (event.key === "ArrowLeft" && target === rowStar) next = rowPick;
    if (!next) return;
    event.preventDefault();
    next.focus();
  };

  const row = (choice: Choice, section: Section) => {
    const favorite = isFavorite(choice.name);
    const favoriteLabel = favorite ? t("removeFavoriteModel") : t("addFavoriteModel");
    // Favorites have no provider heading, so the row says where the model runs once its own logo leads.
    const logo = modelLogo(choice.name);
    const showSource = section.favorites && logo && logo !== logoFile(choice.providerType ?? "");
    return (
      <div
        key={`${section.key}:${choice.name}`}
        data-model-row
        onMouseEnter={() => setLooked(choice.name)}
        onFocus={() => setLooked(choice.name)}
        className={`${SKIP_UNSEEN} group flex items-center gap-1 rounded-xs transition-colors hover:bg-surface-raised focus-within:bg-surface-raised ${
          picked(choice.name) ? "bg-surface-tint" : ""
        }`}
      >
        <button
          type="button"
          data-model-choice={choice.name}
          onClick={() => onPick(choice.name, Boolean(choice.cloud))}
          aria-current={picked(choice.name) ? "true" : undefined}
          className={`flex-1 min-w-0 flex items-center gap-2 rounded-xs text-start outline-none focus-visible:ring-2 focus-visible:ring-focus ${
            onToggleFavorite ? "ps-2 pe-1 py-1" : "px-2 py-1"
          }`}
        >
          <ModelIcon model={choice.name} type={choice.providerType} name={choice.providerLabel} />
          <span className="flex-1 min-w-0 flex items-baseline gap-1.5">
            <span className="truncate text-[0.8125rem] font-medium text-text-primary">{choice.label}</span>
            {section.favorites && <span className="sr-only">, {choice.providerLabel}</span>}
            {choice.detail && <span className="flex-shrink-0 font-mono text-[0.6875rem] text-text-secondary">{choice.detail}</span>}
          </span>
          {showSource &&
            (choice.providerType ? (
              <ProviderIcon type={choice.providerType} name={choice.providerLabel} size="w-3 h-3" />
            ) : (
              <Logo className="w-3 h-3 flex-shrink-0 text-text-primary" />
            ))}
          <span className="flex-shrink-0 text-[0.6875rem] tabular-nums text-text-secondary">
            {running.includes(choice.name) ? (
              <span className="flex items-center gap-1.5">
                <span className="size-1.5 rounded-full bg-ok" />
                {t("modelInMemory")}
              </span>
            ) : (
              formatBytes(choice.size ?? 0)
            )}
            {abilitiesOf(choice.capabilities, t) && <span className="sr-only">, {abilitiesOf(choice.capabilities, t)}</span>}
          </span>
          {picked(choice.name) ? (
            <Icon name="check" size={14} className="flex-shrink-0 text-text-primary" />
          ) : (
            <span className="w-3.5 flex-shrink-0" />
          )}
        </button>
        {onToggleFavorite && (
          <button
            type="button"
            data-favorite-toggle={choice.name}
            aria-label={favoriteLabel}
            aria-pressed={favorite}
            title={favoriteLabel}
            onClick={(event) => {
              event.stopPropagation();
              toggleFavorite(choice, section);
            }}
            className={`flex-shrink-0 p-1 me-1 rounded-xs transition-opacity outline-none focus-visible:ring-2 focus-visible:ring-focus ${
              favorite
                ? "text-warn opacity-100"
                : "text-text-tertiary hover:text-text-primary opacity-0 group-hover:opacity-100 group-focus-within:opacity-100 focus-visible:opacity-100 [@media(pointer:coarse)]:opacity-100"
            }`}
          >
            <Icon name="star" size={13} filled={favorite} />
          </button>
        )}
      </div>
    );
  };

  return (
    <>
      {seeing && <p className="px-1 text-[0.75rem] font-medium text-text-secondary">{t("chooseSeeingModel")}</p>}
      {total > 8 && (
        <label className="flex items-center gap-2 rounded-sm bg-surface-base px-2 py-1.5 text-text-primary shadow-[inset_0_0_0_1px_var(--rule-control)] outline-none focus-within:ring-2 focus-within:ring-focus">
          <Icon name="magnifying-glass" size={12} className="text-text-secondary" />
          <input
            ref={searchRef}
            value={query}
            onChange={(event) => setQuery(event.target.value)}
            onKeyDown={onListKeyDown}
            placeholder={t("searchModelsPlaceholder")}
            aria-label={t("searchModelsPlaceholder")}
            className="flex-1 min-w-0 bg-transparent text-[0.6875rem] font-medium outline-none"
          />
        </label>
      )}
      <div
        ref={listRef}
        onKeyDown={onListKeyDown}
        role={seeing ? "group" : undefined}
        aria-label={seeing ? t("chooseSeeingModel") : undefined}
        tabIndex={seeing ? -1 : undefined}
        className="max-h-[clamp(2.5rem,100vh_-_12.5rem,14rem)] overflow-y-auto space-y-1 pe-1 outline-none"
      >
        {shown.length === 0 ? (
          <p className="text-[0.6875rem] font-medium text-text-secondary px-1 py-1">{t(seeing ? "noSeeingModels" : "noModelsFound")}</p>
        ) : (
          shown.map((section) => (
            <Fragment key={section.key}>
              <div
                data-section={section.key}
                role={section.title ? "group" : undefined}
                aria-label={section.title ?? undefined}
                className="space-y-1"
              >
                {section.title && (
                  <p className="flex items-center gap-1.5 px-2 pt-1 text-[0.75rem] font-medium text-text-secondary">
                    {section.favorites && <Icon name="star" size={12} filled className="flex-shrink-0 text-warn" />}
                    <span className="truncate">{section.title}</span>
                  </p>
                )}
                {section.choices.map((choice) => row(choice, section))}
              </div>
              {section.favorites && <div className="border-t border-rule my-1" aria-hidden="true" />}
            </Fragment>
          ))
        )}
      </div>
      {shown.length > 0 && (
        <p aria-hidden="true" className="px-2 text-[0.6875rem] leading-4 text-text-secondary">
          {toldAbilities ? fill(t("modelCanUse"), { abilities: toldAbilities }) : "\u00a0"}
        </p>
      )}
    </>
  );
}
