import type { AgentHost, OutOfContextInfo } from "./agentLoop";
import type { LiveTurn } from "./liveTurn";
import type { ReplyDelta } from "./replyDelta";
import type { GenerationMetrics } from "../llama";
import { editedPlan } from "../research/session";
import { swallowed } from "../logger";
import type { CommandSandbox } from "../tools/registry";
import type { ResearchPlan } from "../research/run";
import type { PlanItem } from "../plan/plan";
import type { ProviderState } from "../ai/providers";
import type { ReplyEnding, SearchStep, UserQuestion, UserReply } from "../types";

/** `AgentEvent` of `src-tauri/src/agent/events.rs`: one event of a turn the app runs, named by its run and chat. A
 * write into the chat carries the chat's revision after it and the reply it wrote into. */
export type CoreAgentEvent = { runId: string; chatId: string; revision?: number; messageId?: string } & CoreEventBody;

export type CoreEventBody =
  | { type: "patch"; content: string; textContent: string; steps: SearchStep[] }
  | { type: "steps"; steps: SearchStep[] }
  | ReplyDelta
  | { type: "outOfContext"; value: boolean }
  | { type: "startContext"; context: string }
  | { type: "metrics"; metrics: GenerationMetrics }
  | { type: "live"; live: LiveTurn }
  | { type: "grant"; tool: string; target: string | null }
  | { type: "plan"; items: PlanItem[] }
  | { type: "approval"; id: string; tool: string; target: string | null; reason: string }
  | { type: "question"; id: string; question: UserQuestion }
  | { type: "researchPlan"; id: string; plan: ResearchPlan }
  | { type: "sandbox"; id: string; ask: "place" | "settled" | "setUp" }
  | { type: "subagentState"; stepId: string; active: boolean; pending: string[] }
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
  ending?: ReplyEnding;
  providerState: ProviderState | null;
  toolResults: string[];
  outOfContextInfo: OutOfContextInfo | null;
  budgetStop?: string;
}

/** The card's approve choice, as `start_research` reads it. */
export const APPROVE = "approve";

type CoreAgentApi = NonNullable<NonNullable<Window["draggy"]>["agent"]>;

/** Answers Rust's `sandbox` request with the web loop's own reads: wait for a setup or start one, then say where
 * commands run now. `turnPlace` is the turn's place when there is nothing to read. */
export function answerSandbox(
  api: CoreAgentApi,
  event: Extract<CoreEventBody, { type: "sandbox" }>,
  host: Pick<AgentHost, "commandPlace" | "sandboxSettled" | "setUpSandbox">,
  turnPlace: CommandSandbox | undefined,
) {
  const done = event.ask === "settled" ? host.sandboxSettled?.() : event.ask === "setUp" ? host.setUpSandbox?.() : undefined;
  const failed = swallowed("agent", "a sandbox read that failed is answered as no answer");
  void Promise.resolve(done)
    .then(() => (host.commandPlace ? host.commandPlace() : turnPlace))
    .then(
      (place) => api.sandbox({ requestId: event.id, place: place ?? null }),
      (error: unknown) => {
        failed(error);
        return api.sandbox({ requestId: event.id, place: null, failed: true });
      },
    )
    .catch(swallowed("agent", "an answer to a turn that ended is dropped"));
}

export function approvedPlan(reply: UserReply | null, drafted: ResearchPlan): ResearchPlan | null {
  return reply?.choices.includes(APPROVE) ? editedPlan(reply.text, drafted) : null;
}
