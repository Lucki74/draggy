import { useEffect, useMemo, useRef, useState } from "react";
import { Icon } from "../ui/icons/Icon";
import { Menu, type MenuEntry } from "../ui/Menu";
import { Badge, Button, Check, FIELD, Segmented } from "../settings/Controls";
import { fill } from "../onboarding/text";
import { unsettledCapabilities } from "../ai/providers";
import { forceCapability } from "../llama";
import { swallowed } from "../logger";
import { ModelIcon } from "./ModelIcon";
import type { ChangeResult, Providers } from "./useProviders";
import type { ProviderCapability, ProviderCatalogEntry, ProviderInstance, ProviderModel } from "../types";
import { composing } from "../ui/shortcuts";
import { removeAnyway } from "../settings/removeAnyway";
import { useConfirm } from "../settings/useConfirm";
import { ExternalLink } from "../ui/ExternalLink";
import { type Translate, CAPABILITIES, CHOICES, isUnencrypted } from "./providerFacts";
import { FieldRow } from "./providerParts";

/** The name the provider goes by everywhere, saved when the field is left; a blank one takes the catalog's name back. */
export function NameField({
  instance,
  providers,
  onSaved,
  row = false,
  t,
}: {
  instance: ProviderInstance;
  providers: Providers;
  onSaved: (result: ChangeResult) => void;
  row?: boolean;
  t: Translate;
}) {
  const [draft, setDraft] = useState(instance.label);
  const [shown, setShown] = useState(instance.label);
  if (shown !== instance.label) {
    setShown(instance.label);
    setDraft(instance.label);
  }
  const save = () => {
    const name = draft.trim();
    if (name === instance.label) {
      setDraft(name);
      return;
    }
    void providers.update(instance.id, { label: name }).then((result) => {
      onSaved(result);
      setDraft(result.ok && result.instance ? result.instance.label : instance.label);
    });
  };
  const input = (
    <input
      value={draft}
      onChange={(event) => setDraft(event.target.value)}
      onBlur={save}
      onKeyDown={(event) => {
        if (composing(event)) return;
        // Enter saves through the blur, so the two never save twice.
        if (event.key === "Enter") event.currentTarget.blur();
        else if (event.key === "Escape" && draft !== instance.label) {
          // Onboarding takes Escape as a step back; here it only undoes an in-progress edit.
          event.stopPropagation();
          setDraft(instance.label);
        }
      }}
      maxLength={80}
      aria-label={`${t("providerName")} ${instance.label}`}
      className={row ? FIELD.replace("sm:w-52", "") : FIELD}
      spellCheck={false}
      autoComplete="off"
    />
  );
  if (row) {
    return (
      <FieldRow label={t("providerName")}>
        <span className="w-[260px] max-w-full">{input}</span>
      </FieldRow>
    );
  }
  return (
    <div className="flex flex-wrap items-center gap-2">
      <span className="text-xs font-medium text-text-secondary w-24 flex-shrink-0">{t("providerName")}</span>
      {input}
    </div>
  );
}

/** Write-only: what is typed goes to the keystore, and only its last four come back. */
export function KeyField({
  instance,
  entry,
  providers,
  onSaved,
  row = false,
  t,
}: {
  instance: ProviderInstance;
  entry: ProviderCatalogEntry | undefined;
  providers: Providers;
  onSaved: (result: ChangeResult) => void;
  /** Laid out as a settings row: label first, the extras beside it, the field at the end. */
  row?: boolean;
  t: Translate;
}) {
  const [draft, setDraft] = useState("");
  const { ask, dialog } = useConfirm(t);
  const save = () => {
    const key = draft.trim();
    if (!key) return;
    setDraft("");
    void providers.setKey(instance.id, key).then(onSaved);
  };
  const input = (
      <input
        type="password"
        value={draft}
        onChange={(event) => setDraft(event.target.value)}
        onBlur={save}
        onKeyDown={(event) => event.key === "Enter" && save()}
        placeholder={instance.hasKey ? `•••• ${instance.keyHint}` : ""}
        aria-label={`${t("apiKeyLabel")} ${instance.label}`}
        disabled={entry?.available === false}
        className={row ? FIELD.replace("sm:w-52", "") : FIELD}
        spellCheck={false}
        autoComplete="off"
      />
  );
  const extras = (
    <>
      {instance.hasKey && !instance.keys?.length && (
        <Button
          onClick={() =>
            ask({
              title: fill(t("removeKeyTitle"), { name: `${t("apiKeyLabel")} (${instance.label})` }),
              body: t("removeKeyBody"),
              confirmLabel: t("remove"),
              onConfirm: () => void providers.setKey(instance.id, "").then(onSaved),
            })
          }
        >
          {t("remove")}
        </Button>
      )}
      {dialog}
      {entry?.keyUrl && (
        <ExternalLink
          href={entry.keyUrl}
          className="inline-flex items-center gap-1 text-[0.6875rem] font-medium text-text-secondary hover:text-text-primary transition-colors"
        >
          <Icon name="arrow-square-out" size={12} />
          {t("getApiKey")}
        </ExternalLink>
      )}
    </>
  );
  if (row) {
    return (
      <FieldRow label={t("apiKeyLabel")}>
        {extras}
        <span className="w-[260px] max-w-full">{input}</span>
      </FieldRow>
    );
  }
  return (
    <div className="flex flex-wrap items-center gap-2">
      <span className="text-xs font-medium text-text-secondary w-24 flex-shrink-0">{t("apiKeyLabel")}</span>
      {input}
      {extras}
    </div>
  );
}

