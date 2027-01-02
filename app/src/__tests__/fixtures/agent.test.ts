// Golden fixtures for the agent logic: tool-call parsing, repetition, prompts and profiles, announcements, command
// rules and permissions. Each case calls the TypeScript reference. core/crates/agent/tests/fixtures.rs runs the same
// JSON through the Rust port, so both must agree.
// RUNNERS START
import { holdsPath, namesPath, pathCovers, pathsInCommand, ruleIn } from "../../agent/commandPaths";
import { rulePaths, rulesInWorktree, typedRules } from "../../agent/permissionRules";
import fs from "node:fs";
import path from "node:path";
import { afterEach, describe, expect, it, vi } from "vitest";
import {
  TOOL_MARKER_OVERLAP,
  TOOL_MARKER_RE,
  createToolParser,
  extractFileStreamingArgs,
  extractThought,
  parseToolCall,
} from "../../toolParsing";
import { detectRepetition } from "../../agent/repetition";
import { PartialArgsScanner } from "../../agent/partialArgs";
import { announcesAction } from "../../agent/announcement";
import {
  commandCovered,
  commandGrantTargets,
  commandPrefix,
  commandSegments,
  dialectFor,
} from "../../agent/commandRules";
import {
  addGrant,
  commandReadOnly,
  decide,
  deniedByUser,
  grantCovers,
  modeChangeNote,
  grantsFor,
  refusalFor,
  missingTarget,
  pathsFromArgs,
  pathsSent,
  givenBeside,
  targetFromArgs,
} from "../../agent/permissions";
import type { Grant, ToolAnnotations, Verdict } from "../../agent/permissions";
import { smartVerdict, type Band, type Rater } from "../../agent/smart";
import { sandboxOptions } from "../../tools/commands";
import { sentArgs } from "../../tools/mcpSchema";
import type { CommandSandbox, ToolParameter } from "../../tools/registry";
import { VOICE_SEARCH_MARKER, buildProjectPrompt, buildSystemPrompt, buildVoicePrompt, currentTimeNote } from "../../prompts";
import type { PromptMode } from "../../prompts";
import type { ProjectMemory } from "../../project/memory";
import { renderProjectFiles, type ProjectFiles } from "../../project/projectFiles";
import { promptProfileFor } from "../../ai/providers";
import { imageIndex, referenceStrength } from "../../images/imageTracker";
import { renderTranscript } from "../../agent/compaction";
import { trackVideos, videoHandleLine, type TrackedVideo } from "../../tools/video";
import { offerWorktree, wantsWorktree, worktreeNote } from "../../tools/subagent";
import { toWireMessage } from "../../agent/agentLoop";
import { callLane, MAX_PARALLEL_TOOLS, runCalls, runsInParallel } from "../../agent/parallelCalls";
import { charsPerToken, fitWire, keepToolResults, learnRatio, ratioFor, readOverflow, shrinkText, windowFilled } from "../../agent/contextFit";
import { toolGrammar } from "../../agent/toolGrammar";
import { autoContinueWindow } from "../../agent/autoContinue";
import { subagentModel } from "../../tools/subagent";
import { auxJobModel, type AuxPlacement } from "../../ai/auxEngine";
import type { SubagentTier } from "../../tools/registry";
import { classifyTurnError, isTransient } from "../../agent/turnHistory";
import { engineFailure, errorPage } from "../../ai/engineErrors";
import { failureOf, type GatewayError } from "../../ai/llamaStream";
import { translate } from "../../i18n";
import type { OutOfContextInfo } from "../../agent/agentLoop";
import type { ToolDefinition } from "../../tools/registry";
import type { Message, PermissionRule, TurnErrorKind } from "../../types";
import type { TrackedImage } from "../../images/imageTracker";
import {
  allowedEfforts,
  clampEffort,
  effectiveEffort,
  effortFromLegacy,
  effortOnWire,
  localBudget,
  nextEffort,
  supportedEfforts,
  type PickedEffort,
} from "../../ai/effort";
import type { AppMode } from "../../app/modes";
import { registerTools, resetRegistry } from "../../tools/registry";
import type { ToolEnvironment, ToolSpec } from "../../tools/registry";
import type {
  AppSettings,
  EffortLevel,
  InstalledSkill,
  PermissionMode,
  ProviderInstance,
  ProviderModel,
} from "../../types";

