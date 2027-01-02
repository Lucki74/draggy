import { useEffect, useRef, useState } from "react";
import { IconButton } from "./ui/IconButton";
import { Icon } from "./ui/icons/Icon";
import { Menu, type MenuEntry } from "./ui/Menu";
import { EMPTY_BROWSER_STATE, type BrowserState } from "./browser/browserState";
import { splitAddress } from "./browser/browserAgent";
import { fillComposer } from "./chat/mentions";
import { isReloadKey } from "./reload/reload";
import type { BrowserAgentState } from "./types";

/** The chrome above an opened page. The page itself is a separate view in the web session, so the
 * bar keeps the app's policy and the page gets none of it. Everything below goes through IPC.
 *
 * Two homes: the header of the Browser pane (`embedded`), and the top of the separate browser
 * window, which still opens when the user pops a page out. */

type Action = "back" | "forward" | "reload" | "stop" | "navigate" | "external" | "popout";
type HistoryStep = "back" | "forward" | "reload";

interface BrowserBarProps {
  t: (key: string) => string;
  /** In the Browser pane rather than its own window. Adds "Pop out" and leaves menu room alone. */
  embedded?: boolean;
  onState?: (state: BrowserState) => void;
  /** The agent's page while the pane shows it: the address is read-only and history waits for Take over. */
  agent?: BrowserAgentState;
  /** The pane shows the agent browser's setup, so there is no page to steer: what to say in place of the address. */
  setup?: string;
}

