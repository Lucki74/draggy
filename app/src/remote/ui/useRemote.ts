import { useCallback, useEffect, useRef, useState, useSyncExternalStore } from "react";
import { swallowed } from "../../logger";
import type { Message } from "../../types";
import { applyDelta } from "../delta";
import type { RemoteChatMeta, RemoteChatPatch, RemoteChatSummary, RemoteState } from "../protocol";
import type { ConnectionStatus, RemoteConnection } from "./connection";

export interface OpenChat extends RemoteChatMeta {
  messages: Message[];
}

/** Adds what the app sent to the messages already held, in the order the app gives. */
export function applyPatch(held: OpenChat | null, patch: RemoteChatPatch): OpenChat {
  const known = new Map((held?.id === patch.chat.id ? held.messages : []).map((message) => [message.id, message]));
  for (const message of patch.messages) known.set(message.id, message);
  for (const [id, delta] of patch.deltas ?? []) known.set(id, applyDelta(known.get(id), delta) as Message);
  const messages = (patch.order ?? [...known.keys()]).flatMap((id) => known.get(id) ?? []);
  return { ...patch.chat, messages };
}

export interface Remote {
  status: ConnectionStatus;
  state: RemoteState | null;
  chats: RemoteChatSummary[];
  chat: OpenChat | null;
  /** The open chat is gone from the app, or was never there. */
  missing: boolean;
  /** What opens the page could not be read. */
  startFailed: boolean;
  /** The open chat could not be read. */
  chatFailed: boolean;
  /** Reads again what failed. */
  retry: () => void;
}

/** Everything the app shares, kept current while the link is up and fetched again each time it returns. */
export function useRemote(connection: RemoteConnection, chatId: string | null, onError: (error: unknown) => void): Remote {
  const status = useSyncExternalStore(connection.onStatus, () => connection.status);
  const [state, setState] = useState<RemoteState | null>(null);
  const [chats, setChats] = useState<RemoteChatSummary[]>([]);
  const [chat, setChat] = useState<OpenChat | null>(null);
  const [missingId, setMissingId] = useState<string | null>(null);
  /** What could not be read: the first screen, or a chat by its id. */
  const [startFailed, setStartFailed] = useState(false);
  const [failedId, setFailedId] = useState<string | null>(null);
  const [attempt, setAttempt] = useState(0);
  /** Goes up when an update of the open chat was missed, to read that chat again. */
  const [gaps, setGaps] = useState(0);
  const openId = useRef(chatId);
  const revision = useRef<number | undefined>(undefined);
  /** Updates that arrived before the chat they build on, or null when no chat is being read. */
  const early = useRef<RemoteChatPatch[] | null>(null);
  const connected = status === "connected";

  const receive = useCallback((patch: RemoteChatPatch) => {
    if (patch.chat.id !== openId.current) return;
    if (patch.base !== undefined && patch.base !== revision.current) {
      if (early.current) early.current.push(patch);
      else setGaps((last) => last + 1);
      return;
    }
    revision.current = patch.revision;
    setChat((held) => applyPatch(held, patch));
  }, []);

  useEffect(() => {
    const stops = [
      connection.on("state", setState),
      connection.on("chats", setChats),
      connection.on("chat", receive),
      connection.on("resync", () => setAttempt((last) => last + 1)),
    ];
    return () => stops.forEach((stop) => stop());
  }, [connection, receive]);

  useEffect(() => {
    if (!connected) return;
    connection
      .call("start", {})
      .then((first) => {
        setState(first.state);
        setChats(first.chats);
        setStartFailed(false);
      })
      .catch((error: unknown) => {
        setStartFailed(true);
        onError(error);
      });
  }, [connection, connected, onError, attempt]);

  useEffect(() => {
    openId.current = chatId;
    early.current = null;
    if (!connected) return;
    if (!chatId) {
      connection.call("chats.close", {}).catch(swallowed("remote", "the computer drops the chat with the connection"));
      return;
    }
    const waiting: RemoteChatPatch[] = [];
    early.current = waiting;
    const opened = () => {
      if (early.current === waiting) early.current = null;
    };
    connection
      .call("chats.open", { chatId, deltas: true })
      .then((patch) => {
        setFailedId(null);
        opened();
        receive(patch);
        for (const later of waiting) if (later.revision! > (patch.revision ?? 0)) receive(later);
      })
      .catch((error: unknown) => {
        opened();
        if (error instanceof Error && error.message === "not_found") setMissingId(chatId);
        else {
          setFailedId(chatId);
          onError(error);
        }
      });
  }, [connection, connected, chatId, receive, onError, attempt, gaps]);

  const retry = useCallback(() => {
    setStartFailed(false);
    setFailedId(null);
    setMissingId(null);
    setAttempt((last) => last + 1);
  }, []);

  return {
    status,
    state,
    chats,
    chat: chat?.id === chatId ? chat : null,
    missing: chatId !== null && missingId === chatId,
    startFailed: connected && startFailed,
    chatFailed: connected && chatId !== null && failedId === chatId,
    retry,
  };
}
