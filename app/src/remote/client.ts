// @ts-expect-error The existing browser helpers are plain JavaScript.
import { CONNECT_TAG, PAIR_TAG, fromBase64, initiate, keyPair, newKeyPair, toBase64 } from "../../../shared/remote-client/noise.js";
// @ts-expect-error The existing browser helpers are plain JavaScript.
import { deviceMessage, deviceUrl, readOffer } from "../../../shared/remote-client/client.js";

const STORE = "draggy-remote";
const encoder = new TextEncoder();
const decoder = new TextDecoder();

export type RemoteMessage = Record<string, unknown> & { t: string };
export type RemoteApi = {
  connected: boolean;
  send: (message: Record<string, unknown>) => void;
  rpc: (channel: string, args?: unknown[]) => Promise<unknown>;
  subscribe: (channel: string, callback: (value: unknown, channel: string) => void) => () => void;
  prompt: (text: string, code?: boolean) => void;
  newChat: (code?: boolean) => void;
  stop: () => void;
  forget: () => void;
  dispose: () => void;
  onStatus: (callback: (status: string, working: boolean) => void) => () => void;
  onMessage: (callback: (message: RemoteMessage) => void) => () => void;
};

export type RemoteEvents = {
  onOpen?: () => void;
  onReply?: (text: string) => void;
  onReplySnapshot?: (text: string) => void;
  onReplyStart?: () => void;
  onApproval?: (message: { id: string; text: string }) => void;
  onNotice?: (text: string) => void;
};

const wait = (ms: number) => new Promise((resolve) => setTimeout(resolve, ms));

type RemoteError = Error & { code: string };

export function remoteError(code: string): RemoteError {
  // Error messages are codes until the UI translates them.
  const error = { name: "RemoteError", message: code, code } as RemoteError;
  error.code = code;
  return error;
}

