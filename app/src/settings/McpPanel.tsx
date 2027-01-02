import { draggyUrl } from "../appUrl";
import { useCallback, useEffect, useRef, useState, type FocusEvent, type KeyboardEvent } from "react";
import { Icon } from "../ui/icons/Icon";
import { Button } from "../ui/Button";
import { Dialog } from "../ui/Dialog";
import type { MenuEntry } from "../ui/Menu";
import { SegmentedControl } from "../ui/SegmentedControl";
import type { StatusKind } from "../ui/StatusDot";
import { localDescription } from "../extensions/descriptions";
import { ExtensionList, ExtensionRow } from "../extensions/ExtensionRow";
import { counted, fill } from "../onboarding/text";
import { Toggle } from "./Controls";
import { ListUnread } from "./ListUnread";
import { addServer } from "./addServer";
import { removeAnyway } from "./removeAnyway";
import { useConfirm } from "./useConfirm";
import { hostnameOf, hueFor, siteLabel } from "./../utils";
import { iconMissing, markIconMissing } from "../favicon";
import { swallowed } from "../logger";
import { readLocalServer, type LocalServer } from "./localServer";
import type {
  RegistryEntry,
  McpCatalogueEntry,
  McpServerConfig,
  McpServerState,
} from "./../types";
import { backendError } from "../backendErrors";
import { useUnfinished } from "../reload/unfinished";

/** The extensions panel. Turning a server on runs someone else's program with the credentials typed
 * into it, so every entry names the package it fetches. */

type Shown = "all" | "on" | "off";

/** The service's own icon, fetched and cached by the main process and served over `draggy://`,
 * since the renderer may not load remote images. */
/** Services whose icon is a single dark mark: painted with the text colour so it shows on a dark theme too. */
const MONO_HOSTS = new Set(["github.com"]);

function ServerIcon({ entry }: { entry: McpCatalogueEntry }) {
  const hostname = entry.site ? hostnameOf(entry.site) : "";
  const [failed, setFailed] = useState(() => iconMissing(hostname));

  if (hostname && !failed) {
    const src = draggyUrl(`favicon/${encodeURIComponent(hostname)}`);
    if (MONO_HOSTS.has(hostname.replace(/^www\./, ""))) {
      return (
        <span
          aria-hidden="true"
          className="inline-block h-7 w-7 flex-shrink-0 select-none bg-text-primary"
          style={{
            maskImage: `url("${src}")`,
            maskSize: "contain",
            maskRepeat: "no-repeat",
            maskPosition: "center",
            WebkitMaskImage: `url("${src}")`,
            WebkitMaskSize: "contain",
            WebkitMaskRepeat: "no-repeat",
            WebkitMaskPosition: "center",
          }}
        />
      );
    }
    return (
      <img
        src={src}
        alt=""
        aria-hidden="true"
        loading="lazy"
        onError={() => {
          markIconMissing(hostname);
          setFailed(true);
        }}
        className="h-7 w-7 flex-shrink-0 select-none rounded-sm object-contain"
      />
    );
  }

  // A server with no service behind it, or one whose icon would not load,
  // keeps a stable letter rather than leaving a hole in the row.
  const label = hostname ? siteLabel(hostname) : entry.name;

  return (
    <span
      aria-hidden="true"
      className="flex h-7 w-7 flex-shrink-0 select-none items-center justify-center rounded-sm text-[0.6875rem] font-medium text-white"
      style={{ backgroundColor: `hsl(${hueFor(label)} 55% 45%)` }}
    >
      {label.slice(0, 1).toUpperCase()}
    </span>
  );
}

/** What a row says about a server, from what it is doing now down to whether it is switched on. */
function statusOf(
  on: boolean,
  live: McpServerState | null,
  busy: boolean,
  missing: string[],
  t: (key: string) => string,
): { kind: StatusKind; text: string } {
  if (busy) return { kind: "idle", text: t(on ? "serverStarting" : "serverStopping") };
  if (live?.status === "ready") {
    return { kind: "ok", text: `${t("serverRunning")} · ${counted(live.tools.length, t("mcpToolCount_one"), t("mcpToolCount_other"))}` };
  }
  if (live?.status === "error") return { kind: "danger", text: t("serverFailed") };
  if (on && missing.length > 0) return { kind: "warn", text: t("serverNeedsSetup") };
  if (on) return { kind: "idle", text: t("serverIdle") };
  return { kind: "idle", text: t("mcpDisabled") };
}