const FIXTURE_DIR = path.resolve(import.meta.dirname, "../../../../shared/fixtures/agent");

/** One fixture's input: plain JSON whose `op` names the function under test. */
type Fixture = { op: string; [field: string]: unknown };
type Golden = { area: string; description: string; cases: { name: string; input: Fixture; expected: unknown }[] };
type StubTool = { name: string; group: string; usage: string; required: string[] };

afterEach(() => {
  vi.restoreAllMocks();
  resetRegistry();
});

function text(input: Fixture, key: string): string {
  return input[key] as string;
}

/** A call read back the way the fixtures record it: `name` and `args`, each `null` when absent. */
function callOf(raw: string) {
  const parsed = parseToolCall(raw);
  return { name: parsed.name ?? null, args: parsed.args ?? null };
}

function runToolParsing(input: Fixture): unknown {
  const raw = text(input, "raw");
  switch (input.op) {
    case "detect":
      return createToolParser(input.names as string[]).detect(raw);
    case "detectParse": {
      const detected = createToolParser(input.names as string[]).detect(raw);
      return detected === null ? null : callOf(detected);
    }
    case "strip":
      return createToolParser(input.names as string[]).strip(raw, input.thoughtApart === true);
    case "parse":
      return callOf(raw);
    case "thought":
      return extractThought(raw);
    case "markerIn":
      return TOOL_MARKER_RE.test(text(input, "text"));
    case "markerOverlap":
      return TOOL_MARKER_RE.test(text(input, "chunk").slice(-TOOL_MARKER_OVERLAP));
    case "markerAcross": {
      // The agent loop scans the text from the overlap before the new chunk, so a marker split at the boundary is seen.
      const first = text(input, "first");
      const scanFrom = Math.max(0, first.length - TOOL_MARKER_OVERLAP);
      return TOOL_MARKER_RE.test((first + text(input, "second")).slice(scanFrom));
    }
    case "markerOverlapWidth":
      return TOOL_MARKER_OVERLAP;
    case "fileArgs": {
      const args = extractFileStreamingArgs(raw);
      return { filename: args.filename ?? null, content: args.content ?? null };
    }
    default:
      throw new Error(`unknown toolParsing op ${input.op}`);
  }
}

function runRepetition(input: Fixture): unknown {
  // A case that repeats something many times names it once: "text", then "unit" as often as "copies" says, then "after".
  const source = text(input, "text") + String(input.unit ?? "").repeat(Number(input.copies ?? 0)) + String(input.after ?? "");
  if (input.op === "stopsAt") {
    // How much of a reply arrives before it is stopped, or null for one that is left alone.
    let end = 0;
    for (const character of source) {
      end += character.length;
      if (detectRepetition(source.slice(0, end), character).hasLoop) return end;
    }
    return null;
  }
  if (input.op === "prefixLoops") {
    // Every code-point prefix of a streamed reply goes through the check. Rust walks the same points, since a
    // string there cannot end inside a surrogate pair.
    const flags: boolean[] = [];
    let end = 0;
    for (const character of source) {
      end += character.length;
      flags.push(detectRepetition(source.slice(0, end)).hasLoop);
    }
    return flags;
  }
  const result = detectRepetition(source);
  return {
    hasLoop: result.hasLoop,
    pattern: result.pattern ?? null,
    repeatCount: result.repeatCount ?? null,
    trimmedText: result.trimmedText,
  };
}

/** The grammar a fixture reads its command in; bash unless it names a shell, and none for a null shell. */
function shellOf(input: Fixture) {
  return dialectFor(input.shell === undefined ? "bash" : (input.shell as string | null));
}

function runCommandRules(input: Fixture): unknown {
  switch (input.op) {
    case "segments":
      return commandSegments(input.command as string | null, shellOf(input));
    case "prefix":
      return commandPrefix(text(input, "segment"));
    case "targets":
      return commandGrantTargets(input.command as string | null, shellOf(input));
    case "covered":
      return commandCovered(input.allowed as string[], input.command as string | null, shellOf(input));
    default:
      throw new Error(`unknown commandRules op ${input.op}`);
  }
}

