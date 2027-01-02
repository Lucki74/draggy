import { invoke } from "@tauri-apps/api/core";

let page: string | undefined;
let opening: Promise<void> | undefined;

/** Calls one of the app's own commands with the key that says the call comes from the page and not from a frame in it.
 * The page asks for the key with its first call. Another window gets none, and its calls are not asked for one. */
export function callAsPage<T>(command: string, args: Record<string, unknown> = {}): Promise<T> {
  if (page !== undefined) return invoke<T>(command, { ...args, page });
  opening ??= invoke<string>("ipc_open").then(
    (key) => void (page = key),
    () => {}, // silent-ok: the call that follows is refused with the reason if it needed a key.
  );
  return opening.then(() => invoke<T>(command, { ...args, page }));
}