/** The lines typed in a field with several values, without the empty ones. */
const withoutEmptyLines = (config: McpServerConfig): McpServerConfig => ({
  ...config,
  arguments: Object.fromEntries(
    Object.entries(config.arguments).map(([key, value]) => [
      key,
      Array.isArray(value) ? value.map((line) => line.trim()).filter(Boolean) : value,
    ]),
  ),
});

const SERVER_FIELD =
  "mt-1 w-full rounded-sm bg-surface-base px-3 text-[0.8125rem] text-text-primary shadow-[inset_0_0_0_1px_var(--rule-control)] placeholder:text-text-tertiary outline-none focus-visible:ring-2 focus-visible:ring-focus";

export default function McpPanel({ t }: { t: (key: string) => string }) {
  const [catalogue, setCatalogue] = useState<McpCatalogueEntry[]>([]);
  const [config, setConfig] = useState<Record<string, McpServerConfig>>({});
  const [running, setRunning] = useState<McpServerState[]>([]);
  const [busy, setBusy] = useState<string | null>(null);
  const [expanded, setExpanded] = useState<string | null>(null);
  const [filter, setFilter] = useState("");
  const [shown, setShown] = useState<Shown>("all");
  /** The servers switched on, the same for Chat and every project. */
  const [enabled, setEnabled] = useState<string[]>([]);
  /** The registry dialog: whether it is open, what it searches for, and what it found. */
  const [registryOpen, setRegistryOpen] = useState(false);
  const [localOpen, setLocalOpen] = useState(false);
  const [localError, setLocalError] = useState<string | null>(null);
  /** Why the saved servers could not be read. Empty when they were. */
  const [unread, setUnread] = useState("");
  /** Why the last change to a server was not saved, by its id. Empty once one is. */
  const [notSaved, setNotSaved] = useState<Record<string, string>>({});
  /** The number of the last save of each server, as answers may come back out of order. */
  const saves = useRef<Record<string, number>>({});
  /** What was typed in the fields and is not saved yet, by server. */
  const typed = useRef<Record<string, McpServerConfig>>({});
  const lastSave = useRef<Promise<unknown>>(Promise.resolve());
  const [words, setWords] = useState("");
  const { ask, dialog } = useConfirm(t);
  const [found, setFound] = useState<RegistryEntry[] | null>(null);
  const [searching, setSearching] = useState(false);
  const [registryError, setRegistryError] = useState<string | null>(null);

  const api = window.draggy?.mcp;

  /** Lists what is saved. When some of it could not be read, that is said in place of the list. */
  const loadSaved = useCallback(async () => {
    const [saved, on] = await Promise.all([api?.config(), api?.enabled()]);
    const failed = [saved, on].find((answer) => answer?.success === false);
    setUnread(failed ? backendError(failed.error) : "");
    if (failed) return;
    setConfig(saved?.config ?? {});
    setEnabled(on?.ids ?? []);
  }, [api]);

  useEffect(() => {
    if (!api) return;

    api.catalogue().then((result) => setCatalogue(result.servers || [])).catch(swallowed("mcp", "the main process already logged this call"));
    // eslint-disable-next-line react-hooks/set-state-in-effect -- the saved servers are read when the page opens
    loadSaved().catch(swallowed("mcp", "the main process already logged this call"));
    api.running().then((result) => setRunning(result.servers || [])).catch(swallowed("mcp", "the main process already logged this call"));

    const stopWatching = api.onState?.((state) => {
      setRunning(state.servers || []);
    });

    return () => {
      stopWatching?.();
    };
  }, [api, loadSaved]);

  /** Saves one after the other, so that a field that is left by pressing the switch cannot undo the switch. */
  const send = useCallback(
    (id: string, next: McpServerConfig) => {
      delete typed.current[id];
      const answer = lastSave.current
        .then(() => api?.save(id, withoutEmptyLines(next)))
        .catch((error: unknown) => ({ success: false, error: String(error) }));
      lastSave.current = answer;
      return answer;
    },
    [api],
  );

  useEffect(() => {
    const sendTyped = async () => {
      for (const [id, next] of Object.entries(typed.current)) void send(id, next);
      await lastSave.current;
    };
    const stopQuit = window.draggy?.onBeforeQuit?.(sendTyped);
    return () => {
      stopQuit?.();
      void sendTyped();
    };
  }, [send]);

  const stateOf = (id: string) => running.find((server) => server.id === id) || null;

  const entryConfig = (id: string): McpServerConfig =>
    config[id] || { enabled: false, env: {}, arguments: {} };

  /** Notes how a change went, and says whether it was saved. */
  const settled = (id: string, answer: { success: boolean; error?: string } | undefined) => {
    const failed = answer !== undefined && !answer.success;
    setNotSaved((previous) => ({ ...previous, [id]: failed ? backendError(answer.error) || t("backendMcpNotSaved") : "" }));
    return !failed;
  };

  const persist = async (id: string, next: McpServerConfig) => {
    const turn = (saves.current[id] ?? 0) + 1;
    saves.current[id] = turn;
    const isLast = () => saves.current[id] === turn;
    setConfig((previous) => ({ ...previous, [id]: next }));
    const answer = await send(id, next);
    if (!isLast()) return answer?.success !== false;
    if (!settled(id, answer)) return false;
    if (next.keysUnread) {
      // The saved keys can be read again, so the form shows them now.
      const fresh = await api?.config();
      if (fresh?.success && isLast()) setConfig({ ...fresh.config, ...typed.current });
    }
    return true;
  };

  /** Shows what is typed. It is saved when the field is left, so that half a key never reaches the keystore. */
  const edit = (id: string, next: McpServerConfig) => {
    typed.current[id] = next;
    setConfig((previous) => ({ ...previous, [id]: next }));
  };

  const saveTyped = (id: string) => {
    const next = typed.current[id];
    if (next) void persist(id, next);
  };

  const reload = async () => {
    const [, listed] = await Promise.all([loadSaved(), api?.catalogue()]);
    setCatalogue(listed?.servers ?? []);
  };

  const missingFor = (entry: McpCatalogueEntry) => {
    const current = entryConfig(entry.id);
    const missing: string[] = [];

    for (const variable of entry.env || []) {
      if (variable.required && !current.keysUnread && !String(current.env[variable.key] || "").trim()) {
        missing.push(variable.label);
      }
    }
    for (const argument of entry.arguments || []) {
      const value = current.arguments[argument.key];
      const empty = argument.multiple
        ? !Array.isArray(value) || value.filter(Boolean).length === 0
        : !String(value || "").trim();
      if (argument.required && empty) missing.push(argument.label);
    }

    return missing;
  };

  const toggle = async (entry: McpCatalogueEntry, on: boolean) => {
    const before = entryConfig(entry.id);
    if (!(await persist(entry.id, { ...before, enabled: on }))) {
      setConfig((previous) => ({ ...previous, [entry.id]: before }));
      return;
    }
    const switched = await api?.setEnabled(entry.id, on);
    if (switched && !switched.success) {
      await persist(entry.id, before);
      settled(entry.id, switched);
      return;
    }

    setEnabled((previous) =>
      on
        ? [...new Set([...previous, entry.id])]
        : previous.filter((id) => id !== entry.id),
    );

    setBusy(entry.id);
    try {
      // `running()` only lists live servers, so a failed start would lose its reason; the reply
      // from `start` carries it, so keep that one.
      let failed: McpServerState | null = null;

      if (on) {
        const started = await api?.start(entry.id);
        if (started?.state && started.state.status !== "ready") failed = started.state;
      } else {
        await api?.stop(entry.id);
      }

      const fresh = await api?.running();
      const servers = fresh?.servers ?? [];

      setRunning(
        failed
          ? [...servers.filter((server) => server.id !== entry.id), failed]
          : servers,
      );
    } finally {
      setBusy(null);
    }
  };

  const forget = async (entry: McpCatalogueEntry, anyway = false) => {
    const answer = await api?.forget(entry.id, anyway);
    if (!settled(entry.id, answer)) {
      if (answer?.keyStays) ask(removeAnyway(t, entry.name, answer.error, () => void forget(entry, true)));
      return;
    }
    await reload();
    setEnabled((previous) => previous.filter((id) => id !== entry.id));
  };

  const confirmDelete = (entry: McpCatalogueEntry) =>
    ask({
      title: fill(t("deleteServerTitle"), { name: entry.name }),
      body: t("deleteServerBody"),
      confirmLabel: t("delete"),
      onConfirm: () => void forget(entry),
    });

  const searchRegistry = async (text: string) => {
    if (!text.trim()) return;
    setSearching(true);
    setRegistryError(null);
    try {
      const result = await api?.search(text.trim());
      setFound(result?.entries ?? []);
    } finally {
      setSearching(false);
    }
  };

  /** Opened with words already typed in the list's search, it searches for them straight away. */
  const openRegistry = (text: string) => {
    setRegistryOpen(true);
    setWords(text);
    setFound(null);
    setRegistryError(null);
    void searchRegistry(text);
  };

  /** Adds a server from the registry. One that is there already, under whatever id, keeps its id, settings and keys, and
   * only learns which fields it has. */
  const addFromRegistry = async (entry: RegistryEntry) => {
    if (!api) return;
    const isSame = (one: McpServerConfig) =>
      entry.package ? one.package === entry.package : Boolean(entry.url) && one.url === entry.url;
    const [id, stored] = Object.entries(config).find(([, one]) => isSame(one)) ?? [entry.id, undefined];
    const fields = entry.env ?? [];
    const ownFields = (stored?.envDeclarations ?? []).filter((one) => !fields.some((field) => field.key === one.key));
    const name = stored?.name ?? entry.name;
    const server = {
      enabled: false,
      env: {},
      arguments: {},
      ...stored,
      ...(entry.package
        ? {
            package: entry.package,
            name,
            description: entry.description,
            docs: entry.docs,
            // Left out for a stored server that lost them, as an import can still put them back.
            args: stored ? stored.args : entry.args ?? [],
            envDeclarations: [...fields, ...ownFields],
          }
        : {}),
      ...(entry.url ? { url: entry.url, name } : {}),
    };
    const saved = await (stored ? api.save(id, server) : addServer(api, id, server));
    if (!saved.success) {
      setRegistryError(backendError(saved.error) || t("couldNotAddServer"));
      return;
    }
    await reload();
    setRegistryOpen(false);
  };

  const addLocal = async (server: LocalServer) => {
    const slug = server.name.toLowerCase().replace(/[^a-z0-9]+/g, "-").replace(/^-|-$/g, "") || "server";
    if (!api) return;
    const saved = await addServer(api, `local-${slug}`, {
      enabled: false,
      env: server.env,
      arguments: {},
      name: server.name,
      command: server.command,
      args: server.args,
      cwd: server.cwd,
    });
    if (!saved.success) {
      setLocalError(backendError(saved.error) || t("couldNotAddServer"));
      return;
    }
    await reload();
    setLocalOpen(false);
  };

  const wanted = filter.trim().toLowerCase();

  const visible = catalogue.filter((entry) => {
    if (shown !== "all" && enabled.includes(entry.id) !== (shown === "on")) {
      return false;
    }
    if (!wanted) return true;
    return [entry.name, entry.description].some((field) =>
      field.toLowerCase().includes(wanted),
    );
  });

  if (!api) {
    return <p className="text-[0.8125rem] text-text-secondary">{t("mcpUnavailable")}</p>;
  }

  if (unread) return <ListUnread problem={unread} onRetry={() => void reload()} t={t} />;

  return (
    <div className="space-y-3">
      <div className="flex flex-wrap items-center gap-2">
        <label className="flex h-8 min-w-[180px] flex-1 items-center gap-2 rounded-sm bg-surface-base px-3 text-[0.8125rem] text-text-primary shadow-[inset_0_0_0_1px_var(--rule-control)] outline-none focus-within:ring-2 focus-within:ring-focus">
          <Icon name="magnifying-glass" size={14} className="flex-shrink-0 text-text-tertiary" />
          <input
            value={filter}
            onChange={(event) => setFilter(event.target.value)}
            placeholder={t("mcpSearch")}
            aria-label={t("mcpSearch")}
            className="min-w-0 flex-1 bg-transparent outline-none placeholder:text-text-tertiary"
          />
        </label>
        <SegmentedControl
          size="dense"
          ariaLabel={t("extensionFilter")}
          value={shown}
          onChange={setShown}
          options={[
            { value: "all", label: t("mcpAll") },
            { value: "on", label: t("mcpEnabled") },
            { value: "off", label: t("mcpDisabled") },
          ]}
        />
        <Button variant="secondary" size="dense" icon={<Icon name="plus" size={14} />} onClick={() => openRegistry(wanted)}>
          {t("addFromRegistry")}
        </Button>
        <Button variant="ghost" size="dense" icon={<Icon name="plus" size={14} />} onClick={() => { setLocalError(null); setLocalOpen(true); }}>
          {t("addLocalServer")}
        </Button>
      </div>

      {visible.length === 0 ? (
        <p className="px-1 text-[0.8125rem] text-text-secondary">{t("mcpNoMatches")}</p>
      ) : (
        <ExtensionList>
          {visible.map((entry) => {
            const current = entryConfig(entry.id);
            const live = stateOf(entry.id);
            const missing = missingFor(entry);
            const open = expanded === entry.id;
            const hasConfig = Boolean(entry.arguments?.length || entry.env?.length);
            const problem =
              notSaved[entry.id]
                ? notSaved[entry.id]
                : live?.status === "error" && live.error
                ? backendError(live.error)
                : current.keysUnread
                ? t("backendKeysUnread")
                : current.enabled && missing.length > 0
                  ? t("backendMcpNotConfigured").replace("{1}", missing.join(", "))
                  : null;

            // Typing a missing value clears the "not configured" failure it caused.
            const clearStale = () => {
              if (live?.status === "error" && live.error?.startsWith("Not configured yet")) {
                setRunning((previous) => previous.filter((server) => server.id !== entry.id));
              }
            };

            const setArgument = (key: string, value: string | string[]) => {
              edit(entry.id, { ...current, arguments: { ...current.arguments, [key]: value } });
              clearStale();
            };

            const leaving = {
              // A field keeps the focus when only the window loses it, and it is not finished then.
              onBlur: (event: FocusEvent<HTMLElement>) => {
                if (document.activeElement !== event.target) saveTyped(entry.id);
              },
            };
            const leavingLine = {
              ...leaving,
              onKeyDown: (event: KeyboardEvent<HTMLElement>) => {
                if (event.key === "Enter") saveTyped(entry.id);
              },
            };

            const menu: MenuEntry[] = [
              ...(hasConfig
                ? [{ id: "configure", label: t("mcpConfigure"), icon: <Icon name="sliders-horizontal" size={16} />, onSelect: () => setExpanded(open ? null : entry.id) }]
                : []),
              ...(entry.docs
                ? [{ id: "docs", label: t("mcpPackageDocs"), icon: <Icon name="arrow-square-out" size={16} />, onSelect: () => window.open(entry.docs, "_blank", "noreferrer") }]
                : []),
              ...(entry.site
                ? [{ id: "site", label: t("mcpWebsite"), icon: <Icon name="arrow-square-out" size={16} />, onSelect: () => window.open(entry.site, "_blank", "noreferrer") }]
                : []),
              ...(entry.source === "registry" || entry.source === "local" || entry.retired
                ? [
                    { type: "separator" as const, id: "sep" },
                    { id: "delete", label: t("delete"), icon: <Icon name="trash" size={16} />, danger: true, onSelect: () => confirmDelete(entry) },
                  ]
                : []),
            ];

            return (
              <ExtensionRow
                key={entry.id}
                leading={<ServerIcon entry={entry} />}
                name={entry.name}
                status={statusOf(current.enabled, live, busy === entry.id, missing, t)}
                meta={entry.package}
                description={entry.source ? entry.description : localDescription(t, "mcp", entry.id, entry.description)}
                note={
                  <>
                    {entry.retired && <p className="mt-1.5 text-[0.75rem] leading-4 text-text-secondary">{t("mcpRetired")}</p>}
                    {entry.caution && <p className="mt-1.5 text-[0.75rem] leading-4 text-warn">{entry.caution}</p>}
                    {problem && (
                      <p role="alert" className="mt-1.5 break-words text-[0.75rem] leading-4 text-danger">
                        {problem}
                      </p>
                    )}
                  </>
                }
                control={
                  <Toggle
                    checked={current.enabled}
                    label={entry.name}
                    onChange={(value) => {
                      // Starting a server that cannot run wastes ten seconds to report what we
                      // already knew.
                      if (value && missing.length > 0) {
                        setExpanded(entry.id);
                        return;
                      }
                      void toggle(entry, value);
                    }}
                  />
                }
                menu={menu}
                menuLabel={fill(t("extensionActions"), { name: entry.name })}
              >
                {open && hasConfig && (
                  <div className="space-y-3 rounded-md bg-surface-raised/60 p-3">
                    {(entry.arguments || []).map((argument) => (
                      <label key={argument.key} className="block">
                        <span className="text-[0.75rem] font-medium text-text-secondary">{argument.label}</span>
                        {argument.multiple ? (
                          <textarea
                            rows={3}
                            value={((current.arguments[argument.key] as string[]) || []).join("\n")}
                            placeholder={argument.placeholder}
                            onChange={(event) => setArgument(argument.key, event.target.value.split("\n"))}
                            {...leaving}
                            className={`py-1.5 ${SERVER_FIELD}`}
                          />
                        ) : (
                          <input
                            value={String(current.arguments[argument.key] || "")}
                            placeholder={argument.placeholder}
                            onChange={(event) => setArgument(argument.key, event.target.value)}
                            {...leavingLine}
                            className={`h-8 ${SERVER_FIELD}`}
                          />
                        )}
                      </label>
                    ))}

                    {(entry.env || []).map((variable) => (
                      <div key={variable.key}>
                        <label className="block">
                          <span className="text-[0.75rem] font-medium text-text-secondary">
                            {variable.label}
                            {!variable.required && ` (${t("optional")})`}
                          </span>
                          <input
                            aria-describedby={variable.hint && `${entry.id}-${variable.key}-hint`}
                            type={variable.secret ? "password" : "text"}
                            value={String(current.env[variable.key] || "")}
                            onChange={(event) => {
                              edit(entry.id, {
                                ...current,
                                env: { ...current.env, [variable.key]: event.target.value },
                              });
                              clearStale();
                            }}
                            {...leavingLine}
                            className={`h-8 ${SERVER_FIELD}`}
                          />
                        </label>
                        {variable.hint && (
                          <p id={`${entry.id}-${variable.key}-hint`} className="mt-1 text-[0.75rem] leading-4 text-text-secondary">
                            {localDescription(t, "mcp", `${entry.id}.${variable.key}`, variable.hint)}
                          </p>
                        )}
                      </div>
                    ))}
                  </div>
                )}
              </ExtensionRow>
            );
          })}
        </ExtensionList>
      )}

      {/* The registry, asked only when the user asks: everything above works with no network,
          which is the default Draggy keeps. */}
      {wanted.length > 1 && !registryOpen && (
        <Button variant="ghost" size="dense" icon={<Icon name="magnifying-glass" size={14} />} onClick={() => openRegistry(wanted)}>
          {t("searchRegistry")}
        </Button>
      )}

      {dialog}

      <RegistryDialog
        open={registryOpen}
        onClose={() => setRegistryOpen(false)}
        words={words}
        onWords={setWords}
        onSearch={() => void searchRegistry(words)}
        found={found}
        searching={searching}
        problem={registryError}
        onAdd={(entry) => void addFromRegistry(entry)}
        t={t}
      />

      <LocalServerDialog open={localOpen} onClose={() => setLocalOpen(false)} problem={localError} onAdd={(server) => void addLocal(server)} t={t} />
    </div>
  );
}

