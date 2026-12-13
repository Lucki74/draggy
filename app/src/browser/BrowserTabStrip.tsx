import { Icon } from "../ui/icons/Icon";
import { IconButton } from "../ui/IconButton";
import type { BrowserAgentState, BrowserTabItem } from "../types";
import { MAX_BROWSER_TABS, hostOf } from "./browserAgent";

interface BrowserTabStripProps {
  t: (key: string) => string;
  tabs: BrowserTabItem[];
  agent: BrowserAgentState;
  viewingAgent: boolean;
  onSelect: (index: number) => void;
  onClose: (index: number) => void;
  onNew: () => void;
  onSelectAgent: () => void;
  /** Offer the Chrome for Testing setup as a tab of its own, on macOS and Linux before the agent can browse. */
  showSetup?: boolean;
  viewingSetup?: boolean;
  installingSetup?: boolean;
  /** Chrome's sandbox cannot start here, so the tab leads to why rather than to a download. */
  setupUnavailable?: boolean;
  onSelectSetup?: () => void;
}

const TAB = "group flex h-6 min-w-0 flex-shrink-0 cursor-pointer select-none items-center gap-1.5 rounded-pill px-2 text-[0.75rem] font-medium outline-none transition-colors focus-visible:ring-2 focus-visible:ring-focus";
/** Page titles can be any length, so their tabs are capped; the setup tab's label is short fixed text. */
const TITLED_TAB = `${TAB} max-w-44`;

/** The user's own tabs, then the agent's while it browses. The agent's pages never mix into the user's. */
export default function BrowserTabStrip({
  t,
  tabs,
  agent,
  viewingAgent,
  onSelect,
  onClose,
  onNew,
  onSelectAgent,
  showSetup = false,
  viewingSetup = false,
  installingSetup = false,
  setupUnavailable = false,
  onSelectSetup = () => {},
}: BrowserTabStripProps) {
  const needsYou = agent.mode === "needs_user";
  const agentName = t("browserAgentTab").replace("{title}", agent.title || hostOf(agent.url) || t("browserAgentWorking"));
  const choose = (event: React.KeyboardEvent, run: () => void) => {
    if (event.key === "Enter" || event.key === " ") {
      event.preventDefault();
      run();
    }
  };

  return (
    <div className="flex h-8 w-full flex-shrink-0 items-center gap-1 border-b border-rule bg-surface-base px-1.5">
      <div role="tablist" aria-label={t("browserTabs")} className="no-scrollbar flex min-w-0 flex-1 items-center gap-1 overflow-x-auto">
        {tabs.map((tab) => {
          const selected = !viewingAgent && !viewingSetup && tab.active;
          const name = tab.title || hostOf(tab.url) || t("browserNewTab");
          return (
            <div
              key={tab.index}
              role="tab"
              aria-selected={selected}
              tabIndex={selected ? 0 : -1}
              title={tab.url || name}
              onClick={() => onSelect(tab.index)}
              onKeyDown={(event) => choose(event, () => onSelect(tab.index))}
              className={`${TITLED_TAB} ${
                selected
                  ? "bg-surface-canvas text-text-primary shadow-[inset_0_0_0_1px_var(--rule-control)]"
                  : "text-text-secondary hover:bg-surface-raised hover:text-text-primary"
              }`}
            >
              <Icon name="globe-simple" size={12} className="flex-shrink-0 text-text-tertiary" />
              <span className="truncate">{name}</span>
              {tabs.length > 1 && (
                <button
                  type="button"
                  tabIndex={selected ? 0 : -1}
                  aria-label={`${t("browserCloseTab")} ${name}`}
                  onClick={(event) => {
                    event.stopPropagation();
                    onClose(tab.index);
                  }}
                  className={`flex-shrink-0 rounded-pill p-0.5 text-text-tertiary hover:bg-surface-raised hover:text-text-primary focus:opacity-100 group-hover:opacity-100 ${selected ? "opacity-100" : "opacity-0"}`}
                >
                  <Icon name="x" size={10} />
                </button>
              )}
            </div>
          );
        })}
        {showSetup && !agent.active && (
          <div
            role="tab"
            aria-selected={viewingSetup}
            tabIndex={viewingSetup ? 0 : -1}
            onClick={onSelectSetup}
            onKeyDown={(event) => choose(event, onSelectSetup)}
            data-agent-setup-tab
            className={`${TAB} border border-dashed border-accent/55 text-accent-ink ${
              viewingSetup ? "bg-surface-canvas" : "hover:bg-surface-raised"
            }`}
          >
            <Icon
              name={installingSetup ? "circle-notch" : setupUnavailable ? "warning" : "download-simple"}
              size={11}
              className={`flex-shrink-0 ${installingSetup ? "animate-spin" : ""}`}
            />
            <span className="truncate">{t("browserSetupTab")}</span>
          </div>
        )}
        {agent.active && (
          <div
            role="tab"
            aria-selected={viewingAgent}
            tabIndex={viewingAgent ? 0 : -1}
            onClick={onSelectAgent}
            onKeyDown={(event) => choose(event, onSelectAgent)}
            data-agent-tab
            className={`${TITLED_TAB} ${
              viewingAgent
                ? "bg-accent-soft text-accent-ink shadow-[inset_0_0_0_1px_var(--accent)]"
                : "bg-accent-soft/50 text-text-secondary hover:text-text-primary"
            }`}
          >
            <span aria-hidden className={`h-1.5 w-1.5 flex-shrink-0 rounded-full ${needsYou ? "bg-warn" : "bg-accent motion-safe:animate-pulse"}`} />
            <span className="truncate">{agentName}</span>
          </div>
        )}
      </div>
      <IconButton name="plus" size="sm" label={t("browserNewTab")} disabled={tabs.length >= MAX_BROWSER_TABS} onClick={onNew} />
    </div>
  );
}
