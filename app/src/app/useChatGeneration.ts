import { useEffect, useRef } from "react";
import { allowedEfforts, isEffortLevel } from "../ai/effort";
import type { AppMode } from "./modes";
import type { AppSettings, ChatSession, EffortLevel } from "../types";

export type Generation = NonNullable<ChatSession["generation"]>;

export function sameGeneration(a: ChatSession["generation"], b: ChatSession["generation"]): boolean {
  return (
    (a?.model ?? "") === (b?.model ?? "") &&
    (a?.effort ?? "") === (b?.effort ?? "") &&
    Boolean(a?.knowsAuto) === Boolean(b?.knowsAuto) &&
    Boolean(a?.noLimits) === Boolean(b?.noLimits) &&
    (a?.limitedModel ?? "") === (b?.limitedModel ?? "") &&
    (a?.personaId ?? "") === (b?.personaId ?? "") &&
    (a?.preset ?? "") === (b?.preset ?? "")
  );
}

/** A level the user picks in the composer. By their rule, new chats start there too. */
export function pickedEffort(rule: AppSettings["newChatStart"], effort: EffortLevel): Partial<AppSettings> {
  return rule === "last" ? { effort, defaultEffort: effort } : { effort };
}

/** How a chat keeps its level. */
export function keptEffort(effort: EffortLevel): Generation {
  return { effort, knowsAuto: true };
}

/** The level a chat was left on. A Max saved before Auto existed was the old default, so it reads as Auto. */
function savedEffort({ effort, knowsAuto }: Generation): EffortLevel | null {
  if (!isEffortLevel(effort)) return null;
  return effort === "max" && !knowsAuto ? "auto" : effort;
}

interface Options {
  ready: boolean;
  chatId: string | null;
  session: ChatSession | undefined;
  mode: AppMode;
  allowMaxInChat: boolean;
  effort: EffortLevel;
  /** Where a chat without a first message starts. */
  startEffort: EffortLevel;
  model: string | null;
  canUseModel: (model: string) => Promise<boolean>;
  applyEffort: (effort: EffortLevel) => void;
  applyModel: (model: string) => void;
  save: (chatId: string, generation: Generation) => void;
}

/** Opening a chat puts back the model and thinking level it was left on, and a blank one starts at `startEffort`.
 * Changes made while it is open are saved by the caller through `save`. */
export function useChatGeneration(options: Options): void {
  const handled = useRef<string | null>(null);
  const started = useRef<string | null>(null);
  const { ready, chatId, session, mode, allowMaxInChat, effort, startEffort, model } = options;
  const latest = useRef(options);
  useEffect(() => {
    latest.current = options;
  });
  const hasSession = Boolean(session);

  useEffect(() => {
    if (!ready || !chatId) return;
    if (!hasSession) {
      if (started.current === chatId) return;
      started.current = chatId;
      // Going back to the chat open before this one restores it again.
      handled.current = null;
      if (startEffort !== effort) latest.current.applyEffort(startEffort);
      return;
    }
    if (handled.current === chatId) return;
    handled.current = chatId;
    // Coming back to a blank chat from this one starts it again.
    started.current = null;

    const { session: current, canUseModel, applyEffort, applyModel, save } = latest.current;
    const saved = current?.generation;
    if (!saved) {
      save(chatId, { ...(model ? { model } : {}), ...keptEffort(effort) });
      return;
    }
    const left = savedEffort(saved);
    if (left && allowedEfforts(mode, allowMaxInChat).includes(left) && left !== effort) applyEffort(left);
    if (saved.model && saved.model !== model) {
      // A model deleted since is skipped, and so is an answer that came after another chat opened.
      void canUseModel(saved.model).then((usable) => {
        if (usable && handled.current === chatId) applyModel(saved.model as string);
      });
    }
  }, [ready, chatId, hasSession, mode, allowMaxInChat, effort, startEffort, model]);
}
