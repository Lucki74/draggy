import { baseName } from "../files/tree";
import type { TerminalSession } from "../terminal/terminalSessions";
import { filePathOf, terminalIdOf, type PaneId } from "./dockLayout";

/** What each tab of the dock is called. A second shell reads "Terminal 2". */
export function titlesOf(panes: PaneId[], sessions: TerminalSession[], t: (key: string) => string): Partial<Record<PaneId, string>> {
  const titles: Partial<Record<PaneId, string>> = {
    start: t("browserNewTab"),
    plan: t("plan"),
    diff: t("diffPane"),
    files: t("projectFiles"),
    browser: t("browser"),
  };
  let terminals = 0;
  for (const pane of panes) {
    const path = filePathOf(pane);
    if (path) titles[pane] = baseName(path);
    const shellId = terminalIdOf(pane);
    if (shellId) {
      const exited = sessions.find((session) => session.id === shellId)?.exited;
      terminals += 1;
      titles[pane] = `${t("terminal")}${terminals > 1 ? ` ${terminals}` : ""}${exited ? ` (${t("terminalExited")})` : ""}`;
    }
  }
  return titles;
}