/** Finds a server in the public registry and saves it switched off, so it shows in the list above
 * and waits for its settings and its switch. */
function RegistryDialog({
  open,
  onClose,
  words,
  onWords,
  onSearch,
  found,
  searching,
  problem,
  onAdd,
  t,
}: {
  open: boolean;
  onClose: () => void;
  words: string;
  onWords: (words: string) => void;
  onSearch: () => void;
  found: RegistryEntry[] | null;
  searching: boolean;
  problem: string | null;
  onAdd: (entry: RegistryEntry) => void;
  t: (key: string) => string;
}) {
  return (
    <Dialog
      open={open}
      onClose={onClose}
      title={t("addFromRegistry")}
      description={t("registryHint")}
      closeLabel={t("closeDialog")}
      width={520}
    >
      <form
        className="flex gap-2"
        onSubmit={(event) => {
          event.preventDefault();
          onSearch();
        }}
      >
        <input
          data-autofocus
          value={words}
          onChange={(event) => onWords(event.target.value)}
          placeholder={t("mcpSearch")}
          aria-label={t("mcpSearch")}
          className="h-8 min-w-0 flex-1 rounded-sm bg-surface-base px-3 text-[0.8125rem] text-text-primary shadow-[inset_0_0_0_1px_var(--rule-control)] placeholder:text-text-tertiary outline-none focus-visible:ring-2 focus-visible:ring-focus"
        />
        <Button type="submit" variant="secondary" size="dense" disabled={searching || !words.trim()}>
          {searching ? t("loading") : t("searchRegistry")}
        </Button>
      </form>

      {problem && (
        <p role="alert" className="mt-3 text-[0.75rem] text-danger">
          {problem}
        </p>
      )}

      {found && found.length === 0 && <p className="mt-3 text-[0.8125rem] text-text-secondary">{t("mcpNoMatches")}</p>}

      {found && found.length > 0 && (
        <div className="mt-3 max-h-[320px] divide-y divide-rule overflow-y-auto rounded-md shadow-[0_0_0_1px_var(--rule-strong)]">
          {found.map((entry) => (
            <div key={entry.id} className="flex items-center gap-3 px-3 py-2.5">
              <div className="min-w-0 flex-1">
                <p className="flex items-center gap-2">
                  <span className="truncate text-[0.8125rem] font-medium leading-5 text-text-primary">{entry.name}</span>
                  {entry.remote && <span className="flex-shrink-0 text-[0.6875rem] text-text-tertiary">{t("remote")}</span>}
                </p>
                <p className="truncate text-[0.75rem] leading-4 text-text-secondary">{entry.description}</p>
              </div>
              <Button variant="secondary" size="dense" onClick={() => onAdd(entry)}>
                {t("addServer")}
              </Button>
            </div>
          ))}
        </div>
      )}
    </Dialog>
  );
}

