import { imageIndex, trackImages } from "../images/imageTracker";
import { loadSegmentCounts, trackVideos, videoHandleLine, VIDEO_GUIDANCE, type TrackedVideo } from "../tools/video";
import { videoRefOf } from "../chat/videoRef";
import { isSound, soundText } from "../chat/soundRef";

/** How the answer shows a picture; the chat draws the token as the picture itself. */
const IMAGE_PLACEMENT =
  "To show a picture in your answer, write {image}img_1|Short title{image} on a line of its own, with the picture's ID and a title of a few words. A web picture works the same way: {image}https://example.org/photo.jpg|Short title{image}, but only with an address you saw in a page you read with read_url in this conversation. Never guess or build an image address from memory: it will not load. To find one, search, read a page that shows the picture and take the address from its ![…](…) link.";
import { PartialArgsScanner } from "./partialArgs";
import {
  KEEP_ALIVE,
  beginLlamaWork,
  contextSizeFor,
  getModelInfo,
  growContext,
  limitContextSize,
  nextContextSize,
  REPLY_HEADROOM_TOKENS,
  gpuShareFor,
  hasCapability,
  knownCapability,
  isLoadedAt,
  mergeMetrics,
  tokenRate,
  needsTextModeTools,
  grammarRefused,
  noteEngineStart,
  noteGrammarRefused,
  llamaIsBusy,
  onLlamaWork,
  peekContextSize,
  readMetrics,
  recalledCapabilities,
} from "../llama";
import { chatEndpoint, draggyRef, isAux, isRemote, providerOf, scopeToTarget } from "../ai/providers";
import type { DraggyRef, ProviderState } from "../ai/providers";
import type { GenerationMetrics } from "../llama";
import { buildSystemPrompt, currentTimeNote } from "../prompts";
import { loadProjectMemory } from "../project/load";
import { loadAutoMemory } from "../project/autoMemory";
import { filesWindow, loadProjectFiles, renderProjectFiles } from "../project/projectFiles";
import {
  describeSkills,
  loadSingleSkill,
  loadSkills,
  loadedSkillIds,
  renderInvokedSkills,
  renderLoadedSkills,
  renderSkill,
  skillInvocations,
} from "../skills/skills";
import { recordSkillUsage } from "../skills/skillDoctor";
import type { LoadedSkill } from "../types";
import type { SamplingValues } from "../ai/sampling";
import { renderMemory } from "../project/memory";
import { renderCompactionBlock } from "./compaction";
import type { LiveTurn } from "./liveTurn";
import { measureBreakdown } from "./contextBreakdown";
import { colibriEngine, toolLoopLimit } from "../slowMode";
import { effectiveEffort, effortOnWire, isThinking, localBudget, supportedEfforts, type EffectiveEffort } from "../ai/effort";
import type { PromptParts } from "./contextBreakdown";
import {
  FileStreamingArgsReader,
  MAX_TOOL_LOOPS,
  STREAM_UI_INTERVAL_MS,
  TOOL_CLOSER_RE,
  TOOL_MARKER_OVERLAP,
  TOOL_MARKER_RE,
  detectToolCall,
  extractThought,
  THINK_CLOSER_RE,
  THINK_TAG_RE,
  parseToolCall,
  stripThought,
  stripToolSyntax,
} from "../toolParsing";

import { WORK_RECAP_HEADING, buildResumeMessage, describeCompletedWork, joinContinuation, stripWorkRecap } from "./resume";
import { detectRepetition } from "./repetition";
import { stoppedReplyNote } from "./stoppedReply";
import { DRAFT_ID } from "./turnHistory";
import { callLane, runCalls } from "./parallelCalls";
import { announcesAction } from "./announcement";
import { ggufModelName } from "../ai/engineAdapter";
import { engineFailure, engineUnreachable } from "../ai/engineErrors";
import { failureOf, readFailure, sseToLlamaChunks, toLlamaMessages } from "../ai/llamaStream";
import type { GatewayError, GatewayRetry, PromptProgress, ToolArguments } from "../ai/llamaStream";
import { TransientError, isTransientStatus, openStream, withRetries } from "./retry";
import {
  annotationsFor,
  destinationOf,
  parametersFor,
  requiredFor,
  availableTools,
  describeDeferredTools,
  describeToolsForPrompt,
  fileChange,
  runTool,
  toolDefinitions,
  toolGroup,
  withoutTools,
} from "../tools/registry";
import { sentArgs } from "../tools/mcpSchema";
import type { CommandSandbox, SubagentOutcome, SubagentRequest, ToolContext, ToolDefinition, ToolEnvironment, ToolGroup } from "../tools/registry";
import { capNestedSteps, capSummary, childTask, offerTier, offerWorktree, subagentModel, subagentSlots, subagentTurnCap, worktreeNote } from "../tools/subagent";
import { loadedToolNames } from "../tools/toolSearch";
import { takeSubagentMessages, trackSubagent } from "./subagentStop";
import {
  chooseChannel,
  looksLikeCall,
  readRepair,
  repairPrompt,
  repairSchema,
  MAX_UNREADABLE_PASSES,
  unreadableArguments,
} from "./toolChannel";
import type { RepairedCall } from "./toolChannel";
import {
  addGrant,
  ASKED_EVERY_TIME,
  decide,
  deniedByUser,
  nobodyToAsk,
  refusalFor,
  grantsFor,
  givenBeside,
  targetFromArgs,
  declaredArgs,
  pathsFromArgs,
  pathsSent,
  missingTarget,
  modeChangeNote,
} from "./permissions";
import { outsideSandbox, pathCovers, pathsInCommand } from "./commandPaths";
import { rulesInWorktree, withoutBlockedFiles } from "./permissionRules";
import type { Grant } from "./permissions";
import { smartVerdict, type Rater } from "./smart";
import { narrowPermission, type AgentTurn } from "../chat/agentPolicy";
import { describeEdit, describePlan, samePlan, settlePlan } from "../plan/plan";
import type { PlanItem } from "../plan/plan";
import {
  loggedFetch,
  logLlamaInference,
  logLlamaMetrics,
  logStreamChunk,
  logAgentStep,
  logToolCall,
  logRendererEvent,
  logRendererOnce, logSwallow, newCorrelationId, swallowed } from "../logger";
import { generateId, isBinary, safeJsonParse } from "../utils";
import { raceAbort } from "./abortRace";
import { describeEnded, inputFor, isHarmlessInput } from "../tools/tasks";
import { cancelRun, completeRun, detachRun, gatherNudge, loopLimit, prepareWire, resumeRunSession, withoutFooter } from "../research/session";
import { followUpInstruction, holdsFinishedRun } from "../research/command";
import { pagesRead, WebMarks } from "../research/webMarks";
import { toolGrammar } from "./toolGrammar";
import { callsText, ContextOverflowError, FALLBACK_CHARS_PER_TOKEN, fitWire, keepToolResults, learnRatio, ratioFor, readOverflow, windowFilled } from "./contextFit";
import { charsPerTokenOf } from "./tokenCount";
import { canContinueStop, type HookDecision } from "./hooks";
import type { HookRunner } from "./hookRunner";
import type {
  ApprovalAnswer,
  CompactionState,
  Message,
  PermissionMode,
  ReplyEnding,
  SearchStep,
  SubagentStepState,
  TurnSettings,
  UserQuestion,
  UserReply,
} from "../types";
import { uiFill, uiText } from "../i18n";
import { NO_SANDBOX } from "../app/sandbox";

// Re-exported for the screens that warm the model with the same value.
export { KEEP_ALIVE };

const IMAGE_EXTENSIONS = ["png", "jpg", "jpeg", "gif", "webp", "bmp"];

interface LlamaToolCall {
  id?: string;
  function: { name: string; arguments: ToolArguments };
}

interface LlamaChunk {
  message?: {
    content?: string;
    thinking?: string;
    tool_calls?: LlamaToolCall[];
    streaming_tool_calls?: { id?: string; name: string; argsString: string }[];
    tool_call_deltas?: { id?: string; function?: { name?: string; arguments?: string } }[];
  };
  done?: boolean;
  done_reason?: string;
  error?: GatewayError;
  retry?: GatewayRetry;
  provider_state?: ProviderState;
  prompt_eval_count?: number;
  eval_count?: number;
  prompt_eval_duration?: number;
  eval_duration?: number;
  total_duration?: number;
}

export interface WireMessage {
  role: "system" | "user" | "assistant" | "tool";
  content: string;
  /** An earlier reply's reasoning, sent back so the model keeps reasoning. */
  thinking?: string;
  images?: string[];
  tool_calls?: LlamaToolCall[];
  tool_call_id?: string;
  tool_name?: string;
  provider_state?: ProviderState;
  draggy_ref?: DraggyRef;
  /** Kept when a long chat is squeezed into the window: the folded part's record and what a start hook said. Never sent. */
  pinned?: boolean;
}

/** Pictures tools may hand the model in one turn, video frames included. */
export const MAX_TURN_IMAGES = 24;

/** Stamped tail notes by message id, so past user turns stay identical across turns. */
const userTailNotes = new Map<string, string>();

/** The mode each chat's last turn ran in, so the next turn can say when the user switched. */
const lastModes = new Map<string, PermissionMode>();

export function resetTailNotesForTests() {
  userTailNotes.clear();
  lastModes.clear();
}

export function recordSentMode(chatId: string, mode: PermissionMode) {
  lastModes.set(chatId, mode);
}

/** The note for a mode switch since this chat's last sent turn. Only a sent turn records its mode. */
function modeNoteFor(request: TurnInput): string | null {
  const mode = request.permission?.mode;
  if (!mode || !request.chatId || request.isContinuation) return null;
  return modeChangeNote(lastModes.get(request.chatId), mode);
}

/** Heads the tool output a past reply worked from, carried so a later turn can still use it. */
const TOOL_RESULTS_HEADING = "[Tool results this reply used]";

/** Characters of earlier tool work kept per reply; the same text each turn keeps the cache prefix. */
const HISTORY_WORK_BUDGET = 800;

/** Steps that hold a result worth remembering; a bare "searching" label says nothing. */
const HISTORY_WORK_STEPS = new Set<string>(["command", "run_code", "create_file", "image", "video", "results", "library", "reading", "loaded", "scanned"]);

/** `keepThinking` sends a reply's reasoning back with it. With reasoning dropped from history,
 * Laguna wrote none at all; kept, it wrote 400 characters. */
export function toWireMessage(
  message: Message,
  allowImages: boolean,
  keepThinking = false,
  videos: TrackedVideo[] = trackVideos([message]),
  videoTools = true,
): WireMessage {
  let content = message.content || "";
  const images: string[] = [];

  for (const attachment of message.attachments || []) {
    const extension = attachment.name.split(".").pop()?.toLowerCase() || "";
    const isImage =
      attachment.type.startsWith("image/") || IMAGE_EXTENSIONS.includes(extension);

    if (isImage && allowImages) {
      const base64 = (
        attachment.content.includes(",")
          ? attachment.content.slice(attachment.content.indexOf(",") + 1)
          : attachment.content
      ).trim();

      // Sending empty data makes the model reject the whole request with an
      // opaque error, so say plainly that the image could not be read instead.
      if (base64) {
        images.push(base64);
      } else {
        content += `

[Attached image: ${attachment.name}. The image data could not be read, so it was not sent.]`;
      }
    } else if (isImage) {
      content += `\n\n[Attached image: ${attachment.name}. This model cannot read images, so describe the limitation instead of guessing its contents.]`;
    } else if (attachment.type.startsWith("video/")) {
      const ref = videoRefOf(attachment);
      const video = ref && videos.find((known) => known.hash === ref.hash);
      content += video ? `\n\n${videoHandleLine(video, allowImages, videoTools)}` : `\n\n[Attached video: ${attachment.name}. It could not be read.]`;
    } else if (isSound(attachment)) {
      content += `\n\n${soundText(attachment)}`;
    } else if (!isBinary(attachment.content)) {
      content += `\n\n--- ATTACHED FILE: ${attachment.name} ---\n${attachment.content}\n--- END ATTACHED FILE ---`;
    } else {
      content += `\n\n[Attached Binary File: ${attachment.name}]`;
    }
  }

  // Without this the next answer takes the cut-off words for the whole reply, or for an open request it returns to.
  if (message.role === "assistant" && message.stopped) content += `\n\n${stoppedReplyNote(message)}`;

  // Tool results live only in the steps, so without this a later turn cannot see what a script printed or a search found.
  if (message.role === "assistant") {
    const work = describeCompletedWork(
      (message.steps ?? []).filter((step) => HISTORY_WORK_STEPS.has(step.type)),
      HISTORY_WORK_BUDGET,
    );
    if (work) content += `

${WORK_RECAP_HEADING}
${work}`;
    const results = message.toolResults ?? [];
    if (results.length > 0) content += `\n\n${TOOL_RESULTS_HEADING}\n${results.join("\n\n")}`;
  }

  // Thinking read from between tags is in the text already, so it goes back there and not a second time.
  const inText = (thought: string) => THINK_TAG_RE.test(message.content || "") && message.content.includes(thought);
  const thinking =
    keepThinking && message.role === "assistant"
      ? (message.steps ?? [])
          .filter((step) => step.type === "thinking" && step.content.trim() && !inText(step.content))
          .map((step) => step.content)
          .join("\n\n")
      : "";

  return {
    role: message.role,
    content: content.trim() || " ",
    ...(thinking ? { thinking } : {}),
    ...(images.length > 0 ? { images } : {}),
    ...(message.provider_state && !signsThinking(message.provider_state) ? { provider_state: message.provider_state } : {}),
  };
}

// Signed thinking binds the exact request it answered, which later turns rewrite, so the API refuses it there.
// Only the turn under way replays it; a thread id of an account stays.
function signsThinking(tagged: ProviderState): boolean {
  const state = tagged.state as { blocks?: unknown } | null;
  return Array.isArray(state?.blocks);
}

/** The texts of a wire the engine's tokenizer can count: the tool definitions, then each message's words,
 * reasoning and tool calls. Images are not text, so they take the ratio these give. */
export function wireTexts(messages: WireMessage[], toolsText: string): string[] {
  return [toolsText, ...messages.flatMap((message) => [message.content, message.thinking ?? "", callsText(message)])];
}

/** `toolChars` is the tool definitions sent with every request: thousands of tokens the window needs
 * room for, and the reason a small chat could land just over a bucket and be refused. */
export function estimateChars(messages: WireMessage[], toolChars = 0): number {
  return toolChars + messages.reduce(
    (total, message) =>
      total +
      message.content.length +
      (message.thinking?.length || 0) +
      callsText(message).length +
      (message.images?.length || 0) * 4000,
    0,
  );
}

/** Times a pass cut off by the window is grown or fitted and asked again before the turn gives up. */
const MAX_FIT_RETRIES = 4;

const STOPPED = "The subagent was stopped.";

export interface AgentSeed {
  content: string;
  textContent: string;
  steps: SearchStep[];
  /** The tool output the cut-off reply had gathered, sent back whole rather than as a summary. */
  toolResults?: string[];
}

export interface AgentRequest {
  model: string;
  settings: TurnSettings;
  environment: ToolEnvironment;
  messages: Message[];
  isContinuation?: boolean;
  seed?: AgentSeed | null;
  /** The older part of this conversation, already folded into notes. */
  compaction?: CompactionState | null;
  /** Which workspace this turn belongs to, and which conversation in it. */
  workspaceId?: string;
  chatId?: string;
  /** Created where the user pressed send, so the renderer, main and engine lines share it. */
  correlationId?: string;
  /** How much this turn may do on its own, and what the user has already allowed. Left out, the
   * turn runs unguarded, which is what a plain chat with no folder of its own has always done. */
  permission?: { mode: PermissionMode; grants?: Grant[]; rules?: import("../types").PermissionRule[] };
  /** A file-defined agent for this turn: its tool names and a mode it can only lower. */
  agent?: AgentTurn | null;
  /** What the model counted for this very prompt, measured just before, and the wire it was for.
   * The context meter starts from it instead of an estimate. */
  contextBase?: { tokens: number; chars: number } | null;
  /** An interrupted research run this turn carries on, from the state saved in draggy.db. */
  resumeResearchRunId?: string;
  /** The chat has No limits on: the prompt leaves Draggy's own content rules out. */
  noLimits?: boolean;
  /** The chat's sampling preset, sent as top-level request fields. */
  sampling?: SamplingValues;
  /** The reader draws the marks that say which page a statement comes from. Without it the model is not asked for any. */
  webMarks?: boolean;
  signal: AbortSignal;
}

