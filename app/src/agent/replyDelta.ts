import type { SearchStep } from "../types";
import type { CoreAgentEvent } from "./coreBridge";

/** A text that keeps its first `keep` characters and goes on with `add`. */
interface TextDelta {
  keep: number;
  add: string;
}

interface StepDelta {
  index: number;
  set?: Record<string, unknown>;
  grow?: Record<string, TextDelta>;
  gone?: string[];
}

/** `Delta` of `src-tauri/src/agent/events.rs`: what a `patch` changes, or a `steps` when it carries no text. */
export interface ReplyDelta {
  type: "delta";
  seq: number;
  text?: { content: TextDelta; textContent: TextDelta };
  stepCount: number;
  steps: StepDelta[];
}

interface Held {
  seq: number;
  content: string;
  textContent: string;
  steps: SearchStep[];
}

const joined = (held: string, { keep, add }: TextDelta) => held.slice(0, keep) + add;

function changedStep(held: SearchStep | undefined, { set, grow, gone }: StepDelta): SearchStep {
  const step: Record<string, unknown> = { ...held, ...set };
  for (const [name, delta] of Object.entries(grow ?? {})) step[name] = joined(step[name] as string, delta);
  for (const name of gone ?? []) delete step[name];
  return step as unknown as SearchStep;
}

/** Puts the deltas of each run back together, so what comes after reads whole snapshots. A delta that does not
 * follow the one before is dropped, and `resend` asks Rust for the whole reply, one request at a time. */
export function createReplyReader(resend: (runId: string) => Promise<unknown>) {
  const runs = new Map<string, Held>();
  const asked = new Set<string>();

  function read(event: CoreAgentEvent): CoreAgentEvent | null {
    const { runId } = event;
    if (event.type === "done" || event.type === "failed") {
      runs.delete(runId);
      return event;
    }
    if (event.type === "patch" || event.type === "steps") {
      const { content, textContent } = event.type === "patch" ? event : { content: "", textContent: "" };
      runs.set(runId, { seq: 0, content, textContent, steps: event.steps });
      return event;
    }
    if (event.type !== "delta") return event;

    const held = runs.get(runId);
    if (!held || event.seq !== held.seq + 1) {
      runs.delete(runId);
      if (!asked.has(runId)) {
        asked.add(runId);
        void resend(runId).finally(() => asked.delete(runId));
      }
      return null;
    }
    const { chatId, revision, messageId, seq, text, stepCount } = event;
    // The steps that did not change stay the same objects, so their rows do not render again.
    const steps = held.steps.slice(0, stepCount);
    for (const delta of event.steps) steps[delta.index] = changedStep(held.steps[delta.index], delta);
    const from = { runId, chatId, revision, messageId };
    if (!text) {
      runs.set(runId, { ...held, seq, steps });
      return { ...from, type: "steps", steps };
    }
    const content = joined(held.content, text.content);
    const textContent = joined(held.textContent, text.textContent);
    runs.set(runId, { seq, content, textContent, steps });
    return { ...from, type: "patch", content, textContent, steps };
  }

  return { read };
}
