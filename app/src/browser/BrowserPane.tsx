import { useEffect, useRef, useState } from "react";
import BrowserBar from "../BrowserBar";
import { EMPTY_BROWSER_STATE, type BrowserState } from "./browserState";
import BrowserTabStrip from "./BrowserTabStrip";
import AgentControlBar from "./AgentControlBar";
import AgentFooter from "./AgentFooter";
import AgentSetupCard, { AgentBrowserUnavailableCard } from "./AgentSetupCard";
import { agentTabIsNative, useBrowserAgent } from "./browserAgent";
import { Icon } from "../ui/icons/Icon";
import { composing, onMac } from "../ui/shortcuts";
import { overlapsOverlay, subscribeOverlays } from "../ui/overlays";
import { logRendererEvent, swallowed } from "../logger";
import { providePageInPane } from "../reload/reload";
import { browserDriverSetup, browserSandboxBlocked, refreshBrowserDriver, useBrowserDriver } from "../app/browserDriver";
import type { BrowserAgentInput, BrowserAgentState, BrowserTabItem } from "../types";

/** Keys sent to the agent's page as presses rather than text while the user is in control.
 * Tab and Escape stay outside so keyboard users can always move focus back to Resume or Stop. */
const PRESSED_KEYS = new Set([
  "Enter", "Backspace", "Delete", "ArrowUp", "ArrowDown", "ArrowLeft", "ArrowRight",
  "Home", "End", "PageUp", "PageDown",
]);

/** The field that shows a word while an input method composes it, at the place the user clicked last. */
const WRITING_SIZE = { width: 192, height: 32 };

/** The Browser pane: the user's tabs and, while the agent browses, its own tab. On macOS and Linux an "Agent setup"
 * tab offers Chrome for Testing until it is installed. The user's page is a native view main lays over
 * the body; a native view draws above all HTML, so it steps aside for menus, dialogs and the setup card. */