export interface ApprovalRequest {
  id: string;
  tool: string;
  target: string | null;
  /** Why this needs an answer, in the permission engine's words. */
  reason: string;
}

export interface AgentPatch {
  content: string;
  textContent: string;
  steps: SearchStep[];
}

/** The numbers behind a reply cut by the context limit, shown to the user and used to size the retry. */
export interface OutOfContextInfo {
  loaded: number;
  modelMax: number | null;
  used: number;
  canGrow: boolean;
}

export interface AgentHost {
  t: (key: string) => string;
  onPatch: (patch: AgentPatch) => void;
  onSteps: (steps: SearchStep[]) => void;
  /** What the SessionStart hooks said, kept with the reply so later turns are told it too. */
  onStartContext?: (context: string) => void;
  /** What the model reads back from a call that finished, kept with the reply even when the turn is stopped. */
  onToolResult?: (result: string) => void;
  onOutOfContext: (outOfContext: boolean, info?: OutOfContextInfo) => void;
  onMetrics?: (metrics: GenerationMetrics | null) => void;
  /** Puts a call to the user and waits. Without it a turn that needs an answer has no one to ask,
   * and the call is refused rather than run unasked. */
  requestApproval?: (request: ApprovalRequest) => Promise<ApprovalAnswer>;
  /** Nobody answers here, as in a routine: every request comes back as a no at once. */
  unattended?: boolean;
  /** Smart mode: rates one part of a sandboxed command with the local risk model. Without it every such command is
   * asked about. */
  rateCommand?: Rater;
  /** The same for a question the model asks; null when the user dismisses it. */
  requestAnswer?: (question: UserQuestion) => Promise<UserReply | null>;
  /** A permission the user wants kept for this workspace, not just this task. */
  onGrant?: (grant: Grant) => void;
  /** Where a plan the model writes goes, and where the live one comes from. */
  onPlan?: (items: PlanItem[]) => void;
  getPlan?: () => PlanItem[] | null;
  /** The budget check, asked again before each child run starts, since a child spends on the same account. */
  checkBudget?: (model: string) => Promise<string | null>;
  /** Why the turn must stop before another pass through `model`, given what it has spent so far and not saved, one
   * entry per model, or null to go on. */
  passBudget?: (model: string, spent: readonly GenerationMetrics[]) => Promise<string | null>;
  /** What a child on another model than this turn's spent, so it is priced and capped as that model. */
  onChildMetrics?: (metrics: GenerationMetrics) => void;
  /** A child run starts on this model; the function it returns is called when the child ends. */
  onChildRun?: (model: string) => () => void;
  /** Speed and context as the turn runs, a few times a second. */
  onLive?: (live: LiveTurn) => void;
  /** Notes the user typed while the turn ran, handed over once each before every model request. */
  takeSteering?: () => string[];
  /** Where commands run now, read before each command so a setup that ends partway through the turn counts at once.
   * Absent keeps the place the turn started with. */
  commandPlace?: () => Promise<CommandSandbox | undefined>;
  /** The project's mode as it is now. A stricter one than the turn started with holds from the next call. */
  permissionMode?: () => PermissionMode | undefined;
  /** Resolves when the sandbox setup that is running ends. */
  sandboxSettled?: () => Promise<void>;
  /** Runs the sandbox setup the user chose on a command's card, and resolves when it ends. */
  setUpSandbox?: () => Promise<void>;
  /** Runs the hooks for an event, `child` naming the subagent that made the call. Only a deny result changes the turn.
   * Absent means no hooks. */
  runHooks?: HookRunner["runHooks"];
  /** SessionStart runs before a chat's first model call; Stop runs at the final answer and may send the model back.
   * Both belong to the user's own turn, so a subagent runs neither. */
  runLifecycleHook?: (event: "SessionStart" | "Stop", stopHookActive: boolean) => Promise<HookDecision>;
}

export interface AgentResult {
  content: string;
  textContent: string;
  steps: SearchStep[];
  metrics: GenerationMetrics | null;
  outOfContext: boolean;
  loops: number;
  exhausted: boolean;
  aborted: boolean;
  /** How many times the model reached for each tool, refused calls included. */
  toolCalls: Record<string, number>;
  /** How the reply ended short of an answer; absent when it did not. */
  ending?: ReplyEnding;
  /** The last state the provider handed back, stored on the reply for its next turn. */
  providerState?: ProviderState;
  /** This turn's tool output, cut to fit, for the reply to carry into later turns. */
  toolResults?: string[];
  /** The budget's words when the turn stopped between passes because it reached a limit. */
  budgetStop?: string;
}

interface SubagentWaiter {
  readOnly: boolean;
  /** The limit this child was queued under, so a later setting change does not reshape its wait. */
  limit: number;
  start: () => void;
}

/** Child runs in order. Read-only ones overlap up to the limit; an edit child waits for the rest and runs alone. */
const subagentWaiters: SubagentWaiter[] = [];
let subagentRunning = 0;
let subagentEditing = false;

function pumpSubagents() {
  while (subagentWaiters.length > 0) {
    const next = subagentWaiters[0];
    const blocked = subagentEditing || subagentRunning >= next.limit || (!next.readOnly && subagentRunning > 0);
    if (blocked) return;
    subagentWaiters.shift();
    subagentRunning += 1;
    if (!next.readOnly) subagentEditing = true;
    next.start();
  }
}

/** Resolves with a release function once a slot is free, or null when the parent is stopped first. */
export function acquireSubagent(readOnly: boolean, limit: number, signal?: AbortSignal): Promise<(() => void) | null> {
  return new Promise((resolve) => {
    if (signal?.aborted) return resolve(null);
    const waiter: SubagentWaiter = {
      readOnly,
      limit,
      start: () => {
        signal?.removeEventListener("abort", onAbort);
        resolve(() => {
          subagentRunning -= 1;
          if (!readOnly) subagentEditing = false;
          pumpSubagents();
        });
      },
    };
    const onAbort = () => {
      const index = subagentWaiters.indexOf(waiter);
      if (index === -1) return;
      subagentWaiters.splice(index, 1);
      resolve(null);
      pumpSubagents();
    };
    signal?.addEventListener("abort", onAbort, { once: true });
    subagentWaiters.push(waiter);
    pumpSubagents();
  });
}

const EXHAUSTED_MESSAGE =
  "I apologize, but I reached the maximum number of search steps without finding a definitive final answer.";


/** What a tool call answers when the user stops the turn first. */
const CANCELLED_RESULT = "Tool execution cancelled.";

const ACT_ON_ANNOUNCEMENT =
  "You said what you would do next but did not do it. Make that tool call now, or if you have finished, give your final answer.";

export type TurnInput = Pick<
  AgentRequest,
  "model" | "settings" | "environment" | "messages" | "isContinuation" | "seed" | "compaction" | "workspaceId" | "correlationId" | "agent" | "chatId" | "permission" | "noLimits"
>;

/** Everything a turn sends before the model says a word: the prompt, the tools, the wire. Shared
 * with the context meter, so what it measures is exactly what a turn would send. */
export interface PreparedTurn {
  info: Awaited<ReturnType<typeof getModelInfo>>;
  nativeTools: boolean;
  nativeVision: boolean;
  /** Null while nobody knows whether the model thinks: it is then treated as one that may. */
  canThink: boolean | null;
  nativeThinking: boolean;
  /** The level asked for, and the one the turn actually sends after the model and mode limits. */
  effort: EffectiveEffort;
  /** The model is a colibri one whose plan predicts under 3 tokens per second. */
  slow: boolean;
  /** Served by a colibri engine, whose replies feed the speed history. */
  colibri: boolean;
  cleanStream: boolean;
  /** The declarations once this turn's own steps have loaded more tools through tool_search. */
  definitionsAfter: (steps: SearchStep[]) => ToolDefinition[];
  promptParts: PromptParts;
  wire: WireMessage[];
  /** The skill this message started with a slash command, once it has loaded. */
  invokedSkill: { id: string; name: string } | null;
  /** All of them, in the order typed; `invokedSkill` is the first. */
  invokedSkills: Array<{ id: string; name: string }>;
}

export async function prepareTurn(request: TurnInput): Promise<PreparedTurn> {
  const { model, messages } = request;

  const info = await getModelInfo(model);

  // A model that cannot call tools is given none, and one that cannot think is not asked to: the
  // composer shows both as off. A probe that got no answer proves nothing, so an unknown model is
  // left as it was asked for.
  const cannotUseTools = needsTextModeTools(info);
  const settings: TurnSettings = {
    ...request.settings,
    ...(cannotUseTools ? { webMode: "off" as const } : {}),
  };
  const sized = {
    ...request.environment,
    compactTools: (info?.promptProfile ?? "compact") === "compact",
    vision: hasCapability(info, "vision"),
    hasVideos: trackVideos(messages).length > 0,
    // An agent that names its tools gets exactly those, so none of them waits behind tool_search.
    deferToolsAbove: request.agent?.tools ? 0 : settings.toolSearchThreshold,
    loadedTools: loadedToolNames(messages.flatMap((message) => message.steps ?? [])),
  };
  const withResearch = {
    ...sized,
    researchModelStart: settings.researchModelStart !== false,
    researchMaxDepth: settings.researchMaxDepth,
    memory: settings.memoryEnabled !== false,
  };
  const environment = cannotUseTools ? withoutTools(withResearch) : withResearch;

  // A failed probe proves nothing, so what the model said last time stands in. A provider's model gets its
  // tools: the gateway asks once more without them where a server refuses.
  const capabilities = info
    ? info.capabilities
    : await recalledCapabilities(model);

  const nativeTools = info
    ? !cannotUseTools
    : isRemote(model) || chooseChannel(capabilities) === "native";
  const nativeVision = hasCapability(info, "vision");
  const canThink = knownCapability(info, "thinking");
  const { colibri, slow } = await colibriEngine(model);
  // The level the turn runs at. Only a model known not to think loses the level asked for.
  const effort = effectiveEffort({
    asked: settings.effort,
    mode: environment.hasFolder ? "code" : "chat",
    allowMaxInChat: settings.allowMaxInChat,
    canThink,
    supported: supportedEfforts(info?.efforts),
    slowBlocksThinking: slow && !settings.slowModelThinking,
  });
  const nativeThinking = isThinking(effort.sent);
  const cleanStream = nativeTools && nativeThinking && canThink === true;

  // Read every turn rather than once: a project whose rules changed halfway
  // through a conversation should be followed from the next message.
  const memory =
    environment.hasFolder && environment.projectRoot && request.workspaceId
      ? await loadProjectMemory(request.workspaceId, environment.projectRoot)
      : null;
  const autoMemory = await loadAutoMemory(request.workspaceId, Boolean(environment.hasFolder && environment.projectRoot), {
    enabled: settings.memoryEnabled !== false,
    proactive: settings.memoryProactive !== false,
    canSave: availableTools(environment).some((spec) => spec.name === "save_memory"),
  });

  const projectFiles = await loadProjectFiles(request.workspaceId, Boolean(environment.hasFolder), () =>
    filesWindow(model, info?.contextLength ?? null, settings.fixedContextSize),
  );

  // A project is Code's; everything else is Chat's, and each side has its own skills switched on.
  const skills = environment.hasSkills
    ? await loadSkills(request.workspaceId || "default", environment.hasFolder ? "code" : "chat")
    : [];

  // "/code-review src/app.ts" loads that skill with the message, as a slash command should.
  const lastMessage = messages[messages.length - 1];
  const invoked =
    !request.isContinuation && lastMessage?.role === "user"
      ? skillInvocations(lastMessage.content, skills)
      : null;

  const alreadyLoaded = new Set(loadedSkillIds(messages, skills));
  const invokedSkillBodies: LoadedSkill[] = [];
  if (invoked) {
    for (const skill of invoked.skills) {
      if (!alreadyLoaded.has(skill.id)) {
        const loadedResult = await loadSingleSkill(request.workspaceId || "default", skill.id);
        if (loadedResult?.success && loadedResult.skill) {
          invokedSkillBodies.push(loadedResult.skill);
        }
      }
    }
  }

  // A skill loaded anywhere in the conversation stays loaded, as its text would if tool results
  // were carried from turn to turn. Switched off since, it is dropped.
  const loadedSkills = await readLoadedSkills(
    request.workspaceId || "default",
    loadedSkillIds(messages, skills),
  );

  for (const body of invokedSkillBodies) {
    if (!loadedSkills.some((skill) => skill.id === body.id)) {
      loadedSkills.push(body);
    }
  }

  const loadedSection = renderLoadedSkills(loadedSkills);

  const systemPrompt = [
    buildSystemPrompt(
      settings,
      { nativeTools, nativeThinking, effort: effort.sent, profile: info?.promptProfile ?? "compact", sceneExample: info?.sceneExample, noLimits: request.noLimits },
      environment,
      memory,
      skills,
      model,
      autoMemory,
      info?.cloud,
    ),
    loadedSection,
    environment.imageReady ? imageIndex(trackImages(messages)) : "",
    environment.imageReady ? IMAGE_PLACEMENT : "",
    environment.hasVideos && environment.vision ? VIDEO_GUIDANCE : "",
    environment.webMode !== "off" && holdsFinishedRun(messages) ? followUpInstruction() : "",
  ]
    .filter(Boolean)
    .join("\n\n");
  const agentTools = request.agent?.tools;
  const declare = (loaded: string[]) =>
    toolDefinitions({ ...environment, loadedTools: [...(environment.loadedTools ?? []), ...loaded] })
      .filter((one) => !agentTools || agentTools.includes(one.function.name))
      .map((one) => offerWorktree(offerTier(one, settings, model), settings.subagentWorktrees === true));
  const definitions = declare([]);

  const prefill = request.isContinuation
    ? (request.seed?.textContent ?? "")
    : "";

  // On a continuation the half-written reply moves to the very end: a model
  // completes a trailing assistant message but starts afresh after a user one.
  const history =
    request.isContinuation &&
    messages.length > 0 &&
    messages[messages.length - 1].role === "assistant"
      ? messages.slice(0, -1)
      : messages;

  // Messages the summary covers are not sent again, unless the summary no
  // longer fits: a record of messages that are gone is worse than nothing.
  const compaction =
    request.compaction && request.compaction.throughIndex < history.length
      ? request.compaction
      : null;

  // A skill offer is for the user to read: it stays in the chat but is never sent.
  const carried = (compaction ? history.slice(compaction.throughIndex) : history).filter((message) => message.notice !== "skill_draft");
  // Only a provider matches turns by these; hashing every attachment each turn would be wasted on the engine.
  const refs = isRemote(model) ? await Promise.all(carried.map(draggyRef)) : [];
  // Ids come from the whole chat so a video keeps its number after compaction drops its first turn.
  const videos = trackVideos(messages);
  await loadSegmentCounts(videos);

  // What the fixed parts of the prompt cost, so the context view can say where
  // the window went rather than only how full it is.
  const memoryChars = memory ? renderMemory(memory).length : 0;
  const skillChars = describeSkills(skills).length;
  const loadedSkillChars = loadedSection.length;
  // A project's files go with every message too, beside the system prompt and not in it.
  const files = projectFiles && renderProjectFiles(projectFiles, environment.libraryReady);
  const catalogueChars = (nativeTools ? 0 : describeToolsForPrompt(environment).length) + describeDeferredTools(environment).length;

  const promptParts: PromptParts = {
    systemChars: Math.max(
      0,
      systemPrompt.length - memoryChars - skillChars - loadedSkillChars - catalogueChars,
    ),
    toolChars: (nativeTools ? JSON.stringify(definitions).length : 0) + catalogueChars,
    memoryChars: memoryChars + (files?.length ?? 0),
    skillChars,
    summaryChars: compaction ? renderCompactionBlock(compaction).length : 0,
    loadedSkillChars,
    loadedSkills: loadedSkills.map((skill) => ({
      id: skill.id,
      name: skill.name,
      chars: renderSkill(skill).length,
    })),
    toolCount: availableTools(environment).length,
    skillCount: skills.filter((skill) => skill.modelInvocable !== false).length,
  };

  // A provider decides for itself what to do with earlier reasoning, and some refuse a request without it.
  const sendsThinkingBack = nativeThinking || isRemote(model);
  const wire: WireMessage[] = [{ role: "system", content: systemPrompt }];
  if (files) wire.push({ role: "user", content: files, pinned: true });
  if (compaction) wire.push({ role: "user", content: renderCompactionBlock(compaction), pinned: true });
  // What a session-start hook said stays word for word, also once the reply it came with is folded into the notes.
  const pushStart = (message?: Message) => message?.startContext && wire.push({ role: "user", content: message.startContext, pinned: true });
  if (compaction) history.slice(0, compaction.throughIndex).forEach(pushStart);
  const messageAt = new Map<number, Message>();
  carried.forEach((message, index) => {
    pushStart(message);
    messageAt.set(wire.length, message);
    wire.push({
      ...toWireMessage(message, nativeVision, sendsThinkingBack, videos, !cannotUseTools),
      ...(refs[index] ? { draggy_ref: refs[index] } : {}),
    });
  });

  // A history entry that cannot be sent as it is would otherwise just be skipped. Ids and roles only.
  const knownCalls = new Set<string>();
  for (const entry of wire) {
    for (const call of entry.tool_calls ?? []) if (call.id) knownCalls.add(call.id);
    if (!["system", "user", "assistant", "tool"].includes(entry.role)) {
      logRendererEvent("renderer.agent", "WARN", "history message with an unknown role", { role: String(entry.role) }, request.correlationId);
    } else if (entry.role === "tool" && !(entry.tool_call_id && knownCalls.has(entry.tool_call_id))) {
      logRendererEvent("renderer.agent", "WARN", "tool result without a call", { hasCallId: Boolean(entry.tool_call_id) }, request.correlationId);
    }
  }

  if (request.isContinuation) {
    if (history !== messages) pushStart(messages[messages.length - 1]);
    // Tool results only ever existed inside the turn that was cut off, so what
    // was actually done has to be rebuilt from the steps that survived.
    const resume = buildResumeMessage(request.seed?.steps ?? []);
    const seedResults = request.seed?.toolResults ?? [];
    const gathered = seedResults.length > 0 ? `\n\n${TOOL_RESULTS_HEADING}\n${seedResults.join("\n\n")}` : "";
    if (resume || gathered) wire.push({ role: "user", content: `${resume ?? ""}${gathered}`.trim() });

    // Hosted models refuse a request that ends on an assistant message, so the partial reply goes before the note.
    const tailPrefill = !isRemote(model);
    if (prefill && !tailPrefill) wire.push({ role: "assistant", content: prefill });

    wire.push({
      role: "user",
      content:
        "Your previous reply was cut off. Carry straight on from the exact character it stopped at, even if that is in the middle of a word or a sentence. Write only what comes next: no greeting, no preamble, no repetition of what you already wrote, and no repeating work you already finished.",
    });

    if (prefill && tailPrefill) {
      wire.push({ role: "assistant", content: prefill });
    }
  }

  const invokedSkills = (invoked?.skills ?? []).filter((one) => loadedSkills.some((skill) => skill.id === one.id));
  const invokedSkill = invokedSkills[0] ?? null;

  const lastUserIndex = wire.map((entry) => entry.role).lastIndexOf("user");

  // Past turns keep their time note on the local engine so the KV cache prefix stays identical across turns.
  const preservePastNotes = !isRemote(model);

  for (let i = 0; i < wire.length; i++) {
    const entry = wire[i];
    if (entry.role !== "user") continue;
    const key = messageAt.get(i)?.id || String(i);
    const isLast = i === lastUserIndex;

    // A draft is only measured, and the next one may say something else, so its note is not kept.
    const keepsNote = preservePastNotes && key !== DRAFT_ID;

    let tail = keepsNote ? userTailNotes.get(key) : undefined;
    if (!tail && isLast) {
      const skillPart = invoked && invokedSkill ? `\n\n${renderInvokedSkills(invokedSkills, invoked.request)}` : "";
      const modeNote = modeNoteFor(request);
      tail = `${skillPart}${modeNote ? `\n\n${modeNote}` : ""}\n\n${currentTimeNote()}`;
      if (keepsNote) userTailNotes.set(key, tail);
    }
    if (tail) {
      wire[i] = { ...wire[i], content: `${wire[i].content}${tail}` };
    }
  }

  return {
    info,
    nativeTools,
    nativeVision,
    canThink,
    nativeThinking,
    effort,
    slow,
    colibri,
    cleanStream,
    definitionsAfter: (steps) => declare(loadedToolNames(steps)),
    promptParts,
    wire,
    invokedSkill: invokedSkill ? { id: invokedSkill.id, name: invokedSkill.name } : null,
    invokedSkills: invokedSkills.map((one) => ({ id: one.id, name: one.name })),
  };
}

