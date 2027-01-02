import { logBreadcrumb, logRendererEvent, logSwallow, swallowed } from "../logger";
import { uiFill } from "../i18n";
import { createTerminalView, type TerminalView } from "./xtermView";
import { promptText } from "./terminalBus";
import { atPrompt, screenTells } from "./atPrompt";
import type { ShellId } from "./shells";
import { holdReload } from "../reload/unfinished";

/** The open terminals, kept outside the pane so switching to another dock pane and back does not
 * close a shell. Each one is an xterm on its own element that the pane attaches where it shows. */

export interface TerminalSession {
  id: string;
  workspaceId: string;
  shell: string;
  exited: boolean;
  exitCode?: number;
  host: HTMLElement;
  view: TerminalView | null;
  queue: string[];
}

export interface OpenOutcome {
  success: boolean;
  id?: string;
  /** The shell that started, which differs from the one asked for when that one is missing. */
  shell?: string;
  notice?: string;
  unavailable?: boolean;
  error?: string;
}

let sessions: TerminalSession[] = [];
const active = new Map<string, string>();
const listeners = new Set<() => void>();
let disposers: Array<() => void> = [];
/** Settles once the listeners are in place. */
let listening: Promise<unknown> = Promise.resolve();

type ShellEvent = { id: string; data: string } | { id: string; exitCode?: number };
/** Shells being started. Their first output can arrive before the answer that names them. */
let starting = 0;
let early: ShellEvent[] = [];

/** Shells at their prompt at the last look. One that nothing is known about counts as at work. */
let idle = new Set<string>();

// A reloaded window cannot show a shell opened before it, and nothing else would ever close that shell.
holdReload({
  look: async () => {
    if (!sessions.length) return;
    const open = sessions;
    idle = new Set();
    const busy = await api()?.busy?.();
    if (!busy) return;
    const waits = ({ id, shell, view }: TerminalSession) => !busy.includes(id) && (!screenTells(shell) || atPrompt(shell, view?.cursorLine()));
    idle = new Set(open.filter(waits).map((session) => session.id));
  },
  list: () => sessions.filter((session) => !session.exited && !idle.has(session.id)).map(() => "terminal" as const),
  // Their tabs stay until the page goes, or the app would see a terminal missing and start a new shell.
  end: () => Promise.all(sessions.map((session) => api()?.close(session.id))),
});

const notify = () => {
  sessions = [...sessions];
  for (const listener of listeners) listener();
};

const byId = (id: string) => sessions.find((session) => session.id === id);
type OwnShells = NonNullable<Window["draggy"]>["shell"];
/** Here or on another computer, whose shells end without a code when the link to it goes. */
export type ShellBridge = Omit<OwnShells, "onExit"> & { onExit: (callback: (event: { id: string; exitCode?: number }) => void) => ReturnType<OwnShells["onExit"]> };
let remote: ShellBridge | null = null;
const api = () => remote ?? window.draggy?.shell;

/** Shells on another computer, which a paired device reaches over its link. */
export function setShellBridge(bridge: ShellBridge): void {
  remote = bridge;
}

export const terminalAvailable = (): boolean => Boolean(api());

export function subscribeSessions(listener: () => void): () => void {
  listeners.add(listener);
  return () => void listeners.delete(listener);
}

export const allSessions = (): TerminalSession[] => sessions;
export const sessionsFor = (workspaceId: string): TerminalSession[] => sessions.filter((session) => session.workspaceId === workspaceId);
export const activeSessionId = (workspaceId: string): string | null => active.get(workspaceId) ?? null;

/** The name a shell tab carries. PowerShell and pwsh are one shell, so both read "Pwsh". */
export function shellName(shell: string): string {
  const id = shell.toLowerCase().replace(/\.exe$/, "");
  if (id === "pwsh" || id === "powershell") return "Pwsh";
  if (id === "cmd") return "CMD";
  return id ? id[0].toUpperCase() + id.slice(1) : "Shell";
}

/** Tab names for a workspace's shells; a second shell of one kind reads "Bash 2". */
export function sessionLabels(workspaceId: string): Map<string, string> {
  const seen = new Map<string, number>();
  const labels = new Map<string, string>();
  for (const session of sessionsFor(workspaceId)) {
    const name = shellName(session.shell);
    const count = (seen.get(name) ?? 0) + 1;
    seen.set(name, count);
    labels.set(session.id, count === 1 ? name : `${name} ${count}`);
  }
  return labels;
}

/** The shells installed here, as the ids a new terminal takes. */
export async function availableShells(): Promise<ShellId[]> {
  const result = await api()?.list();
  return (result?.shells ?? []) as ShellId[];
}

export function selectSession(workspaceId: string, id: string): void {
  active.set(workspaceId, id);
  notify();
}

