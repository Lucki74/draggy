/** Installs `window.draggy` when the page runs inside Tauri, and does nothing outside it. Import it before anything reads the API. */

import { listen } from "@tauri-apps/api/event";
import type { UnlistenFn } from "@tauri-apps/api/event";
import { createDraggyApi } from "./draggyApi";
import type { IpcLike } from "./draggyApi";
import { logRendererEvent } from "../logger";
import { callAsPage } from "./page";
import { inTurn, stagedChunks } from "./stagedArgs";

type Listener = (event: unknown, value: unknown) => void;

/** Tauri rejects with a bare string; callers expect an Error. */
function asError(reason: unknown): Error {
  return reason instanceof Error ? reason : new Error(String(reason));
}

/** Sends a large argument list as staged chunks, then invokes the channel with their id. */
async function invokeStaged(channel: string, chunks: string[]): Promise<unknown> {
  const id = crypto.randomUUID();
  await inTurn(async () => {
    for (let index = 0; index < chunks.length; index += 1) {
      await callAsPage("ipc_stage", { id, index, total: chunks.length, chunk: chunks[index] });
    }
  });
  return callAsPage("ipc_invoke", { channel, args: [], stagedId: id });
}

/** `listen` is async but `removeListener` is not, so a removal before the subscription lands
 * is remembered and applied the moment it does. */
function createTauriIpc(): IpcLike {
  const active = new Map<string, Map<Listener, { unlisten?: UnlistenFn; removed: boolean }>>();
  return {
    invoke: (channel, ...args) => {
      const chunks = stagedChunks(JSON.stringify(args));
      const call = chunks
        ? invokeStaged(channel, chunks)
        : callAsPage("ipc_invoke", { channel, args });
      return call.catch((reason) => {
        // The log's own channels failing must not log through themselves.
        if (!channel.startsWith("logs:")) logRendererEvent("ipc", "WARN", "invoke failed", { channel, error: asError(reason).message });
        throw asError(reason);
      });
    },
    send: (channel, ...args) => {
      callAsPage("ipc_send", { channel, args }).catch((reason) => {
        // The log's own channels failing must not log through themselves.
        if (channel.startsWith("logs:")) return;
        logRendererEvent("ipc", "WARN", "send failed", { channel, error: asError(reason).message });
      });
    },
    on: (channel, listener) => {
      const entry: { unlisten?: UnlistenFn; removed: boolean } = { removed: false };
      if (!active.has(channel)) active.set(channel, new Map());
      active.get(channel)!.set(listener, entry);
      return listen(channel, (event) => listener({}, event.payload))
        .then((unlisten) => {
          if (entry.removed) unlisten();
          else entry.unlisten = unlisten;
        })
        .catch((reason) => logRendererEvent("ipc", "WARN", "listen failed", { channel, error: asError(reason).message }));
    },
    removeListener: (channel, listener) => {
      const entry = active.get(channel)?.get(listener);
      if (!entry) return;
      entry.removed = true;
      entry.unlisten?.();
      active.get(channel)!.delete(listener);
    },
  };
}

if ((window as unknown as { __TAURI_INTERNALS__?: unknown }).__TAURI_INTERNALS__) {
  window.draggy = createDraggyApi(createTauriIpc());
}
