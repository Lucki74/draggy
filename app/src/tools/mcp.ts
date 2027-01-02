import { registerTools, unregisterGroup } from "./registry";
import type { ToolSpec } from "./registry";
import { fromText, shortForm, toolArguments } from "./mcpSchema";
import type { ToolAnnotations } from "../agent/permissions";
import { toolSearch } from "./toolSearch";

/** Turns an MCP server's tools into tools Draggy can call. The registry already had an unused
 * "external" group, so this side is only a translation. */

/** The hints a server may attach to a tool, straight from the MCP schema. */
export interface McpToolHints {
  readOnlyHint?: boolean;
  destructiveHint?: boolean;
  idempotentHint?: boolean;
  openWorldHint?: boolean;
}

export interface McpToolDescription {
  name: string;
  qualifiedName: string;
  description: string;
  annotations?: McpToolHints;
  /** The server's own JSON schema, whatever it holds. */
  inputSchema: unknown;
}

export interface McpServerState {
  id: string;
  status: string;
  error: string | null;
  tools: McpToolDescription[];
}

/** Short stable hash (FNV-1a), so two long tool names that share a start stay apart. */
function digest(text: string): string {
  let hash = 0x811c9dc5;
  for (let i = 0; i < text.length; i++) {
    hash ^= text.charCodeAt(i);
    hash = Math.imul(hash, 0x01000193) >>> 0;
  }
  return hash.toString(16).padStart(8, "0");
}

/** Characters of a failure shown to the reader. The model gets all of it. */
const MAX_REASON = 300;

/** OpenAI and Gemini refuse a whole request when one tool name is over 64 characters or starts with a digit. */
const MAX_TOOL_NAME = 64;

/** The name the model sees. A long one keeps its start and a hash of the whole, so two long names stay apart. */
function providerToolName(qualified: string): string {
  const name = /^[0-9]/.test(qualified) ? `_${qualified}` : qualified;
  if (name.length <= MAX_TOOL_NAME) return name;
  return `${name.slice(0, MAX_TOOL_NAME - 9)}_${digest(qualified)}`;
}

/** A server's hints read as the MCP specification defines them: a tool that says nothing is assumed
 * able to change and lose things. */
export function toAnnotations(hints?: McpToolHints): ToolAnnotations {
  const readOnly = hints?.readOnlyHint === true;
  const destructive = readOnly ? false : hints?.destructiveHint !== false;
  const idempotent = hints?.idempotentHint === true;
  const openWorld = hints?.openWorldHint !== false;

  return {
    serverHints: true,
    readOnly,
    readOnlyHint: readOnly,
    destructive,
    destructiveHint: destructive,
    idempotent,
    idempotentHint: idempotent,
    openWorld,
    openWorldHint: openWorld,
  };
}

export function describeMcpTool(
  serverId: string,
  tool: McpToolDescription,
  call: (serverId: string, toolName: string, args: Record<string, unknown>, correlationId?: string) => Promise<
    | {
        success: boolean;
        text?: string;
        error?: string;
        app?: { uri: string; html: string };
      }
    | undefined
  >,
): ToolSpec {
  const { parameters, required, note } = toolArguments(tool.inputSchema);
  const name = providerToolName(tool.qualifiedName);

  const described = tool.description || `The ${tool.name} tool from the ${serverId} server.`;
  const summary = note ? `${described} ${note}` : described;

  return {
    name,
    group: "external",
    description: summary,
    parameters,
    required,
    // The server knows which of its arguments may be empty.
    mayBeEmpty: required,
    annotations: toAnnotations(tool.annotations),
    usage: `${shortForm(parameters, required)} → ${summary}`,
    run: async (args, ctx) => {
      // An external tool has to appear in the timeline like a built-in one, or
      // a server that takes ten seconds looks like the app has stopped.
      if (ctx.signal?.aborted) return "Tool execution cancelled.";
      const prepared = fromText(args, parameters);
      if ("error" in prepared) return `TOOL RESULT (${name}): Failed - ${prepared.error}`;
      const stepId = ctx.newId();
      ctx.pushStep({
        id: stepId,
        type: "extension",
        content: `${ctx.t("callingTool")} **${tool.name}** · ${serverId}`,
        isComplete: false,
      });

      const abortPromise = new Promise<null>((resolve) => {
        ctx.signal?.addEventListener("abort", () => resolve(null), { once: true });
      });

      const result = await Promise.race([
        call(serverId, tool.name, prepared.args, ctx.correlationId),
        abortPromise,
      ]);

      if (ctx.signal?.aborted) {
        ctx.patchStep(stepId, { isComplete: true });
        ctx.syncSteps();
        return "Tool execution cancelled.";
      }

      if (!result) {
        ctx.patchStep(stepId, { isComplete: true, type: "error" });
        ctx.syncSteps();
        return `TOOL RESULT (${name}): The ${serverId} server is unavailable.`;
      }

      if (!result.success) {
        ctx.patchStep(stepId, {
          isComplete: true,
          type: "error",
          content: `${ctx.t("toolCallFailed")} **${tool.name}** · ${serverId}`,
          reason: (result.error || "unknown error").slice(0, MAX_REASON),
        });
        ctx.syncSteps();
        return `TOOL RESULT (${name}): Failed - ${result.error || "unknown error"}`;
      }

      ctx.patchStep(stepId, {
        isComplete: true,
        content: `${ctx.t("calledTool")} **${tool.name}** · ${serverId}`,
      });

      // A widget is shown, never described to the model: the markup came from
      // somebody else's server and has no business in the context window.
      if (result.app?.html) {
        ctx.pushStep({
          id: ctx.newId(),
          type: "app",
          content: serverId,
          isComplete: true,
          app: { serverId, html: result.app.html },
        });
      }

      ctx.syncSteps();

      return `TOOL RESULT (${name}):\n${result.text}`;
    },
  };
}

/** Replaces every external tool wholesale. A stopped server must not leave its tools in the
 * catalogue, having been offered as available. */
export function syncMcpTools(
  servers: McpServerState[],
  call: (serverId: string, toolName: string, args: Record<string, unknown>, correlationId?: string) => Promise<
    | {
        success: boolean;
        text?: string;
        error?: string;
        app?: { uri: string; html: string };
      }
    | undefined
  >,
): number {
  unregisterGroup("external");

  const specs: ToolSpec[] = [];
  for (const server of servers) {
    // A server that crashed is idle, and a call starts it again.
    if (server.status !== "ready" && server.status !== "idle") continue;
    for (const tool of server.tools) {
      specs.push(describeMcpTool(server.id, tool, call));
    }
  }

  // tool_search comes and goes with the tools it searches. The registry offers it only once they are deferred.
  if (specs.length > 0) registerTools([...specs, toolSearch]);
  return specs.length;
}
