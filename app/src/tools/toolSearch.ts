import { TOOL_SEARCH, allTools, availableTools, toolOk } from "./registry";
import type { ToolContext, ToolSpec } from "./registry";
import type { SearchStep } from "../types";

/** Loads held-back external tools the model picks from MORE TOOLS. A loaded tool stays declared for the conversation. */

/** Most tools one word search loads, so a vague query cannot bring the whole list back. */
export const MAX_FOUND_TOOLS = 5;

/** The tools loaded anywhere in these steps. Folded messages keep their steps, so compaction does not unload a tool. */
export function loadedToolNames(steps: SearchStep[]): string[] {
  return [...new Set(steps.flatMap((step) => step.loadedTools ?? []))];
}

/** Every name in the query, when it is a list of names; else the unloaded tools whose name and description share its words. */
export function findTools(query: string, pool: ToolSpec[], loaded: string[] = []): ToolSpec[] {
  const terms = query.split(/[\s,]+/).filter(Boolean);
  const named = terms.map((term) => pool.find((spec) => spec.name === term));
  if (terms.length > 0 && named.every(Boolean)) return named as ToolSpec[];

  const words = query.toLowerCase().split(/[^\p{L}\p{N}]+/u).filter((word) => word.length > 1);
  const score = (spec: ToolSpec) => {
    const name = spec.name.toLowerCase();
    const description = spec.description.toLowerCase();
    return words.reduce((total, word) => total + (name.includes(word) ? 2 : 0) + (description.includes(word) ? 1 : 0), 0);
  };

  return pool
    .filter((spec) => !loaded.includes(spec.name))
    .map((spec) => ({ spec, score: score(spec) }))
    .filter((entry) => entry.score > 0)
    .sort((a, b) => b.score - a.score)
    .slice(0, MAX_FOUND_TOOLS)
    .map((entry) => entry.spec);
}

function searchable(ctx: ToolContext): ToolSpec[] {
  const offered = ctx.environment ? availableTools({ ...ctx.environment, deferToolsAbove: 0 }) : allTools();
  return offered.filter((spec) => spec.group === "external" && spec.name !== TOOL_SEARCH);
}

export const toolSearch: ToolSpec = {
  name: TOOL_SEARCH,
  group: "external",
  description:
    "Load tools listed under MORE TOOLS in your instructions. Pass exact tool names, or a few words about the job. Returns each tool's full description; the tools can be called from then on.",
  parameters: {
    query: {
      type: "string",
      description: "Tool names separated by spaces, or words to match against names and descriptions.",
    },
  },
  required: ["query"],
  usage: '{"query": "github__create_issue"} → that tool\'s description, and the tool becomes callable',
  annotations: {
    readOnly: true,
    readOnlyHint: true,
    destructive: false,
    destructiveHint: false,
    idempotent: true,
    idempotentHint: true,
    openWorld: false,
    openWorldHint: false,
  },
  run: async (args, ctx) => {
    const found = findTools(String(args.query), searchable(ctx), ctx.environment?.loadedTools);
    if (found.length === 0) {
      return toolOk(`TOOL RESULT (${TOOL_SEARCH}): No tool matched. Try a tool name from the list, or other words.`);
    }

    const names = found.map((spec) => spec.name);
    ctx.pushStep({
      id: ctx.newId(),
      type: "extension",
      content: `${ctx.t("loadedTools")} ${names.map((name) => `**${name}**`).join(", ")}`,
      isComplete: true,
      loadedTools: names,
    });
    ctx.syncSteps();

    const schemas = found.map((spec) =>
      JSON.stringify({
        name: spec.name,
        description: spec.description,
        parameters: { type: "object", properties: spec.parameters, required: spec.required },
      }),
    );
    return toolOk(`TOOL RESULT (${TOOL_SEARCH}): Loaded ${names.join(", ")}. Call them directly from now on.\n${schemas.join("\n")}`);
  },
};