const FIELD =
  "mt-1 w-full rounded-sm bg-surface-base px-3 text-[0.8125rem] text-text-primary shadow-[inset_0_0_0_1px_var(--rule-control)] placeholder:text-text-tertiary outline-none focus-visible:ring-2 focus-visible:ring-focus";

/** Adds a program on this machine as a server, saved switched off like a registry one. */
function LocalServerDialog({
  open,
  onClose,
  problem,
  onAdd,
  t,
}: {
  open: boolean;
  onClose: () => void;
  problem: string | null;
  onAdd: (server: LocalServer) => void;
  t: (key: string) => string;
}) {
  const [name, setName] = useState("");
  const [command, setCommand] = useState("");
  const [args, setArgs] = useState("");
  const [env, setEnv] = useState("");
  const [cwd, setCwd] = useState("");
  const ready = name.trim() !== "" && command.trim() !== "";
  useUnfinished("text", open && [name, command, args, env, cwd].some((text) => text.trim() !== ""));

  return (
    <Dialog open={open} onClose={onClose} title={t("addLocalServer")} description={t("localServerHint")} closeLabel={t("closeDialog")} width={520}>
      <form
        className="space-y-3"
        onSubmit={(event) => {
          event.preventDefault();
          if (ready) onAdd(readLocalServer(name, command, args, env, cwd));
        }}
      >
        <label className="block text-[0.75rem] text-text-secondary">
          {t("localServerName")}
          <input data-autofocus value={name} onChange={(event) => setName(event.target.value)} className={`h-8 ${FIELD}`} />
        </label>
        <label className="block text-[0.75rem] text-text-secondary">
          {t("localServerCommand")}
          <input value={command} onChange={(event) => setCommand(event.target.value)} className={`h-8 ${FIELD}`} />
        </label>
        <label className="block text-[0.75rem] text-text-secondary">
          {t("localServerArgs")}
          <textarea rows={3} value={args} onChange={(event) => setArgs(event.target.value)} className={`py-1.5 ${FIELD}`} />
        </label>
        <label className="block text-[0.75rem] text-text-secondary">
          {t("localServerEnv")}
          <textarea rows={3} value={env} onChange={(event) => setEnv(event.target.value)} placeholder="API_KEY=..." className={`py-1.5 ${FIELD}`} />
        </label>
        <label className="block text-[0.75rem] text-text-secondary">
          {t("localServerFolder")}
          <input value={cwd} onChange={(event) => setCwd(event.target.value)} className={`h-8 ${FIELD}`} />
        </label>
        {problem && (
          <p role="alert" className="text-[0.75rem] text-danger">
            {problem}
          </p>
        )}
        <div className="flex justify-end">
          <Button type="submit" variant="secondary" size="dense" disabled={!ready}>
            {t("addServer")}
          </Button>
        </div>
      </form>
    </Dialog>
  );
}
