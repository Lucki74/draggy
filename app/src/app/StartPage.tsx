import type { KeyboardEvent } from "react";
import { Icon, type IconName } from "../ui/icons/Icon";
import { Kbd } from "../ui/Kbd";
import { keyLabel } from "../ui/shortcuts";

export interface StartPageProps {
  t: (key: string) => string;
  onOpenFiles: () => void;
  /** Missing on a paired device. */
  onOpenBrowser?: () => void;
  /** Missing without a project folder, where a shell starts. */
  onOpenTerminal?: () => void;
  /** Diff and plan belong to Code, so Chat leaves them out. */
  onOpenDiff?: () => void;
  onOpenPlan?: () => void;
  hasPlan: boolean;
  /** Off in a browser, which keeps some of these keys for itself. */
  showKeys?: boolean;
}

interface StartEntry {
  id: string;
  icon: IconName;
  label: string;
  shortcut: string;
  onOpen?: () => void;
  /** Why the entry cannot be opened now. */
  problem?: string;
}

function moveFocus(event: KeyboardEvent<HTMLElement>) {
  const entries = [...event.currentTarget.querySelectorAll<HTMLElement>("button:enabled")];
  const index = entries.indexOf(document.activeElement as HTMLElement);
  const next = { ArrowDown: index + 1, ArrowUp: index - 1, Home: 0, End: -1 }[event.key];
  if (next === undefined) return;
  event.preventDefault();
  entries.at(next % entries.length)?.focus();
}

/** What the right sidebar shows with no pane chosen: everything it can open. */
export function StartPage({
  t,
  onOpenFiles,
  onOpenBrowser,
  onOpenTerminal,
  onOpenDiff,
  onOpenPlan,
  hasPlan,
  showKeys = true,
}: StartPageProps) {
  const entries: StartEntry[] = [
    { id: "files", icon: "folder-simple", label: t("projectFiles"), shortcut: "Mod+Shift+F", onOpen: onOpenFiles },
  ];
  if (onOpenDiff) entries.push({ id: "diff", icon: "git-diff", label: t("diffPane"), shortcut: "Mod+Shift+D", onOpen: onOpenDiff });
  if (onOpenBrowser) entries.push({ id: "browser", icon: "globe-simple", label: t("browser"), shortcut: "Mod+Shift+B", onOpen: onOpenBrowser });
  entries.push({
    id: "terminal",
    icon: "terminal-window",
    label: t("terminal"),
    shortcut: "Mod+Shift+T",
    onOpen: onOpenTerminal,
    problem: onOpenTerminal ? undefined : t("startNeedsProject"),
  });
  if (onOpenPlan) {
    entries.push({
      id: "plan",
      icon: "check",
      label: t("plan"),
      shortcut: "Mod+Shift+L",
      onOpen: onOpenPlan,
      problem: hasPlan ? undefined : t("startNoPlan"),
    });
  }

  return (
    <div data-start-page className="flex min-h-full flex-col items-center justify-center p-4">
      <div className="w-full max-w-80">
        <h2 id="start-page-title" className="px-2 pb-2 text-[0.75rem] font-medium text-text-secondary">
          {t("startPageTitle")}
        </h2>
        <div role="group" aria-labelledby="start-page-title" onKeyDown={moveFocus}>
          {entries.map((entry) => (
            <button
              key={entry.id}
              type="button"
              disabled={Boolean(entry.problem)}
              onClick={entry.onOpen}
              className="flex w-full items-center gap-3 rounded-md px-2 py-1.5 text-start text-text-primary transition-colors enabled:cursor-pointer enabled:hover:bg-surface-raised disabled:cursor-not-allowed outline-none focus-visible:ring-2 focus-visible:ring-focus"
            >
              <span className={`flex h-8 w-8 shrink-0 items-center justify-center rounded-sm border border-rule bg-surface-tint text-text-secondary ${entry.problem ? "opacity-40" : ""}`}>
                <Icon name={entry.icon} size={16} />
              </span>
              <span className="min-w-0 flex-1">
                <span className={`block text-[0.8125rem] font-medium ${entry.problem ? "text-text-tertiary" : ""}`}>{entry.label}</span>
                {entry.problem && <span className="block text-[0.75rem] text-text-secondary">{entry.problem}</span>}
              </span>
              {showKeys && <Kbd className={`shrink-0 ${entry.problem ? "opacity-40" : ""}`}>{keyLabel(entry.shortcut)}</Kbd>}
            </button>
          ))}
        </div>
      </div>
    </div>
  );
}