type FixtureRater = { bands?: [string, Band][]; error?: string };

/** A stand-in for the risk model: rates a part by the highest band among the listed texts it holds, or fails. */
function fixedRater(fixture: FixtureRater): Rater {
  const order: Band[] = ["notFlagged", "review", "risky"];
  return async (segment) => {
    if (fixture.error) throw new Error(fixture.error);
    return (fixture.bands ?? [])
      .filter(([text]) => segment.includes(text))
      .map(([, band]) => band)
      .reduce<Band>((high, band) => (order.indexOf(band) > order.indexOf(high) ? band : high), "notFlagged");
  };
}

async function runPermissions(input: Fixture): Promise<unknown> {
  const tool = text(input, "tool");
  switch (input.op) {
    case "decide": {
      const verdict = decide({
        mode: input.mode as PermissionMode,
        tool,
        annotations: (input.annotations ?? {}) as ToolAnnotations,
        target: (input.target ?? null) as string | null,
        grants: (input.grants ?? []) as Grant[],
        shell: (input.shell as string | undefined) ?? "bash",
        rules: (input.rules ?? []) as PermissionRule[],
        paths: (input.paths ?? []) as string[],
        unanswered: input.unanswered === true,
        hostFallback: input.hostFallback === true,
      });
      const settled = await smartVerdict(
        verdict,
        (input.target ?? null) as string | null,
        (input.shell as string | undefined) ?? "bash",
        input.rater === undefined ? null : fixedRater(input.rater as FixtureRater),
      );
      return {
        decision: settled.decision,
        reason: settled.reason,
        ...(settled.concern ? { concern: settled.concern } : {}),
      };
    }
    case "modes": {
      const decisions: Record<string, unknown> = {};
      for (const mode of ["plan", "ask", "acceptEdits", "smart", "turbo", "auto"]) decisions[mode] = ((await runPermissions({ ...input, op: "decide", mode })) as Verdict).decision;
      return decisions;
    }
    case "grantCovers":
      return grantCovers(input.grant as Grant, tool, (input.target ?? null) as string | null);
    case "addGrant":
      return addGrant(input.grants as Grant[], input.grant as Grant);
    case "grantsFor":
      return grantsFor(
        tool,
        (input.target ?? null) as string | null,
        (input.annotations ?? {}) as ToolAnnotations,
        (input.shell as string | undefined) ?? "bash",
      );
    case "givenBeside":
      return givenBeside(input.args as Record<string, unknown>, (input.target as string | undefined) ?? null) ?? null;
    case "targetFromArgs":
      return targetFromArgs(input.args as Record<string, unknown>);
    case "pathsFromArgs":
      return pathsFromArgs(input.args as Record<string, unknown>);
    case "pathRule": {
      const args = input.args as Record<string, unknown>;
      const paths = input.connected ? pathsSent(sentArgs(args, input.parameters as Record<string, ToolParameter>)) : pathsFromArgs(args);
      const rules = [{ id: "r", effect: "deny" as const, kind: "path" as const, value: String(input.rule) }];
      return decide({ mode: "auto", tool: "tool", paths, rules }).decision;
    }
    case "missingTarget":
      return missingTarget(input.args as Record<string, unknown>, input.required as string[]);
    case "refusal":
      return refusalFor(tool, input.verdict as Verdict);
    case "denied":
      return deniedByUser(tool);
    case "commandReadOnly":
      return commandReadOnly((input.command ?? null) as string | null, (input.shell as string | undefined) ?? "bash");
    case "ruleCovers":
      return pathCovers(ruleIn(input.root as string | null, String(input.rule)), String(input.path), input.exact === true);
    case "typedRules":
      return typedRules(input.kind as "path" | "command" | "site" | "tool", String(input.text));
    case "rulesInWorktree": {
      const effect = input.effect as "allow" | "deny";
      const held = rulePaths(input.root as string, { effect, value: String(input.rule) }).map((value) => ({ effect, kind: "path" as const, value }));
      return rulesInWorktree(held, String(input.worktree), input.root as string).map((rule) => rule.value);
    }
    case "commandNamesBlocked": {
      const text = (key: string) => input[key] as string | undefined;
      const { named, removed } = pathsInCommand(text("command") ?? "", text("folder"), text("last"), input.elsewhere === true);
      const rule = text("rule") ?? "";
      return named.some((path) => namesPath(rule, path)) || removed.some((path) => holdsPath(rule, path));
    }
    case "modeNote":
      return modeChangeNote(input.previous as PermissionMode | undefined, input.current as PermissionMode);
    case "runsOnHost":
      return "outsideSandbox" in sandboxOptions(input.mode as string, (input.place ?? undefined) as CommandSandbox | undefined, input.outside === true);
    default:
      throw new Error(`unknown permissions op ${input.op}`);
  }
}

