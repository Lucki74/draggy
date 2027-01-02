import { useCallback, useEffect, useState } from "react";
import { forgetRemoteModelInfo } from "../llama";
import { providerOf } from "../ai/providers";
import type { DiscoveredServer, ProviderCatalogEntry, ProviderFailure, ProviderInstance, RoutingMode, ScanProgress } from "../types";
import { rulesFor, withMode, withRouting } from "./routing";
import { logRendererEvent, swallowed } from "../logger";

const listeners = new Set<() => void>();
let bridge: (() => void) | null = null;

/** Runs when a provider is added, changed or removed, so menus list the models it now offers. */
export function onProvidersChange(listener: () => void): () => void {
  listeners.add(listener);
  // The main process also reports models it found on its own, so menus follow without a click.
  if (!bridge) bridge = api()?.onModelsChanged?.(() => providersChanged()) ?? null;
  return () => {
    listeners.delete(listener);
    if (listeners.size === 0) {
      bridge?.();
      bridge = null;
    }
  };
}

function providersChanged() {
  forgetRemoteModelInfo();
  for (const listener of listeners) listener();
}

/** The keys can be read after all, so lists and menus ask again. */
export function savedKeysOpened(): void {
  providersChanged();
}

type Api = NonNullable<NonNullable<Window["draggy"]>["providers"]>;
const api = (): Api | undefined => (typeof window === "undefined" ? undefined : window.draggy?.providers);

/** Sets the mode a model runs in, in its own rules when it has some and in the defaults otherwise. */
export async function setRoutingMode(instanceId: string, model: string, mode: RoutingMode): Promise<void> {
  const providers = api();
  // Read again: the whole set is sent, and the settings page may have changed the rest of it.
  const list = await providers?.list().catch(swallowed("providers", "the main process already logged this call", null));
  const rules = list?.find((instance) => instance.id === instanceId)?.routing;
  if (!providers || !list) return;
  const scope = rules?.models?.[model] ? model : null;
  await providers
    .update(instanceId, { routing: withRouting(rules, scope, withMode(rulesFor(rules, scope), mode)) })
    .catch(swallowed("providers", "the main process already logged this call"));
  providersChanged();
}

/** Where the last scan stands: running with its latest progress, done with its counts, or failed. */
export type ScanState =
  | { phase: "idle" }
  | { phase: "scanning"; progress: ScanProgress | null }
  | { phase: "done"; checked: number; found: number; silent: number[] }
  | { phase: "failed" };

export type ChangeResult = { ok: true; instance?: ProviderInstance } | { ok: false; error: ProviderFailure };

/** No model of it was ever ticked or unticked, and it is a server, not a service whose list runs into the hundreds. */
const neverTicked = (instance: ProviderInstance) =>
  instance.kind !== "account" && !instance.needsKey && instance.pinnedModels.length === 0 && !instance.seenModels;

/** Asks the providers for their models in the background, so one added to a server since is in the menus by itself. */
export function refreshModels(): void {
  void api()?.refresh?.().catch(swallowed("providers", "the menus keep the models they know"));
}

/** The providers the user set up, the catalog to add from, and the servers found on this computer.
 * `scanOnOpen` asks this computer's ports once, when the page opens: never in the background. */