/** The instructions of the skills a conversation loaded, skipping any that can no longer be read. */
async function readLoadedSkills(workspaceId: string, ids: string[]): Promise<LoadedSkill[]> {
  if (ids.length === 0) return [];

  const results = await Promise.all(
    ids.map((id) =>
      window.draggy?.skills?.read(workspaceId, id, { enabledOnly: true }).catch(swallowed("agent", "the main process already logged this call")),
    ),
  );

  return results.flatMap((result) => (result?.success && result.skill ? [result.skill] : []));
}

export interface ContextMeasurement {
  /** What the model counted for the prompt: exact, not estimated. */
  tokens: number;
  /** The size of the wire it was counted for, to tell how much has been added since. */
  chars: number;
  window: number;
  parts: PromptParts;
}

/** How many tokens the model reads for this turn, asked of the model itself: a one-token reply to
 * the exact prompt a turn would send. Null whenever asking would cost a reply anything. */
export async function measureTurn(
  input: TurnInput,
  options: { signal: AbortSignal; allowLoad: boolean },
): Promise<ContextMeasurement | null> {
  if (isRemote(input.model) || isAux(input.model) || llamaIsBusy()) return null;

  const turn = await prepareTurn(input);
  const definitions = turn.definitionsAfter([]);
  const toolsText = turn.nativeTools ? JSON.stringify(definitions) : "";
  const chars = estimateChars(turn.wire, toolsText.length);
  const promptTokens = Math.ceil(chars / (await charsPerTokenOf(input.model, wireTexts(turn.wire, toolsText), options.signal)));

  // A user-fixed window overrides the automatic bucket; null means let Draggy choose.
  const maxContext = turn.info?.contextLength ?? null;
  const fixedContext = input.settings.fixedContextSize ?? null;

  // A look that may not load the model must not grow the window either, or a later turn reloads.
  const numCtx = options.allowLoad
    ? contextSizeFor(input.model, promptTokens, maxContext, fixedContext)
    : peekContextSize(input.model, promptTokens, maxContext, fixedContext);

  if (!options.allowLoad && (await isLoadedAt(input.model, numCtx)) !== true) return null;
  if (options.signal.aborted || llamaIsBusy()) return null;

  if (options.allowLoad && typeof window !== "undefined" && window.draggy?.gguf) {
    const warmStart = await window.draggy.gguf.start({
      modelPath: ggufModelName(input.model),
      contextSize: numCtx,
      exactContext: typeof fixedContext === "number",
    });
    if (!warmStart?.success && !warmStart?.alreadyRunning) return null;
    noteEngineStart(input.model, warmStart);
  }

  // Gives way the moment a reply starts. What it evaluated stays cached, so that reply loses nothing.
  const controller = new AbortController();
  const abort = () => controller.abort();
  options.signal.addEventListener("abort", abort);
  const stopWatching = onLlamaWork(() => {
    if (llamaIsBusy()) controller.abort();
  });

  try {
    const response = await loggedFetch(chatEndpoint(input.model), {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({
        model: ggufModelName(input.model),
        stream: false,
        max_tokens: 1,
        messages: toLlamaMessages(turn.wire, input.model),
        ...(!isRemote(input.model) ? { cache_prompt: true } : {}),
        ...(turn.nativeTools ? { tools: definitions } : {}),
      }),
      signal: controller.signal,
    });
    if (!response.ok) return null;

    const body = safeJsonParse<{ usage?: { prompt_tokens?: number } }>(await response.text());
    const tokens = Number(body?.usage?.prompt_tokens) || 0;
    return tokens > 0 ? { tokens, chars, window: numCtx, parts: turn.promptParts } : null;
  } catch (error) {
    logSwallow("agent", error, "prompt token count unavailable");
    return null;
  } finally {
    stopWatching();
    options.signal.removeEventListener("abort", abort);
  }
}

/** Designs whose template has the thinking switch behind the last message. In others it stands at the top of the prompt,
 * and turning it for one question would make the engine read the whole chat twice. */
const THINKING_SWITCH_LAST = /^qwen3/;

interface AskedAtEnd {
  text: string;
  promptTokens: number;
  responseTokens: number;
  responseMs: number;
}

/** Sends one small request. It gives way the moment a reply starts. */
async function askOnce(model: string, body: Record<string, unknown>, signal: AbortSignal): Promise<AskedAtEnd | null> {
  const controller = new AbortController();
  const abort = () => controller.abort();
  signal.addEventListener("abort", abort);
  const stopWatching = onLlamaWork(() => {
    if (llamaIsBusy()) controller.abort();
  });
  try {
    const response = await loggedFetch(chatEndpoint(model), {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ model: ggufModelName(model), stream: false, temperature: 0, ...body }),
      signal: controller.signal,
    });
    if (!response.ok) return null;
    const answer = safeJsonParse<{
      choices?: { message?: { content?: string | null; tool_calls?: unknown[] } }[];
      usage?: { prompt_tokens?: number; completion_tokens?: number };
      timings?: { predicted_ms?: number };
    }>(await response.text());
    const reply = answer?.choices?.[0]?.message;
    return {
      // A reply that calls a tool is no answer to the question, and nothing here runs one.
      text: reply?.tool_calls?.length ? "" : (reply?.content ?? ""),
      promptTokens: Number(answer?.usage?.prompt_tokens) || 0,
      responseTokens: Number(answer?.usage?.completion_tokens) || 0,
      responseMs: Number(answer?.timings?.predicted_ms) || 0,
    };
  } finally {
    stopWatching();
    signal.removeEventListener("abort", abort);
  }
}

/** The same question to a server of the person's own, which may also hold one prompt. It stands where the next message
 * will, so what the server reads for it is what that message needs read anyway. */
export async function askAtServerChatEnd(input: TurnInput, question: string, maxTokens: number, signal: AbortSignal): Promise<AskedAtEnd | null> {
  const { model } = input;
  if (!isRemote(model) || llamaIsBusy()) return null;
  const turn = await prepareTurn({ ...input, messages: [...input.messages, { id: DRAFT_ID, role: "user", content: question }] });
  const switchLast = THINKING_SWITCH_LAST.test(ggufModelName(model).split("/").pop()!.toLowerCase());
  const level = turn.effort.sent;
  const thinks = turn.nativeThinking && (turn.canThink === true || level !== "auto");
  if (turn.colibri || (thinks && !switchLast) || signal.aborted || llamaIsBusy()) return null;
  const maxContext = turn.info?.contextLength ?? null;
  return askOnce(
    model,
    {
      max_tokens: maxTokens,
      // Ollama loads a model again for another window.
      options: { num_ctx: contextSizeFor(model, 0, maxContext), num_predict: maxTokens },
      messages: toLlamaMessages([...turn.wire.slice(0, -1), { role: "user", content: question }], model),
      ...(turn.canThink !== false && (level === "off" || switchLast) ? { think: false, chat_template_kwargs: { enable_thinking: false } } : {}),
      // As the chat sends them, since a server that hears that none may be called can leave them out and read it all again.
      ...(turn.nativeTools ? { tools: turn.definitionsAfter([]) } : {}),
      draggy_once: true,
    },
    signal,
  );
}

/** One question at the end of the chat's own prompt: the engine keeps one, and after another it would read the chat again.
 * `start` begins the reply, or a small model greets and calls tools. Null whenever asking would hold up a reply. */
export async function askAtChatEnd(
  input: TurnInput,
  question: string,
  start: string,
  maxTokens: number,
  signal: AbortSignal,
): Promise<AskedAtEnd | null> {
  if (isRemote(input.model) || isAux(input.model) || llamaIsBusy()) return null;
  const turn = await prepareTurn(input);
  const design = turn.info?.architecture;
  if (!design || turn.colibri || (turn.nativeThinking && !THINKING_SWITCH_LAST.test(design))) return null;
  const definitions = turn.definitionsAfter([]);
  const wire: WireMessage[] = [...turn.wire, { role: "user", content: question }, { role: "assistant", content: start }];
  const chars = estimateChars(wire, turn.nativeTools ? JSON.stringify(definitions).length : 0);
  const numCtx = peekContextSize(
    input.model,
    Math.ceil(chars / FALLBACK_CHARS_PER_TOKEN) + maxTokens,
    turn.info?.contextLength ?? null,
    input.settings.fixedContextSize ?? null,
  );
  if ((await isLoadedAt(input.model, numCtx)) !== true || signal.aborted || llamaIsBusy()) return null;

  const asked = await askOnce(
    input.model,
    {
      max_tokens: maxTokens,
      messages: toLlamaMessages(wire, input.model),
      cache_prompt: true,
      stop: ['"', "\n"],
      // A model cannot think in front of a reply that has begun.
      ...(turn.canThink !== false ? { think: false, chat_template_kwargs: { enable_thinking: false } } : {}),
      // The tools stay in the prompt, where the engine has read them, and none may be called.
      ...(turn.nativeTools ? { tools: definitions, parallel_tool_calls: true, tool_choice: "none" } : {}),
    },
    signal,
  );
  return asked && { ...asked, text: asked.text.startsWith(start) ? asked.text.slice(start.length) : asked.text };
}

/** How often the speed line and the meter hear from a running turn. */
const LIVE_INTERVAL_MS = 250;

export async function runAgentTurn(request: AgentRequest, host: AgentHost): Promise<AgentResult> {
  const end = beginLlamaWork(request.model);
  let context: ToolContext | undefined;
  try {
    const result = await runTurn(request, host, (made) => (context = made));
    // Stop skips the end of the loop, so a run still open is cancelled here.
    if (result.aborted && context) await cancelRun(context);
    return result;
  } catch (error) {
    // A failed turn is not the user's choice: the run is let go as it stands, so it can be resumed.
    if (context) {
      const settle = request.signal.aborted ? cancelRun : detachRun;
      await settle(context).catch(swallowed("agent", "the turn error is rethrown below"));
    }
    throw error;
  } finally {
    end();
  }
}