/** Registers the turn's tools as bare stubs, so `availableTools` returns exactly the list the fixture records. */
function stubTools(tools: StubTool[]): void {
  resetRegistry();
  registerTools(tools.map((tool) => ({ ...tool, description: "", parameters: {}, run: async () => "" }) as unknown as ToolSpec));
}

function runSystem(input: Fixture): string {
  stubTools(input.tools as StubTool[]);
  const date = vi.spyOn(Date.prototype, "toLocaleDateString").mockReturnValue(text(input, "date"));
  try {
    return buildSystemPrompt(
      input.settings as AppSettings,
      input.mode as PromptMode,
      input.environment as ToolEnvironment,
      (input.memory ?? null) as ProjectMemory | null,
      (input.skills ?? []) as InstalledSkill[],
      typeof input.model === "string" ? input.model : undefined,
    );
  } finally {
    date.mockRestore();
    resetRegistry();
  }
}

function runPrompts(input: Fixture): unknown {
  switch (input.op) {
    case "system":
      return runSystem(input);
    case "time": {
      const time = vi.spyOn(Date.prototype, "toLocaleTimeString").mockReturnValue(text(input, "time"));
      try {
        return currentTimeNote();
      } finally {
        time.mockRestore();
      }
    }
    case "project":
      return buildProjectPrompt(text(input, "root"));
    case "voice":
      return buildVoicePrompt(input.searchEnabled as boolean, input.cues as string[], input.instructions as string | undefined);
    case "voiceSearch":
      return text(input, "text").split("\n")[0].match(VOICE_SEARCH_MARKER)?.[1] ?? null;
    default:
      throw new Error(`unknown prompts op ${input.op}`);
  }
}

function runProfile(input: Fixture): unknown {
  return promptProfileFor(
    text(input, "model"),
    (input.instance ?? null) as Pick<ProviderInstance, "kind" | "promptProfile"> | null,
    (input.listed ?? null) as Pick<ProviderModel, "id" | "contextLength"> | null,
  );
}

function runEffort(input: Fixture): unknown {
  const allowMaxInChat = input.allowMaxInChat as boolean;
  switch (input.op) {
    case "effective":
      return effectiveEffort({
        asked: text(input, "asked") as EffortLevel,
        mode: text(input, "mode") as AppMode,
        allowMaxInChat,
        canThink: input.canThink as boolean | null,
        supported: (input.supported ?? null) as PickedEffort[] | null,
        slowBlocksThinking: input.slowBlocksThinking as boolean,
      });
    case "next":
      return nextEffort(text(input, "level") as EffortLevel, { mode: text(input, "mode") as AppMode, allowMaxInChat });
    case "clamp":
      return clampEffort(text(input, "level") as PickedEffort, input.supported as PickedEffort[]);
    case "supported":
      return supportedEfforts(input.listed as string[] | null);
    case "wire":
      return effortOnWire(text(input, "level") as PickedEffort, input.listed as string[] | null);
    case "allowed":
      return allowedEfforts(text(input, "mode") as AppMode, allowMaxInChat);
    case "budget":
      return localBudget(text(input, "level") as EffortLevel, input.numCtx as number);
    case "legacy":
      return effortFromLegacy(input.value) ?? null;
    default:
      throw new Error(`unknown effort op ${input.op}`);
  }
}