export function useProviders({ scanOnOpen = true }: { scanOnOpen?: boolean } = {}) {
  const [instances, setInstances] = useState<ProviderInstance[]>([]);
  /** The saved providers could not be read, so nothing is known about them. */
  const [unread, setUnread] = useState(false);
  const [catalog, setCatalog] = useState<ProviderCatalogEntry[]>([]);
  const [servers, setServers] = useState<DiscoveredServer[]>([]);
  const [scanState, setScanState] = useState<ScanState>({ phase: "idle" });

  const reload = useCallback(async () => {
    const providers = api();
    if (!providers) return;
    const list = await providers.list().catch(swallowed("providers", "the main process already logged this call", null));
    setUnread(!list);
    if (list) setInstances(list);
  }, []);

  const scan = useCallback(async () => {
    const providers = api();
    if (!providers) return;
    setScanState({ phase: "scanning", progress: null });
    // A report can land after the answer; it never turns a finished scan back into a running one.
    const stop = providers.onScanProgress?.((progress) =>
      setScanState((state) => (state.phase === "scanning" ? { phase: "scanning", progress } : state)),
    );
    const answer = await providers.scan().catch(swallowed("providers", "the main process already logged this call", null));
    stop?.();
    if (answer?.success) {
      setServers(answer.servers);
      setScanState({ phase: "done", checked: answer.checked, found: answer.servers.length, silent: answer.silent ?? [] });
    } else {
      setScanState({ phase: "failed" });
    }
  }, []);

  useEffect(() => {
    // The catalog says which providers can be switched on, which changes when the saved keys open.
    const loadCatalog = () =>
      void api()
        ?.catalog()
        .then(setCatalog)
        .catch(swallowed("providers", "the main process already logged this call"));
    // eslint-disable-next-line react-hooks/set-state-in-effect -- initial fetch populates instances on mount
    void reload();
    loadCatalog();
    if (scanOnOpen) void scan();
    return onProvidersChange(() => {
      void reload();
      loadCatalog();
    });
  }, [reload, scan, scanOnOpen]);

  /** Runs one change, then lists again, so the page shows what main kept rather than what was asked. */
  const change = useCallback(
    async (run: (providers: Api) => Promise<{ success: boolean; error?: ProviderFailure; instance?: ProviderInstance }>): Promise<ChangeResult> => {
      const providers = api();
      if (!providers) return { ok: false, error: { kind: "provider-unknown-error" } };
      const answer: { success: boolean; error?: ProviderFailure; instance?: ProviderInstance } = await run(providers).catch(
        (error: unknown) => {
          logRendererEvent("renderer.providers", "ERROR", "provider change threw", {
            error: error instanceof Error ? error.name : "Error",
          });
          return { success: false, error: { kind: "provider-unknown-error", message: String(error) } };
        },
      );
      logRendererEvent("renderer.providers", "INFO", "provider change", { ok: answer.success, kind: answer.error?.kind ?? null });
      await reload();
      providersChanged();
      return answer.success ? { ok: true, instance: answer.instance } : { ok: false, error: answer.error ?? { kind: "provider-unknown-error" } };
    },
    [reload],
  );

  /** Ticks the models a server lists while nobody has chosen any, and switches it on with them if it is still off, so
   * they reach the menus by themselves. Every way of adding one ends here. */
  const tickListed = async (server: ProviderInstance) => {
    if (!neverTicked(server)) return;
    const answer = await api()?.models(server.id).catch(swallowed("providers", "the main process already logged this call", null));
    const listed = answer?.success ? answer.models : [];
    const pinnedModels = listed.filter((model) => !model.noise).map((model) => model.id);
    if (pinnedModels.length === 0) return;
    // Read again: the user may have switched it, ticked a model or changed its address while it answered.
    const list = await api()?.list().catch(swallowed("providers", "the main process already logged this call", null));
    const kept = list?.find((instance) => instance.id === server.id);
    if (!kept || kept.pinnedModels.length > 0 || kept.enabled !== server.enabled || kept.baseUrl !== server.baseUrl) return;
    // With what it listed, so the background refresh can tell a model added later from one left out here.
    const ticks = { pinnedModels, seenModels: listed.map((model) => model.id) };
    await change((p) => p.update(server.id, server.enabled ? ticks : { enabled: true, ...ticks }));
  };
  const thenTick = async (changing: Promise<ChangeResult>) => {
    const result = await changing;
    if (result.ok && result.instance) void tickListed(result.instance);
    return result;
  };

  return {
    instances,
    unread,
    reload,
    catalog,
    servers,
    scanState,
    scanning: scanState.phase === "scanning",
    scan,
    /** Adds a provider, off until it lists models. */
    add: (input: Parameters<Api["add"]>[0]) => thenTick(change((p) => p.add(input))),
    /** Adds a found server, with its key if it wants one, and switches it on, in one change: the list is read again only
     * once all of it is done. A key that can't be saved takes the server back out. */
    addFound: (input: Parameters<Api["add"]>[0], key?: string) =>
      thenTick(change(async (p) => {
        const added = await p.add(input);
        if (!added.success) return added;
        const { id } = added.instance;
        if (!key) return p.update(id, { enabled: true });
        const stored = await p.setKey(id, key).catch((error: unknown) => ({ success: false as const, error: { kind: "provider-unknown-error" as const, message: String(error) } }));
        if (stored.success) return p.update(id, { enabled: true });
        await p.remove(id);
        return stored;
      })),
    update: (id: string, patch: Parameters<Api["update"]>[1]) => {
      const changing = change((p) => p.update(id, patch));
      return patch.enabled ? thenTick(changing) : changing;
    },
    remove: (id: string, anyway = false) => change((p) => p.remove(id, anyway)),
    setKey: (id: string, key: string) => {
      const changing = change((p) => p.setKey(id, key));
      return key ? thenTick(changing) : changing;
    },
    addKey: (id: string, label: string, key: string) => change((p) => p.addKey(id, label, key)),
    removeKey: (id: string, slot: string) => change((p) => p.removeKey(id, slot)),
  };
}

export type Providers = ReturnType<typeof useProviders>;

/** The provider a model belongs to, kept current as providers change; null for the engine's own. */
export function useProviderOf(model: string): ProviderInstance | null {
  const [instances, setInstances] = useState<ProviderInstance[]>([]);
  const remote = providerOf(model);
  useEffect(() => {
    if (!remote) return;
    let live = true;
    const load = () => void api()?.list().then((list) => live && setInstances(list)).catch(swallowed("providers", "the main process already logged this call"));
    load();
    const stop = onProvidersChange(load);
    return () => {
      live = false;
      stop();
    };
  }, [remote]);
  return remote ? (instances.find((instance) => instance.id === remote) ?? null) : null;
}
