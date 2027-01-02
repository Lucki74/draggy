import { useEffect, useRef, useState } from "react";
import { askForChatName } from "../agent/askName";
import type { TurnInput } from "../agent/agentLoop";
import type { TurnBase } from "../agent/taskManager";
import { modelHistory } from "../agent/turnHistory";
import { firstExchange } from "../chat/chatName";
import { swallowed } from "../logger";
import { noLimitsOf } from "../noLimits/chatFlag";
import type { ChatSession } from "../types";

interface Input {
  /** The chat on screen, and the model picked there. */
  chatId: string | null;
  model: string;
  sessions: ChatSession[];
  /** The chats with a turn in flight. */
  running: string[];
  enabled: boolean;
  /** What a chat's turn starts with now. It is read as the first turn starts, so the engine finds the prompt it holds. */
  turnBaseOf: (chatId: string) => TurnBase;
  updateSession: (chatId: string, updater: (session: ChatSession) => ChatSession) => void;
  t: (key: string) => string;
}

/** Once more after another chat's message got in the way, and then the chat keeps its first name. */
const MAX_TRIES = 2;

/** Gives each chat a short name after its first answer, also one that runs out of sight or was started from the phone.
 * One is asked for at a time and only while nothing runs. Any message stops the request, whichever runtime runs it. */
export function useChatNames({ chatId, model, sessions, running, enabled, turnBaseOf, updateSession, t }: Input) {
  const untitled = t("newDiscussion");
  /** The chats answered since the window opened: an older one is never named afterwards. */
  const bases = useRef(new Map<string, TurnBase>());
  /** Those of them whose turn is over, the latest last. */
  const ended = useRef<string[]>([]);
  const tries = useRef(new Map<string, number>());
  const asking = useRef<{ chatId: string; question: string; model: string; controller: AbortController } | null>(null);
  const [round, setRound] = useState(0);

  useEffect(() => {
    for (const id of running) if (!bases.current.has(id)) bases.current.set(id, turnBaseOf(id));
    const over = [...bases.current.keys()].filter((id) => !running.includes(id) && !ended.current.includes(id));
    ended.current = [...ended.current.filter((id) => !running.includes(id)), ...over];
  }, [running, turnBaseOf]);

  useEffect(() => {
    const exchangeOf = (id: string) => {
      const session = sessions.find((one) => one.id === id);
      const exchange = firstExchange(session, untitled);
      // Another model picked for the chat on screen is about to take the engine.
      return session && exchange && (id !== chatId || exchange.model === model) ? { session, exchange } : null;
    };
    const idle = enabled && running.length === 0;
    const now = asking.current;
    if (now) {
      if (idle && exchangeOf(now.chatId)?.exchange.question === now.question) return;
      now.controller.abort();
      asking.current = null;
    }
    if (!idle) return;

    for (const id of [...ended.current].reverse()) {
      const base = bases.current.get(id);
      const tried = tries.current.get(id) ?? 0;
      const found = base && tried < MAX_TRIES ? exchangeOf(id) : null;
      if (!base || !found) continue;
      const { session, exchange } = found;
      const controller = new AbortController();
      const request = { chatId: id, question: exchange.question, model: exchange.model, controller };
      asking.current = request;
      tries.current.set(id, tried + 1);
      const input: TurnInput = {
        ...base,
        model: exchange.model,
        messages: modelHistory(session.messages),
        compaction: session.compaction,
        workspaceId: session.workspaceId ?? base.workspaceId,
        noLimits: noLimitsOf(id, session).noLimits,
      };
      askForChatName(input, id, exchange, controller.signal, ended.current.at(-1) === id)
        .then((name) => {
          if (controller.signal.aborted) return;
          tries.current.set(id, MAX_TRIES);
          // Read again: the person may have named it or written on in the same moment.
          if (name) updateSession(id, (current) => (firstExchange(current, untitled)?.question === exchange.question ? { ...current, title: name } : current));
        })
        .catch(swallowed("chat", "the chat keeps its first name"))
        .finally(() => {
          if (asking.current !== request) return;
          asking.current = null;
          setRound((before) => before + 1);
        });
      return;
    }
  }, [chatId, model, sessions, running, enabled, untitled, updateSession, round]);

  useEffect(() => () => asking.current?.controller.abort(), []);
}