export function createRemoteClient(events: RemoteEvents = {}): RemoteApi {
  let socket: WebSocket | null = null;
  let transport: { seal: (bytes: Uint8Array) => Promise<Uint8Array>; open: (bytes: Uint8Array) => Promise<Uint8Array> } | null = null;
  let queue = Promise.resolve();
  let retryTimer: number | undefined;
  let retry = 1000;
  let closedForGood = false;
  let generation = 0;
  let nextId = 0;
  let partial = "";
  let snapshot = "";
  let snapshotStarted = false;
  let snapshotContinuing = false;
  const pending = new Map<string, { resolve: (value: unknown) => void; reject: (error: RemoteError) => void; timer: number }>();
  const chunks = new Map<string, string>();
  const listeners = new Map<string, Set<(value: unknown, channel: string) => void>>();
  const statusListeners = new Set<(status: string, working: boolean) => void>();
  const messageListeners = new Set<(message: RemoteMessage) => void>();

  const show = (status: string, working = false) => {
    for (const callback of statusListeners) callback(status, working);
  };

  const failPending = (error: RemoteError) => {
    for (const waiting of pending.values()) {
      clearTimeout(waiting.timer);
      waiting.reject(error);
    }
    pending.clear();
    chunks.clear();
    partial = "";
    snapshot = "";
    snapshotStarted = false;
    snapshotContinuing = false;
  };

  const send = (json: string, onFailure?: (error: unknown) => void) => {
    const currentSocket = socket;
    const currentTransport = transport;
    const currentGeneration = generation;
    if (!currentTransport || currentSocket?.readyState !== WebSocket.OPEN) return false;
    queue = queue.then(async () => {
      if (generation !== currentGeneration || socket !== currentSocket || transport !== currentTransport || currentSocket.readyState !== WebSocket.OPEN) return;
      const sealed = await currentTransport.seal(encoder.encode(json));
      if (generation === currentGeneration && socket === currentSocket && transport === currentTransport && currentSocket.readyState === WebSocket.OPEN) {
        currentSocket.send(new Uint8Array(sealed).buffer);
      }
    }).catch((error: unknown) => {
      // A failed seal rejects only this request; later sends can still use the connection.
      onFailure?.(error);
    });
    return true;
  };

  const subscribe = (channel: string, callback: (value: unknown, channel: string) => void) => {
    let callbacks = listeners.get(channel);
    if (!callbacks) {
      callbacks = new Set();
      listeners.set(channel, callbacks);
      send(deviceMessage("listen", { channel }));
    }
    callbacks.add(callback);
    return () => {
      callbacks.delete(callback);
      if (callbacks.size === 0) {
        listeners.delete(channel);
        send(deviceMessage("unlisten", { channel }));
      }
    };
  };

  const receive = (message: RemoteMessage) => {
    for (const callback of messageListeners) callback(message);
    switch (message.t) {
      case "reply": {
        partial += String(message.text ?? "");
        if (!message.more) {
          events.onReply?.(partial);
          partial = "";
        }
        break;
      }
      case "replySnapshot": {
        const part = String(message.text ?? "");
        if (message.reset) {
          events.onReplyStart?.();
          snapshot = part;
          snapshotStarted = true;
          snapshotContinuing = Boolean(message.more);
        } else if (snapshotStarted && snapshotContinuing) {
          snapshot += part;
          snapshotContinuing = Boolean(message.more);
        } else {
          snapshot = part;
          snapshotStarted = true;
          snapshotContinuing = Boolean(message.more);
        }
        if (message.more) break;
        events.onReplySnapshot?.(snapshot);
        snapshot = "";
        snapshotStarted = false;
        snapshotContinuing = false;
        partial = "";
        break;
      }
      case "status":
        show(String(message.working ? "working" : "connected"), Boolean(message.working));
        break;
      case "approval":
        events.onApproval?.(message as unknown as { id: string; text: string });
        break;
      case "notice":
        events.onNotice?.(String(message.text ?? ""));
        break;
      case "rpcResult": {
        const waiting = pending.get(String(message.id));
        if (!waiting) break;
        pending.delete(String(message.id));
        clearTimeout(waiting.timer);
        if (message.error) waiting.reject(remoteError("requestFailed"));
        else waiting.resolve(message.result);
        break;
      }
      case "chunk": {
        const key = `${message.channel}:${message.id}`;
        const text = (chunks.get(key) ?? "") + String(message.text ?? "");
        if (message.more) {
          chunks.set(key, text);
          break;
        }
        chunks.delete(key);
        try {
          const complete = JSON.parse(text) as RemoteMessage;
          if (message.channel === "result") {
            const id = String(complete.id);
            const waiting = pending.get(id);
            if (waiting) {
              pending.delete(id);
              clearTimeout(waiting.timer);
              if (complete.error) waiting.reject(remoteError("requestFailed"));
              else waiting.resolve(complete.result);
            }
          } else {
            for (const callback of listeners.get(String(message.channel)) ?? []) callback(complete.value, String(message.channel));
          }
        } catch {
          events.onNotice?.("couldNotReadResponse");
        }
        break;
      }
      case "event":
        for (const callback of listeners.get(String(message.channel)) ?? []) callback(message.value, String(message.channel));
        break;
      case "confirm":
        events.onNotice?.("desktopApproval");
        break;
    }
  };

  const rpc = (channel: string, args: unknown[] = []) => {
    const id = `w${Date.now().toString(36)}-${(++nextId).toString(36)}`;
    return new Promise((resolve, reject) => {
      const timer = window.setTimeout(() => {
        if (pending.delete(id)) reject(remoteError("rpcTimeout"));
      }, 120000);
      pending.set(id, { resolve, reject, timer });
      if (!send(deviceMessage("rpc", { id, channel, args }), () => {
        if (pending.delete(id)) {
          clearTimeout(timer);
          reject(remoteError("requestFailed"));
        }
      })) {
        pending.delete(id);
        clearTimeout(timer);
        reject(remoteError("notConnected"));
      }
    });
  };

  const scheduleRetry = (reason: string) => {
    if (closedForGood) return;
    show(reason === "offline" ? "offline" : "disconnected");
    retryTimer = window.setTimeout(() => {
      retryTimer = undefined;
      void dial().catch(() => scheduleRetry("error"));
    }, retry);
    retry = Math.min(retry * 2, 30000);
  };

  const dial = async () => {
    if (closedForGood) return;
    if (retryTimer !== undefined) {
      window.clearTimeout(retryTimer);
      retryTimer = undefined;
    }
    const currentGeneration = ++generation;
    const offer = readOffer(location.hash);
    let saved = loadSaved();
    let pairing = null;
    let local;
    if (offer) {
      local = await newKeyPair();
      pairing = offer;
      saved = { relay: offer.relay, room: offer.room, key: offer.key, private: toBase64(local.raw) };
      history.replaceState(null, "", location.pathname);
    } else if (saved) {
      local = await keyPair(fromBase64(saved.private));
    } else {
      show("scan");
      return;
    }
    show(pairing ? "pairing" : "connecting");
    const hello = pairing ? JSON.stringify({ name: deviceName() }) : "{}";
    const handshake = await initiate({
      local,
      app: fromBase64(saved.key),
      room: fromBase64(saved.room),
      secret: pairing ? fromBase64(pairing.secret) : null,
      payload: encoder.encode(hello),
    });
    const tag = handshake.frame[0];
    if (tag !== (pairing ? PAIR_TAG : CONNECT_TAG)) throw remoteError("badHandshake");
    const currentSocket = new WebSocket(deviceUrl(saved.relay, saved.room));
    socket = currentSocket;
    currentSocket.binaryType = "arraybuffer";
    let answered = false;
    currentSocket.addEventListener("open", () => {
      if (generation === currentGeneration && socket === currentSocket) currentSocket.send(handshake.frame);
    });
    currentSocket.addEventListener("message", (event) => {
      const bytes = new Uint8Array(event.data as ArrayBuffer);
      queue = queue.then(async () => {
        if (generation !== currentGeneration || socket !== currentSocket) return;
        if (!answered) {
          answered = true;
          const done = await handshake.finish(bytes);
          transport = done.transport;
          if (pairing) {
            const { deviceId } = JSON.parse(decoder.decode(done.payload));
            localStorage.setItem(STORE, JSON.stringify({ ...saved, deviceId }));
            events.onNotice?.("paired");
          }
          retry = 1000;
          show("connected");
          events.onOpen?.();
          chunks.clear();
          partial = "";
          snapshot = "";
          snapshotStarted = false;
          snapshotContinuing = false;
          for (const channel of listeners.keys()) send(deviceMessage("listen", { channel }));
          return;
        }
        receive(JSON.parse(decoder.decode(await transport?.open(bytes))) as RemoteMessage);
      }).catch(() => {
        if (generation === currentGeneration && socket === currentSocket) currentSocket.close();
      });
    });
    currentSocket.addEventListener("close", (event) => {
      if (generation !== currentGeneration || socket !== currentSocket) return;
      if (socket === currentSocket) {
        socket = null;
        transport = null;
      }
      failPending(remoteError(event.reason === "offline" ? "offline" : "disconnected"));
      if (pairing && !answered) {
        show("pairing-failed");
        return;
      }
      scheduleRetry(event.reason === "offline" ? "offline" : "disconnected");
    });
  };

  const forget = () => {
    closedForGood = true;
    generation += 1;
    if (retryTimer !== undefined) window.clearTimeout(retryTimer);
    retryTimer = undefined;
    localStorage.removeItem(STORE);
    socket?.close();
    socket = null;
    transport = null;
    failPending(remoteError("forgot"));
    show("forgot");
  };

  const hashchange = () => {
    if (readOffer(location.hash)) location.reload();
  };
  addEventListener("hashchange", hashchange);
  void dial().catch(() => scheduleRetry("error"));

  return {
    get connected() { return Boolean(transport && socket?.readyState === WebSocket.OPEN); },
    send: (message) => send(JSON.stringify(message)),
    rpc,
    subscribe,
    prompt: (text, code) => {
      send(deviceMessage("prompt", code === undefined ? { text } : { text, code }));
    },
    newChat: (code) => {
      send(deviceMessage("new", code === undefined ? {} : { code }));
    },
    stop: () => { send(deviceMessage("stop")); },
    forget,
    dispose: () => {
      closedForGood = true;
      generation += 1;
      if (retryTimer !== undefined) window.clearTimeout(retryTimer);
      retryTimer = undefined;
      failPending(remoteError("forgot"));
      socket?.close();
      socket = null;
      transport = null;
      removeEventListener("hashchange", hashchange);
    },
    onStatus: (callback) => { statusListeners.add(callback); return () => statusListeners.delete(callback); },
    onMessage: (callback) => { messageListeners.add(callback); return () => messageListeners.delete(callback); },
  };
}

function loadSaved() {
  try {
    const saved = JSON.parse(localStorage.getItem(STORE) ?? "null");
    return saved && saved.relay && saved.room && saved.key && saved.private ? saved : null;
  } catch {
    return null;
  }
}

function deviceName() {
  const agent = navigator.userAgent;
  if (/iPhone/.test(agent)) return "iPhone";
  if (/iPad/.test(agent)) return "iPad";
  if (/Android/.test(agent)) return "Android device";
  if (/Mac/.test(agent)) return "Mac";
  if (/Windows/.test(agent)) return "Windows PC";
  if (/Linux/.test(agent)) return "Linux PC";
  return "Device";
}

export { wait };