async function runTurn(
  request: AgentRequest,
  host: AgentHost,
  onContext?: (context: ToolContext) => void,
): Promise<AgentResult> {
  const { model, settings, environment, signal } = request;
  // One id for every pass and tool round-trip in this turn, so its log lines join back together.
  const correlationId = request.correlationId ?? newCorrelationId();

  const agentTools = request.agent?.tools;
  const startMode: PermissionMode = narrowPermission(request.permission?.mode ?? "auto", request.agent?.permissions);
  const currentMode = () => narrowPermission(startMode, host.permissionMode?.());
  const steps: SearchStep[] = [...(request.seed?.steps ?? [])];

  logAgentStep(
    "turn_start",
    {
      model,
      mode: startMode,
      hasProjectRoot: Boolean(environment.projectRoot),
      initialSteps: steps.length,
    },
    correlationId,
  );

  const syncSteps = () => host.onSteps([...steps]);

  // Rows for calls the model is still writing. The first real step after them takes their place.
  const liveStepIds = new Set<string>();
  const dropLive = (): boolean => {
    if (liveStepIds.size === 0) return false;
    for (let i = steps.length - 1; i >= 0; i--) {
      if (liveStepIds.has(steps[i].id)) steps.splice(i, 1);
    }
    liveStepIds.clear();
    return true;
  };

  const dropOldestLive = () => {
    const index = steps.findIndex((entry) => liveStepIds.has(entry.id));
    if (index === -1) return;
    liveStepIds.delete(steps[index].id);
    steps.splice(index, 1);
  };

  // A real step replaces the oldest live row, so a call never shows two rows. Prose and reasoning clear all.
  const CLEARS_ALL_LIVE = new Set(["text", "thinking", "loading", "steer", "tool_call"]);
  const pushStep = (step: SearchStep) => {
    if (CLEARS_ALL_LIVE.has(step.type)) dropLive();
    else dropOldestLive();
    steps.push({ ...step, startedAt: step.startedAt ?? Date.now() });
    syncSteps();
  };

  const patchStep = (id: string, patch: Partial<SearchStep>) => {
    const index = steps.findIndex((entry) => entry.id === id);
    const prev = steps[index];
    // The verbose view shows how long each step took.
    const took = patch.isComplete && prev && !prev.isComplete && prev.startedAt ? { tookMs: Date.now() - prev.startedAt } : {};
    if (index !== -1) steps[index] = { ...prev, ...patch, ...took };
    else logRendererOnce("agent.patch-missing", "renderer.agent", "WARN", "step patch target missing", { stepId: id, fields: Object.keys(patch).join(",") });
  };

  const dropStep = (id: string) => {
    const index = steps.findIndex((entry) => entry.id === id);
    if (index !== -1) steps.splice(index, 1);
  };

  const finishIncompleteSteps = () => {
    let changed = dropLive();
    for (let i = steps.length - 1; i >= 0; i--) {
      if (!steps[i].isComplete) {
        if (steps[i].type === "loading") {
          steps.splice(i, 1);
        } else {
          steps[i] = { ...steps[i], isComplete: true };
        }
        changed = true;
      }
    }
    if (changed) syncSteps();
  };

  let imagesThisTurn = 0;
  const webMarks = request.webMarks ? new WebMarks(pagesRead([...request.messages, { steps: request.seed?.steps }])) : undefined;
  const ask = host.requestAnswer;
  const toolContext: ToolContext = {
    t: host.t,
    settings,
    workspaceId: request.workspaceId,
    chatId: request.chatId,
    permissionMode: startMode,
    correlationId,
    projectRoot: environment.projectRoot,
    environment,
    // The model knows what it just wrote, so a plan it sets itself is not an
    // edit to be told about on the next pass.
    onPlan: (items) => {
      lastSeenPlan = items;
      host.onPlan?.(items);
    },
    // Stopping a child alone leaves the parent's prompts open, so its stop dismisses the question.
    askUser: ask && ((question) => raceAbort(signal, () => ask(question), null)),
    pushStep,
    patchStep,
    findStep: (predicate) => steps.find(predicate),
    syncSteps,
    newId: generateId,
    attachImage: (base64) => {
      // A looping model could otherwise flood the window with frames.
      if (!toolContext.vision || imagesThisTurn >= MAX_TURN_IMAGES) return false;
      imagesThisTurn++;
      pendingImages.push(base64);
      return true;
    },

    webMarks,
    signal,
    memo: new Map<string, unknown>(),
  };

  /** Pictures tools produced during this pass, sent after their results since a tool message
   * cannot carry one. */
  const pendingImages: string[] = [];
  const flushImages = () => {
    if (pendingImages.length === 0) return;
    wire.push({ role: "user", content: "Image from the tool result above.", images: pendingImages.splice(0) });
  };

  /** The plan as the model last saw it, so only the user's edits are reported. */
  let lastSeenPlan: PlanItem[] | null = null;

  let grants: Grant[] = [...(request.permission?.grants ?? [])];
  const rules = request.permission?.rules ?? [];

  /** For the statistics page: which tools this turn reached for, and how often. */
  const toolCalls: Record<string, number> = {};

  // Queue state is module-wide, so every chat shares the slots; the limit comes from this turn's settings.
  /** Child runs started by this parent turn, checked against the per-turn cap. */
  let subagentsStarted = 0;
  /** The budget note that stops a child run, or null to let it run. */
  const childBudget = async (childModel: string) =>
    host.checkBudget ? host.checkBudget(childModel).catch(swallowed("agent", "an unreadable budget never blocks a child run", null)) : null;
  const spawnChild = async (asked: SubagentRequest): Promise<SubagentOutcome> => {
    // Plan mode changes nothing, so a child asked to edit still starts there, with read-only tools.
    const plan = currentMode() === "plan";
    const child = plan ? { ...asked, allowEdits: false, worktree: false } : asked;
    const turnCap = subagentTurnCap(settings.subagentTurnLimit);
    if (subagentsStarted >= turnCap) {
      return { summary: `TOOL ERROR (run_subagent): this turn already started ${turnCap} subagents, so this one was not started.`, toolCount: 0, status: "failed" };
    }
    // A child never gets tools the parent chat lacks right now. The request is refused, so the model knows it.
    const openHere = new Set(availableTools(environment).map((spec) => spec.group));
    const lacking = child.groups.filter((group) => !openHere.has(group));
    if (lacking.length > 0) {
      return { summary: `TOOL ERROR (run_subagent): this chat has no ${lacking.join(" or ")} tools enabled right now, so the subagent was not started. Ask again without them.`, toolCount: 0, status: "failed" };
    }
    // Every shell tool can change files, so a read-only child would run without the commands its task needs.
    if (!child.allowEdits && child.groups.includes("shell")) {
      const advice = plan
        ? "plan mode runs no commands, so the subagent was not started. Ask again without shell."
        : "shell needs allow_edits: true, so the subagent was not started. Ask again with it, or without shell.";
      return { summary: `TOOL ERROR (run_subagent): ${advice}`, toolCount: 0, status: "failed" };
    }
    const childModel = subagentModel(settings, child.tier, model);
    // Counted before the wait, so children asked for together cannot pass the cap; given back when refused.
    subagentsStarted += 1;
    const overBudget = await childBudget(childModel);
    if (overBudget) {
      subagentsStarted -= 1;
      return { summary: `TOOL ERROR (run_subagent): ${overBudget} The subagent was not started.`, toolCount: 0, status: "failed" };
    }
    const childGroups = environment.allowedGroups
      ? child.groups.filter((group) => environment.allowedGroups?.includes(group))
      : child.groups;
    if (childGroups.length === 0) {
      subagentsStarted -= 1;
      return { summary: "None of the tool groups asked for are open in this turn, so the subagent did not run.", toolCount: 0, status: "failed" };
    }
    // The step appears at once as queued, so the user sees a waiting child and can stop it.
    const stepId = generateId();
    let current: SubagentStepState = {
      task: child.task,
      label: child.label,
      status: "queued",
      readOnly: !child.allowEdits,
      toolCount: 0,
      steps: [],
    };
    pushStep({ id: stepId, type: "subagent", content: child.label, subagent: current, isComplete: false });
    const publish = (patch: Partial<SubagentStepState>) => {
      // A summary only comes with the final update, so long outputs inside the child are cut once, when it ends.
      current = { ...current, ...patch, ...(patch.summary === undefined ? {} : { steps: capNestedSteps(current.steps) }) };
      patchStep(stepId, { subagent: current });
      syncSteps();
    };
    const slots = subagentSlots(isRemote(childModel), settings.subagentConcurrency);
    const own = trackSubagent(stepId, signal);
    try {
      const release = await acquireSubagent(!child.allowEdits, slots, own.signal);
      if (!release) {
        const outcome: SubagentOutcome = { summary: "The subagent was stopped before it started.", toolCount: 0, status: "stopped" };
        publish({ status: "stopped", summary: outcome.summary });
        patchStep(stepId, { isComplete: true });
        syncSteps();
        return outcome;
      }
      publish({ status: "running" });
      const ended = host.onChildRun?.(childModel);
      try {
        return await runChild(child, childGroups, stepId, publish, childModel, own.signal);
      } finally {
        release();
        ended?.();
      }
    } finally {
      own.done();
    }
  };

  const runChild = async (
    child: SubagentRequest,
    childGroups: ToolGroup[],
    stepId: string,
    publish: (patch: Partial<SubagentStepState>) => void,
    childModel: string,
    childSignal: AbortSignal,
  ): Promise<SubagentOutcome> => {
    // A child asked to work apart gets a task project in a worktree of its own, locked to it while it runs.
    let place: { workspaceId: string; root: string; branch: string } | null = null;
    if (child.worktree) {
      const made = await (window.draggy?.worktree?.create(request.workspaceId ?? "", child.label, stepId) ??
        Promise.resolve({ success: false }))
        .catch((error: unknown) => ({ success: false, error: error instanceof Error ? error.message : String(error) }));
      if (!made.success || !("workspace" in made) || !made.workspace || !made.task) {
        const outcome: SubagentOutcome = {
          summary: `TOOL ERROR (run_subagent): the subagent's worktree could not be made: ${("error" in made && made.error) || "unknown error"}`,
          toolCount: 0,
          status: "failed",
        };
        publish({ status: "failed", summary: outcome.summary });
        patchStep(stepId, { isComplete: true });
        syncSteps();
        return outcome;
      }
      place = { workspaceId: made.workspace.id, root: made.task.path, branch: made.task.branch };
    }
    const childEnvironment: ToolEnvironment = {
      ...environment,
      ...(place ? { projectRoot: place.root } : {}),
      subagentDepth: 1,
      browserAbsence: undefined,
      readOnlyTools: child.allowEdits ? environment.readOnlyTools : true,
      allowedGroups: childGroups,
    };
    /** Steps of the child's finished turns, kept above the one running now. */
    let earlier: SearchStep[] = [];
    const parentBudget = host.passBudget;
    const childHost: AgentHost = {
      t: host.t,
      onPatch: () => undefined,
      onSteps: (childSteps) => publish({ steps: [...earlier, ...childSteps] }),
      onOutOfContext: () => undefined,
      requestApproval: host.requestApproval,
      unattended: host.unattended,
      rateCommand: host.rateCommand,
      requestAnswer: host.requestAnswer,
      commandPlace: host.commandPlace,
      permissionMode: host.permissionMode,
      // A hook that guards a tool guards it here too, or handing the work to a child would get around it.
      runHooks: host.runHooks && ((event, name, input, response) => host.runHooks!(event, name, input, response, { cwd: place?.root, signal: childSignal })),
      sandboxSettled: host.sandboxSettled,
      setUpSandbox: host.setUpSandbox,
      // A grant the child gets is kept by the parent too, so the parent does not ask again for it.
      onGrant: (grant) => {
        grants = addGrant(grants, grant);
        host.onGrant?.(grant);
      },
      checkBudget: host.checkBudget,
      takeSteering: () => takeSubagentMessages(stepId),
      // The child's passes count with the parent's so far; its own spend joins the parent's only once it ends.
      passBudget: parentBudget && ((sending, spent) => parentBudget(sending, [...(metrics ? [metrics] : []), ...spent.map((own) => ({ ...own, model: childModel }))])),
    };
    let outcome: SubagentOutcome;
    let reply = "";
    /** Set when the budget runs out before the child could answer a message sent to it. */
    let overBudget: string | null = null;
    let toolCount = 0;
    try {
      let conversation: Message[] = [{ id: generateId(), role: "user", content: childTask(child.task, !!childEnvironment.readOnlyTools) }];
      let result: AgentResult;
      for (;;) {
        result = await runAgentTurn(
          {
            model: childModel,
            settings,
            environment: childEnvironment,
            messages: conversation,
            workspaceId: place?.workspaceId ?? request.workspaceId,
            chatId: request.chatId,
            correlationId: newCorrelationId(),
            permission: { mode: currentMode(), grants: [...grants], rules: place ? rulesInWorktree(rules, place.root, environment.projectRoot) : rules },
            seed: null,
            compaction: null,
            contextBase: null,
            sampling: request.sampling,
            signal: childSignal,
          },
          childHost,
        );
        toolCount += Object.values(result.toolCalls).reduce((sum, count) => sum + count, 0);
        // The child's calls count in this turn's statistics too.
        for (const [name, count] of Object.entries(result.toolCalls)) toolCalls[name] = (toolCalls[name] ?? 0) + count;
        // Its tokens count toward usage and the budget: in this turn's on the same model, as their own on another.
        if (result.metrics && childModel !== model && host.onChildMetrics) host.onChildMetrics({ ...result.metrics, model: childModel });
        else if (result.metrics) {
          const merged = mergeMetrics(metrics, result.metrics);
          if (merged) metrics = { ...merged, promptTokens: (metrics?.promptTokens ?? 0) + result.metrics.promptTokens };
        }
        reply = (result.textContent || result.content).trim();
        // The turn's final steps come back on its result, not through onSteps.
        publish({ steps: [...earlier, ...result.steps] });
        // A message sent during the child's last pass arrives after its answer, so the child answers it in one more turn.
        const late = result.aborted || result.budgetStop ? [] : takeSubagentMessages(stepId);
        if (late.length === 0) break;
        earlier = [
          ...earlier,
          ...result.steps,
          ...(reply ? [{ id: generateId(), type: "text" as const, content: reply, isComplete: true }] : []),
          ...late.map((note) => ({ id: generateId(), type: "steer" as const, content: note, isComplete: true })),
        ];
        publish({ steps: earlier });
        // Each extra turn spends on the same account, so it waits on the budget like the child's first.
        overBudget = await childBudget(childModel);
        // Spend this turn has not saved yet counts too, since a new child turn does not price its first pass.
        if (!overBudget && parentBudget && metrics) overBudget = await parentBudget(childModel, [metrics]).catch(swallowed("agent", "an unreadable budget never blocks a child run", null));
        if (overBudget) break;
        conversation = [
          ...conversation,
          { id: generateId(), role: "assistant", content: result.content, textContent: reply, toolResults: result.toolResults, steps: result.steps },
          { id: generateId(), role: "user", content: late.join("\n\n") },
        ];
      }
      const text = capSummary(overBudget ? `${reply}\n\n${overBudget} The subagent did not answer the message sent to it.`.trim() : reply);
      // An empty answer means the model call failed or the child stopped before it wrote anything.
      const status = result.aborted ? "stopped" : text && !result.budgetStop ? "done" : "failed";
      const summary = result.budgetStop ? `The subagent stopped before it finished. ${result.budgetStop}${text ? `\n\n${text}` : ""}` : text || (result.aborted ? STOPPED : "The subagent gave no answer.");
      outcome = { summary: place && status === "done" ? `${summary}\n\n${worktreeNote(place.branch)}` : summary, toolCount, status };
    } catch (error) {
      const message = error instanceof Error ? error.message : String(error);
      // A stop mid-request surfaces as the request's abort error, which is a stop, not a failure.
      outcome = childSignal.aborted
        ? { summary: STOPPED, toolCount, status: "stopped" }
        : { summary: `The subagent failed: ${message}`, toolCount, status: "failed" };
    }
    if (place) await window.draggy?.worktree?.release(place.workspaceId, stepId).catch(swallowed("agent", "a lock left behind is taken over once its process ends"));
    // The parent gets the capped summary; the step keeps the whole answer for the child's own view.
    const whole = outcome.status === "done" && reply !== outcome.summary ? { reply } : {};
    publish({ status: outcome.status, toolCount: outcome.toolCount, summary: outcome.summary, ...whole });
    patchStep(stepId, { isComplete: true });
    syncSteps();
    return outcome;
  };
  toolContext.spawnSubagent = spawnChild;

  /** Every tool call goes through here. A forbidden call returns an ordinary result, because a
   * refused model carries on and a model handed an exception stops. */
  async function runGuardedTool(
    name: string,
    args: Record<string, unknown>,
  ): Promise<string> {
    if (signal.aborted) return CANCELLED_RESULT;
    // An agent file may only narrow the tools; a call to one it left out is refused even if the model names it.
    if (agentTools && !agentTools.includes(name)) {
      return `TOOL ERROR (${name}): the agent "${request.agent?.id}" does not allow this tool.`;
    }
    const pre = await host.runHooks?.("PreToolUse", name, args);
    if (pre?.action === "deny") return pre.message;
    // Stop pressed while the hook ran: the hook was cut short, so it has not allowed anything.
    if (signal.aborted) return CANCELLED_RESULT;
    // A failed hook does not block, so the model is told the call ran without that check.
    if (pre?.action === "error") return `${await runCheckedTool(name, args)}\n\nA PreToolUse hook failed, so this call ran without it: ${pre.message}`;
    return runCheckedTool(name, args);
  }

  async function runCheckedTool(name: string, args: Record<string, unknown>): Promise<string> {
    const mode = currentMode();
    const command = name === "run_command" || name === "request_outside_sandbox";
    let place = command && host.commandPlace ? await host.commandPlace() : environment.commandSandbox;
    if (command && place === "settingUp" && host.sandboxSettled) {
      const waitId = generateId();
      pushStep({ id: waitId, type: "command", content: `${host.t("sandboxWaiting")} \`${String(args.command)}\``, isComplete: false });
      await raceAbort(signal, host.sandboxSettled, undefined);
      patchStep(waitId, { isComplete: true });
      syncSteps();
      if (signal.aborted) return CANCELLED_RESULT;
      place = host.commandPlace ? await host.commandPlace() : place;
    }
    if (command && signal.aborted) return CANCELLED_RESULT;
    if (command && place === undefined && NO_SANDBOX) return "TOOL RESULT (run_command): Commands cannot run here.";
    const placed = place === environment.commandSandbox ? environment : { ...environment, commandSandbox: place };
    // Without a ready sandbox, a command runs on the computer only after the user approves that one command.
    const noSandbox = command && (place === "notSetUp" || place === "failed" || place === "unavailable") ? place : undefined;
    const hostPlace = mode === "auto" || !command ? undefined : (noSandbox ?? (place === "mac" ? place : undefined));
    // Typing into a task is a command in all but name: the user is asked about the text itself.
    const typing = name === "task_input";
    // Control characters can rewrite the line before it runs, so no saved rule covers a text that holds one.
    // eslint-disable-next-line no-control-regex
    const rewrites = typing && /[\x00-\x1f\x7f]/.test(inputFor(args)?.replace(/\r$/, "") ?? "");
    // A direct request to leave a sandbox that is not ready gets the same per-command card, and so does typing.
    // A turn that started in YOLO runs its commands on this computer, so in a stricter mode each one is asked about.
    const leftYolo = command && startMode === "auto" && mode !== "auto";
    const hostFallback =
      leftYolo ||
      hostPlace !== undefined || (mode !== "auto" && (rewrites || ((typing || name === "request_outside_sandbox") && place !== "vm")));
    const asked = { name, args };
    if (noSandbox && name === "run_command") {
      name = "request_outside_sandbox";
      args = { ...args, reason: "The sandbox VM is not available on this computer." };
    }
    toolCalls[name] = (toolCalls[name] ?? 0) + 1;

    // A Mac has no sandbox: run_command runs on the computer there, so it asks like any outside command.
    const annotations = place === "mac" && name === "run_command" ? { ...annotationsFor(name), outsideSandbox: true } : annotationsFor(name);
    const declared = declaredArgs(args, parametersFor(name));
    const target = typing ? (inputFor(args)?.replace(/\r$/, "") ?? null) : targetFromArgs(declared, !!annotations.executes);
    // A relative path is read from the project's folder, so a rule for a full path covers it too.
    const sent = annotations.serverHints ? sentArgs(args, parametersFor(name) ?? {}) : null;
    const paths = sent ? pathsSent(sent, environment.projectRoot) : pathsFromArgs(declared, environment.projectRoot);
    // Without a path the whole project is compared.
    if (name === "git_diff" && paths.length === 0 && environment.projectRoot) paths.push(environment.projectRoot);
    const blockedPaths = rules.filter((rule) => rule.effect === "deny" && rule.kind === "path").map((rule) => rule.value);
    const isCommand = typing || (annotations.executes && declared.command !== undefined);
    // Where the whole project is blocked, a word such as "npm" names nothing in it.
    const wordsFrom = blockedPaths.some((path) => environment.projectRoot && pathCovers(path, environment.projectRoot)) ? undefined : environment.projectRoot;
    let inCommand: string[] = [];
    let removed: string[] = [];
    let unanswered: boolean | undefined = false;
    if (isCommand && target && blockedPaths.length > 0) {
      // A command starts in the folder the last one ended in.
      const last = wordsFrom && request.chatId ? await window.draggy?.commands?.folder?.(request.chatId).catch(swallowed("agent", "a folder nobody knows is checked as any folder", null)) : undefined;
      // The folder is empty before the first command.
      const found = pathsInCommand(target, wordsFrom, last || wordsFrom, typing || last === null);
      // Where the whole project is blocked no folder was given, and the sandbox still has its own path to it.
      const real = (names: string[]) => (wordsFrom ? names : names.flatMap((path) => outsideSandbox(path, environment.projectRoot)));
      inCommand.push(...real(found.named));
      removed = real(found.removed);
    }
    const allowedPaths = rules.filter((rule) => rule.effect === "allow" && rule.kind === "path").map((rule) => rule.value);
    const ledOut = window.draggy?.files?.ledOut;
    let led: string[] = [];
    if (allowedPaths.length > 0 && paths.length > 0 && !annotations.executes && ledOut) {
      // Without an answer a link may lead anywhere, so no Always allow path covers the call.
      led = await ledOut([...paths], allowedPaths).catch(swallowed("agent", "no allowed path counts, so the user is asked", [""]));
      if (signal.aborted) return CANCELLED_RESULT;
    }
    const aliasesOf = window.draggy?.files?.blockedAliases;
    if (blockedPaths.length > 0 && aliasesOf) {
      // Without an answer nothing says the call stays clear of them, so it is refused.
      if (paths.length > 0) paths.push(...(await aliasesOf([...paths], blockedPaths, environment.projectRoot).catch(swallowed("agent", "every blocked path counts as named, so the call is refused", [blockedPaths]))).flat());
      if (signal.aborted) return CANCELLED_RESULT;
    }
    paths.push(...led);
    // A path deep in the arguments, or under a name that only reads like one, may only refuse a call: "Always allow" for
    // its folder says nothing about the target.
    if (sent && target && paths.length > 0 && pathsFromArgs(declared).length === 0) paths.push(target);
    const onDisk = window.draggy?.files?.blockedInCommand;
    if (inCommand.length + removed.length > 0 && onDisk) {
      const reached = await onDisk({ named: inCommand, removed }, blockedPaths, wordsFrom).catch(swallowed("agent", "every blocked path counts as named, so the command is refused", { named: blockedPaths, removed: [], unanswered: true }));
      ({ named: inCommand, removed, unanswered } = reached);
      if (signal.aborted) return CANCELLED_RESULT;
    }
    // The line is read in the shell that runs it: bash in the sandbox VM unless the call names one. On the computer a
    // missing shell is its default, and run_as_admin has the system's own. Neither is known here.
    const named = typeof args.shell === "string" ? args.shell : null;
    const sandboxed = !annotations.outsideSandbox && mode !== "auto";
    const shell = typing || name === "run_as_admin" ? null : (named ?? (sandboxed ? "bash" : null));
    let verdict = decide({ mode, tool: name, annotations, target, grants, rules, paths, named: inCommand, removed, unanswered, shell, hostFallback });
    // A plain y/n or a key press skips the question, but not Plan only or a Never allow rule.
    if (typing && verdict.decision === "ask" && isHarmlessInput(args)) verdict = { decision: "allow", reason: "An answer to a prompt." };
    // Only a command the rules would ask about waits for the risk model.
    if (verdict.rateable) {
      verdict = await smartVerdict(verdict, target, shell, host.rateCommand);
      if (signal.aborted) return CANCELLED_RESULT;
    }
    logRendererEvent("agent.permissions", "DEBUG", "verdict", { tool: name, mode, decision: verdict.decision, concern: verdict.concern }, correlationId);
    const kind = annotations.executes ? ("command" as const) : undefined;
    const findDestination = destinationOf(name);
    let destination: { target: string; others?: boolean } | undefined;
    const agreedContext = () => (destination ? { ...toolContext, approvedDestination: destination.target } : toolContext);
    if (verdict.decision === "allow" && findDestination) {
      const found = await raceAbort(signal, () => findDestination(args, toolContext), { refused: CANCELLED_RESULT });
      if ("refused" in found) return found.refused;
      destination = found;
      if (found.others) verdict = ASKED_EVERY_TIME;
    }

    if (verdict.decision === "allow") {
      const toolStart = performance.now();
      logToolCall(name, "start", args, correlationId);
      try {
        const toolOutput = await raceAbort(
          signal,
          () => runNamed(name, args, placed, agreedContext()),
          CANCELLED_RESULT,
        );
        logToolCall(name, "complete", { durationMs: performance.now() - toolStart }, correlationId);
        const shown = name === "code_search" || name === "repo_map" ? await withoutBlockedFiles(String(toolOutput), rules, environment.projectRoot, aliasesOf) : String(toolOutput);
        return withPostHooks(name, args, shown);
      } catch (err) {
        logToolCall(
          name,
          "error",
          { durationMs: performance.now() - toolStart, error: (err as Error).message },
          correlationId,
        );
        throw err;
      }
    }

    const stepId = generateId();

    if (verdict.decision === "deny") {
      logToolCall(name, "error", { reason: verdict.reason, verdict: "deny" }, correlationId);
      pushStep({
        id: stepId,
        type: "approval",
        content: host.t("toolRefused"),
        isComplete: true,
        answer: "no",
        approval: { id: stepId, tool: name, target, reason: verdict.reason, kind },
      });
      return refusalFor(name, verdict);
    }

    const missing = missingTarget(declared, requiredFor(name));
    if (missing) return `TOOL ERROR (${name}): missing required argument(s): ${missing}.`;

    // Nobody to ask, or the user has already stopped the turn.
    if (!host.requestApproval || signal.aborted) {
      return signal.aborted ? refusalFor(name, verdict) : nobodyToAsk(name);
    }

    if (findDestination && !destination) {
      const found = await raceAbort(signal, () => findDestination(args, toolContext), { refused: refusalFor(name, verdict) });
      if ("refused" in found) return found.refused;
      destination = found;
      if (found.others) verdict = ASKED_EVERY_TIME;
    }
    const shownTarget = destination?.target ?? target;
    // What "always" would remember, shown on the card so the user knows before choosing. No answer covers a later post
    // to somebody else's place.
    const remembered = typing || hostFallback || destination?.others ? [] : grantsFor(name, target, annotations, shell);

    const approval: SearchStep["approval"] = {
      id: stepId,
      tool: name,
      target: shownTarget,
      reason: verdict.reason,
      kind,
      allows: kind || destination?.others ? remembered.map((grant) => grant.target ?? "") : undefined,
      ...(verdict.concern ? { concern: verdict.concern } : {}),
      ...(leftYolo ? { outside: true } : {}),
      ...(hostPlace ? { sandbox: hostPlace, ...(asked.name === "run_command" ? { rerouted: true } : {}) } : {}),
    };
    const change = fileChange(name, args, toolContext);
    // A command line says it all. A commit counts as a command too, and has only its arguments to show.
    const given = typing || change || (kind && target) ? undefined : givenBeside(args, target);
    pushStep({ id: stepId, type: "approval", content: host.t("approvalNeeded"), isComplete: false, approval: { ...approval, ...(change ? { change } : {}), ...(given ? { given } : {}) } });

    logRendererEvent("agent", "INFO", "approval asked", { tool: name, mode }, correlationId);
    const askedAt = performance.now();
    // Stopping a child alone leaves the parent's prompts open, so its stop answers no here.
    const answer = await raceAbort(signal, () => host.requestApproval!({ id: stepId, tool: name, target: shownTarget, reason: verdict.reason }), "no");
    logRendererEvent(
      "agent",
      "INFO",
      "approval answered",
      { tool: name, answer, waitMs: Math.round(performance.now() - askedAt) },
      correlationId,
    );

    // The edit's own step keeps what changed, so the chat does not store it twice.
    patchStep(stepId, { answer, isComplete: true, approval });
    syncSteps();

    if (answer === "no") return host.unattended ? nobodyToAsk(name) : deniedByUser(name);

    // The card's setup button: the command runs in the sandbox once it is ready, else the card asks again.
    if (answer === "sandbox") {
      await raceAbort(signal, async () => host.setUpSandbox?.(), undefined);
      if (signal.aborted) return CANCELLED_RESULT;
      const ready = host.commandPlace ? await host.commandPlace() : place;
      if (signal.aborted) return CANCELLED_RESULT;
      if (ready !== "vm") return runCheckedTool(asked.name, asked.args);
      return withPostHooks("run_command", asked.args, await raceAbort(signal, () => runTool("run_command", asked.args, toolContext, { ...environment, commandSandbox: ready }), CANCELLED_RESULT));
    }

    // "once" leaves nothing behind: the next call of the same tool asks again.
    if (answer === "task" || answer === "workspace") {
      for (const grant of remembered) grants = addGrant(grants, grant);
    }
    if (answer === "workspace") {
      for (const grant of remembered) host.onGrant?.(grant);
    }

    if (hostFallback) {
      // A command meant for the sandbox runs there if it became ready while the card waited.
      const now = asked.name !== "run_command" ? undefined : host.commandPlace ? await host.commandPlace() : place;
      if (signal.aborted) return CANCELLED_RESULT;
      if (now === "vm") return withPostHooks("run_command", asked.args, await raceAbort(signal, () => runTool("run_command", asked.args, toolContext, { ...environment, commandSandbox: now }), CANCELLED_RESULT));
      // The model is not offered this request without a ready sandbox: the yes to this one command is what allows it.
      if (name === "request_outside_sandbox") return withPostHooks(name, args, await raceAbort(signal, () => runTool(name, args, toolContext, { ...environment, commandSandbox: "vm" }), CANCELLED_RESULT));
    }
    return withPostHooks(name, args, await raceAbort(signal, () => runNamed(name, args, placed, agreedContext()), CANCELLED_RESULT));
  }

  /** Runs a tool. A plan is first held against the user's changes, which it may be too old to know. */
  async function runNamed(name: string, args: Record<string, unknown>, place: ToolEnvironment, context: ToolContext): Promise<string> {
    if (name !== "update_plan") return runTool(name, args, context, place);
    const settled = settlePlan(String(args.steps ?? ""), lastSeenPlan, host.getPlan?.() ?? null);
    if ("refusal" in settled) return settled.refusal;
    if (!settled.note) return runTool(name, args, context, place);
    return (await runTool(name, { ...args, steps: settled.steps }, context, place)) + settled.note;
  }

  /** A call's result after its PostToolUse hooks, whether the call was allowed or the user approved it. A deny adds
   * the hook's words. */
  async function withPostHooks(name: string, args: Record<string, unknown>, output: string): Promise<string> {
    const post = await host.runHooks?.("PostToolUse", name, args, output);
    return post?.action === "deny" ? `${output}\n\n${post.message}` : output;
  }

  /** One repair per turn for a malformed call: asked again with a JSON schema, so the sampler
   * can only produce a valid call. Costs one short request. */
  let repairsLeft = 1;

  async function repairCall(
    broken: string,
    definitions: ToolDefinition[],
    abort: AbortSignal,
  ): Promise<RepairedCall> {
    // A repair resends the whole conversation: on a provider that doubles the turn's cost, for calls hosted models rarely break.
    if (repairsLeft <= 0 || isRemote(model)) return {};
    repairsLeft--;

    try {
      const response = await loggedFetch(chatEndpoint(model), {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({
          model: ggufModelName(model),
          stream: false,
          max_tokens: 500,
          response_format: { type: "json_schema", json_schema: { name: "tool_call", schema: repairSchema(definitions) } },
          messages: [
            ...scopeToTarget(wire, model),
            { role: "user", content: repairPrompt(broken) },
          ],
          cache_prompt: true,
          // The limit above has no room for a model that reasons first.
          chat_template_kwargs: { enable_thinking: false },
          thinking_budget_tokens: 0,
        }),
        signal: abort,
      });

      if (!response.ok) return {};

      const body = safeJsonParse<{ choices?: { message?: { content?: string } }[] }>(
        await response.text(),
      );

      return readRepair(body?.choices?.[0]?.message?.content ?? "");
    } catch (error) {
      // A repair that fails leaves the turn exactly as it was: the reply is
      // shown as written, which is what happened before this existed.
      logSwallow("agent", error, "repair pass failed, reply kept as written");
      return {};
    }
  }

  const {
    info,
    nativeTools,
    nativeVision,
    canThink,
    nativeThinking,
    effort,
    slow,
    colibri,
    cleanStream,
    definitionsAfter,
    promptParts,
    wire,
    invokedSkills,
  } = await prepareTurn(request);
  if (request.chatId && request.permission) recordSentMode(request.chatId, request.permission.mode);
  onContext?.(toolContext);
  if (request.resumeResearchRunId) {
    // The saved run state goes with the user's own message, so chat templates that want turns to alternate still take it.
    const resumed = await resumeRunSession(toolContext, request.resumeResearchRunId);
    const asked = wire.findLastIndex((entry) => entry.role === "user");
    if (resumed && asked >= 0) wire[asked] = { ...wire[asked], content: `${wire[asked].content}\n\n${resumed}`.trim() };
    else if (resumed) wire.push({ role: "user", content: resumed });
  }
  toolContext.vision = nativeVision;
  // The tool list was built with these flags, so a call to a tool that needs them is checked against the same ones.
  environment.vision = nativeVision;
  toolContext.images = trackImages(request.messages);
  toolContext.videos = trackVideos(request.messages);
  environment.hasVideos = toolContext.videos.length > 0;
  // tool_search leaves tools loaded in earlier turns out of a word search.
  environment.loadedTools = loadedToolNames(request.messages.flatMap((message) => message.steps ?? []));
  // A parent waits on its subagent, so only a subagent keeps the pass cap; a turn runs until it ends or is stopped.
  const baseLimit = toolLoopLimit(slow, environment.subagentDepth ? MAX_TOOL_LOOPS : Infinity);
  // A research run carries its own call budget, so the cap rises once one starts.
  const currentLimit = () => loopLimit(toolContext, baseLimit);

  let definitions = definitionsAfter([]);
  let toolsText = nativeTools ? JSON.stringify(definitions) : "";
  let toolChars = toolsText.length;
  // With the window on automatic the prompt is held inside it: grown when it can be, else shrunk.
  const autoWindow = settings.fixedContextSize == null && !isRemote(model) && !isAux(model);
  // Wire entries from here on are this turn's own work; the one before is the user's request.
  let turnStart = wire.length;
  // What the tools returned, kept on the reply so later turns see it and not only a recap.
  const turnResults: string[] = [];
  let fitRetries = 0;
  let fitScale = 1;

  // A slash command's skill shows where it loaded, as one the model asked for does.
  for (const invokedSkill of invokedSkills) {
    recordSkillUsage(invokedSkill.id);
    pushStep({
      id: generateId(),
      type: "skill",
      content: `${host.t("usedSkill")} **${invokedSkill.name}**`,
      isComplete: true,
      skill: invokedSkill.id,
    });
  }

  let loopCount = 0;
  let isFinished = false;
  let turnState: ProviderState | undefined;
  // How the last pass ended: with the window full, at the most the model may write at once, or going round in circles.
  let outOfContext = false;
  let outputLimit = false;
  let repeating = false;
  let unreadablePasses = 0;
  // Assigned on the first pass of the loop below, which always runs.
  let numCtx: number;
  let metrics: GenerationMetrics | null = null;

  // Stream chunks stand in for tokens until a pass ends and the engine gives the real counts. Chunks
  // run a little under tokens, so each pass corrects the ratio for the next.
  let contextCheckpoint = request.contextBase ?? null;
  if (contextCheckpoint) learnRatio(model, contextCheckpoint);
  // Characters per token: the engine's own count of the wire when it can give one, else the last real count.
  let wireRatio = ratioFor(model);
  let finishedTokens = 0;
  let tokensPerChunk = 1;
  let liveRate = 0;
  let liveAt = 0;

  const emitLive = (passChunks: number, passStartedAt: number | null, exact = false) => {
    if (!host.onLive) return;
    const now = performance.now();
    if (!exact && now - liveAt < LIVE_INTERVAL_MS) return;
    liveAt = now;

    const streamed = passChunks * tokensPerChunk;
    if (passStartedAt !== null && passChunks > 1 && now > passStartedAt) {
      liveRate = streamed / ((now - passStartedAt) / 1000);
    }

    const wireChars = estimateChars(wire, toolChars);
    // Nothing added since the model last counted: that count still stands exactly.
    const unchanged = contextCheckpoint !== null && passChunks === 0 && wireChars === contextCheckpoint.chars;
    const known = contextCheckpoint
      ? contextCheckpoint.tokens + Math.max(0, wireChars - contextCheckpoint.chars) / wireRatio
      : wireChars / wireRatio;

    host.onLive({
      responseTokens: Math.round(finishedTokens + streamed),
      tokensPerSecond: liveRate,
      contextTokens: Math.round(
        (exact || unchanged) && contextCheckpoint ? contextCheckpoint.tokens : known + streamed,
      ),
      contextExact: (exact || unchanged) && contextCheckpoint !== null,
      contextWindow: numCtx,
      parts: promptParts,
    });
  };


  let fullFinalContent = request.seed?.content ?? "";
  let fullFinalTextContent = request.seed?.textContent ?? "";

  /** Set once reasoning arrives in a field of its own. From then on a tag in this reply is text the model wrote. */
  let thoughtApart = false;

  /** Leaves only the marks whose page says the statement, and keeps the passages on the steps that read the pages. */
  const checkMarks = (text: string, streaming: boolean): string => {
    if (!webMarks) return text;
    const settled = webMarks.settle(text, streaming);
    for (const { id, cited } of steps) {
      const passages = cited && settled.cited[cited.id];
      if (passages && JSON.stringify(passages) !== JSON.stringify(cited.passages)) patchStep(id, { cited: { ...cited, passages } });
    }
    return settled.text;
  };

  /** Trimming is right for a fresh reply and wrong for a continued one: that space is the only
   * thing keeping the joined words apart. Runaway repetition loops are trimmed first. */
  const cleanText = (raw: string, streaming = false): string => {
    const trimmed = stripWorkRecap(detectRepetition(raw).trimmedText);
    const cleaned = checkMarks(cleanStream ? (thoughtApart ? trimmed : stripThought(trimmed)).trim() : stripToolSyntax(trimmed, thoughtApart), streaming);
    if (!cleaned || !request.isContinuation) return cleaned;
    return /^\s/.test(raw) ? " " + cleaned : cleaned;
  };

  const combine = (raw: string, text: string): AgentPatch => ({
    content: fullFinalContent + raw,
    // No separator: a reply cut off mid-word has to be completed, not
    // continued on a new line.
    textContent: joinContinuation(fullFinalTextContent, text),
    steps: [...steps],
  });

  let answerAsked = false;
  let actionAsked = false;
  // Stop hooks that sent the model back this turn, capped by canContinueStop.
  let stopContinues = 0;
  // Text-mode results come back as user turns, so the wire alone cannot say whether a tool ran.
  let toolsRan = false;
  // The first user message of a chat is the chat's first turn; SessionStart output joins its context.
  const firstTurn = !request.isContinuation && request.messages.filter((message) => message.role === "user").length <= 1;
  if (firstTurn && host.runLifecycleHook) {
    const start = await host.runLifecycleHook("SessionStart", false);
    if (start.action === "continue" && start.context) {
      wire.push({ role: "user", content: start.context, pinned: true });
      host.onStartContext?.(start.context);
    }
  }

  while (!isFinished && loopCount < currentLimit()) {
    if (signal.aborted) {
      finishIncompleteSteps();
      host.onPatch(combine("", ""));
      return {
        content: fullFinalContent,
        textContent: fullFinalTextContent,
        steps,
        metrics,
        outOfContext,
        loops: loopCount,
        exhausted: false,
        aborted: true,
        toolCalls,
        toolResults: keepToolResults(turnResults),
      };
    }

    // A tool pass can spend the rest of a budget, so each later pass is priced before it is sent.
    if (loopCount > 0 && metrics && host.passBudget) {
      const budgetStop = await host.passBudget(model, [metrics]).catch(swallowed("agent", "an unreadable budget never stops a turn", null));
      if (signal.aborted) continue;
      if (budgetStop) {
        logAgentStep("budget_stop", { loops: loopCount }, correlationId);
        await detachRun(toolContext);
        finishIncompleteSteps();
        host.onPatch(combine("", ""));
        return {
          content: fullFinalContent,
          textContent: fullFinalTextContent,
          steps,
          metrics,
          outOfContext,
          loops: loopCount,
          exhausted: false,
          aborted: false,
          toolCalls,
          toolResults: keepToolResults(turnResults),
          budgetStop,
        };
      }
    }

    loopCount++;
    // A tool_search earlier in this turn declares what it loaded from this request on.
    definitions = definitionsAfter(steps);
    toolsText = nativeTools ? JSON.stringify(definitions) : "";
    toolChars = toolsText.length;

    /** The plan, if any. First pass it catches the model up, which is also how a resumed task
     * restarts; after that only the user's edits are sent. */
    const livePlan = host.getPlan?.() ?? null;

    if (livePlan && !samePlan(lastSeenPlan ?? [], livePlan)) {
      wire.push({
        role: "user",
        content:
          lastSeenPlan === null ? describePlan(livePlan) : describeEdit(livePlan),
      });
      lastSeenPlan = livePlan;
    }

    // A note typed mid-turn reaches the model at the next request, not after the whole task.
    const steering = host.takeSteering?.() ?? [];
    for (const note of steering) {
      steps.push({ id: generateId(), type: "steer", content: note, isComplete: true });
      wire.push({ role: "user", content: note });
    }
    if (steering.length > 0) host.onSteps([...steps]);

    // Background tasks that ended since the model last looked are reported once, here.
    if (toolContext.chatId) {
      const ended = await window.draggy?.tasks?.takeInbox(toolContext.chatId).catch(swallowed("agent", "the report of ended tasks is retried on the next request", null));
      if (ended?.items && ended.items.length > 0) wire.push({ role: "user", content: describeEnded(ended.items, host.t) });
    }

    // Pages already noted shrink to receipts. The run state rides on each research tool result,
    // not in the system prompt, so the cached prefix survives the run.
    await prepareWire(toolContext, wire);

    const loopController = new AbortController();
    const abortHandler = () => loopController.abort();
    if (signal.aborted) {
      loopController.abort();
    } else {
      signal.addEventListener("abort", abortHandler, { once: true });
    }

    const thinkStepId = generateId();
    let thinkStartTime: number | null = null;
    let thoughtTime: number | null = null;
    let firstTokenAt: number | null = null;

    pushStep({ id: thinkStepId, type: "thinking", content: "", isComplete: false });

    /** Prose from this pass, shown as a step among the tool activity. On the last pass the step is
     * removed and the text becomes the reply. */
    let textStepId: string | null = null;
    /** The file being written this pass, shown while its content streams. */
    let fileStepId: string | null = null;

    // A continued reply is shown whole while it streams: the new words sit in the timeline above
    // the old body, so on their own they would read before the text they carry on from (B2).
    const showText = (raw: string) => {
      if (!raw.trim()) return;
      const value = request.isContinuation ? joinContinuation(fullFinalTextContent, raw) : raw;

      if (textStepId === null) {
        textStepId = generateId();
        pushStep({ id: textStepId, type: "text", content: value, isComplete: false });
        return;
      }

      patchStep(textStepId, { content: value });
    };

    // Recomputed each pass as tool results arrive, and asked of the shared
    // tally: a disagreement with the warm-up costs a full reload.
    // Sized from a real count: four characters a token ran short and overflowed.
    wireRatio = await charsPerTokenOf(model, wireTexts(wire, toolsText), signal);
    const priorCtx = autoWindow ? peekContextSize(model, 0, info?.contextLength ?? null, null) : 0;
    numCtx = contextSizeFor(
      model,
      Math.ceil(estimateChars(wire, toolChars) / wireRatio),
      info?.contextLength ?? null,
      settings.fixedContextSize ?? null,
    );
    if (autoWindow) {
      const budget = Math.floor((numCtx - REPLY_HEADROOM_TOKENS) * wireRatio * fitScale);
      const fitted = fitWire(wire, budget, toolChars, turnStart);
      turnStart -= fitted.dropped;
      if (fitted.changed) logAgentStep("context_fit", { numCtx, budget, dropped: fitted.dropped, fits: fitted.fits }, correlationId);
    }
    // The meter has a figure from the start of each pass, not only once tokens arrive.
    emitLive(0, null);

    // A load is the long silence before the first token, and all it used to
    // show was the typing dots: 15 to 26 s for a 20 GB model on an 8 GB card.
    // The same row goes on to say that the engine reads the prompt.
    let waitStepId: string | null =
      (await isLoadedAt(model, numCtx, typeof settings.fixedContextSize === "number")) === false ? generateId() : null;
    if (waitStepId !== null) {
      pushStep({
        id: waitStepId,
        type: "loading",
        content: host.t("loadingModel").replace("{model}", model),
        isComplete: false,
        model,
        startedAt: Date.now(),
      });
    }

    // A provider's retry is a wait like a load, so it shows as one, counting down to the next attempt.
    let retryStepId: string | null = null;
    const endRetry = () => {
      if (retryStepId === null) return;
      dropStep(retryStepId);
      retryStepId = null;
      syncSteps();
    };
    const endWait = () => {
      if (waitStepId === null) return;
      dropStep(waitStepId);
      waitStepId = null;
      syncSteps();
    };
    const doneLoading = () => {
      endRetry();
      endWait();
    };
    const showPrompt = (prompt: PromptProgress) => {
      if (signal.aborted) return;
      endRetry();
      if (waitStepId !== null) {
        patchStep(waitStepId, { prompt });
      } else {
        waitStepId = generateId();
        pushStep({ id: waitStepId, type: "loading", content: host.t("readingPrompt"), isComplete: false, prompt });
      }
      syncSteps();
    };
    const showRetry = ({ attempt, of, retryAfterMs }: GatewayRetry) => {
      const retry = { attempt, of, until: Date.now() + retryAfterMs };
      // What the wait was for is gone.
      endWait();
      if (retryStepId !== null) {
        patchStep(retryStepId, { retry });
      } else {
        retryStepId = generateId();
        pushStep({ id: retryStepId, type: "loading", content: "", isComplete: false, retry });
      }
      syncSteps();
    };

    const requestStart = performance.now();

    logLlamaInference({ model, numCtx, stream: true, nativeThinking, nativeTools }, correlationId);

    try {
      // A provider's model has no file to load; starting the engine for it fails as a missing model. The auxiliary
      // engine starts itself on the request.
      if (typeof window !== "undefined" && window.draggy?.gguf && !isRemote(model) && !isAux(model)) {
        const started = await window.draggy.gguf.start({
          modelPath: ggufModelName(model),
          contextSize: numCtx,
          exactContext: typeof settings.fixedContextSize === "number",
        });
        if (!started?.success && !started?.alreadyRunning) {
          // A bigger window that will not start falls back to the one that did, and the prompt is fitted to it.
          // A smaller window cannot help an engine that could not be installed, and trying again downloads it again.
          if (autoWindow && numCtx > priorCtx && started?.kind !== "engine-missing") {
            limitContextSize(model, priorCtx);
            throw new ContextOverflowError(engineFailure(started, { markdown: true }), null, true);
          }
          throw new Error(engineFailure(started, { markdown: true }));
        }
        noteEngineStart(model, started);
        // An engine left running from before keeps its own window; the prompt is fitted to that one.
        if (autoWindow && started?.contextSize && started.contextSize < numCtx) {
          limitContextSize(model, started.contextSize);
          throw new ContextOverflowError(uiFill("engineWindowServed", { n: started.contextSize }), null, true);
        }
        if (waitStepId !== null) {
          patchStep(waitStepId, { loaded: true });
          syncSteps();
        }
      }

      const thinkingBudget = localBudget(effort.sent, numCtx);
      const level = effort.sent !== "auto" && canThink !== false ? effort.sent : null;
      const llamaMessages = toLlamaMessages(wire, model);
      if (
        effort.sent === "off" &&
        canThink === true &&
        !isRemote(model) &&
        !request.isContinuation &&
        llamaMessages[llamaMessages.length - 1]?.role !== "assistant"
      ) {
        llamaMessages.push({ role: "assistant", content: "Answer:\n" });
      }
      // A text-channel reply is decoded against the tools' grammar; an engine that refuses it gets the old parsing.
      const grammar =
        !nativeTools && !isRemote(model) && !colibri && settings.constrainedToolCalls !== false && !grammarRefused(model)
          ? toolGrammar(definitions)
          : "";
      const requestFields = {
        model: ggufModelName(model),
        stream: true,
        stream_options: { include_usage: true },
        options: { num_ctx: numCtx, num_predict: -1 },
        messages: llamaMessages,
        ...request.sampling,
        ...(!isRemote(model) ? { cache_prompt: true, return_progress: true } : {}),

        // Auto says nothing about thinking. llama-server ignores `think` and takes the template option.
        ...(level
          ? { think: nativeThinking, chat_template_kwargs: { enable_thinking: nativeThinking } }
          : {}),
        // llama-server cuts reasoning off at this many tokens and moves on to the answer.
        ...(level && thinkingBudget !== null && !isRemote(model) ? { thinking_budget_tokens: thinkingBudget } : {}),
        // The pill's level, for a provider that takes one; the engine's body stays as it always was.
        ...(level && isRemote(model) ? { thinking_level: effortOnWire(level, info?.efforts) } : {}),
        ...(nativeTools ? { tools: definitions } : {}),
        // llama-server answers with one call per reply unless told otherwise; a provider's models already do several.
        ...(nativeTools && !isRemote(model) ? { parallel_tool_calls: true } : {}),
      };
      const plainBody = JSON.stringify(requestFields);
      const requestBody = grammar ? JSON.stringify({ ...requestFields, grammar }) : plainBody;

      // A dropped connection or an engine that is still starting is tried again before the turn fails.
      const stream = await withRetries(
        async () => {
          let attempt: Response;
          try {
            const post = (body: string) =>
              loggedFetch(
                chatEndpoint(model),
                {
                  method: "POST",
                  headers: { "Content-Type": "application/json" },
                  body,
                  signal: loopController.signal,
                },
                correlationId,
              );
            attempt = await post(requestBody);
            // A 400 is retried once without the grammar. Only a retry that succeeds blames the grammar,
            // and an overflow is not the grammar's doing, so it is not retried.
            if (!attempt.ok && attempt.status === 400 && grammar && readOverflow(await attempt.clone().text()) === null) {
              const plain = await post(plainBody);
              if (plain.ok) noteGrammarRefused(model);
              attempt = plain;
            }
          } catch (error) {
            // A refused connection is a TypeError; an abort must keep its own name so stopping stays quiet.
            if (error instanceof TypeError) {
              throw new TransientError(engineUnreachable({ markdown: true }), null, { cause: error });
            }
            throw error;
          }

          if (!attempt.ok) {
            const failure = await attempt.text();
            const message = engineFailure(readFailure(failure, attempt.statusText), { markdown: true });
            const overflow = autoWindow ? readOverflow(failure) : null;
            if (overflow !== null) throw new ContextOverflowError(message, overflow || null);
            if (isTransientStatus(attempt.status)) throw new TransientError(message, attempt.status);
            throw new Error(message);
          }
          const body = attempt.body?.getReader();
          if (!body) throw new Error(uiText("engineNoResponse"));
          // The first chunk is read here so a reply that drops before saying anything is asked for again.
          return openStream(sseToLlamaChunks(body), ({ prompt_progress: progress }) => {
            if (progress) showPrompt(progress);
            return progress !== undefined;
          });
        },
        {
          signal: loopController.signal,
          onRetry: (attempt, of, waitMs) => showRetry({ attempt, of, retryAfterMs: waitMs }),
        },
      );

      repeating = false;
      let rawChunk = "";
      let thinkingText = "";
      let currentThought = "";
      const thoughtSoFar = () => (thoughtApart ? thinkingText : (extractThought(rawChunk) ?? currentThought));
      let textContent = "";
      let toolMatch: string | null = null;
      let maybeToolCall = false;
      let writesFile = false;
      const fileArgs = new FileStreamingArgsReader();
      fileStepId = null;
      // One live row and one scanner per call index, so each chunk scans only the new text.
      const liveCalls = new Map<number, { stepId: string; scanner: PartialArgsScanner }>();
      const showLive = (index: number, tool: string | undefined, argsText: string) => {
        let live = liveCalls.get(index);
        let created = false;
        // A step pushed meanwhile (prose) clears the live rows; the row comes back with the next chunk.
        if (!live || !liveStepIds.has(live.stepId)) {
          created = true;
          live = { stepId: generateId(), scanner: live?.scanner ?? new PartialArgsScanner() };
          liveCalls.set(index, live);
          liveStepIds.add(live.stepId);
          patchStep(thinkStepId, { isComplete: true });
          steps.push({ id: live.stepId, type: "tool_call", content: "", isComplete: false });
        }
        const parsed = argsText ? live.scanner.update(argsText) : null;
        patchStep(live.stepId, {
          ...(tool ? { tool } : {}),
          ...(parsed ? { liveArgs: parsed } : {}),
        });
        // A new row shows at once; later chunks wait for the shared update interval.
        if (created) syncSteps();
      };
      let lastUpdateTime = performance.now();
      let lastEmittedLength = -1;

      const nativeCalls: LlamaToolCall[] = [];
      let passChunks = 0;
      let lastStreamingCallsLen = 0;
      let finalChunk: Record<string, unknown> | null = null;
      let hitLimit = false;
      let passTokens = 0;
      let passState: ProviderState | undefined;

      const readChunk = (parsed: LlamaChunk) => {
        if (parsed.message?.tool_calls) nativeCalls.push(...parsed.message.tool_calls);
        // A state tagged for another instance could only be misdirected later, so it is not kept.
        if (parsed.provider_state?.instanceId === providerOf(model)) passState = parsed.provider_state;
        const chunkObj = parsed as unknown as Record<string, unknown>;
        if (
          parsed.done ||
          chunkObj.prompt_eval_count !== undefined ||
          chunkObj.eval_count !== undefined ||
          chunkObj.eval_duration !== undefined
        ) {
          finalChunk = { ...(finalChunk || {}), ...chunkObj };
          if (parsed.done_reason === "length") hitLimit = true;
        }
      };

      const readStream = async function* () {
        for await (const chunk of stream) {
          yield chunk as LlamaChunk;
        }
      };

      try {
        for await (const parsed of readStream()) {
          // A provider that fails after the stream opened says so in it, since the status is already 200.
          if (parsed.error) throw new Error(engineFailure(failureOf(parsed.error), { markdown: true }));
          if (parsed.retry) {
            showRetry(parsed.retry);
            continue;
          }
          doneLoading();
          const added = parsed.message?.content || "";
          let checkForCall = false;
          const thinkingAdded = parsed.message?.thinking || "";
          const toolDeltas = parsed.message?.tool_call_deltas;
          const streamingCalls = parsed.message?.streaming_tool_calls;
          const currentCallsLen = streamingCalls?.reduce(
            (sum, t) => sum + (t.argsString?.length ?? 0) + (t.name?.length ?? 0),
            0,
          ) ?? 0;
          const callsAdded = currentCallsLen > lastStreamingCallsLen;
          if (callsAdded) lastStreamingCallsLen = currentCallsLen;

          const toolAdded = Boolean(
            (toolDeltas && toolDeltas.some((d) => d.function?.arguments || d.function?.name || d.id)) ||
            callsAdded,
          );
          if (added || thinkingAdded || toolAdded) passChunks++;
          readChunk(parsed);

          if ((added || thinkingAdded || toolAdded) && firstTokenAt === null) {
            firstTokenAt = performance.now();
          }

          if (thinkingAdded) {
            if (thinkStartTime === null) thinkStartTime = performance.now();
            thinkingText += thinkingAdded;
            if (thinkingAdded.trim()) thoughtApart = true;
          }
          // A tool call ends the reasoning just as reply text does; the timer stops there.
          if (toolAdded && thinkStartTime !== null && thoughtTime === null) {
            thoughtTime = (performance.now() - thinkStartTime) / 1000;
          }

          if (added) {
            logStreamChunk(added, correlationId);

            if (thinkingText && thinkStartTime !== null && thoughtTime === null) {
              thoughtTime = (performance.now() - thinkStartTime) / 1000;
            }

            const scanFrom = Math.max(0, rawChunk.length - TOOL_MARKER_OVERLAP);
            rawChunk += added;
            // Only the new text is searched on each token. Earlier tokens already searched the rest.
            const scanned = rawChunk.slice(scanFrom);
            if (!writesFile && scanned.includes("create_file")) writesFile = true;

            if (!thoughtApart) {
              const closes = THINK_CLOSER_RE.test(scanned);
              if (thinkStartTime === null && THINK_TAG_RE.test(scanned)) {
                // A closing tag alone ends reasoning that began with the reply.
                thinkStartTime = closes ? firstTokenAt : performance.now();
              }
              if (thoughtTime === null && thinkStartTime !== null && closes) {
                thoughtTime = (performance.now() - thinkStartTime) / 1000;
              }
            }

            if (
              !nativeTools &&
              !maybeToolCall &&
              TOOL_MARKER_RE.test(scanned)
            ) {
              maybeToolCall = true;
              // Not every tool name is a marker, so the call may have closed before the marker showed.
              checkForCall = true;
            }
            if (maybeToolCall && TOOL_CLOSER_RE.test(added)) checkForCall = true;

            // Break degenerate model repetition loops before runaway output.
            const loopCheck = detectRepetition(rawChunk, added);
            if (loopCheck.hasLoop) {
              repeating = true;
              rawChunk = loopCheck.trimmedText;
              loopController.abort();
              break;
            }
          }

          // Live feedback while the model generates a file for the user. Project writes stay one row each.
          let streamingCallStr: string | null = null;
          if (parsed.message?.streaming_tool_calls) {
            const fileCall = parsed.message.streaming_tool_calls.find((t) => t.name === "create_file");
            if (fileCall?.argsString) streamingCallStr = fileCall.argsString;
          } else if (writesFile) {
            streamingCallStr = rawChunk;
          }

          if (streamingCallStr) {
            const { filename: sFn, content: sContent } = fileArgs.read(streamingCallStr);
            if (sFn || sContent !== undefined) {
              const displayFn = sFn || host.t("untitledFile");
              if (fileStepId === null) {
                // The model is writing the file again after a cut, so the cut card gives way to it.
                for (const old of steps.filter((entry) => entry.cut)) dropStep(old.id);
                fileStepId = generateId();
                if (thinkStepId) patchStep(thinkStepId, { isComplete: true });
                pushStep({
                  id: fileStepId,
                  type: "create_file",
                  content: `${host.t("creatingFile")} **${displayFn}**`,
                  isComplete: false,
                  filename: sFn || "",
                  fileContent: sContent || "",
                  filepath: "",
                });
              } else {
                patchStep(fileStepId, {
                  filename: sFn || "",
                  fileContent: sContent || "",
                  content: `${host.t("creatingFile")} **${displayFn}**`,
                });
              }
            }
          }

          // The file card above already carries a create_file call. Every other call gets a live row.
          if (streamingCalls) {
            streamingCalls.forEach((call, index) => {
              if (call.name === "create_file") return;
              if (call.name || call.argsString) showLive(index, call.name || undefined, call.argsString);
            });
          } else if (!nativeTools && maybeToolCall && fileStepId === null && !liveCalls.has(0)) {
            // A call written as text has no stream of its own to read, so it shows as pending.
            showLive(0, undefined, "");
          }

          if (checkForCall) {
            toolMatch = detectToolCall(rawChunk);
            if (toolMatch) {
              loopController.abort();
              break;
            }
          }

          const now = performance.now();
          const allToolCallsLength = parsed.message?.streaming_tool_calls?.reduce(
            (sum, t) => sum + (t.argsString?.length ?? 0) + (t.name?.length ?? 0),
            0,
          ) ?? (streamingCallStr?.length ?? 0);
          const emitted = rawChunk.length + thinkingText.length + allToolCallsLength;

          if (
            now - lastUpdateTime > STREAM_UI_INTERVAL_MS &&
            emitted !== lastEmittedLength
          ) {
            lastUpdateTime = now;
            lastEmittedLength = emitted;

            currentThought = thoughtSoFar();
            textContent = cleanText(rawChunk, true);

            patchStep(thinkStepId, {
              content: currentThought,
              thoughtTime:
                thoughtTime ??
                (thinkStartTime !== null
                  ? (performance.now() - thinkStartTime) / 1000
                  : undefined),
              ...(thoughtTime !== null ? { isComplete: true } : {}),
            });

            // The reply body only ever holds text from passes that are already
            // finished; whatever is being written now belongs to the timeline.
            showText(textContent);
            if (fileStepId !== null || liveCalls.size > 0) syncSteps();
            host.onPatch(combine("", ""));
            emitLive(passChunks, firstTokenAt);
          }
        }
      } catch (error: unknown) {
        if (error instanceof Error && error.name !== "AbortError") throw error;
      }


      // Reasoning that came goes back with its reply, asked for or not: a server that takes none drops it.
      // Signatures belong to the tool cycle under way, so the state rides on this pass's reply.
      const carried = passState ? { provider_state: passState } : {};
      if (passState) turnState = passState;
      const keptWithReply = () => ({ ...(thinkingText.trim() ? { thinking: thinkingText } : {}), ...carried });

      let turnMetrics: GenerationMetrics | null = null;
      if (finalChunk) {
        const generationDurationMs =
          firstTokenAt !== null ? performance.now() - firstTokenAt : performance.now() - requestStart;
        turnMetrics = readMetrics(
          finalChunk,
          model,
          numCtx,
          firstTokenAt === null ? null : firstTokenAt - requestStart,
          generationDurationMs,
        );
        if (turnMetrics) logLlamaMetrics(turnMetrics, correlationId);
        metrics = mergeMetrics(metrics, turnMetrics);

        // The real counts for this pass: the checkpoint the meter and the speed line snap to.
        const counts = finalChunk as Record<string, unknown>;
        const promptTokens = Number(counts.prompt_eval_count) || 0;
        const writtenTokens = Number(counts.eval_count) || 0;
        if (passChunks > 0 && writtenTokens > 0) {
          tokensPerChunk = Math.min(1.5, Math.max(1, writtenTokens / passChunks));
        }
        finishedTokens += writtenTokens || passChunks;
        if (turnMetrics && turnMetrics.tokensPerSecond > 0) {
          liveRate = turnMetrics.tokensPerSecond;
        } else if (firstTokenAt !== null && performance.now() > firstTokenAt && (writtenTokens || passChunks) > 0) {
          const elapsed = (performance.now() - firstTokenAt) / 1000;
          if (elapsed > 0) liveRate = (writtenTokens || passChunks) / elapsed;
        }
        if (promptTokens > 0) {
          passTokens = promptTokens + writtenTokens;
          contextCheckpoint = {
            tokens: passTokens,
            chars: estimateChars(wire, toolChars) + rawChunk.length + thinkingText.length,
          };
          learnRatio(model, contextCheckpoint);
        }
        emitLive(0, null, true);
      }

      if (!turnMetrics && passChunks > 0) {
        // Stream aborted mid-pass (such as on tool calls) or engine reported no counts; keep counts for later passes.
        const passWritten = Math.round(passChunks * tokensPerChunk);
        finishedTokens += passWritten;
        const passDurationMs = firstTokenAt !== null ? performance.now() - firstTokenAt : 0;
        const passRate = tokenRate(passWritten, passDurationMs);
        if (passRate > 0) liveRate = passRate;
        const currentWireChars = estimateChars(wire, toolChars) + rawChunk.length + thinkingText.length;
        if (contextCheckpoint) {
          contextCheckpoint = {
            tokens: contextCheckpoint.tokens + passWritten,
            chars: currentWireChars,
          };
        } else {
          contextCheckpoint = {
            tokens: Math.round(currentWireChars / wireRatio),
            chars: currentWireChars,
          };
        }
        const passMetrics: GenerationMetrics = {
          promptTokens: contextCheckpoint.tokens,
          responseTokens: passWritten,
          promptMs: firstTokenAt !== null ? Math.max(0, firstTokenAt - requestStart) : 0,
          responseMs: passDurationMs,
          loadMs: 0,
          totalMs: (firstTokenAt !== null ? Math.max(0, firstTokenAt - requestStart) : 0) + passDurationMs,
          tokensPerSecond: passRate,
          timeToFirstTokenMs: firstTokenAt === null ? null : firstTokenAt - requestStart,
          contextWindow: numCtx,
          model,
          gpuPercent: null,
        };
        metrics = mergeMetrics(metrics, passMetrics);
        emitLive(0, null, false);
      }


      // The request sets a local engine no output limit, so only its window can have cut the reply.
      outOfContext = hitLimit && (!isRemote(model) || windowFilled(passTokens, info?.contextLength ?? null));
      outputLimit = hitLimit && !outOfContext;

      // A pass the window cut off is done again in a bigger or a fitted window, not ended for the turn.
      if (outOfContext && autoWindow && fitRetries < MAX_FIT_RETRIES && !signal.aborted) {
        throw new ContextOverflowError(uiText("replyRanOutOfContext"));
      }
      fitRetries = 0;

      currentThought = thoughtSoFar();
      if (!nativeTools && !toolMatch) toolMatch = detectToolCall(rawChunk);
      const postLoop = detectRepetition(rawChunk);
      if (postLoop.hasLoop) {
        repeating = true;
        rawChunk = postLoop.trimmedText;
      }
      textContent = cleanText(rawChunk);

      // A reply that was trying to be a tool call and came out mangled: worth
      // one constrained retry before it is shown to the user as prose.
      if (
        !nativeTools &&
        !repeating &&
        toolMatch === null &&
        looksLikeCall(rawChunk, definitions.map((one) => one.function.name))
      ) {
        const repaired = await repairCall(
          rawChunk,
          definitions,
          loopController.signal,
        );
        if (repaired.name) {
          toolMatch = JSON.stringify({
            name: repaired.name,
            args: repaired.args ?? {},
          });
        }
      }

      // A call a limit cut off mid-way arrives with its arguments lost. Run as it stands, create_file
      // reported "missing filename, content" and the model rewrote the whole file into the same wall.
      const pendingCalls = nativeTools && !hitLimit ? nativeCalls : [];
      const hasToolCall = nativeTools ? pendingCalls.length > 0 : toolMatch !== null;

      if (signal.aborted) {
        // Stopping mid-sentence keeps what was written as the reply, or the saved turn is blank
        // and the next turn's model sees its question unanswered and starts over.
        if (textStepId !== null) dropStep(textStepId);
        finishIncompleteSteps();
        fullFinalContent += rawChunk;
        if (textContent) fullFinalTextContent = joinContinuation(fullFinalTextContent, textContent);
        host.onPatch(combine("", ""));
        return {
          content: fullFinalContent,
          textContent: fullFinalTextContent,
          steps,
          metrics,
          outOfContext,
          loops: loopCount,
          exhausted: false,
          aborted: true,
          toolCalls,
          toolResults: keepToolResults(turnResults),
        };
      }

      if (thinkStartTime !== null && thoughtTime === null) {
        thoughtTime = (performance.now() - thinkStartTime) / 1000;
      }

      const thinkIndex = steps.findIndex((entry) => entry.id === thinkStepId);
      if (thinkIndex !== -1) {
        const hiddenTokens = turnMetrics?.passUsage?.[0]?.reasoning ?? 0;
        if (!currentThought.trim() && hiddenTokens > 0) {
          steps[thinkIndex] = { ...steps[thinkIndex], content: "", hiddenTokens, isComplete: true };
        } else if (!currentThought.trim()) {
          steps.splice(thinkIndex, 1);
        } else {
          steps[thinkIndex] = {
            ...steps[thinkIndex],
            content: currentThought,
            thoughtTime: thoughtTime || 0,
            isComplete: true,
          };
        }
      }

      host.onOutOfContext(
        outOfContext,
        outOfContext
          ? {
              loaded: numCtx,
              modelMax: info?.contextLength ?? null,
              used: contextCheckpoint?.tokens ?? 0,
              canGrow:
                typeof settings.fixedContextSize !== "number" &&
                nextContextSize(model, info?.contextLength ?? null) !== null,
            }
          : undefined,
      );

      if (!hasToolCall) {
        if (dropLive()) syncSteps();
        if (fileStepId !== null) {
          const partial = steps.find((entry) => entry.id === fileStepId);
          // A file cut mid-way is kept, so a resume can say what was lost instead of losing it silently.
          if (hitLimit && partial?.fileContent) {
            patchStep(fileStepId, { isComplete: true, cut: true, content: `${host.t("fileCutOff")} **${partial.filename || host.t("untitledFile")}**` });
          } else {
            dropStep(fileStepId);
          }
          fileStepId = null;
          syncSteps();
        }
        // A research run with empty sub-questions and time left is not over because the model stopped calling tools.
        const nudge = loopCount < currentLimit() ? await gatherNudge(toolContext) : null;
        if (nudge) {
          if (textContent.trim()) {
            showText(textContent);
            if (textStepId !== null) patchStep(textStepId, { content: textContent, isComplete: true });
            fullFinalContent += rawChunk + "\n";
            host.onPatch(combine("", ""));
          }
          const kept = keptWithReply();
          wire.push({ role: "assistant", content: rawChunk || " ", ...kept });
          wire.push({ role: "user", content: nudge });
          continue;
        }

        // Asked once only: a model that stays silent twice would otherwise burn every remaining loop.

        if (
          !textContent.trim() &&
          !answerAsked &&
          loopCount < currentLimit() &&
          (thinkingText.trim() || toolsRan || wire.some((m) => m.role === "tool"))
        ) {
          answerAsked = true;
          const kept = keptWithReply();
          wire.push({ role: "assistant", content: rawChunk || " ", ...kept });
          wire.push({
            role: "user",
            content:
              "Please provide your final answer to the user based on your reasoning and the gathered information.",
          });
          continue;
        }

        // "Let me check the source." followed by nothing: asked once to act on it, not saved as the answer.
        if (
          !actionAsked &&
          definitions.length > 0 &&
          loopCount < currentLimit() &&
          announcesAction(textContent)
        ) {
          actionAsked = true;
          showText(textContent);
          if (textStepId !== null) patchStep(textStepId, { content: textContent, isComplete: true });
          fullFinalContent += rawChunk + "\n";
          host.onPatch(combine("", ""));

          const kept = keptWithReply();
          wire.push({ role: "assistant", content: rawChunk, ...kept });
          wire.push({ role: "user", content: ACT_ON_ANNOUNCEMENT });
          continue;
        }

        // Nothing follows this, so it is the reply. It moves out of the
        // timeline and into the message body.
        // The Stop hook runs first, so a blocked reply keeps its streamed draft on screen.
        const stop = host.runLifecycleHook ? await host.runLifecycleHook("Stop", stopContinues > 0) : null;
        if (stop?.action === "deny" && canContinueStop(stopContinues)) {
          stopContinues += 1;
          const kept = keptWithReply();
          wire.push({ role: "assistant", content: rawChunk || " ", ...kept });
          wire.push({ role: "user", content: stop.message });
          continue;
        }

        if (textStepId !== null) dropStep(textStepId);

        isFinished = true;
        fullFinalContent += rawChunk;
        if (textContent) {
          fullFinalTextContent = joinContinuation(fullFinalTextContent, textContent);
        }
        host.onPatch(combine("", ""));
        continue;
      }

      // A tool call follows, so this text stays where the model wrote it.
      showText(textContent);
      if (textStepId !== null) {
        patchStep(textStepId, { content: textContent, isComplete: true });
      }

      fullFinalContent += rawChunk + "\n";
      host.onPatch(combine("", ""));

      // The reasoning goes back with the call, since a model that cannot see
      // it reasoned before one stops reasoning before the next.
      const kept = keptWithReply();

      if (nativeTools) {
        const unreadable = (call: LlamaToolCall) => typeof call.function?.arguments === "string";
        // An engine's chat template parses the arguments of a call it is sent back, so unreadable ones go as none.
        const sent = pendingCalls.map((call) => (unreadable(call) ? { ...call, function: { ...call.function, arguments: {} } } : call));
        wire.push({ role: "assistant", content: rawChunk, ...kept, tool_calls: sent });

        // Calls that only read go out together, and so do child agents; anything else waits its turn, so a write is never reordered past a read.
        // A call counts as run once it starts, as in core, so a later call that throws still keeps the quiet retry out.
        if (!signal.aborted) toolsRan = true;
        const results = await runCalls(pendingCalls, {
          laneOf: (call) => {
            if (unreadable(call)) return null;
            const callName = call.function?.name || "";
            return callLane(callName, annotationsFor(callName), toolGroup(callName), call.function?.arguments);
          },
          run: async (call) => {
            const { name = "", arguments: args = {} } = call.function ?? {};
            if (typeof args === "string") {
              toolCalls[name] = (toolCalls[name] ?? 0) + 1;
              return unreadableArguments(name, args);
            }
            const result = await runGuardedTool(name, args);
            if (!signal.aborted) host.onToolResult?.(withoutFooter(result));
            return result;
          },
          stopped: () => signal.aborted,
        });

        for (const [index, call] of pendingCalls.entries()) {
          const result = results[index];
          if (signal.aborted || result === undefined) break;
          turnResults.push(withoutFooter(result));
          wire.push({
            role: "tool",
            content: result,
            tool_call_id: call.id,
            tool_name: call.function?.name || "",
          });
        }
        flushImages();
        unreadablePasses = pendingCalls.every(unreadable) ? unreadablePasses + 1 : 0;
        if (unreadablePasses >= MAX_UNREADABLE_PASSES && !signal.aborted) throw new Error(host.t("toolArgsUnreadable"));
      } else {
        wire.push({ role: "assistant", content: rawChunk, ...kept });
        let { name, args } = parseToolCall(toolMatch as string);

        if (!name && !signal.aborted) {
          const repaired = await repairCall(
            toolMatch as string,
            definitions,
            loopController.signal,
          );
          name = repaired.name;
          args = repaired.args;
        }

        if (!signal.aborted) {
          toolsRan = true;
          const result = await runGuardedTool(name || "", args || {});
          turnResults.push(withoutFooter(result));
          if (!signal.aborted) host.onToolResult?.(withoutFooter(result));
          wire.push({ role: "user", content: result });
          flushImages();
        }
      }

      if (signal.aborted) {
        if (textStepId !== null) dropStep(textStepId);
        finishIncompleteSteps();
        host.onPatch(combine("", ""));
        return {
          content: fullFinalContent + rawChunk,
          textContent: textContent
            ? joinContinuation(fullFinalTextContent, textContent)
            : fullFinalTextContent,
          steps,
          metrics,
          outOfContext,
          loops: loopCount,
          exhausted: false,
          aborted: true,
          toolCalls,
          toolResults: keepToolResults(turnResults),
        };
      }

      // Tool results went in after the last count, so until the next pass ends this is an estimate.
      emitLive(0, null);
    } catch (error) {
      if (!(error instanceof ContextOverflowError) || !autoWindow || fitRetries >= MAX_FIT_RETRIES || signal.aborted) {
        // A failed turn keeps the tool output it gathered, so Retry carries on from it instead of starting over,
        // and says whether a tool ran, so the quiet retry does not run it again.
        if (error instanceof Error) Object.assign(error, { toolResults: keepToolResults(turnResults), toolsRan });
        throw error;
      }
      fitRetries += 1;
      // The engine's count of the refused prompt calibrates the next estimate.
      if (error.promptTokens) contextCheckpoint = { tokens: error.promptTokens, chars: estimateChars(wire, toolChars) };
      const grown = error.memory ? null : growContext(model, info?.contextLength ?? null, numCtx);
      if (grown === null && !error.memory) fitScale = Math.max(0.3, fitScale * 0.7);
      logAgentStep("context_overflow", { numCtx, grown, fitScale, attempt: fitRetries, memory: error.memory }, correlationId);
      // The cut-off pass is thrown away and asked again; it does not count as a loop.
      dropStep(thinkStepId);
      if (textStepId !== null) dropStep(textStepId);
      if (fileStepId !== null) dropStep(fileStepId);
      dropLive();
      outOfContext = false;
      loopCount -= 1;
      syncSteps();
      continue;
    } finally {
      doneLoading();
      signal.removeEventListener("abort", abortHandler);
    }
  }

  const exhausted = !isFinished && loopCount >= currentLimit();
  // The reply is the report: its citations are checked and the run saved. A turn out of passes did not
  // write one, so its run stays open to resume. A stopped turn's run is cancelled in runAgentTurn.
  if (!signal.aborted) {
    if (exhausted) await detachRun(toolContext);
    else await completeRun(toolContext, fullFinalTextContent);
  }

  if (exhausted) {
    dropLive();
    for (let i = 0; i < steps.length; i++) {
      if (!steps[i].isComplete) steps[i] = { ...steps[i], isComplete: true };
    }
    if (!fullFinalTextContent) fullFinalTextContent = EXHAUSTED_MESSAGE;
    host.onSteps([...steps]);
  }
  // The reasoning and the tool output are no answer, so a reply without one says so instead of showing them as its text.
  const blank = !fullFinalTextContent.trim() && !signal.aborted;
  const ending: ReplyEnding | undefined = outOfContext ? "contextFull" : outputLimit ? "outputLimit" : repeating ? "repeating" : blank ? "nothing" : undefined;

  if (!signal.aborted) host.onPatch(combine("", ""));

  if (metrics) {
    // The window holds the last pass's prompt and its reply. Summed response tokens would count earlier passes twice.
    const contextTokens = contextCheckpoint?.tokens ?? metrics.promptTokens + metrics.responseTokens;
    metrics = {
      ...metrics,
      gpuPercent: await gpuShareFor(model),
      contextTokens,
      breakdown: measureBreakdown(promptParts, contextTokens, 0, wireRatio),
    };
    host.onMetrics?.(metrics);
    // Counts and timings only: the speed this computer reached feeds the plan's estimate for the model.
    if (colibri && !signal.aborted && metrics.tokensPerSecond > 0) {
      void window.draggy?.tier?.record?.({ tokPerSec: metrics.tokensPerSecond, tokens: metrics.responseTokens });
    }
  }

  logAgentStep(
    "turn_complete",
    {
      loops: loopCount,
      outOfContext,
      exhausted,
      aborted: signal.aborted,
      toolCalls,
      toolResults: keepToolResults(turnResults),
      totalTokens: metrics ? metrics.promptTokens + metrics.responseTokens : 0,
    },
    correlationId,
  );

  return {
    content: fullFinalContent,
    textContent: fullFinalTextContent,
    steps,
    metrics,
    outOfContext,
    loops: loopCount,
    exhausted,
    aborted: signal.aborted,
    toolCalls,
    ...(ending ? { ending } : {}),
    toolResults: keepToolResults(turnResults),
    ...(turnState ? { providerState: turnState } : {}),
  };
}