export default function BrowserPane({ t }: { t: (key: string) => string }) {
  const bodyRef = useRef<HTMLDivElement>(null);
  const [page, setPage] = useState<BrowserState>(EMPTY_BROWSER_STATE);
  const [tabs, setTabs] = useState<BrowserTabItem[]>([]);
  const agent = useBrowserAgent();
  const driver = useBrowserDriver();
  const [paneView, setPaneView] = useState<"user" | "agent" | "setup">("user");
  const native = agentTabIsNative();
  const hasPage = page.loading || (Boolean(page.url) && page.url !== "about:blank");
  // A failed load has no page to show, so the native view steps aside for the error panel.
  const showPage = hasPage && !page.error;
  const showAgent = paneView === "agent" && agent.active;
  const setup = browserDriverSetup(driver.status);
  const installing = driver.installing || driver.status.state === "installing";
  const blocked = browserSandboxBlocked(driver.status);
  const showSetupTab = !agent.active && (setup !== null || blocked !== null);
  const showSetup = paneView === "setup" && showSetupTab;
  // On Windows the agent's tab is a native view too; elsewhere its picture is drawn here instead.
  const nativeShows = showSetup ? false : showAgent ? native : showPage;

  useEffect(() => {
    if (!native) void refreshBrowserDriver();
  }, [native]);

  // Once Chrome is installed the setup tab goes, and the user's tab comes back.
  if (paneView === "setup" && !showSetupTab && driver.status.state !== "loading") setPaneView("user");

  useEffect(() => {
    if (page.error) logRendererEvent("browser", "WARN", "page load failed", { error: page.error, offline: navigator.onLine === false });
  }, [page.error]);

  useEffect(() => {
    const api = window.draggy?.browserPane;
    if (!api) return;
    void api.tabs("list").then((reply) => setTabs(reply.tabs ?? []), swallowed("browser", "main already logged the tab list call"));
    return api.onTabs(setTabs);
  }, []);

  // The agent's tab comes forward as it starts and whenever it needs the user. On Windows the pane has one native
  // view, so every agent step brings the agent's tab back too.
  const [before, setBefore] = useState<BrowserAgentState>(agent);
  if (before !== agent) {
    setBefore(agent);
    const started = agent.active && !before.active;
    const asked = agent.mode === "needs_user" && before.mode !== "needs_user";
    const stepped = native && agent.active && agent.stepCount !== before.stepCount;
    if (started || asked || stepped) setPaneView("agent");
  }

  // Windows switches the native view between the user's front tab and the agent's.
  const shownAgent = useRef<boolean | null>(null);
  useEffect(() => {
    const api = window.draggy?.browserPane;
    if (!native || !api || shownAgent.current === showAgent) return;
    shownAgent.current = showAgent;
    const front = tabs.find((tab) => tab.active);
    if (showAgent) void api.tabs("select-agent");
    else if (front) void api.tabs("select", { index: front.index });
  }, [native, showAgent, tabs]);

  useEffect(() => {
    const api = window.draggy?.browserPane;
    const body = bodyRef.current;
    if (!api || !body) return;

    let shown: boolean | null = null;
    let last = "";
    let scaleQuery: MediaQueryList | undefined;

    const sync = () => {
      const rect = body.getBoundingClientRect();
      // Main places the page in screen pixels: page zoom and display scaling are both in devicePixelRatio.
      const scale = window.devicePixelRatio || 1;
      const key = `${rect.left},${rect.top},${rect.width},${rect.height},${scale}`;
      if (key !== last) {
        last = key;
        api.setBounds({ x: rect.left * scale, y: rect.top * scale, width: rect.width * scale, height: rect.height * scale });
      }
      const next = nativeShows && rect.width > 0 && rect.height > 0 && !overlapsOverlay(rect);
      if (next !== shown) {
        shown = next;
        api.setVisible(next);
      }
    };

    // A move to a screen with another scale changes the ratio without resizing anything.
    const onScale = () => {
      sync();
      watchScale();
    };
    // A narrow band around the ratio, since the ratio can carry float noise that an exact resolution never equals.
    const watchScale = () => {
      const ratio = window.devicePixelRatio || 1;
      scaleQuery = window.matchMedia?.(`(min-resolution: ${ratio - 0.01}dppx) and (max-resolution: ${ratio + 0.01}dppx)`);
      scaleQuery?.addEventListener("change", onScale, { once: true });
    };

    sync();
    watchScale();
    const observer = new ResizeObserver(sync);
    observer.observe(body);
    // A dock sliding in or the window resizing moves the body without resizing it.
    window.addEventListener("resize", sync);
    document.addEventListener("transitionend", sync, true);
    const unsubscribe = subscribeOverlays(sync);

    return () => {
      observer.disconnect();
      scaleQuery?.removeEventListener("change", onScale);
      window.removeEventListener("resize", sync);
      document.removeEventListener("transitionend", sync, true);
      unsubscribe();
      api.setVisible(false);
    };
  }, [nativeShows]);

  // The reload key does what the bar's button does, and nothing where that button is off.
  useEffect(() =>
    providePageInPane({
      holds: (element) => bodyRef.current?.parentElement?.contains(element) ?? false,
      nativeShown: () => nativeShows,
      reload: () => {
        if (showAgent && agent.mode === "takeover") void window.draggy?.browserAgent.sendInput({ kind: "history", action: "reload" });
        else if (!showAgent && !showSetup && hasPage) void window.draggy?.browserBar.action("reload");
      },
    }),
  );

  const pane = window.draggy?.browserPane;
  const selectUserTab = (index: number) => {
    setPaneView("user");
    void pane?.tabs("select", { index });
  };

  const offline = typeof navigator !== "undefined" && navigator.onLine === false;

  return (
    <div
      className="flex h-full flex-col bg-surface-canvas"
      onKeyDown={(event) => {
        // Esc stops the agent from its page; a page in the user's hands gets its own Esc.
        if (event.key !== "Escape" || !showAgent || agent.mode === "takeover") return;
        event.preventDefault();
        event.stopPropagation();
        void window.draggy?.browserAgent.stop();
      }}
    >
      <BrowserTabStrip
        t={t}
        tabs={tabs}
        agent={agent}
        viewingAgent={showAgent}
        onSelect={selectUserTab}
        onClose={(index) => {
          // Main always keeps one tab, so the last one makes way for an empty tab first.
          if (tabs.length > 1) void pane?.tabs("close", { index });
          else void pane?.tabs("new").then(() => pane?.tabs("close", { index }));
        }}
        onNew={() => {
          setPaneView("user");
          void pane?.tabs("new");
        }}
        onSelectAgent={() => setPaneView("agent")}
        showSetup={showSetupTab}
        viewingSetup={showSetup}
        installingSetup={installing}
        setupUnavailable={blocked !== null}
        onSelectSetup={() => setPaneView("setup")}
      />
      <BrowserBar t={t} embedded onState={setPage} agent={showAgent ? agent : undefined} setup={showSetup ? t(blocked ? "agentBrowserNoSandboxTitle" : "browserSetupAddress") : undefined} />
      {showAgent && <AgentControlBar t={t} agent={agent} />}
      {!showAgent && !showSetup && page.loading && (
        <div role="progressbar" aria-label={t("browserLoading")} className="h-0.5 w-full animate-pulse bg-accent-ink" />
      )}
      <div ref={bodyRef} className="relative min-h-0 flex-1" data-browser-body>
        {showAgent && !native && <AgentViewport t={t} agent={agent} />}
        {showSetup && blocked && (
          <div className="flex h-full items-center justify-center overflow-auto bg-surface-canvas p-5">
            <AgentBrowserUnavailableCard t={t} blocked={blocked} />
          </div>
        )}
        {showSetup && setup && (
          <div className="flex h-full items-center justify-center overflow-auto bg-surface-canvas p-5">
            <AgentSetupCard t={t} driver={driver} setup={setup} onNotNow={() => setPaneView("user")} />
          </div>
        )}
        {!showAgent && !showSetup && !hasPage && (
          <div className="flex h-full flex-col items-center justify-center gap-2 px-6 text-center">
            <Icon name="globe-simple" size={20} className="text-text-tertiary" />
            <p className="max-w-64 text-[0.8125rem] leading-5 text-text-secondary">{t("browserEmpty")}</p>
          </div>
        )}
        {!showAgent && !showSetup && hasPage && page.error && (
          <div role="alert" className="flex h-full flex-col items-center justify-center gap-3 px-6 text-center">
            <Icon name="warning" size={20} className="text-text-tertiary" />
            <p className="max-w-72 text-[0.8125rem] leading-5 text-text-secondary">
              {offline ? t("browserOffline") : t("browserLoadFailed")}
            </p>
            <button
              type="button"
              onClick={() => void window.draggy?.browserBar.action("navigate", page.url)}
              className="h-7 rounded-pill bg-surface-raised px-3 text-[0.75rem] font-medium text-text-primary shadow-[inset_0_0_0_1px_var(--rule-control)] hover:bg-surface-base focus-visible:ring-2 focus-visible:ring-focus"
            >
              {t("browserRetry")}
            </button>
          </div>
        )}
      </div>
      {showAgent && <AgentFooter t={t} agent={agent} />}
    </div>
  );
}