function runImageReference(input: Fixture): unknown {
  switch (input.op) {
    case "index":
      return imageIndex(input.images as TrackedImage[]);
    case "strength":
      return referenceStrength(input.hasReference as boolean, (input.explicit as number | null) ?? undefined) ?? null;
    default:
      throw new Error(`unknown imageReference op ${input.op}`);
  }
}

function runSubagentWorktree(input: Fixture): unknown {
  const enabled = input.enabled === true;
  switch (input.op) {
    case "offered": {
      const definition: ToolDefinition = {
        type: "function",
        function: { name: "run_subagent", description: "", parameters: { type: "object", properties: { task: { type: "string", description: "" } }, required: ["task"] } },
      };
      return "worktree" in offerWorktree(definition, enabled).function.parameters.properties;
    }
    case "wants":
      return wantsWorktree(input.args as Record<string, unknown>, enabled);
    case "note":
      return worktreeNote(input.branch as string);
    default:
      throw new Error(`unknown subagentWorktree op ${input.op}`);
  }
}

function runSoundText(input: Fixture): unknown {
  const message = input.message as Message;
  return input.op === "wire" ? toWireMessage(message, true).content : renderTranscript([message]);
}

function runVideoHandle(input: Fixture): unknown {
  const vision = input.vision === true;
  switch (input.op) {
    case "line":
      return videoHandleLine({ hash: "", ...(input.video as Omit<TrackedVideo, "hash">) }, vision);
    case "wire": {
      const messages = input.messages as Message[];
      return toWireMessage(messages[input.index as number], vision, false, trackVideos(messages)).content;
    }
    default:
      throw new Error(`unknown videoHandle op ${input.op}`);
  }
}

/** Parses the text whole, then in two parts at every code-point split, and requires the same answer. */
function runPartialArgs(input: Fixture): unknown {
  const raw = text(input, "raw");
  const whole = new PartialArgsScanner().update(raw);
  const points = Array.from(raw);
  for (let i = 1; i < points.length; i++) {
    const scanner = new PartialArgsScanner();
    scanner.update(points.slice(0, i).join(""));
    expect(scanner.update(raw), `split at ${i}`).toEqual(whole);
  }
  return whole;
}

type FixtureCall = { name: string; annotations?: ToolAnnotations; group?: string; arguments?: unknown };

/** The groups runCalls forms, read off which calls are in flight together. Every call of a group starts at once
 * when the limit is as wide as the reply. */
async function callGroups(calls: FixtureCall[]): Promise<{ parallel: boolean; calls: number[] }[]> {
  const groups: { parallel: boolean; calls: number[] }[] = [];
  const laneOf = (call: FixtureCall) => callLane(call.name, call.annotations ?? {}, call.group, call.arguments);
  let running = 0;
  await runCalls(
    calls.map((call, index) => ({ ...call, index })),
    {
      laneOf,
      run: async (call) => {
        if (running === 0) groups.push({ parallel: laneOf(call) !== null, calls: [] });
        groups[groups.length - 1].calls.push(call.index);
        running += 1;
        await Promise.resolve();
        running -= 1;
      },
      stopped: () => false,
      limit: Math.max(1, calls.length),
    },
  );
  return groups;
}

function runParallelCalls(input: Fixture): unknown {
  switch (input.op) {
    case "runsInParallel":
      return runsInParallel(text(input, "name"), (input.annotations ?? {}) as ToolAnnotations, input.group as string | undefined);
    case "groups":
      return callGroups(input.calls as FixtureCall[]);
    case "limit":
      return MAX_PARALLEL_TOOLS;
    default:
      throw new Error(`unknown parallelCalls op ${input.op}`);
  }
}

type FitMessage = { role: string; content: string; thinking?: string; images?: string[]; tool_calls?: unknown[] };

