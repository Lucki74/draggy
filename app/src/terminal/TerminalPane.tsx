import { useEffect, useRef, useSyncExternalStore } from "react";
import { subscribeTasks, taskSnapshot } from "../tasks/taskStore";
import { fill } from "../onboarding/text";
import { moveAlongTabs } from "../ui/tabKeys";
import { agentBlocks, currentTerminalView, setTerminalView, subscribeAgentBlocks, subscribeTerminalView, type AgentBlock, type PaneView } from "./terminalBus";
import TasksView from "./TasksView";
import { allSessions, fitSession, focusSession, subscribeSessions } from "./terminalSessions";

const VIEWS: PaneView[] = ["shell", "tasks"];

const STATUS_KEYS = {
  done: "terminalCommandDone",
  failed: "terminalCommandFailed",
  stopped: "terminalCommandStopped",
  background: "terminalCommandBackground",
} satisfies Record<Exclude<AgentBlock["status"], "running">, string>;

interface TerminalPaneProps {
  /** The shell this dock tab shows. */
  sessionId: string;
  /** The title of a chat that is not the one on screen. */
  otherChatTitle?: (chatId: string) => string | undefined;
  /** On a paired device, which hears nothing of the agent's commands and tasks. */
  shellOnly?: boolean;
  t: (key: string) => string;
}

/** One interactive shell, and under it what the agent ran. The person types into the shell; the
 * agent's commands are shown here but never typed into. */
export default function TerminalPane({ sessionId, otherChatTitle, shellOnly = false, t }: TerminalPaneProps) {
  const sessions = useSyncExternalStore(subscribeSessions, allSessions);
  const blocks = useSyncExternalStore(subscribeAgentBlocks, agentBlocks);
  const bodyRef = useRef<HTMLDivElement>(null);
  const current = sessions.find((session) => session.id === sessionId) ?? null;
  const view = useSyncExternalStore(subscribeTerminalView, currentTerminalView);

  // Arrow keys on the tabs leave the focus there; a click on Shell hands it to the shell.
  const shellTakesKeys = useRef(view === "shell");

  // The shell's display sits in the body; it moves here when the tab comes forward.
  useEffect(() => {
    const body = bodyRef.current;
    if (!body || !current) return;
    body.replaceChildren(current.host);
    fitSession(current.id);
    // The shell sits hidden behind the task list, so only the shell view takes the keys.
    if (view !== "shell" || !current.view || !shellTakesKeys.current) return;
    shellTakesKeys.current = false;
    focusSession(current.id);
  }, [current, current?.view, view]);

  useEffect(() => {
    const body = bodyRef.current;
    if (!body || !current || typeof ResizeObserver === "undefined") return;
    const observer = new ResizeObserver(() => fitSession(current.id));
    observer.observe(body);
    return () => observer.disconnect();
  }, [current]);

  const { tasks } = useSyncExternalStore(subscribeTasks, taskSnapshot);
  const running = tasks.filter((task) => task.status === "running").length;
  const tabs = (
    <div className="terminal-view-tabs" role="tablist" aria-label={t("terminal")}>
      {VIEWS.map((name, index) => (
        <button
          key={name}
          type="button"
          role="tab"
          aria-selected={view === name}
          tabIndex={view === name ? 0 : -1}
          className="terminal-view-tab"
          onClick={() => {
            shellTakesKeys.current = name === "shell" && view !== "shell";
            setTerminalView(name);
          }}
          onKeyDown={(event) =>
            moveAlongTabs(event, index, VIEWS.length, (next) => {
              shellTakesKeys.current = false;
              setTerminalView(VIEWS[next]);
            })
          }
        >
          {name === "shell" ? t("shellTab") : `${t("tasksTab")}${running > 0 ? ` (${running})` : ""}`}
        </button>
      ))}
    </div>
  );

  return (
    <div className="terminal-pane">
      {!shellOnly && tabs}
      {view === "tasks" ? <TasksView otherChatTitle={otherChatTitle} t={t} /> : null}
      <div ref={bodyRef} className="terminal-body" data-terminal-body hidden={view === "tasks"} />
      {view === "shell" && blocks.length ? (
        <div className="terminal-agent" aria-label={t("terminalAgentCommands")}>
          <p className="terminal-agent-title">{t("terminalAgentCommands")}</p>
          {blocks.map((block) => {
            const chat = block.chatId && otherChatTitle?.(block.chatId);
            return (
              <div key={block.id} className="terminal-agent-block" data-status={block.status}>
                {chat ? <p className="terminal-agent-chat">{fill(t("terminalOtherChat"), { title: chat })}</p> : null}
                <code className="terminal-agent-command">{block.command}</code>
                <pre className="terminal-agent-output">{block.output || (block.status === "running" ? "…" : "")}</pre>
                {block.status !== "running" ? (
                  <span className="terminal-agent-status">
                    {t(STATUS_KEYS[block.status])}
                    {block.status === "failed" && block.exitCode ? ` · ${fill(t("terminalExitCode"), { code: String(block.exitCode) })}` : null}
                  </span>
                ) : null}
              </div>
            );
          })}
        </div>
      ) : null}
    </div>
  );
}