/** The agent's page on macOS and Linux, drawn from main's latest picture. Once the user takes over, their clicks,
 * keys and scrolling go to that page. */
function AgentViewport({ t, agent }: { t: (key: string) => string; agent: BrowserAgentState }) {
  const inControl = agent.mode === "takeover";
  const scrolling = useRef(false);
  const queue = useRef<Promise<unknown>>(Promise.resolve());
  const send = (input: BrowserAgentInput) => {
    const next = queue.current.then(() =>
      window.draggy?.browserAgent.sendInput(input).catch(swallowed("browser", "main already logged the input")),
    );
    queue.current = next;
    return next;
  };

  /** Takes the keys while the user is in control: an input method only writes into a real field. */
  const field = useRef<HTMLTextAreaElement>(null);
  const [writing, setWriting] = useState(false);
  const [place, setPlace] = useState({ left: 0, top: 0 });
  const sendWritten = () => {
    if (!field.current?.value) return;
    void send({ kind: "type", text: field.current.value });
    field.current.value = "";
  };

  return (
    <div
      role={inControl ? "application" : "img"}
      aria-label={t("browserAgentViewport")}
      tabIndex={-1}
      data-agent-viewport
      onFocus={(event) => {
        if (event.target === event.currentTarget) field.current?.focus({ preventScroll: true });
      }}
      onKeyDown={(event) => {
        if (!inControl || composing(event)) return;
        if (event.key === "Escape") {
          field.current?.blur();
          return;
        }
        // Option writes characters on a Mac, such as the @ of a German keyboard.
        const optionTypes = onMac() && event.altKey && !event.ctrlKey && !event.metaKey && event.key.length === 1;
        const chord = [event.ctrlKey && "Control", event.altKey && !optionTypes && "Alt", event.metaKey && "Meta"].filter(Boolean);
        if (event.key.length === 1 && chord.length === 0) void send({ kind: "type", text: event.key });
        else if (PRESSED_KEYS.has(event.key) || (event.key.length === 1 && chord.length > 0))
          void send({ kind: "key", key: [...chord, event.shiftKey && event.key.length > 1 && "Shift", event.key].filter(Boolean).join("+") });
        else return;
        event.preventDefault();
        event.stopPropagation();
      }}
      onWheel={(event) => {
        if (!inControl || scrolling.current) return;
        scrolling.current = true;
        void Promise.resolve(send({ kind: "scroll", dx: event.deltaX, dy: event.deltaY })).finally(() => {
          scrolling.current = false;
        });
      }}
      className={`absolute inset-0 overflow-auto bg-surface-base shadow-[inset_0_0_0_2px_var(--accent)] outline-none ${inControl ? "cursor-pointer" : ""}`}
    >
      {agent.previewDataUrl ? (
        <img
          src={agent.previewDataUrl}
          alt=""
          draggable={false}
          onClick={(event) => {
            if (!inControl) return;
            const box = event.currentTarget.getBoundingClientRect();
            if (box.width <= 0 || box.height <= 0) return;
            setPlace({
              left: Math.max(0, Math.min(event.clientX - box.left, box.width - WRITING_SIZE.width)),
              top: Math.max(0, Math.min(event.clientY - box.top, box.height - WRITING_SIZE.height)),
            });
            field.current?.focus({ preventScroll: true });
            void send({ kind: "click", x: (event.clientX - box.left) / box.width, y: (event.clientY - box.top) / box.height });
          }}
          className="block h-auto w-full select-none"
        />
      ) : (
        <div className="flex h-full flex-col items-center justify-center gap-2 px-6 text-center">
          <Icon name="globe-simple" size={20} className="text-text-tertiary" />
          <p className="text-[0.8125rem] text-text-secondary">{t("browserAgentWorking")}</p>
        </div>
      )}
      {inControl && (
        <textarea
          ref={field}
          aria-label={t("browserAgentViewport")}
          rows={1}
          autoComplete="off"
          spellCheck={false}
          onInput={(event) => {
            if (!writing && !(event.nativeEvent as InputEvent).isComposing) sendWritten();
          }}
          onCompositionStart={() => setWriting(true)}
          onCompositionEnd={() => {
            setWriting(false);
            sendWritten();
          }}
          style={{ ...place, ...WRITING_SIZE }}
          className={`pointer-events-none absolute resize-none overflow-hidden whitespace-nowrap rounded-sm bg-surface-raised px-2 text-[0.8125rem] leading-8 text-text-primary shadow-[0_0_0_1px_var(--rule-strong)] outline-none ${writing ? "" : "opacity-0"}`}
        />
      )}
    </div>
  );
}
