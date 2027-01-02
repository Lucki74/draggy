import type { TrackedImage } from "../images/imageTracker";
import type { TrackedVideo } from "./video";
import type { AppSettings, AskedChange, PermissionMode, SearchStep, UserQuestion, UserReply } from "../types";
import type { ToolAnnotations } from "../agent/permissions";
import type { PlanItem } from "../plan/plan";
import { logRendererEvent } from "../logger";

export type ToolGroup =
  | "web"
  | "browser"
  | "files"
  | "code"
  | "library"
  | "plan"
  | "ask"
  | "skill"
  | "agent"
  | "git"
  | "shell"
  | "image"
  | "video"
  | "external"
  | "memory";

/** Draggy's own tools use only the first three. The rest is for connected tools, as JSON schema means it. */
export interface ToolParameter {
  type?: "string" | "integer" | "number" | "boolean" | "array" | "object";
  description: string;
  enum?: (string | number | boolean)[];
  anyOf?: ToolParameter[];
  items?: ToolParameter;
  properties?: Record<string, ToolParameter>;
  required?: string[];
  additionalProperties?: ToolParameter;
}

/** `vm` runs in the sandbox and `settingUp` waits for its setup. `notSetUp`, `failed` and `unavailable` ask for each
 * command on this computer, `host` is YOLO without a ready sandbox, and `mac` is macOS, which has no sandbox. */
export type CommandSandbox = "vm" | "settingUp" | "notSetUp" | "failed" | "unavailable" | "host" | "mac";

export interface ToolEnvironment {
  webMode: AppSettings["webMode"];
  /** Whether the model may start research on its own. When false, it may not. */
  researchModelStart?: boolean;
  /** The deepest run the user allows. */
  researchMaxDepth?: AppSettings["researchMaxDepth"];
  /** False where the browser pane has no driver, which takes every browser tool away. Unset means it has one. */
  browserAvailable?: boolean;
  /** Why the browser tools are missing, when the model should hear it: Chrome for Testing has a build here and is not
   * installed, so the prompt says where to set it up, or its sandbox cannot start on this system. */
  browserAbsence?: "notSetUp" | "unavailable";
  /** The scripts of a drawing in the chat run, so the model may write some. */
  drawingScripts?: boolean;
  /** Whether the agent may use the pane beyond reading and plain clicks: coordinates, hover, drag, scroll and the rest. */
  browserActions?: boolean;
  codeExecution: boolean;
  libraryReady: boolean;
  /** Whether this conversation has a folder of the user's to work in. */
  hasFolder?: boolean;
  /** False when the user switched memory off, which takes save_memory away. */
  memory?: boolean;
  /** That folder, for the system prompt. Absent in a plain chat. */
  projectRoot?: string;
  /** Whether the user has written any skills down for this workspace. */
  hasSkills?: boolean;
  /** Whether that folder is a git repository and git is installed to read it. */
  hasGit?: boolean;
  /** A chat with no project: commands run in a folder of the chat's own, always sandboxed. */
  chatFolder?: boolean;
  /** Whether commands can run in that folder. Code only. */
  canRunCommands?: boolean;
  /** YOLO: a command may ask for administrator rights, which the user confirms in a dialog and then to the system. */
  canElevate?: boolean;
  /** Where commands run. Without it no command tools are offered. */
  commandSandbox?: CommandSandbox;
  /** Whether the VM gets the network through the proxy, as the setting says. */
  sandboxNetwork?: boolean;
  /** The Debian packages the VM's image comes with, its tier's, once the VM is ready. */
  sandboxTools?: string[];
  /** Whether the image engine and an image model are both installed. */
  imageReady?: boolean;
  /** Whether the chat model can read pictures, which is what lets it look at one of the chat's images. */
  vision?: boolean;
  /** Whether a video is attached somewhere in the chat, which is what offers the video tools. */
  hasVideos?: boolean;
  /** The only groups this turn may use, when set. A request from the local API gets the web and
   * nothing else: not the user's extensions, not their files. */
  allowedGroups?: ToolGroup[];
  /** Only tools that change nothing. Set for a nested exploration, which reads the project on the
   * conversation's behalf and must not act on it. */
  readOnlyTools?: boolean;
  /** 0 for a conversation turn, 1 inside a subagent, which cannot start another. */
  subagentDepth?: number;
  /** A small model gets the short tool list: tools marked `extended` are left out. */
  compactTools?: boolean;
  /** Past this many external tools, only loaded ones are declared and tool_search finds the rest. 0 or unset never defers. */
  deferToolsAbove?: number;
  /** External tools that tool_search loaded earlier in this conversation. */
  loadedTools?: string[];
}

