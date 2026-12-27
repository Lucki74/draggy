/** Runs the configured hooks through `hooks:run` and turns each result into the loop's decision. */

import { logRendererError, logSwallow } from "../logger";
import { buildHookPayload, decideFromExit, hooksFor, type HookDecision, type HookEntry, type HookEvent } from "./hooks";
import { PROJECT_HOOKS_PATH } from "./projectHooks";

/** Shown in the chat, so a skipped or failed hook is never silent. */
export type HookNotice =
  | { kind: "untrusted" }
  | { kind: "error"; event: HookEvent; message: string }
  | { kind: "unanswered"; event: HookEvent; command: string; cause: Unanswered["cause"]; message: string; seconds: number; project: boolean }
  | { kind: "unreadable"; message: string };

type Unanswered = Extract<HookDecision, { action: "unanswered" }>;

/** Hooks that never answered and hooks files that cannot be read, which the chat was already told about. */
const shownOnce = new Set<string>();

export interface HookRunContext {
  /** User hooks. Config order is run order. */
  entries: HookEntry[];
  /** Project hooks, read on the first hook call of the turn so the turn starts at once. Untrusted ones are not returned;
   * `unreadable` says why a trusted project's file cannot be read. */
  loadProject?: () => Promise<{ entries: HookEntry[]; untrusted: boolean; unreadable?: string | null }>;
  /** Shows a notice in the chat and says whether it was shown; a replaced turn drops it. */
  onNotice?: (notice: HookNotice) => boolean;
  /** The project folder, or "" for a chat with none. */
  workspaceId: string;
  chatId: string;
  cwd: string;
  permissionMode: string;
  /** Cancelling the chat ends the running hook and skips the hooks that would follow. */
  signal?: AbortSignal;
}

/** The subagent a tool call belongs to. Its hooks are the chat's, run in the chat's folder, where their scripts are. */
export interface HookChild {
  /** The child's worktree, told to the hook as `cwd`. Absent when it works in the chat's folder. */
  cwd?: string;
  /** Stopping the child alone ends its running hook. */
  signal: AbortSignal;
}

export interface HookRunner {
  runHooks: (event: "PreToolUse" | "PostToolUse", toolName: string, toolInput: unknown, toolResponse?: string, child?: HookChild) => Promise<HookDecision>;
  runLifecycleHook: (event: "SessionStart" | "Stop", stopHookActive: boolean) => Promise<HookDecision>;
}

interface HookInput {
  toolName?: string;
  toolInput?: unknown;
  toolResponse?: unknown;
  stopHookActive?: boolean;
  child?: HookChild;
}

let hookRunSeq = 0;
/** How often a stop is sent again while the host has no such run yet, as the Rust turn's poll does. */
const STOP_RETRY_MS = 50;