/** Every stored key of a provider: pick the one requests use, name and add more, delete one. */
export function KeyList({
  instance,
  providers,
  onSaved,
  t,
}: {
  instance: ProviderInstance;
  providers: Providers;
  onSaved: (result: ChangeResult) => void;
  t: Translate;
}) {
  const [adding, setAdding] = useState(false);
  const [label, setLabel] = useState("");
  const [key, setKey] = useState("");
  const [busy, setBusy] = useState(false);
  const keys = instance.keys ?? [];
  const add = async () => {
    if (!key.trim()) return;
    setBusy(true);
    const result = await providers.addKey(instance.id, label, key);
    setBusy(false);
    onSaved(result);
    if (result.ok) {
      setAdding(false);
      setLabel("");
      setKey("");
    }
  };
  const { ask, dialog } = useConfirm(t);
  const nameOf = (index: number, given: string) => given || fill(t("keyNumbered"), { n: String(index + 1) });
  return (
    <div className="flex flex-col gap-2">
      {dialog}
      {keys.length > 0 && (
        <ul role="radiogroup" aria-label={t("apiKeysLabel")} className="flex flex-col overflow-hidden rounded-[12px] shadow-[inset_0_0_0_1px_var(--rule)]">
          {keys.map((slot, index) => (
            <li key={slot.id} className="flex items-center gap-3 border-t border-rule px-3 py-2 first:border-t-0">
              <button
                type="button"
                role="radio"
                aria-checked={slot.active}
                aria-label={fill(t("useKey"), { name: nameOf(index, slot.label) })}
                onClick={() => !slot.active && void providers.update(instance.id, { activeKey: slot.id }).then(onSaved)}
                className="grid size-4 shrink-0 cursor-pointer place-items-center rounded-full shadow-[inset_0_0_0_1.5px_var(--rule-control)] transition-shadow aria-checked:shadow-[inset_0_0_0_1.5px_var(--action-bg)] focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-focus"
              >
                {slot.active && <span className="size-2 rounded-full bg-action-bg" />}
              </button>
              <span className="min-w-0 flex-1 truncate text-[0.8125rem] font-medium text-text-primary">{nameOf(index, slot.label)}</span>
              <span className="font-mono text-[0.6875rem] text-text-tertiary" dir="ltr">•••• {slot.hint}</span>
              {slot.active && <Badge>{t("keyInUse")}</Badge>}
              <button
                type="button"
                aria-label={fill(t("removeKeyNamed"), { name: nameOf(index, slot.label) })}
                title={t("remove")}
                onClick={() =>
                  ask({
                    title: fill(t("removeKeyTitle"), { name: nameOf(index, slot.label) }),
                    body: t("removeKeyBody"),
                    confirmLabel: t("remove"),
                    onConfirm: () => void providers.removeKey(instance.id, slot.id).then(onSaved),
                  })
                }
                className="grid size-6 cursor-pointer place-items-center rounded-full text-text-tertiary transition-colors hover:bg-surface-raised hover:text-danger focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-focus"
              >
                <Icon name="trash" size={13} />
              </button>
            </li>
          ))}
        </ul>
      )}
      {adding ? (
        <div className="flex flex-wrap items-center gap-2">
          <input
            value={label}
            onChange={(event) => setLabel(event.target.value)}
            placeholder={t("keyNamePlaceholder")}
            aria-label={t("keyNamePlaceholder")}
            maxLength={40}
            className={`${FIELD} sm:w-36`}
          />
          <input
            type="password"
            value={key}
            onChange={(event) => setKey(event.target.value)}
            onKeyDown={(event) => event.key === "Enter" && void add()}
            placeholder={t("apiKeyLabel")}
            aria-label={t("newApiKey")}
            className={`${FIELD} min-w-0 flex-1`}
            spellCheck={false}
            autoComplete="off"
          />
          <Button tone="primary" onClick={() => void add()} disabled={busy || !key.trim()}>{t("addKey")}</Button>
          <Button onClick={() => setAdding(false)}>{t("cancel")}</Button>
        </div>
      ) : (
        <button
          type="button"
          onClick={() => setAdding(true)}
          className="inline-flex w-fit cursor-pointer items-center gap-1.5 rounded-full px-2 py-1 text-[0.75rem] font-medium text-text-secondary transition-colors hover:bg-surface-raised hover:text-text-primary"
        >
          <Icon name="plus" size={12} />
          {t("addAnotherKey")}
        </button>
      )}
    </div>
  );
}