export interface ToolContext {
  t: (key: string) => string;
  settings: AppSettings;
  /** Which workspace the call belongs to. The main process resolves it to a folder. */
  workspaceId?: string;
  /** The conversation, so a change to a file can be traced back to it. */
  chatId?: string;
  /** The permission mode of this turn; decides whether a command runs in the sandbox. */
  permissionMode?: PermissionMode;
  /** The turn this call belongs to, for log lines in the main process. */
  correlationId?: string;
  /** The project folder, for the rules a folder deeper in may carry. */
  projectRoot?: string;
  /** What this turn was given, for a tool that starts a turn of its own. */
  environment?: ToolEnvironment;
  /** Where a plan the model writes goes. */
  onPlan?: (items: PlanItem[]) => void;
  /** Puts a question to the user and waits. Null means they dismissed it; missing means no one is there. */
  askUser?: (question: UserQuestion) => Promise<UserReply | null>;
  /** Shows a research plan for approval and editing. Null means the user cancelled it. */
  approveResearch?: (plan: import("../research/run").ResearchPlan) => Promise<import("../research/run").ResearchPlan | null>;
  pushStep: (step: SearchStep) => void;
  patchStep: (id: string, patch: Partial<SearchStep>) => void;
  findStep?: (predicate: (step: SearchStep) => boolean) => SearchStep | undefined;
  syncSteps: () => void;

  newId: () => string;
  /** Whether the model can read images. A tool that would return one checks this first. */
  vision?: boolean;
  /** The pictures in this chat, numbered img_1 upward. A tool that makes one adds it here. */
  images?: TrackedImage[];
  /** The videos in this chat, numbered v1 upward. */
  videos?: TrackedVideo[];
  /** Hands the model a base64 image with this tool's result. False when it was not sent: no vision, or the turn's image budget is spent. */
  attachImage?: (base64: string) => boolean | void;
  /** Runs a child agent with its own context and returns its final summary. Absent where children are not allowed. */
  spawnSubagent?: (request: SubagentRequest) => Promise<SubagentOutcome>;
  /** Takes a page this turn read, so the reply can show which statement comes from it. Absent where marks aren't drawn. */
  webMarks?: import("../research/webMarks").WebMarks;
  signal: AbortSignal;
  /** The place this one call may post to, as it was looked up before, and agreed to where it may be somebody else's. */
  approvedDestination?: string;
  /** Scratch space shared by every tool call in one turn and thrown away after it. Tools use it to
   * notice that they are being asked the same thing twice. */
  memo: Map<string, unknown>;
}

export interface ToolSpec {
  name: string;
  group: ToolGroup;
  description: string;
  parameters: Record<string, ToolParameter>;
  required: string[];
  /** Required arguments that may be an empty string, such as the new text of an edit. Any other counts as missing then. */
  mayBeEmpty?: string[];
  usage: string;
  /** What this tool can do to the world, for the permission engine. A missing declaration reads as
   * the most cautious one, costing a prompt, not a mistake. */
  annotations?: ToolAnnotations;
  available?: (environment: ToolEnvironment) => boolean;
  /** Left out of the list a small model sees, to spare its context. It can still be called. */
  extended?: boolean;
  /** What a call would write to a file, for the card that asks about it. */
  change?: (args: Record<string, unknown>, context: ToolContext) => AskedChange;
  /** The place outside this computer a call posts to, looked up before the call runs or is asked about. A post to a
   * place of `others`, which may belong to someone else, is asked about in every mode. `refused` is
   * the call's result when the place cannot be found out, and the user is not asked. */
  destination?: (args: Record<string, unknown>, context: ToolContext) => Promise<{ target: string; others?: boolean } | { refused: string }>;
  run: (args: Record<string, unknown>, context: ToolContext) => Promise<string | ToolOutcome>;
}