function runContextFit(input: Fixture): unknown {
  switch (input.op) {
    case "charsPerToken":
      return charsPerToken(input.checkpoint as { tokens: number; chars: number } | null);
    case "ratioFor": {
      for (const checkpoint of (input.learn ?? []) as { tokens: number; chars: number }[]) {
        learnRatio(text(input, "model"), checkpoint);
      }
      return ratioFor(text(input, "model"));
    }
    case "windowFilled":
      return windowFilled(input.used as number, input.window as number | null);
    case "readOverflow":
      return readOverflow(text(input, "text"));
    case "shrinkText":
      return shrinkText(text(input, "text"), input.keep as number);
    case "keepToolResults":
      return keepToolResults(input.results as string[]);
    case "fitWire": {
      const wire = structuredClone(input.wire) as FitMessage[];
      const result = fitWire(wire, input.budget as number, input.toolChars as number, input.turnStart as number);
      const kept = wire.map(({ role, content, thinking }) => (thinking === undefined ? { role, content } : { role, content, thinking }));
      return { ...result, wire: kept };
    }
    default:
      throw new Error(`unknown contextFit op ${input.op}`);
  }
}

function runRetry(input: Fixture): unknown {
  switch (input.op) {
    case "classify":
      return classifyTurnError(text(input, "text"));
    case "isTransient":
      return isTransient(input.kind as TurnErrorKind);
    default:
      throw new Error(`unknown retry op ${input.op}`);
  }
}

/** The Rust port is handed the page and the strings, so each is checked against what the window would send. */
function runEngineFailure(input: Fixture): unknown {
  const language = text(input, "language");
  expect(text(input, "page")).toBe(errorPage(language));
  for (const [key, value] of Object.entries(input.strings as Record<string, string>)) expect(value).toBe(translate(language, key));
  vi.stubGlobal("document", { documentElement: { lang: language } });
  try {
    const error = input.error as string | GatewayError;
    return engineFailure(failureOf(typeof error === "string" ? { message: error } : error), { markdown: true });
  } finally {
    vi.unstubAllGlobals();
  }
}

function run(file: string, input: Fixture): unknown {
  switch (file) {
    case "engineFailure":
      return runEngineFailure(input);
    case "contextFit":
      return runContextFit(input);
    case "toolGrammar":
      return toolGrammar(input.definitions as ToolDefinition[]);
    case "autoContinue":
      return autoContinueWindow(input.cut as OutOfContextInfo | undefined, input.next as number | null);
    case "retry":
      return runRetry(input);
    case "parallelCalls":
      return runParallelCalls(input);
    case "partialArgs":
      return runPartialArgs(input);
    case "imageReference":
      return runImageReference(input);
    case "projectFiles":
      return renderProjectFiles(input.files as ProjectFiles, input.canSearch as boolean);
    case "videoHandle":
      return runVideoHandle(input);
    case "soundText":
      return runSoundText(input);
    case "subagentWorktree":
      return runSubagentWorktree(input);
    case "effort":
      return runEffort(input);
    case "toolParsing":
      return runToolParsing(input);
    case "repetition":
      return runRepetition(input);
    case "announcement":
      return announcesAction(text(input, "text"));
    case "commandRules":
      return runCommandRules(input);
    case "permissions":
      return runPermissions(input);
    case "prompts":
      return runPrompts(input);
    case "promptProfile":
      return runProfile(input);
    case "subagentTier": {
      const tiers = input.tiers as Record<string, string>;
      const settings = { subagentModelWeak: tiers.weak, subagentModelMedium: tiers.medium, subagentModelStrong: tiers.strong };
      return subagentModel(settings, (input.tier as SubagentTier | null) ?? undefined, input.parent as string);
    }
    case "auxJob":
      return auxJobModel(input.auxModel as string, (input.placement as AuxPlacement | null) ?? null, input.weakTier as string, input.active as string);
    default:
      throw new Error(`no runner for ${file}`);
  }
}

for (const file of fs.readdirSync(FIXTURE_DIR).filter((name) => name.endsWith(".json")).sort()) {
  const golden = JSON.parse(fs.readFileSync(path.join(FIXTURE_DIR, file), "utf8")) as Golden;
  describe(`agent fixtures: ${golden.area}/${file}`, () => {
    for (const fixture of golden.cases) {
      it(fixture.name, async () => {
        expect(await run(file.replace(/\.json$/, ""), fixture.input)).toEqual(fixture.expected);
      });
    }
  });
}
