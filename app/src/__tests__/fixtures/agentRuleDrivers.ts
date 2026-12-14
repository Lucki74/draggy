// Drivers for the hook, skill-draft and auto memory rules. core/crates/agent/tests/machines/ runs the same
// cases through the Rust port. A result that is undefined is returned as null, since JSON has no undefined.
import {
  BLOCKING_EXIT_CODE,
  DEFAULT_HOOK_TIMEOUT,
  HOOK_EVENTS,
  HOOK_PAYLOAD_STRING_LIMIT,
  HOOKS_NOT_AN_OBJECT,
  MAX_HOOK_TIMEOUT,
  MAX_STOP_CONTINUES,
  NOT_AN_OBJECT,
  buildHookPayload,
  canContinueStop,
  clampTimeout,
  decideFromExit,
  describeCommandForLog,
  hookMatchesTool,
  hooksFor,
  isProjectHooksTrusted,
  parseHooksConfig,
  sanitizeHookEntries,
} from "../../agent/hooks";
import type { HookEntry, HookEvent, HookPayload } from "../../agent/hooks";
import { createHookRunner, hookNoticeText } from "../../agent/hookRunner";
import {
  SKILL_DRAFT_MIN_TOOL_CALLS,
  SKILL_NAME_MAX,
  buildDraftSource,
  draftMessages,
  lastAsk,
  parseSkillDraft,
  shouldOfferSkillDraft,
  slugify,
  toolSequence,
  totalToolCalls,
} from "../../agent/skillDraft";
import type { OfferInput } from "../../agent/skillDraft";
import {
  GROUP_BUDGET_CHARS,
  MAX_BODY_CHARS,
  MAX_MEMORIES_PER_SCOPE,
  MAX_PROMPT_CHARS,
  MAX_TITLE_CHARS,
  MAX_TOPIC_CHARS,
  MAX_TOPICS,
  REFUSALS,
  USER_MEMORY_DB_KEY,
  applyChange,
  cleanMemory,
  cleanTopic,
  fromLegacyNotes,
  groupByTopic,
  nextId,
  projectMemoryDbKey,
  renderAutoMemory,
  renderMemoryList,
} from "../../project/autoMemory";
import type { AutoMemoryOptions, Memory, MemoryChange, MemoryScope } from "../../project/autoMemory";
import type { Message, SearchStep, SkillDraftSource } from "../../types";

type Json = Record<string, unknown>;

/** Long text without a long fixture: `{ "$text": ["head", ["x", 200000]] }` joins its pieces, repeating each pair. */
function expandText(value: unknown): unknown {
  if (Array.isArray(value)) return value.map(expandText);
  if (!value || typeof value !== "object") return value;
  const pieces = (value as Json).$text;
  if (Array.isArray(pieces)) {
    return pieces.map((piece) => (typeof piece === "string" ? piece : String(piece[0]).repeat(Number(piece[1])))).join("");
  }
  return Object.fromEntries(Object.entries(value).map(([key, item]) => [key, expandText(item)]));
}

export function hooksCase(raw: Json): unknown {
  const input = expandText(raw) as Json;
  switch (input.op) {
    case "constants":
      return {
        HOOK_EVENTS,
        DEFAULT_HOOK_TIMEOUT,
        MAX_HOOK_TIMEOUT,
        BLOCKING_EXIT_CODE,
        MAX_STOP_CONTINUES,
        NOT_AN_OBJECT,
        HOOKS_NOT_AN_OBJECT,
        HOOK_PAYLOAD_STRING_LIMIT,
      };
    case "parseHooksConfig":
      return parseHooksConfig(input.raw);
    case "sanitizeHookEntries":
      return sanitizeHookEntries(input.list);
    case "clampTimeout":
      return clampTimeout(input.seconds as number);
    case "hookMatchesTool":
      return hookMatchesTool(input.entry as HookEntry, input.toolName as string);
    case "hooksFor":
      return hooksFor(input.hooks as HookEntry[], input.event as HookEvent, (input.toolName ?? undefined) as string | undefined);
    case "buildHookPayload":
      return buildHookPayload(input.event as HookEvent, input.context as Omit<HookPayload, "hook_event_name">);
    case "decideFromExit":
      return decideFromExit(
        input.event as HookEvent,
        input.exitCode as number | null,
        input.stdout as string,
        input.stderr as string,
        (input.timedOut ?? undefined) as boolean | undefined,
      );
    case "canContinueStop":
      return canContinueStop(input.continuesSoFar as number);
    case "isProjectHooksTrusted":
      return isProjectHooksTrusted((input.trusted ?? undefined) as string | undefined, input.digest as string);
    case "describeCommandForLog":
      return describeCommandForLog(input.command as string);
    default:
      throw new Error(`no hooks case for ${JSON.stringify(input)}`);
  }
}

interface HookRunnerCall {
  event: HookEvent;
  /** The tool's name for PreToolUse and PostToolUse, "" for a call with none. */
  tool?: string;
  aborted?: boolean;
}

/** One turn's hook calls through `createHookRunner`, with each hook's `hooks:run` reply scripted by its command. The
 * notices are the chat lines the chat shows, each once-per-chat line only the first time. */
