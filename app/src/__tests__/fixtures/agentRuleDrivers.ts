// Drivers for the hook, lint-loop and skill-draft rules in src/agent. core/crates/agent/tests/machines/ runs the same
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
import {
  CHECK_TIMEOUT_SECONDS,
  DEFAULT_RETRY_CAP,
  backgroundTaskId,
  detectChecks,
  digest,
  failureReport,
  isRefusedResult,
  isSuccessfulEdit,
  nextStep,
  outcomeOf,
  parseExitCode,
  readLintConfig,
  runnableChecks,
  stripAnsi,
  trimFailure,
} from "../../agent/lintLoop";
import type { CheckCommand, CheckOutcome, ManifestFiles, ProjectLintConfig } from "../../agent/lintLoop";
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

export function lintCase(raw: Json): unknown {
  const input = expandText(raw) as Json;
  switch (input.op) {
    case "constants":
      return { DEFAULT_RETRY_CAP, CHECK_TIMEOUT_SECONDS };
    case "digest":
      return digest(input.text as string);
    case "detectChecks":
      return detectChecks(input.files as ManifestFiles);
    case "runnableChecks":
      return runnableChecks((input.config ?? undefined) as ProjectLintConfig | undefined, input.detected as CheckCommand[]);
    case "backgroundTaskId":
      return backgroundTaskId(input.result as string);
    case "outcomeOf":
      return outcomeOf(input.check as CheckCommand, input.result as string, input.body as string);
    case "trimFailure":
      return trimFailure(input.output as string, (input.max ?? undefined) as number | undefined);
    case "failureReport":
      return failureReport(input.outcomes as CheckOutcome[]);
    case "nextStep":
      return nextStep(input.passed as boolean, input.attempt as number, (input.cap ?? undefined) as number | undefined);
    case "readLintConfig":
      return readLintConfig(input.value) ?? null;
    case "stripAnsi":
      return stripAnsi(input.text as string);
    case "parseExitCode":
      return parseExitCode(input.result as string);
    case "isRefusedResult":
      return isRefusedResult(input.result as string);
    case "isSuccessfulEdit":
      return isSuccessfulEdit(input.name as string, input.result as string);
    default:
      throw new Error(`no lint case for ${JSON.stringify(input)}`);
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
