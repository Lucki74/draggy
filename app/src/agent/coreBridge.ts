import type { OutOfContextInfo } from "./agentLoop";
import type { LiveTurn } from "./liveTurn";
import type { GenerationMetrics } from "../llama";
import { editedPlan } from "../research/session";
import type { ResearchPlan } from "../research/run";
import type { PlanItem } from "../plan/plan";
import type { ProviderState } from "../ai/providers";
import type { ApprovalAnswer, SearchStep, UserQuestion, UserReply } from "../types";

/** `AgentEvent` of `src-tauri/src/agent/events.rs`: one event of a turn the app runs, named by its run and chat. A
 * write into the chat carries the chat's revision after it and the reply it wrote into. */
export type CoreAgentEvent = { runId: string; chatId: string; revision?: number; messageId?: string } & CoreEventBody;

export type CoreEventBody =
  | { type: "patch"; content: string; textContent: string; steps: SearchStep[] }
  | { type: "steps"; steps: SearchStep[] }
  | { type: "outOfContext"; value: boolean }
  | { type: "metrics"; metrics: GenerationMetrics }
  | { type: "live"; live: LiveTurn }
  | { type: "grant"; tool: string; target: string | null }
  | { type: "plan"; items: PlanItem[] }
  | { type: "approval"; id: string; tool: string; target: string | null; reason: string }
  | { type: "question"; id: string; question: UserQuestion }
  | { type: "researchPlan"; id: string; plan: ResearchPlan }
  | { type: "sandbox"; id: string; ask: "place" | "settled" | "setUp" }
  | { type: "subagentState"; stepId: string; active: boolean; pending: string[] }
  | { type: "childMetrics"; metrics: GenerationMetrics }
  | { type: "childRun"; model: string; active: boolean }
  | { type: "done"; result: CoreTurnResult }
  | { type: "failed"; message: string };

/** `TurnResult` of `events.rs`. */
export interface CoreTurnResult {
  content: string;
  textContent: string;
  steps: SearchStep[];
  metrics: GenerationMetrics | null;
  outOfContext: boolean;
  loops: number;
  exhausted: boolean;
  aborted: boolean;
  toolCalls: Record<string, number>;
  providerState: ProviderState | null;
  toolResults: string[];
  outOfContextInfo: OutOfContextInfo | null;
  budgetStop?: string;
}

/** The card's approve choice, as `start_research` reads it. */
export const APPROVE = "approve";

/** The Rust loop has no sandbox setup on the card yet, so that answer refuses the call. */
export function coreAnswer(answer: ApprovalAnswer): Exclude<ApprovalAnswer, "sandbox"> {
  return answer === "sandbox" ? "no" : answer;
}

export function approvedPlan(reply: UserReply | null, drafted: ResearchPlan): ResearchPlan | null {
  return reply?.choices.includes(APPROVE) ? editedPlan(reply.text, drafted) : null;
}
