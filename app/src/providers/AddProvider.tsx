import { useEffect, useRef, useState } from "react";
import { Icon } from "../ui/icons/Icon";
import { Badge, Button } from "../settings/Controls";
import { fill } from "../onboarding/text";
import { VENDOR_NAMES } from "./vendors";
import { ProviderIcon } from "./ProviderIcon";
import type { Providers } from "./useProviders";
import type { ProviderCatalogEntry, ProviderInstance } from "../types";
import { swallowed } from "../logger";
import { composing } from "../ui/shortcuts";
import { type Translate, GENERIC } from "./providerFacts";
import { useUnfinished } from "../reload/unfinished";

const untouched = (instance: ProviderInstance | undefined, added: ProviderInstance) =>
  instance !== undefined && !instance.enabled && instance.pinnedModels.length === 0 && instance.baseUrl === added.baseUrl;

/** After an add, a provider with no key to wait for is switched on with the chat models it lists ticked,
 * unless the user switched it, ticked a model or changed its address while the listing was on its way. */
async function switchOnListed(providers: Providers, added: ProviderInstance) {
  if (!untouched(added, added) || (added.needsKey && !added.hasKey)) return;
  const main = window.draggy?.providers;
  const answer = await main?.models(added.id).catch(swallowed("providers", "the main process already logged this call", null));
  const chat = answer?.success ? answer.models.filter((model) => !model.noise).map((model) => model.id) : [];
  if (chat.length === 0) return;
  const kept = await main?.list().catch(swallowed("providers", "the main process already logged this call", null));
  if (untouched(kept?.find((instance) => instance.id === added.id), added)) {
    await providers.update(added.id, { enabled: true, pinnedModels: chat });
  }
}