export function createHookRunner(context: HookRunContext): HookRunner {
  const runOne = async (
    entry: HookEntry,
    event: HookEvent,
    input: HookInput,
  ): Promise<HookDecision> => {
    const signal = input.child?.signal ?? context.signal;
    const api = window.draggy?.hooks;
    if (!api) return { action: "continue" };
    const payload = buildHookPayload(event, {
      session_id: context.chatId,
      cwd: input.child?.cwd ?? context.cwd,
      permission_mode: context.permissionMode,
      tool_name: input.toolName,
      tool_input: input.toolInput,
      tool_response: input.toolResponse,
      stop_hook_active: input.stopHookActive,
    });
    if (signal?.aborted) return { action: "continue" };
    const runId = `hook-${Date.now()}-${++hookRunSeq}`;
    let answered = false;
    // A large run's arguments reach the host after a stop sent meanwhile, so the stop is sent until the host has the run.
    const stop = async () => {
      while (!answered && !(await api.cancel?.(runId))?.cancelled) await new Promise((wait) => setTimeout(wait, STOP_RETRY_MS));
    };
    const cancel = () => void stop().catch((error: unknown) => logSwallow("agent", error, "a hook stop that could not be sent"));
    signal?.addEventListener("abort", cancel, { once: true });
    try {
      const result = await api.run(context.workspaceId, runId, entry.command, {
        chatId: context.chatId,
        chatFolder: !context.workspaceId,
        payload: JSON.stringify(payload),
        timeoutMs: entry.timeout * 1000,
      });
      if (result.error) return { action: "unanswered", cause: "cannotStart", message: result.error };
      // Stopping the chat ends the hook; that is a cancel, not a hook that failed.
      if (signal?.aborted) return { action: "continue" };
      return decideFromExit(event, result.exitCode ?? null, result.stdout ?? "", result.stderr ?? "", result.timedOut === true);
    } catch (error) {
      logRendererError("agent", "hook run failed", error, { event, entryKind: entry.event });
      return { action: "unanswered", cause: "cannotStart", message: error instanceof Error ? error.message : String(error) };
    } finally {
      answered = true;
      signal?.removeEventListener("abort", cancel);
    }
  };

  /** Shows a notice once per chat and key, marking the key only when the chat took the notice. */
  const noticeOnce = (key: string, notice: HookNotice) => {
    const scoped = `${context.chatId}\n${key}`;
    if (!shownOnce.has(scoped) && context.onNotice?.(notice)) shownOnce.add(scoped);
  };

  let allEntries: Promise<{ entries: HookEntry[]; unreadable: string | null }> | null = null;
  const entriesNow = () => {
    allEntries ??= (async () => {
      let project: { entries: HookEntry[]; untrusted: boolean; unreadable?: string | null } = { entries: [], untrusted: false };
      try {
        project = context.loadProject ? await context.loadProject() : project;
      } catch (error) {
        context.onNotice?.({ kind: "error", event: "SessionStart", message: error instanceof Error ? error.message : String(error) });
      }
      if (project.untrusted) context.onNotice?.({ kind: "untrusted" });
      return { entries: [...context.entries, ...project.entries], unreadable: project.unreadable ?? null };
    })();
    return allEntries;
  };

  /** A turn tried again after a failed connection is the same start of the same session. */
  let started: Promise<HookDecision> | undefined;

  /** The first deny wins. A hook that never answered, or a trusted project hooks file that cannot be read, blocks the
   * tool calls it guards and is shown once per chat; other errors never block but each is shown. SessionStart output is
   * joined. */
  const runAll = async (
    event: HookEvent,
    toolName: string | undefined,
    input: HookInput,
  ): Promise<HookDecision> => {
    const contexts: string[] = [];
    let firstError: HookDecision | null = null;
    // A cancelled chat does not start Stop or Post hooks; a running one was already ended.
    if ((input.child?.signal ?? context.signal)?.aborted && event !== "PreToolUse" && event !== "SessionStart") return { action: "continue" };
    const { entries, unreadable } = await entriesNow();
    if (unreadable) {
      noticeOnce(PROJECT_HOOKS_PATH, { kind: "unreadable", message: unreadable });
      const why = `the project's hooks file ${PROJECT_HOOKS_PATH} cannot be read: ${unreadable}`;
      if (event === "PreToolUse") return { action: "deny", message: `This call was blocked because ${why}. Tell the user; it stays blocked until they fix or remove the file.` };
    }
    for (const entry of hooksFor(entries, event, toolName)) {
      const decision = await runOne(entry, event, input);
      if (decision.action === "deny") return decision;
      if (decision.action === "unanswered") {
        const { cause, message } = decision;
        const project = !context.entries.includes(entry);
        const notice = { kind: "unanswered", event, command: entry.command, cause, message, seconds: entry.timeout, project } as const;
        noticeOnce([event, entry.matcher, entry.command, cause].join("\n"), notice);
        const what = cause === "cannotStart" ? `could not start: ${message}` : cause === "timedOut" ? `timed out after ${entry.timeout} s` : "was stopped before it finished";
        if (event === "PreToolUse") return { action: "deny", message: `This call was blocked because the hook "${entry.command}" ${what}. Tell the user; it stays blocked until they fix or turn off the hook.` };
        firstError ??= { action: "error", message: `${entry.command}: ${decision.message}` };
        continue;
      }
      if (decision.action === "error") {
        const named = { action: "error" as const, message: `${entry.command}: ${decision.message}` };
        firstError ??= named;
        context.onNotice?.({ kind: "error", event, message: named.message });
      }
      if (decision.action === "continue" && decision.context) contexts.push(decision.context);
    }
    if (contexts.length > 0) return { action: "continue", context: contexts.join("\n") };
    return firstError ?? { action: "continue" };
  };

  return {
    runHooks: (event, toolName, toolInput, toolResponse, child) =>
      // A call with no readable name matches no tool, so tool hooks skip it.
      toolName === "" ? Promise.resolve({ action: "continue" }) : runAll(event, toolName, { toolName, toolInput, toolResponse, child }),
    runLifecycleHook: (event, stopHookActive) => {
      if (event === "SessionStart") return (started ??= runAll(event, undefined, { stopHookActive }));
      return runAll(event, undefined, { stopHookActive });
    },
  };
}

/** The chat line for a hook notice. A hook that never answered is named with its cause and where to fix it. */
export function hookNoticeText(notice: HookNotice, t: (key: string) => string): string {
  if (notice.kind === "untrusted") return t("hooksUntrustedNotice");
  if (notice.kind === "error") return `${t("hookFailedNotice")} ${notice.event}: ${notice.message}`;
  // A function replacement keeps the text as written: `$&` in a JSON error must not be read as a pattern.
  if (notice.kind === "unreadable") return t("hooksFileUnreadable").replace("{error}", () => notice.message);
  const what = notice.cause === "cannotStart" ? "hookCannotStart" : notice.cause === "timedOut" ? "hookTimedOut" : "hookKilled";
  const error = notice.message.trim().replace(/\.$/, "");
  const where = t(notice.project ? "hookFixInProject" : "hookFixInSettings");
  return `${t(what).replace("{command}", () => notice.command).replace("{error}", () => error).replace("{seconds}", String(notice.seconds))} ${where}`;
}
