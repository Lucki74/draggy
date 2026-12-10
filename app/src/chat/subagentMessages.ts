import type { Message, SearchStep } from "../types";

/** The child's conversation as chat messages: its task, then its reply with every step and its whole answer. */
export function subagentMessages(step: SearchStep): [Message, Message] | null {
  const run = step.subagent;
  if (!run) return null;
  // A stopped child's summary only says it stopped, which the reply's own stopped line already shows.
  const answer = run.reply ?? (run.status === "stopped" ? "" : (run.summary ?? ""));
  return [
    { id: `${step.id}-task`, role: "user", content: run.task },
    { id: `${step.id}-reply`, role: "assistant", content: answer, textContent: answer, steps: run.steps, stopped: run.status === "stopped" },
  ];
}