export default function BrowserBar({ t, embedded = false, onState, agent, setup }: BrowserBarProps) {
  const [state, setState] = useState<BrowserState>(EMPTY_BROWSER_STATE);
  const [draft, setDraft] = useState("");
  const [focused, setFocused] = useState(false);
  const inputRef = useRef<HTMLInputElement>(null);

  /** Whether the address bar belongs to the user now. A ref, because the subscription is registered
   * once and would close over the first value. */
  const editingRef = useRef(false);
  const onStateRef = useRef(onState);
  useEffect(() => {
    onStateRef.current = onState;
  });

  useEffect(() => {
    const api = window.draggy?.browserBar;
    if (!api) return;

    return api.onState((next: BrowserState) => {
      setState(next);
      onStateRef.current?.(next);
      // A page finishing its load must not overwrite a half-typed address.
      if (!editingRef.current) setDraft(next.url);
    });
  }, []);

  const act = (name: Action, value?: string) => window.draggy?.browserBar.action(name, value);

  // In its own window the bar is a page too, and the key would load the bar again instead of the page under it.
  useEffect(() => {
    if (embedded) return;
    const onKeyDown = (event: KeyboardEvent) => {
      if (!isReloadKey(event)) return;
      event.preventDefault();
      if (!event.repeat) void window.draggy?.browserBar.action("reload");
    };
    window.addEventListener("keydown", onKeyDown, true);
    return () => window.removeEventListener("keydown", onKeyDown, true);
  }, [embedded]);

  const submit = (event: React.FormEvent) => {
    event.preventDefault();
    editingRef.current = false;
    inputRef.current?.blur();
    // The blur puts back the old page's address; the typed one stays until the new page reports.
    setDraft(draft);
    act("navigate", draft);
  };

  const hasPage = Boolean(state.url) && state.url !== "about:blank";
  const webPage = /^https?:\/\//i.test(state.url);
  const adblockItem: MenuEntry = {
    id: "adblock",
    label: t("adBlocker"),
    icon: <Icon name="shield" size={16} />,
    checked: state.adblock,
    toggle: true,
    onSelect: () => window.draggy?.browserBar.setAdblock(!state.adblock),
  };
  const menu = (items: MenuEntry[]) => (
    <Menu
      label={t("browserSettings")}
      align="end"
      items={items}
      // The separate window draws the menu inside the toolbar view, which has to grow to fit it.
      onOpenChange={embedded ? undefined : (open) => window.draggy?.browserBar.setMenuOpen(open)}
      trigger={(props) => <IconButton {...props} name="dots-three" size="dense" label={t("browserSettings")} />}
    />
  );

  if (setup) {
    return (
      <div className="flex h-10 w-full flex-shrink-0 items-center gap-0.5 border-b border-rule bg-surface-canvas px-1.5">
        <IconButton name="arrow-left" size="dense" mirrored label={t("browserBack")} disabled />
        <IconButton name="arrow-right" size="dense" mirrored label={t("browserForward")} disabled />
        <IconButton name="arrow-clockwise" size="dense" label={t("browserReload")} disabled />
        <div
          aria-label={t("browserAddress")}
          className="mx-1 flex h-7 min-w-0 flex-1 items-center rounded-pill bg-surface-base px-2.5 text-[0.8125rem] text-text-tertiary shadow-[inset_0_0_0_1px_var(--rule-control)]"
        >
          <span className="truncate">{setup}</span>
        </div>
        {menu([adblockItem])}
      </div>
    );
  }

  if (agent) {
    const inControl = agent.mode === "takeover";
    const step = (action: HistoryStep) => window.draggy?.browserAgent.sendInput({ kind: "history", action });
    const address = splitAddress(agent.url ?? "");
    return (
      <div className="flex h-10 w-full flex-shrink-0 items-center gap-0.5 border-b border-rule bg-surface-canvas px-1.5">
        <IconButton name="arrow-left" size="dense" mirrored label={t("browserBack")} disabled={!inControl} onClick={() => step("back")} />
        <IconButton name="arrow-right" size="dense" mirrored label={t("browserForward")} disabled={!inControl} onClick={() => step("forward")} />
        <IconButton name="arrow-clockwise" size="dense" label={t("browserReload")} disabled={!inControl} onClick={() => step("reload")} />
        <div
          aria-label={t("browserAddress")}
          className="mx-1 flex h-7 min-w-0 flex-1 items-center gap-1.5 rounded-pill bg-surface-base px-2.5 text-[0.8125rem] shadow-[inset_0_0_0_1px_var(--rule-control)]"
        >
          {address?.secure && <Icon name="lock-simple" size={12} className="flex-shrink-0 text-ok" />}
          <span className="min-w-0 flex-1 truncate">
            <span className="text-text-primary">{address?.host ?? agent.url}</span>
            <span className="text-text-tertiary">{address?.rest}</span>
          </span>
          {agent.isolated && (
            <span className="flex-shrink-0 rounded-pill px-1.5 font-mono text-[0.625rem] text-text-tertiary shadow-[inset_0_0_0_1px_var(--rule-control)]">
              {t("browserIsolated")}
            </span>
          )}
        </div>
        {menu([adblockItem])}
      </div>
    );
  }

  const address = splitAddress(state.url);
  const showAddress = !focused && hasPage && address !== null;

  const items: MenuEntry[] = [
    adblockItem,
    ...(embedded
      ? [
          { type: "separator" as const, id: "sep" },
          {
            id: "popout",
            label: t("browserPopOut"),
            icon: <Icon name="arrow-square-out" size={16} />,
            disabled: !hasPage,
            onSelect: () => act("popout"),
          },
        ]
      : [
          { type: "separator" as const, id: "sep" },
          {
            id: "external",
            label: t("browserOpenExternal"),
            icon: <Icon name="globe-simple" size={16} />,
            disabled: !webPage,
            onSelect: () => act("external"),
          },
        ]),
  ];

  return (
    <div className="flex h-10 w-full flex-shrink-0 items-center gap-0.5 border-b border-rule bg-surface-canvas px-1.5">
      <IconButton
        name="arrow-left"
        size="dense"
        mirrored
        label={t("browserBack")}
        disabled={!state.canGoBack}
        onClick={() => act("back")}
      />
      <IconButton
        name="arrow-right"
        size="dense"
        mirrored
        label={t("browserForward")}
        disabled={!state.canGoForward}
        onClick={() => act("forward")}
      />
      <IconButton
        name={state.loading ? "x" : "arrow-clockwise"}
        size="dense"
        label={state.loading ? t("browserStop") : t("browserReload")}
        disabled={!hasPage && !state.loading}
        onClick={() => act(state.loading ? "stop" : "reload")}
      />

      <form
        onSubmit={submit}
        className="mx-1 flex h-7 min-w-0 flex-1 items-center gap-1.5 rounded-pill bg-surface-base px-2.5 shadow-[inset_0_0_0_1px_var(--rule-control)] focus-within:shadow-[inset_0_0_0_1px_var(--focus)]"
      >
        {showAddress && address.secure && !state.error && <Icon name="lock-simple" size={12} className="flex-shrink-0 text-ok" />}
        <div className="relative min-w-0 flex-1">
          <input
            ref={inputRef}
            type="text"
            value={draft}
            spellCheck={false}
            onChange={(event) => setDraft(event.target.value)}
            onFocus={(event) => {
              editingRef.current = true;
              setFocused(true);
              event.target.select();
            }}
            onBlur={() => {
              editingRef.current = false;
              setFocused(false);
              setDraft(state.url);
            }}
            onKeyDown={(event) => {
              if (event.key === "Escape") {
                // Esc only leaves the address; it does not reach the dock's restore or the agent's stop.
                event.stopPropagation();
                setDraft(state.url);
                inputRef.current?.blur();
              }
            }}
            placeholder={t("browserAddress")}
            aria-label={t("browserAddress")}
            className={`h-7 w-full truncate bg-transparent text-[0.8125rem] outline-none placeholder:text-text-tertiary ${showAddress ? "text-transparent" : "text-text-primary"}`}
          />
          {showAddress && (
            <span aria-hidden className="pointer-events-none absolute inset-0 flex items-center truncate text-[0.8125rem]">
              <span className="truncate">
                <span className="text-text-primary">{address.host}</span>
                <span className="text-text-tertiary">{address.rest}</span>
              </span>
            </span>
          )}
        </div>
        <button
          type="button"
          aria-label={t("adBlocker")}
          aria-pressed={state.adblock}
          title={t("adBlocker")}
          onClick={() => window.draggy?.browserBar.setAdblock(!state.adblock)}
          className="grid size-6 flex-shrink-0 place-items-center rounded-pill text-text-tertiary hover:text-text-primary focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-focus"
        >
          <Icon name={state.adblock ? "shield-check" : "shield"} size={14} />
        </button>
      </form>

      {embedded && (
        <>
          <IconButton
            name="chat-circle"
            size="dense"
            label={t("browserSendToChat")}
            disabled={!webPage}
            onClick={() => fillComposer(state.url)}
            className="text-accent-ink"
          />
          <IconButton
            name="arrow-square-out"
            size="dense"
            label={t("browserOpenExternal")}
            disabled={!webPage}
            onClick={() => act("external")}
          />
        </>
      )}
      {menu(items)}
    </div>
  );
}