/** Ticked models are the only ones the menus offer; each can override what it is said to do. */
export function ModelList({
  instance,
  models,
  providers,
  onModels,
  t,
}: {
  instance: ProviderInstance;
  models: ProviderModel[] | null;
  providers: Providers;
  onModels: (change: (list: ProviderModel[]) => ProviderModel[]) => void;
  t: Translate;
}) {
  const [query, setQuery] = useState("");
  // What was last sent, so quick clicks build on each other rather than on a stale instance.
  const saved = useRef({ pinned: instance.pinnedModels, overrides: instance.modelOverrides });
  useEffect(() => {
    saved.current = { pinned: instance.pinnedModels, overrides: instance.modelOverrides };
  }, [instance.pinnedModels, instance.modelOverrides]);
  const shown = useMemo(() => {
    const needle = query.trim().toLowerCase();
    return (models ?? []).filter((model) => !needle || model.id.toLowerCase().includes(needle));
  }, [models, query]);

  if (models === null) return null;
  if (models.length === 0) return <p className="text-xs font-medium text-text-secondary">{t("noModelsListed")}</p>;

  // The list changes at once and the save follows, so a toggle never waits for the provider to list again.
  const pin = (id: string, on: boolean) => {
    const pinned = saved.current.pinned;
    saved.current.pinned = on ? [...pinned.filter((p) => p !== id), id] : pinned.filter((p) => p !== id);
    onModels((list) => list.map((model) => (model.id === id ? { ...model, pinned: on } : model)));
    // Seen and left empty is a choice, which keeps Draggy from ticking them all when the provider is switched on again.
    const emptied = saved.current.pinned.length === 0 && !instance.seenModels;
    void providers.update(instance.id, { pinnedModels: saved.current.pinned, ...(emptied ? { seenModels: models.map((model) => model.id) } : {}) });
  };
  /** The user's yes or no for a capability, or null to go by what Draggy finds out. */
  const choose = (model: ProviderModel, flag: ProviderCapability, choice: boolean | null) => {
    const { [flag]: _replaced, ...others } = saved.current.overrides[model.id] ?? {};
    const override = choice === null ? others : { ...others, [flag]: choice };
    saved.current.overrides = { ...saved.current.overrides, [model.id]: override };
    const withFlag = (flags: string[], on: boolean) => [...flags.filter((entry) => entry !== flag), ...(on ? [flag] : [])];
    onModels((list) =>
      list.map((item) =>
        item.id === model.id
          ? { ...item, override, capabilities: withFlag(item.capabilities, choice === true), unknown: withFlag(unsettledCapabilities(item), choice === null) }
          : item,
      ),
    );
    const save = providers.update(instance.id, { modelOverrides: saved.current.overrides });
    // Only the core knows what it had found out before the choice.
    if (choice === null) {
      void save
        .then(() => window.draggy?.providers?.models(instance.id))
        .then((answer) => answer?.success && onModels(() => answer.models))
        .catch(swallowed("providers", "it shows as not known until the list is opened again"));
    }
    // A "Yes" given in the composer would otherwise keep adding back what was just turned off here.
    if (choice !== true && (flag === "tools" || flag === "thinking")) void forceCapability(model.ref, flag, false);
  };

  const on = models.filter((model) => model.pinned).length;
  return (
    <div className="flex flex-col gap-2.5">
      <div className="flex items-baseline gap-2">
        <h4 className="flex-1 text-[0.8125rem] font-semibold text-text-primary">{t("modelsInPicker")}</h4>
        <span className="text-[0.6875rem] text-text-tertiary">{fill(t("modelsOnCount"), { on: String(on), count: String(models.length) })}</span>
      </div>
      {models.length > 8 && (
        <label className="flex items-center gap-2 rounded-[10px] bg-surface-base px-3 py-2 text-text-primary shadow-[inset_0_0_0_1px_var(--rule-control)] outline-none focus-within:ring-2 focus-within:ring-focus">
          <Icon name="magnifying-glass" size={14} className="text-text-secondary" />
          <input
            value={query}
            onChange={(event) => setQuery(event.target.value)}
            placeholder={t("searchModelsPlaceholder")}
            aria-label={t("searchModelsPlaceholder")}
            className="flex-1 min-w-0 bg-transparent text-[0.8125rem] font-medium outline-none"
          />
        </label>
      )}
      <ul className="flex max-h-[26rem] flex-col divide-y divide-rule overflow-y-auto rounded-[12px] shadow-[inset_0_0_0_1px_var(--rule)]">
        {shown.map((model) => {
          const cloud = instance.kind === "local" && model.cloud;
          const unsettled = unsettledCapabilities(model);
          const abilities = CAPABILITIES.flatMap(({ flag, label }) =>
            model.capabilities.includes(flag) ? [t(label)] : unsettled.includes(flag) ? [`${t(label)}?`] : [],
          );
          return (
            <li key={model.id} className="flex flex-wrap items-center gap-x-3 gap-y-1 px-3 py-2.5 transition-colors hover:bg-surface-raised/50">
              <label className="flex min-w-[8rem] flex-1 cursor-pointer items-center gap-3">
                <Check
                  checked={model.pinned}
                  onChange={(next) => pin(model.id, next)}
                  label={cloud ? `${model.id} ${t("cloudModelBadge")}` : model.id}
                />
                <ModelIcon model={model.id} type={instance.type} name={instance.label} />
                <span className="truncate text-[0.8125rem] font-medium" dir="ltr" title={model.name && model.name !== model.id ? model.id : undefined}>
                  {model.name || model.id}
                </span>
                {cloud && <Badge title={t("cloudModelHint")}>{t("cloudModelBadge")}</Badge>}
              </label>
              <Menu
                label={`${t("modelAbilities")} ${model.id}`}
                align="end"
                fitWindow
                items={CAPABILITIES.flatMap(({ flag, label }): MenuEntry[] => {
                  const choice = model.override?.[flag] ?? null;
                  const found = model.capabilities.includes(flag) ? "answerYes" : unsettled.includes(flag) ? "capabilityUnknown" : "answerNo";
                  return [
                    { type: "heading", id: flag, label: t(label) },
                    ...CHOICES.map(({ value, name }) => ({
                      id: `${flag}-${name}`,
                      label: t(name),
                      checked: choice === value,
                      ...(value === null && choice === null ? { description: t(found) } : {}),
                      onSelect: () => choose(model, flag, value),
                    })),
                  ];
                })}
                trigger={(props) => (
                  <button
                    {...props}
                    type="button"
                    className="inline-flex flex-shrink-0 items-center gap-1 rounded-md px-1.5 py-0.5 text-[0.6875rem] text-text-tertiary transition-colors hover:bg-surface-raised hover:text-text-primary"
                  >
                    {abilities.length ? abilities.join(" · ") : t("modelAbilities")}
                    <Icon name="caret-down" size={10} />
                  </button>
                )}
              />
            </li>
          );
        })}
      </ul>
    </div>
  );
}

