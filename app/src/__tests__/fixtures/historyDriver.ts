// Version history fixtures: retry, edit, version switch, rewind and fork over plain message lists. Null fields are
// left out, since core/crates/agent/src/turn_history.rs keeps typed messages that write null as absent.
import { forkAt } from "../../chat/fork";
import { rewindCut } from "../../chat/rewind";
import { editAt, retryAt, shownMessage, shownSlot, switchAt } from "../../agent/turnHistory";
import type { ChatSession, Message } from "../../types";

type Json = Record<string, unknown>;

const withoutNulls = (value: unknown): unknown => JSON.parse(JSON.stringify(value, (key, item) => (item === null && key !== "" ? undefined : item)) ?? "null");

export function historyCase(input: Json): unknown {
  const messages = (input.messages ?? []) as Message[];
  const index = input.index as number;
  switch (input.op) {
    case "shownSlot":
      return messages.map(shownSlot);
    case "shownMessage":
      return withoutNulls(messages.map(shownMessage));
    case "retryAt":
      return withoutNulls(retryAt(messages, index));
    case "editAt":
      return withoutNulls(editAt(messages, index, input.content as string));
    case "switchAt": {
      const out = switchAt(messages, index, input.slot as number);
      return { changed: out !== messages, messages: withoutNulls(out) };
    }
    case "rewindCut":
      return withoutNulls(rewindCut(messages, index));
    case "forkAt": {
      let next = 0;
      const fork = forkAt(input.session as ChatSession, index, "fork", "Fork title", () => `copy-${++next}`);
      if (!fork) return null;
      const { updatedAt: _updatedAt, ...session } = fork.session;
      return withoutNulls({ session, draft: fork.draft ?? null });
    }
    default:
      throw new Error(`no history case for ${JSON.stringify(input)}`);
  }
}
