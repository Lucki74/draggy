import { createContext, useMemo, useState } from "react";
import type { ChatSession, SearchStep } from "../types";

/** A request the running turn waits on, and the subagent that makes it. */
export interface OpenAsk {
  step: SearchStep;
  by?: string;
}

const waits = (step: SearchStep) => (step.type === "approval" && step.approval && !step.answer) || (step.type === "question" && step.question && !step.reply);

function openAsks(steps: SearchStep[] | undefined, by?: string): OpenAsk[] {
  return (steps ?? []).flatMap((step) => [...(waits(step) ? [{ step, by }] : []), ...openAsks(step.subagent?.steps, step.subagent?.label || step.subagent?.task)]);
}

/** Whether the turn drawn here waits on an answer, so the calls after the asked one have not begun. */
export const AnswerAwaitedContext = createContext(false);

export const awaitsAnswer = (steps: SearchStep[] | undefined) => openAsks(steps).length > 0;

/** The ids of the requests asked in the place of the message box: the first is on show, the rest wait behind it. */
export const AskPlaceContext = createContext<string[] | null>(null);

/** What the running turn asks, read from the chat itself, so a request counts also where its row is not drawn.
 * In the order it came up: a new one never takes the place of the one on show. */
export function useOpenAsks(chat: ChatSession): { asks: OpenAsk[]; ids: string[] } {
  const steps = chat.isGenerating ? chat.messages.at(-1)?.steps : undefined;
  const open = useMemo(() => openAsks(steps), [steps]);
  const [ids, setIds] = useState<string[]>([]);
  const now = [...ids.filter((id) => open.some((ask) => ask.step.id === id)), ...open.map((ask) => ask.step.id).filter((id) => !ids.includes(id))];
  if (now.join() !== ids.join()) setIds(now);
  return { asks: now.map((id) => open.find((ask) => ask.step.id === id)!), ids };
}