/** The catalog, searchable; picking one adds it, and one that needs no key is switched on by `switchOnListed`. */
export function AddProvider({
  catalog,
  providers,
  onAdded,
  onPlan,
  startOpen = false,
  onClose,
  t,
}: {
  catalog: ProviderCatalogEntry[];
  providers: Providers;
  onAdded: (id: string) => void;
  /** Shown already open, as the two-pane page does when Add provider is picked. */
  startOpen?: boolean;
  /** Called once the list is done with, so the page can show something else. */
  onClose?: () => void;
  /** Where a plan is signed in to; without one, a vendor with a plan goes straight to its key. */
  onPlan?: (accountId: string) => void;
  t: Translate;
}) {
  const [open, setOpen] = useState(startOpen);
  const [query, setQuery] = useState("");
  const [busy, setBusy] = useState(false);
  const [confirming, setConfirming] = useState<ProviderCatalogEntry | null>(null);
  const [choosing, setChoosing] = useState<{ key: ProviderCatalogEntry; plan: ProviderCatalogEntry } | null>(null);
  const [addressing, setAddressing] = useState<ProviderCatalogEntry | null>(null);
  const [address, setAddress] = useState("");
  const [name, setName] = useState("");
  const [refused, setRefused] = useState(false);
  useUnfinished("text", Boolean(addressing && (address.trim() || name.trim())));
  const searchRef = useRef<HTMLInputElement>(null);
  const refusalRef = useRef<HTMLParagraphElement>(null);
  // The panel ends the page, so the reason is scrolled to once rather than left below the fold.
  useEffect(() => {
    if (refused) refusalRef.current?.scrollIntoView?.({ block: "nearest" });
  }, [refused]);
  const needle = query.trim().toLowerCase();
  // Accounts are signed in to from their own group, never added with a key. The generic server only names found
  // servers, which have an address; Custom is the way to add one by hand, and it leads the list. A cloud service
  // already added is left out: another account's key goes in that provider's key list.
  const addedTypes = new Set(providers.instances.map((instance) => instance.type));
  const shown = catalog
    .filter(
      (entry) =>
        entry.kind !== "account" &&
        entry.id !== GENERIC &&
        !(entry.kind === "cloud" && entry.id !== "custom" && addedTypes.has(entry.id)) &&
        (!needle || entry.name.toLowerCase().includes(needle)),
    )
    .sort((a, b) => Number(b.id === "custom") - Number(a.id === "custom"));

  const planOf = (entry: ProviderCatalogEntry) =>
    onPlan && entry.vendor ? catalog.find((other) => other.kind === "account" && other.vendor === entry.vendor) : undefined;
  // The registry keeps no custom provider without an address, so it is asked before adding.
  const byKey = (entry: ProviderCatalogEntry) =>
    entry.id === "custom" ? setAddressing(entry) : entry.remote ? setConfirming(entry) : void add(entry);
  const pick = (entry: ProviderCatalogEntry) => {
    const plan = planOf(entry);
    setConfirming(null);
    setAddressing(null);
    setName("");
    setRefused(false);
    if (plan) setChoosing({ key: entry, plan });
    else byKey(entry);
  };
  const close = () => {
    onClose?.();
    setOpen(false);
    setQuery("");
    setChoosing(null);
    setAddressing(null);
    setAddress("");
    setRefused(false);
  };

  const add = async (entry: ProviderCatalogEntry, baseUrl?: string, label?: string) => {
    setBusy(true);
    setRefused(false);
    const added = await providers.add({ type: entry.id, label, baseUrl });
    setBusy(false);
    setConfirming(null);
    if (added.ok && added.instance) {
      close();
      onAdded(added.instance.id);
      void switchOnListed(providers, added.instance);
    } else {
      setRefused(true);
    }
  };
  // Enter reaches this while an add is still on its way, and a second one would add twice.
  const addAddressed = () => !busy && addressing && address.trim() && void add(addressing, address.trim(), name.trim() || undefined);
  const dismiss = () => {
    setAddressing(null);
    setRefused(false);
    searchRef.current?.focus();
  };
  const addressKeys = (event: React.KeyboardEvent<HTMLInputElement>) => {
    if (composing(event)) return;
    if (event.key === "Enter") addAddressed();
    else if (event.key === "Escape") {
      // Onboarding takes Escape as a step back; here it only closes the field.
      event.stopPropagation();
      dismiss();
    }
  };

  if (!open) {
    return (
      <div className="px-4 py-3">
        <Button onClick={() => setOpen(true)}>
          <span className="inline-flex items-center gap-1.5">
            <Icon name="plus" size={14} />
            {t("addProvider")}
          </span>
        </Button>
      </div>
    );
  }

  return (
    <div className="px-4 py-3 flex flex-col gap-2">
      <label className="flex items-center gap-2 rounded-sm bg-surface-base px-3 py-2 text-text-primary shadow-[inset_0_0_0_1px_var(--rule-control)] outline-none focus-within:ring-2 focus-within:ring-focus">
        <Icon name="magnifying-glass" size={14} className="text-text-secondary" />
        <input
          ref={searchRef}
          autoFocus
          value={query}
          onChange={(event) => setQuery(event.target.value)}
          placeholder={t("searchProviders")}
          aria-label={t("searchProviders")}
          className="flex-1 min-w-0 bg-transparent text-sm font-medium outline-none"
        />
        {busy && <Icon name="circle-notch" size={14} className="animate-spin" />}
      </label>
      <ul className="flex flex-col max-h-64 overflow-y-auto">
        {shown.map((entry) => (
          <li key={entry.id}>
            <button
              type="button"
              disabled={busy}
              onClick={() => pick(entry)}
              className="w-full flex items-center gap-2 px-2 py-2 rounded-lg text-start hover:bg-surface-raised transition-colors"
            >
              <ProviderIcon type={entry.id} name={entry.name} />
              <span className="flex-1 min-w-0 truncate text-sm font-medium">{entry.name}</span>
              {entry.kind === "local" && <Badge>{t("onThisComputer")}</Badge>}
            </button>
          </li>
        ))}
      </ul>
      {choosing && (
        <div role="group" aria-label={choosing.key.name} className="flex flex-col gap-1 px-2 py-2">
          {/* Neither way is marked recommended: the lines say what each costs (spec §7.1). */}
          <button
            type="button"
            onClick={() => {
              onPlan?.(choosing.plan.id);
              close();
            }}
            className="w-full flex flex-col items-start px-2 py-2 rounded-lg text-start hover:bg-surface-raised transition-colors"
          >
            <span className="text-sm font-medium">{t("planRoute")}</span>
            <span className="text-[0.6875rem] font-medium text-text-secondary">{t("planRouteBody")}</span>
          </button>
          <button
            type="button"
            disabled={busy}
            onClick={() => {
              setChoosing(null);
              byKey(choosing.key);
            }}
            className="w-full flex flex-col items-start px-2 py-2 rounded-lg text-start hover:bg-surface-raised transition-colors"
          >
            <span className="text-sm font-medium">{t("keyRoute")}</span>
            <span className="text-[0.6875rem] font-medium text-text-secondary">
              {fill(t("keyRouteBody"), { name: VENDOR_NAMES[choosing.key.vendor ?? "openai"] })}
            </span>
          </button>
        </div>
      )}
      {confirming && (
        <div role="alertdialog" aria-label={confirming.name} className="flex flex-col gap-2 px-2 py-2">
          <p className="text-[0.6875rem] font-medium text-text-secondary">{fill(t("remoteProviderNotice"), { name: confirming.name })}</p>
          <p className="text-xs font-medium font-mono break-all">{confirming.baseUrl}</p>
          <div className="flex gap-2">
            <Button onClick={() => void add(confirming)}>{t("confirm")}</Button>
            <Button onClick={() => setConfirming(null)}>{t("cancel")}</Button>
          </div>
        </div>
      )}
      {addressing && (
        <div role="group" aria-label={addressing.name} className="flex flex-col gap-2 px-2 py-2">
          <label className="flex flex-col gap-1">
            <span className="text-xs font-medium text-text-secondary">{t("providerAddress")}</span>
            <input
              autoFocus
              value={address}
              onChange={(event) => setAddress(event.target.value)}
              onKeyDown={addressKeys}
              dir="ltr"
              className="h-8 w-full rounded-sm bg-surface-base px-3 text-[0.8125rem] text-text-primary shadow-[inset_0_0_0_1px_var(--rule-control)] placeholder:text-text-tertiary outline-none focus-visible:ring-2 focus-visible:ring-focus"
              spellCheck={false}
              autoComplete="off"
            />
          </label>
          <label className="flex flex-col gap-1">
            <span className="text-xs font-medium text-text-secondary">{t("providerName")}</span>
            <input
              value={name}
              onChange={(event) => setName(event.target.value)}
              onKeyDown={addressKeys}
              maxLength={80}
              placeholder={addressing.name}
              className="h-8 w-full rounded-sm bg-surface-base px-3 text-[0.8125rem] text-text-primary shadow-[inset_0_0_0_1px_var(--rule-control)] placeholder:text-text-tertiary outline-none focus-visible:ring-2 focus-visible:ring-focus"
              spellCheck={false}
              autoComplete="off"
            />
          </label>
          <div className="flex gap-2">
            <Button onClick={addAddressed} disabled={busy || !address.trim()}>
              {t("confirm")}
            </Button>
            <Button onClick={dismiss}>{t("cancel")}</Button>
          </div>
        </div>
      )}
      {refused && (
        <p ref={refusalRef} className="px-2 text-xs font-medium text-danger break-words">
          {t("providerChangeFailed")}
        </p>
      )}
    </div>
  );
}