export async function hookRunnerCase(input: Json): Promise<unknown> {
  const set = input.set as { user: HookEntry[]; project: HookEntry[]; untrusted: boolean; unreadable: string | null; loadError: string | null };
  const replies = new Map(Object.entries((input.replies ?? {}) as Record<string, Json[]>).map(([command, list]) => [command, [...list]]));
  const strings = (input.strings ?? {}) as Record<string, string>;
  const text = (key: string) => strings[key] ?? key;
  let ran: string[] = [];
  let notices: string[] = [];
  const controller = { aborted: false };
  const signal = { get aborted() { return controller.aborted; }, addEventListener() {}, removeEventListener() {} } as unknown as AbortSignal;
  const saved = (globalThis as { window?: unknown }).window;
  (globalThis as { window?: unknown }).window = {
    draggy: {
      hooks: {
        run: async (_workspace: string, _runId: string, command: string) => {
          ran.push(command);
          return replies.get(command)?.shift() ?? { success: true, exitCode: 0, stdout: "", stderr: "", timedOut: false };
        },
        cancel: async () => ({ cancelled: false }),
      },
    },
  };
  try {
    const runner = createHookRunner({
      entries: set.user,
      loadProject: async () => {
        if (set.loadError) throw new Error(set.loadError);
        return { entries: set.project, untrusted: set.untrusted, unreadable: set.unreadable };
      },
      onNotice: (notice) => (notices.push(hookNoticeText(notice, text)), true),
      workspaceId: "ws",
      chatId: String(input.chatId),
      cwd: "/project",
      permissionMode: "auto",
      signal,
    });
    const results: unknown[] = [];
    for (const call of input.calls as HookRunnerCall[]) {
      controller.aborted = call.aborted === true;
      const decision =
        call.event === "PreToolUse" || call.event === "PostToolUse"
          ? await runner.runHooks(call.event, call.tool ?? "", {}, call.event === "PostToolUse" ? "done" : undefined)
          : await runner.runLifecycleHook(call.event, false);
      results.push({ decision, ran, notices });
      ran = [];
      notices = [];
    }
    return { calls: results };
  } finally {
    (globalThis as { window?: unknown }).window = saved;
  }
}

export function skillDraftCase(input: Json): unknown {
  const steps = (input.steps ?? undefined) as SearchStep[] | undefined;
  switch (input.op) {
    case "constants":
      return { SKILL_DRAFT_MIN_TOOL_CALLS, SKILL_NAME_MAX };
    case "totalToolCalls":
      return totalToolCalls((input.toolCalls ?? undefined) as Record<string, number> | undefined);
    case "shouldOfferSkillDraft":
      return shouldOfferSkillDraft(input.offer as OfferInput);
    case "lastAsk":
      return lastAsk(input.messages as Message[]);
    case "toolSequence":
      return toolSequence(steps);
    case "buildDraftSource":
      return buildDraftSource(input.chatId as string, input.model as string, input.messages as Message[], steps);
    case "draftMessages":
      return draftMessages(input.source as SkillDraftSource);
    case "slugify":
      return slugify(input.text as string);
    case "parseSkillDraft":
      return parseSkillDraft(input.raw as string);
    default:
      throw new Error(`no skill draft case for ${JSON.stringify(input)}`);
  }
}

/** A memory list, or `{ "count": n }` for pages m1..mn updated at 1..n, so a full scope stays short. */
function memoryList(value: unknown): Memory[] {
  const count = (value as { count?: number } | undefined)?.count;
  if (count === undefined) return (value ?? []) as Memory[];
  return Array.from({ length: count }, (_, index) => ({
    id: `m${index + 1}`,
    title: `Note ${index + 1}`,
    body: `Body ${index + 1}`,
    updated: index + 1,
  }));
}

export function autoMemoryCase(raw: Json): unknown {
  const input = expandText(raw) as Json;
  switch (input.op) {
    case "constants":
      return {
        USER_MEMORY_DB_KEY,
        projectKey: projectMemoryDbKey(input.workspaceId as string),
        MAX_TITLE_CHARS,
        MAX_BODY_CHARS,
        MAX_TOPIC_CHARS,
        MAX_TOPICS,
        MAX_MEMORIES_PER_SCOPE,
        GROUP_BUDGET_CHARS,
        MAX_PROMPT_CHARS,
        REFUSALS,
      };
    case "nextId":
      return nextId(memoryList(input.memories));
    case "cleanTopic":
      return cleanTopic((input.topic ?? undefined) as string | undefined);
    case "cleanMemory":
      return cleanMemory(input.title as string, input.body as string);
    case "applyChange": {
      const before = memoryList(input.memories);
      const result = applyChange(before, input.change as MemoryChange, input.scope as MemoryScope, input.now as number);
      // A refusal hands back the list it was given; saying so keeps a full scope out of the expected value.
      return result.refusal ? { refusal: result.refusal, unchanged: result.memories === before } : result;
    }
    case "groupByTopic":
      return groupByTopic(memoryList(input.memories));
    case "renderAutoMemory":
      return renderAutoMemory(memoryList(input.user), memoryList(input.project), input.options as AutoMemoryOptions);
    case "renderMemoryList":
      return renderMemoryList(memoryList(input.memories));
    case "fromLegacyNotes":
      return fromLegacyNotes(input.text as string);
    default:
      throw new Error(`no auto memory case for ${JSON.stringify(input)}`);
  }
}
