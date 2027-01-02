import { splitText } from "../platform/stagedArgs";
import type { Message, MessageVersion, SearchStep } from "../types";

/** A reply the user stopped: how it is kept, and what the model is told about it on later turns. */

/** Steps that are not a call, so a stop leaves none of them unfinished. */
const NOT_CALLS = new Set<SearchStep["type"]>(["thinking", "text", "loading", "tool_call", "steer"]);

const LABEL_CHARS = 120;

/** The steps of a stopped turn: nothing spins on, and a call the stop cut off says so. */
function settleStopped(steps: SearchStep[], unfinished: ReadonlySet<string>): SearchStep[] {
  return steps
    .filter((step) => step.isComplete || !["loading", "text", "tool_call"].includes(step.type))
    .map((step) => {
      const cutOff = unfinished.has(step.id) || (!step.isComplete && !NOT_CALLS.has(step.type));
      if (step.isComplete && !cutOff) return step;
      return { ...step, isComplete: true, ...(cutOff ? { unfinished: true } : {}) };
    });
}

/** The reply as it stood on screen at the stop. Its streaming text is still a step then, and a message sent at once
 * is answered before the stopped turn can write that text itself. */
export function stopReply(message: Message): Message {
  const steps = message.steps ?? [];
  const streaming = steps.find((step) => step.type === "text" && !step.isComplete)?.content ?? "";
  const before = message.textContent ?? "";
  const added = before && streaming.startsWith(before) ? streaming.slice(before.length) : streaming;
  return {
    ...message,
    stopped: true,
    ...(streaming ? { content: (message.content || "") + added, textContent: streaming } : {}),
    ...(message.steps ? { steps: settleStopped(steps, new Set()) } : {}),
  };
}

/** What a stopped turn may still write while it unwinds: how its calls ended, never more words. */
export function lateWrites(message: Message, change: Partial<MessageVersion>): Partial<MessageVersion> {
  const late: Partial<MessageVersion> = {};
  if (change.metrics) late.metrics = change.metrics;
  if (change.steps) {
    const unfinished = new Set((message.steps ?? []).filter((step) => step.unfinished).map((step) => step.id));
    late.steps = settleStopped(change.steps, unfinished);
  }
  return late;
}

function callName(step: SearchStep): string {
  const tool = step.approval?.tool ?? step.tool ?? "";
  const label = (step.approval ? (step.approval.target ?? "") : step.content).replace(/\*\*/g, "").replace(/\s+/g, " ").trim();
  const short = label.length > LABEL_CHARS ? `${splitText(label, LABEL_CHARS)[0]}…` : label;
  return tool && short ? `${tool} (${short})` : tool || short;
}

/** Said right after the words of a stopped reply: where it was cut off, and which calls never finished. */
export function stoppedReplyNote(message: Message): string {
  const steps = message.steps ?? [];
  const thinking = steps[steps.length - 1]?.type === "thinking";
  const where = message.content?.trim()
    ? "here. They saw nothing after this point."
    : `${thinking ? "while you were thinking, " : ""}before you had written any of it.`;
  const calls = [...new Set(steps.filter((step) => step.unfinished).map(callName).filter(Boolean))];
  const open = calls.length > 0 ? ` Not finished when it stopped: ${calls.join("; ")}.` : "";
  return `[The user stopped this reply ${where}${open} Do not continue it unless they ask.]`;
}