/** A result that says outright whether the tool worked, so nothing has to guess from its wording. */
export interface ToolOutcome {
  text: string;
  ok: boolean;
}

export const toolOk = (text: string): ToolOutcome => ({ text, ok: true });
export const toolFailed = (text: string): ToolOutcome => ({ text, ok: false });

/** What the model asked a child run to do. */
export interface SubagentRequest {
  task: string;
  label: string;
  groups: ToolGroup[];
  allowEdits: boolean;
  /** Which of the user's subagent models runs the child. Unset runs the parent's model. */
  tier?: SubagentTier;
  /** Run the child in a git worktree of its own, on a new branch the user merges back. */
  worktree?: boolean;
}

export type SubagentTier = "weak" | "medium" | "strong";

/** What a child run hands back to the tool call that started it. */
export interface SubagentOutcome {
  summary: string;
  toolCount: number;
  status: "done" | "stopped" | "failed";
}

export interface ToolDefinition {
  type: "function";
  function: {
    name: string;
    description: string;
    parameters: {
      type: "object";
      properties: Record<string, ToolParameter>;
      required: string[];
    };
  };
}

const registry = new Map<string, ToolSpec>();

const listeners = new Set<() => void>();

function notify() {
  for (const listener of listeners) listener();
}

export function onRegistryChange(listener: () => void): () => void {
  listeners.add(listener);
  return () => listeners.delete(listener);
}

/** An external (MCP) tool never takes the name of a built-in one: the built-in keeps it. */
function shadowsBuiltin(spec: ToolSpec): boolean {
  const existing = registry.get(spec.name);
  if (!existing || spec.group !== "external" || existing.group === "external") return false;
  logRendererEvent("renderer.tools", "WARN", "external tool refused: name belongs to a built-in", { tool: spec.name });
  return true;
}

export function registerTool(spec: ToolSpec): void {
  if (shadowsBuiltin(spec)) return;
  registry.set(spec.name, spec);
  notify();
}

export function registerTools(specs: ToolSpec[]): void {
  for (const spec of specs) if (!shadowsBuiltin(spec)) registry.set(spec.name, spec);
  notify();
}

export function unregisterTool(name: string): void {
  if (registry.delete(name)) notify();
}

export function unregisterGroup(group: ToolGroup): void {
  let changed = false;
  for (const [name, spec] of registry) {
    if (spec.group === group) {
      registry.delete(name);
      changed = true;
    }
  }
  if (changed) notify();
}

export function allTools(): ToolSpec[] {
  return [...registry.values()];
}

export function allToolNames(): string[] {
  return [...registry.keys()];
}

/** The tool that loads deferred external tools by name or description. */
export const TOOL_SEARCH = "tool_search";

function offeredTools(environment: ToolEnvironment): ToolSpec[] {
  return allTools().filter((spec) => {
    // A read-only run gets the tools that say so and nothing else: an annotation missing is treated
    // as "not safe", which is the cautious way round.
    if (environment.readOnlyTools && !(spec.annotations?.readOnlyHint ?? spec.annotations?.readOnly)) return false;
    if (environment.allowedGroups && !environment.allowedGroups.includes(spec.group)) return false;
    if (environment.compactTools && spec.extended) return false;

    return !spec.available || spec.available(environment);
  });
}