/** The address, extra headers and prompt profile, and removing the provider. */
export function Advanced({
  instance,
  entry,
  providers,
  onSaved,
  t,
}: {
  instance: ProviderInstance;
  entry: ProviderCatalogEntry | undefined;
  providers: Providers;
  onSaved: (result: ChangeResult) => void;
  t: Translate;
}) {
  const [open, setOpen] = useState(false);
  return (
    <div className="flex flex-col gap-3">
      <button
        type="button"
        onClick={() => setOpen((value) => !value)}
        aria-expanded={open}
        className="self-start inline-flex items-center gap-1 text-xs font-medium text-text-secondary hover:text-text-primary"
      >
        {t("advancedSettings")}
        <Icon name="caret-down" size={12} className={`transition-transform ${open ? "rotate-180" : ""}`} />
      </button>
      {open && (
        <>
          <AdvancedFields instance={instance} entry={entry} providers={providers} onSaved={onSaved} t={t} />
          <div>
            <RemoveProvider instance={instance} providers={providers} onSaved={onSaved} t={t} />
          </div>
        </>
      )}
    </div>
  );
}

/** The address, extra headers and prompt profile. */
export function AdvancedFields({
  instance,
  entry,
  providers,
  onSaved,
  t,
}: {
  instance: ProviderInstance;
  entry: ProviderCatalogEntry | undefined;
  providers: Providers;
  onSaved: (result: ChangeResult) => void;
  t: Translate;
}) {
  const [address, setAddress] = useState(instance.baseUrl);
  const headerText = Object.entries(instance.headers ?? {})
    .map(([name, value]) => `${name}: ${value}`)
    .join("\n");
  const [headers, setHeaders] = useState(headerText);

  const saveHeaders = () => {
    if (headers === headerText) return;
    const parsed: Record<string, string> = {};
    for (const line of headers.split("\n")) {
      const colon = line.indexOf(":");
      if (colon > 0) parsed[line.slice(0, colon).trim()] = line.slice(colon + 1).trim();
    }
    void providers.update(instance.id, { headers: parsed }).then(onSaved);
  };

  return (
    <div className="flex flex-col gap-3">
    {entry?.editableBaseUrl && (
      <label className="flex flex-col gap-1">
        <span className="text-xs font-medium text-text-secondary">{t("providerAddress")}</span>
        <input
          value={address}
          onChange={(event) => setAddress(event.target.value)}
          onBlur={() => address !== instance.baseUrl && void providers.update(instance.id, { baseUrl: address }).then(onSaved)}
          dir="ltr"
          className="h-8 w-full rounded-sm bg-surface-base px-3 text-[0.8125rem] text-text-primary shadow-[inset_0_0_0_1px_var(--rule-control)] placeholder:text-text-tertiary outline-none focus-visible:ring-2 focus-visible:ring-focus"
          spellCheck={false}
        />
        {isUnencrypted(address) && <span className="text-[0.6875rem] font-medium text-danger">{t("unencryptedAddress")}</span>}
      </label>
    )}

    <label className="flex flex-col gap-1">
      <span className="text-xs font-medium text-text-secondary">{t("providerHeaders")}</span>
      <textarea
        value={headers}
        onChange={(event) => setHeaders(event.target.value)}
        onBlur={saveHeaders}
        rows={2}
        dir="ltr"
        placeholder={t("providerHeadersHint")}
        className="w-full resize-y rounded-sm bg-surface-base px-3 py-2 text-[0.8125rem] text-text-primary shadow-[inset_0_0_0_1px_var(--rule-control)] placeholder:text-text-tertiary outline-none focus-visible:ring-2 focus-visible:ring-focus"
        spellCheck={false}
      />
    </label>

    <div className="flex flex-col gap-1">
      <span className="text-xs font-medium text-text-secondary">{t("promptProfile")}</span>
      <Segmented
        label={t("promptProfile")}
        value={instance.promptProfile}
        options={[
          { id: "auto", label: t("automatic") },
          { id: "compact", label: t("promptCompact") },
          { id: "full", label: t("promptFull") },
        ]}
        onChange={(promptProfile) => void providers.update(instance.id, { promptProfile }).then(onSaved)}
      />
      <span className="text-[0.6875rem] font-medium text-text-secondary">{t("promptProfileHint")}</span>
    </div>
    </div>
  );
}

/** Removing the provider, behind a confirmation. */
export function RemoveProvider({ instance, providers, onSaved, t }: { instance: ProviderInstance; providers: Providers; onSaved: (result: ChangeResult) => void; t: Translate }) {
  const { ask, dialog } = useConfirm(t);
  const remove = async (anyway = false) => {
    const result = await providers.remove(instance.id, anyway);
    onSaved(result);
    if (!result.ok && result.error.keyStays) ask(removeAnyway(t, instance.label, result.error.message, () => void remove(true)));
  };
  const confirm = () =>
    ask({
      title: fill(t("removeProviderTitle"), { name: instance.label }),
      body: t("removeProviderBody"),
      confirmLabel: t("remove"),
      onConfirm: () => void remove(),
    });
  return (
    <>
      <Button tone="danger" onClick={confirm}>
        {t("remove")}
      </Button>
      {dialog}
    </>
  );
}