function show(session: TerminalSession, text: string): void {
  if (session.view) session.view.write(text);
  else session.queue.push(text);
}

function receive(event: ShellEvent): void {
  const session = byId(event.id);
  if (!session) {
    if (starting) early.push(event);
    return;
  }
  if ("data" in event) return show(session, event.data);
  const { id, exitCode } = event;
  session.exited = true;
  session.exitCode = exitCode;
  logRendererEvent("terminal", "INFO", "session exited", { id, exitCode });
  // A shell that went with the link to its computer has no code to tell.
  if (exitCode !== undefined) show(session, `\r\n[${uiFill("terminalExitCode", { code: exitCode })}]\r\n`);
  notify();
}

function listen(bridge: ShellBridge): Promise<unknown> {
  if (!disposers.length) {
    const added = [bridge.onData(receive), bridge.onExit(receive)];
    disposers = added;
    listening = Promise.all(added.map((stop) => stop.ready)).catch(swallowed("terminal", "the shell still opens, without its output"));
  }
  return listening;
}

function release(): void {
  if (sessions.length || starting) return;
  for (const dispose of disposers) dispose();
  disposers = [];
}

export async function openSession(workspaceId: string, shell: ShellId | undefined, defaultShell: string | undefined): Promise<OpenOutcome> {
  const bridge = api();
  if (!bridge) return { success: false, unavailable: true };

  logBreadcrumb("terminal:open", { shell: shell ?? defaultShell ?? "default" });
  starting += 1;
  try {
    return await startSession(bridge, workspaceId, shell, defaultShell);
  } finally {
    starting -= 1;
    if (!starting) early = [];
    release();
  }
}

async function startSession(bridge: ShellBridge, workspaceId: string, shell: ShellId | undefined, defaultShell: string | undefined): Promise<OpenOutcome> {
  await listen(bridge);
  const result = await bridge.open(workspaceId, { shell, defaultShell });
  if (!result.success || !result.id) {
    logRendererEvent("terminal", "WARN", "spawn failed", { unavailable: result.unavailable, error: result.error });
    return { success: false, unavailable: result.unavailable, error: result.error };
  }

  const id = result.id;
  logRendererEvent("terminal", "INFO", "session spawned", { id, shell: result.shell ?? shell ?? "shell" });
  const host = document.createElement("div");
  host.className = "h-full w-full";
  const session: TerminalSession = { id, workspaceId, shell: result.shell ?? shell ?? "shell", exited: false, host, view: null, queue: [] };
  sessions = [...sessions, session];
  active.set(workspaceId, id);
  for (const event of early) if (event.id === id) receive(event);
  notify();

  createTerminalView(host, {
    onInput: (data) => bridge.write(id, data),
    onLink: (uri) => void window.open(uri, "_blank"),
  })
    .then((view) => {
      if (!byId(id)) {
        view.dispose();
        return;
      }
      session.view = view;
      for (const chunk of session.queue.splice(0)) view.write(chunk);
      notify();
    })
    .catch((error) => logSwallow("terminal", error, "the terminal view did not load; the session stays open without a display"));

  return { success: true, id, shell: session.shell, notice: result.notice };
}

export function closeSession(id: string): void {
  const session = byId(id);
  if (!session) return;
  sessions = sessions.filter((entry) => entry.id !== id);
  session.view?.dispose();
  session.host.remove();
  void api()?.close(id);
  if (active.get(session.workspaceId) === id) {
    const next = sessionsFor(session.workspaceId).at(-1);
    if (next) active.set(session.workspaceId, next.id);
    else active.delete(session.workspaceId);
  }
  notify();
  release();
}

/** Fits the shell's display to its container and tells the shell the new size. */
export function fitSession(id: string): void {
  const session = byId(id);
  const size = session?.view?.fit();
  if (size) void api()?.resize(id, size.cols, size.rows);
}

export function focusSession(id: string): void {
  byId(id)?.view?.focus();
}

/** Puts text on the prompt without pressing Enter. A multi-line command goes in as a paste, so no
 * line runs before the person has read it. */
export function prefillSession(id: string, command: string): boolean {
  const session = byId(id);
  const bridge = api();
  if (!session || !bridge || session.exited) return false;

  const lines = String(command).split("\n").map(promptText).filter(Boolean);
  if (!lines.length) return false;
  bridge.write(id, lines.length === 1 ? lines[0] : `\u001b[200~${lines.join("\n")}\u001b[201~`);
  session.view?.focus();
  return true;
}

export function resetSessions(): void {
  for (const session of sessions) session.view?.dispose();
  sessions = [];
  active.clear();
  for (const dispose of disposers) dispose();
  disposers = [];
}
