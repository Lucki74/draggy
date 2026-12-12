// Types for pipeline.mjs.
import type { Corpus, ReplayLog } from "./replay.mjs";
import type { PipelineRun } from "./metrics.mjs";

type ToolCall = { id: string; function: { name: string; arguments: string } };
type ChatMessage = { role: string; content?: string | null; tool_calls?: ToolCall[]; tool_call_id?: string };
export type PipelineChat = (body: { model: string; messages: ChatMessage[]; tools: unknown[] }) => Promise<{
  choices: { message: { role: string; content?: string | null; tool_calls?: ToolCall[] } }[];
}>;
/** The Draggy modules the pipeline drives, as the bench loads them. */
export type PipelineTools = {
  registerBuiltinTools: () => void;
  registerResearchTools: () => void;
  resetRegistry: () => void;
  toolDefinitions: (environment: never) => unknown[];
  runTool: (name: string, args: Record<string, unknown>, context: never, environment: never) => Promise<string>;
  liveRun: (ctx: never) => unknown;
  gatherNudge: (ctx: never) => Promise<string | null>;
  completeRun: (ctx: never, report: string) => Promise<unknown>;
};

export const PIPELINE_SYSTEM: string;
export function runPipelineQuestion(options: {
  chat: PipelineChat;
  model: string;
  maxSteps: number;
  depth?: "quick" | "standard" | "deep";
  corpus: Corpus;
  question: string;
  tools: PipelineTools;
}): Promise<{
  answer: string;
  run: (PipelineRun & { status: string; endedAt?: number }) | null;
  log: ReplayLog;
  toolLog: { tool: string; args: Record<string, unknown>; result: string }[];
  notesRejected: number;
  repeatedQueries: number;
  nudges: number;
  wallMs: number;
}>;