/** External tools that wait for tool_search, loaded or not. None while they fit under the threshold. */
function deferrableTools(environment: ToolEnvironment): ToolSpec[] {
  const external = offeredTools(environment).filter((spec) => spec.group === "external" && spec.name !== TOOL_SEARCH);
  const above = environment.deferToolsAbove ?? 0;
  return above <= 0 || external.length <= above ? [] : external;
}

/** External tools held back from this turn until tool_search loads them. */
export function deferredTools(environment: ToolEnvironment): ToolSpec[] {
  const loaded = new Set(environment.loadedTools);
  return deferrableTools(environment).filter((spec) => !loaded.has(spec.name));
}

export function availableTools(environment: ToolEnvironment): ToolSpec[] {
  const deferred = new Set(deferredTools(environment));
  return offeredTools(environment).filter((spec) =>
    spec.name === TOOL_SEARCH ? deferred.size > 0 : !deferred.has(spec),
  );
}

/** The deferrable tools by name and first line, so the model knows what tool_search can load. */
export function describeDeferredTools(environment: ToolEnvironment): string {
  // Loaded tools stay listed, so a load changes the declared tools but never the prompt cached before them.
  const deferrable = deferrableTools(environment);
  if (deferrable.length === 0) return "";

  const lines = deferrable.map((spec) => `- ${spec.name}: ${summaryLine(spec.description)}`);
  return `MORE TOOLS
These tools are installed. Before using one for the first time, call ${TOOL_SEARCH} with its name or a few words about the job. It returns the full description, and the tool stays callable for the rest of the conversation. Tools you already loaded are declared, so call them directly.
${lines.join("\n")}`;
}

/** Longest summary kept per deferred tool, so a server with long descriptions cannot refill the prompt. */
const SUMMARY_CHARS = 80;

function summaryLine(description: string): string {
  const first = description.split("\n")[0].split(/(?<!\b(?:e\.g|i\.e|etc|vs)\.)(?<=\.)\s/)[0].trim();
  return first.length > SUMMARY_CHARS ? `${first.slice(0, SUMMARY_CHARS - 1).trimEnd()}…` : first;
}

/** The parameters a tool declares, or undefined for a tool nobody registered. */
export function parametersFor(name: string): Record<string, ToolParameter> | undefined {
  return registry.get(name)?.parameters;
}

/** How a tool finds the place a call posts to, for the few that post outside this computer. */
export function destinationOf(name: string): ToolSpec["destination"] {
  return registry.get(name)?.destination;
}

/** The arguments every call of a tool must have. */
export function requiredFor(name: string): string[] {
  return registry.get(name)?.required ?? [];
}

export function annotationsFor(name: string): ToolAnnotations {
  return registry.get(name)?.annotations ?? {};
}

export function fileChange(name: string, args: Record<string, unknown>, context: ToolContext): AskedChange | undefined {
  return registry.get(name)?.change?.(args, context);
}

export function toolGroup(name: string): ToolGroup | undefined {
  return registry.get(name)?.group;
}

export function isBrowsingTool(name: string): boolean {
  const spec = registry.get(name);
  return spec?.group === "web" || spec?.group === "browser";
}

/** The same turn with nothing to call. For a model that cannot use tools, so that neither the prompt nor
 * the request offers what it could only get wrong. The folder stays, since its rules are still text. */
export function withoutTools(environment: ToolEnvironment): ToolEnvironment {
  return {
    ...environment,
    webMode: "off",
    browserAbsence: undefined,
    codeExecution: false,
    libraryReady: false,
    hasSkills: false,
    hasGit: false,
    canRunCommands: false,
    imageReady: false,
    allowedGroups: [],
  };
}

export function toolDefinitions(environment: ToolEnvironment): ToolDefinition[] {
  return availableTools(environment).map((spec) => ({
    type: "function" as const,
    function: {
      name: spec.name,
      description: spec.description,
      parameters: {
        type: "object" as const,
        properties: spec.parameters,
        required: spec.required,
      },
    },
  }));
}

