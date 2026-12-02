/** Runs the configured hooks through `hooks:run` and turns each result into the loop's decision. */

import { logRendererError } from "../logger";
import { buildHookPayload, decideFromExit, hooksFor, type HookDecision, type HookEntry, type HookEvent, type HookStartFailure } from "./hooks";

/** Shown in the chat, so a skipped or failed hook is never silent. */
export type HookNotice =
  | { kind: "untrusted" }
  | { kind: "error"; event: HookEvent; message: string }
  | { kind: "cannotStart"; event: HookEvent; command: string; reason: HookStartFailure; message: string; project: boolean };

/** Hooks whose start failure the chat was already told about, keyed by chat, event, matcher and command. */
const startFailuresShown = new Set<string>();

export interface HookRunContext {
  /** User hooks. Config order is run order. */
  entries: HookEntry[];
  /** Project hooks, read on the first hook call of the turn so the turn starts at once. Untrusted ones are not returned. */
  loadProject?: () => Promise<{ entries: HookEntry[]; untrusted: boolean }>;
  /** Shows a notice in the chat. */
  onNotice?: (notice: HookNotice) => void;
  /** The project folder, or "" for a chat with none. */
  workspaceId: string;
  chatId: string;
  cwd: string;
  permissionMode: string;
  /** Cancelling the chat ends the running hook and skips the hooks that would follow. */
  signal?: AbortSignal;
}

export interface HookRunner {
  runHooks: (event: "PreToolUse" | "PostToolUse", toolName: string, toolInput: unknown, toolResponse?: string) => Promise<HookDecision>;
  runLifecycleHook: (event: "SessionStart" | "Stop", stopHookActive: boolean) => Promise<HookDecision>;
}

let hookRunSeq = 0;

export function createHookRunner(context: HookRunContext): HookRunner {
  const runOne = async (
    entry: HookEntry,
    event: HookEvent,
    input: { toolName?: string; toolInput?: unknown; toolResponse?: unknown; stopHookActive?: boolean },
  ): Promise<HookDecision> => {
    const api = window.draggy?.hooks;
    if (!api) return { action: "continue" };
    const payload = buildHookPayload(event, {
      session_id: context.chatId,
      cwd: context.cwd,
      permission_mode: context.permissionMode,
      tool_name: input.toolName,
      tool_input: input.toolInput,
      tool_response: input.toolResponse,
      stop_hook_active: input.stopHookActive,
    });
    if (context.signal?.aborted) return { action: "continue" };
    const runId = `hook-${Date.now()}-${++hookRunSeq}`;
    const cancel = () => void api.cancel?.(runId);
    context.signal?.addEventListener("abort", cancel, { once: true });
    try {
      const result = await api.run(context.workspaceId, runId, entry.command, {
        chatId: context.chatId,
        chatFolder: !context.workspaceId,
        payload: JSON.stringify(payload),
        timeoutMs: entry.timeout * 1000,
      });
      if (result.error) return { action: "cannotStart", message: result.error, reason: result.startFailure ?? "other" };
      return decideFromExit(event, result.exitCode ?? null, result.stdout ?? "", result.stderr ?? "", result.timedOut === true);
    } catch (error) {
      logRendererError("agent", "hook run failed", error, { event, entryKind: entry.event });
      return { action: "cannotStart", message: error instanceof Error ? error.message : String(error), reason: "other" };
    } finally {
      context.signal?.removeEventListener("abort", cancel);
    }
  };

  let allEntries: Promise<HookEntry[]> | null = null;
  const entriesNow = (): Promise<HookEntry[]> => {
    allEntries ??= (async () => {
      let project: { entries: HookEntry[]; untrusted: boolean } = { entries: [], untrusted: false };
      try {
        project = context.loadProject ? await context.loadProject() : project;
      } catch (error) {
        context.onNotice?.({ kind: "error", event: "SessionStart", message: error instanceof Error ? error.message : String(error) });
      }
      if (project.untrusted) context.onNotice?.({ kind: "untrusted" });
      return [...context.entries, ...project.entries];
    })();
    return allEntries;
  };

  /** The first deny wins. A hook that cannot start blocks what it guards, a tool call or the first finish of a reply,
   * and is shown once per chat. Other errors never block but each is shown. SessionStart output is joined. */
  const runAll = async (
    event: HookEvent,
    toolName: string | undefined,
    input: { toolName?: string; toolInput?: unknown; toolResponse?: unknown; stopHookActive?: boolean },
  ): Promise<HookDecision> => {
    const contexts: string[] = [];
    let firstError: HookDecision | null = null;
    // A cancelled chat does not start Stop or Post hooks; a running one was already ended.
    if (context.signal?.aborted && event !== "PreToolUse" && event !== "SessionStart") return { action: "continue" };
    for (const entry of hooksFor(await entriesNow(), event, toolName)) {
      const decision = await runOne(entry, event, input);
      if (decision.action === "deny") return decision;
      if (decision.action === "cannotStart") {
        const key = [context.chatId, event, entry.matcher, entry.command].join("\n");
        if (!startFailuresShown.has(key)) {
          startFailuresShown.add(key);
          const project = !context.entries.includes(entry);
          context.onNotice?.({ kind: "cannotStart", event, command: entry.command, reason: decision.reason, message: decision.message, project });
        }
        const why = `the hook "${entry.command}" could not start: ${decision.message}`;
        if (event === "PreToolUse") return { action: "deny", message: `This call was blocked because ${why}. Tell the user; it stays blocked until they fix or turn off the hook.` };
        if (event === "Stop" && !input.stopHookActive) return { action: "deny", message: `Your reply was held back because ${why}. Tell the user so they can fix or turn off the hook.` };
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
    runHooks: (event, toolName, toolInput, toolResponse) =>
      // A call with no readable name matches no tool, so tool hooks skip it.
      toolName === "" ? Promise.resolve({ action: "continue" }) : runAll(event, toolName, { toolName, toolInput, toolResponse }),
    runLifecycleHook: (event, stopHookActive) =>
      runAll(event, undefined, { stopHookActive }),
  };
}

const START_FAILURE_KEYS = { shell: "hookStartShell", command: "hookStartCommand", folder: "hookStartFolder", other: "hookStartOther" } as const;

/** The chat line for a hook notice. A hook that cannot start is named with what is wrong and where to fix it. */
export function hookNoticeText(notice: HookNotice, t: (key: string) => string): string {
  if (notice.kind === "untrusted") return t("hooksUntrustedNotice");
  if (notice.kind === "error") return `${t("hookFailedNotice")} ${notice.event}: ${notice.message}`;
  const problem = t(START_FAILURE_KEYS[notice.reason]).replace("{command}", notice.command).replace("{error}", notice.message);
  const fix = t(notice.project ? "hookStartFixProject" : "hookStartFixUser");
  return notice.event === "PreToolUse" ? `${problem} ${fix} ${t("hookStartBlocks")}` : `${problem} ${fix}`;
}
