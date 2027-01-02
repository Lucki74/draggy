import { useEffect, useMemo, useRef } from "react";
import { askForChatName } from "../agent/askName";
import type { TurnInput } from "../agent/agentLoop";
import { modelHistory } from "../agent/turnHistory";
import { applyPersona, applyPersonaToEnvironment, personaOf } from "../chat/personas";
import { firstExchange } from "../chat/chatName";
import { swallowed } from "../logger";
import { noLimitsOf } from "../noLimits/chatFlag";
import type { ChatSession } from "../types";

interface Input {
  /** The chat on screen. */
  chatId: string | null;
  session: ChatSession | undefined;
  /** The chats with a turn in flight. */
  running: string[];
  model: string;
  /** What the chat's next turn is built from, so the engine finds the prompt it already holds. */
  turn: Pick<TurnInput, "settings" | "environment" | "workspaceId">;
  updateSession: (chatId: string, updater: (session: ChatSession) => ChatSession) => void;
  t: (key: string) => string;
}

/** Gives the chat on screen a short name after its first answer, once. A message, a rename, another chat or another
 * model stops the request, and works the same whichever runtime ran the turn: it is no part of one. */
export function useChatNames({ chatId, session, running, model, turn, updateSession, t }: Input) {
  const untitled = t("newDiscussion");
  const exchange = useMemo(() => firstExchange(session, untitled), [session, untitled]);
  const ready = exchange !== null && exchange.model === model && running.length === 0 && turn.settings.nameChats !== false;

  /** Chats answered since the window opened: an older one is never named afterwards. */
  const answered = useRef(new Set<string>());
  const asked = useRef(new Set<string>());
  const latest = useRef({ session, exchange, turn });
  useEffect(() => {
    latest.current = { session, exchange, turn };
    for (const id of running) answered.current.add(id);
  });

  useEffect(() => {
    if (!ready || !chatId || !answered.current.has(chatId) || asked.current.has(chatId)) return;
    const { session: chat, exchange: first, turn: from } = latest.current;
    if (!chat || !first) return;
    asked.current.add(chatId);
    const controller = new AbortController();
    const persona = personaOf(from.settings, chatId, chat);
    const input: TurnInput = {
      settings: applyPersona(from.settings, persona),
      environment: applyPersonaToEnvironment(from.environment, persona),
      model,
      messages: modelHistory(chat.messages),
      compaction: chat.compaction,
      workspaceId: chat.workspaceId ?? from.workspaceId,
      noLimits: noLimitsOf(chatId, chat).noLimits,
    };
    askForChatName(input, chatId, first, controller.signal)
      .then((name) => {
        if (!name || controller.signal.aborted) return;
        // Read again: the person may have named it or written on in the same moment.
        updateSession(chatId, (now) => (firstExchange(now, untitled)?.question === first.question ? { ...now, title: name } : now));
      })
      .catch(swallowed("chat", "the chat keeps its first name"));
    return () => controller.abort();
  }, [ready, chatId, model, untitled, updateSession]);
}