export function describeToolsForPrompt(environment: ToolEnvironment): string {
  const specs = availableTools(environment);
  if (specs.length === 0) return "";

  const lines = specs.map(
    (spec, index) => `${index + 1}. ${spec.name}: ${spec.usage}`,
  );

  return `AVAILABLE TOOLS
${lines.join("\n")}

To use a tool, output EXACTLY this JSON format inside <tool> tags and nothing else:
<tool>
{"name": "${specs[0].name}", "args": {${specs[0].required
    .map((key) => `"${key}": "..."`)
    .join(", ")}}}
</tool>

Call one tool at a time and wait for its result before deciding what to do next. Stop calling tools and answer as soon as you have what you need.`;
}

/** The required arguments a call does not carry. */
export function missingArguments(spec: ToolSpec, args: Record<string, unknown>): string[] {
  return spec.required.filter(
    (key) => args[key] === undefined || args[key] === null || (args[key] === "" && !spec.mayBeEmpty?.includes(key)),
  );
}

export async function runTool(
  name: string,
  args: Record<string, unknown>,
  context: ToolContext,
  environment: ToolEnvironment,
): Promise<string> {
  const spec = registry.get(name);

  if (!spec) {
    return `TOOL ERROR: There is no tool called "${name}". Available tools: ${availableTools(
      environment,
    )
      .map((entry) => entry.name)
      .join(", ")}.`;
  }

  // A tool outside the groups this turn was given is not there, however the
  // model came to know its name.
  if (environment.allowedGroups && !environment.allowedGroups.includes(spec.group)) {
    return `TOOL RESULT (${name}): This tool is not available here.`;
  }

  if (spec.available && !spec.available(environment)) {
    if (spec.group === "browser" && environment.browserAvailable === false) {
      return `TOOL RESULT (${name}): The browser is not available on this computer.`;
    }
    if (spec.group === "web" || spec.group === "browser") {
      return "TOOL RESULT: Web access is turned off for this conversation. Answer from your own knowledge.";
    }
    return `TOOL RESULT (${name}): This tool is not enabled right now.`;
  }

  const missing = missingArguments(spec, args);
  if (missing.length > 0) {
    return `TOOL ERROR (${name}): missing required argument(s): ${missing.join(", ")}.`;
  }

  const startedAt = performance.now();
  let result: string;
  let failed: boolean;
  try {
    // Each step names the tool behind it, which is how a skill offer lists what the turn did.
    // A proxy, not a copy: tools write back to the shared context, as the image tool does with `images`.
    const stamped = new Proxy(context, {
      get: (target, key) => (key === "pushStep" ? (step: SearchStep) => target.pushStep({ tool: name, ...step }) : Reflect.get(target, key)),
    });
    const output = await spec.run(args, stamped);
    if (typeof output === "string") {
      result = output;
      // Only a tool that returns plain text is read by its wording.
      failed = result.startsWith("TOOL ERROR") || FAILED_RESULT.test(result);
    } else {
      result = output.text;
      failed = !output.ok;
    }
  } catch (error) {
    failed = true;
    const message = error instanceof Error ? error.message : String(error);
    result = `TOOL RESULT (${name}): Failed - ${message}`;
    logRendererEvent("renderer.tools", "ERROR", "tool threw", {
      tool: name,
      error: error instanceof Error ? error.name : "Error",
      message,
    }, context.correlationId);
  }
  logRendererEvent("renderer.tools", failed ? "WARN" : "DEBUG", "tool run", {
    tool: name,
    durMs: Math.round(performance.now() - startedAt),
    ok: !failed,
    resultChars: result.length,
    argKeys: Object.keys(args).length,
  }, context.correlationId);
  return result;
}

/** A result that reports a failure without throwing: a non-zero exit code or a command that never started. */
const FAILED_RESULT = /^TOOL RESULT \([^)]+\): (Exit code -?[1-9]|Could not run|Failed)/;

export function resetRegistry(): void {
  registry.clear();
  notify();
}
