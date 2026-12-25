import { onDiskChange, openState, pathKey, type CanvasState } from "./drafts";

/** Edits that were not on disk yet when their file was closed, kept until the file is opened again. */
const unsaved = new Map<string, CanvasState>();

const keyOf = (workspaceId: string, path: string) => `${workspaceId}\n${pathKey(path)}`;

/** The last write of each file that is still on its way. */
const writes = new Map<string, Promise<unknown>>();

/** Resolves once every write of the file asked for so far has ended, well or not. */
export async function writesEnded(workspaceId: string, path: string): Promise<void> {
  await writes.get(keyOf(workspaceId, path));
}

/** Runs a write of a file after the earlier ones, so an older text never lands on a newer one. */
export function writeInTurn<Result>(
  workspaceId: string,
  path: string,
  write: () => Promise<Result>,
): Promise<Result> {
  const key = keyOf(workspaceId, path);
  const writing = writesEnded(workspaceId, path).then(write);
  const ended = Promise.allSettled([writing]).then(() => {
    if (writes.get(key) === ended) writes.delete(key);
  });
  writes.set(key, ended);
  return writing;
}

export function keepUnsaved(workspaceId: string, path: string, state: CanvasState): void {
  unsaved.set(keyOf(workspaceId, path), state);
}

/** Where files went that were just renamed. */
const moves = new Map<string, string>();

/** For the host of an editor: the file has a new name, which the editor may not have heard yet when it closes. */
export function fileMoved(workspaceId: string, from: string, to: string): void {
  moves.set(keyOf(workspaceId, from), to);
}

/** The new place of a file that was renamed while its editor was open. Told once, as another file may take the old name. */
export function takeMove(workspaceId: string, path: string): string | undefined {
  const key = keyOf(workspaceId, path);
  const to = moves.get(key);
  moves.delete(key);
  return to;
}

/** Drops kept edits that reached the disk, unless newer ones took their place. Without a state, whatever is kept. */
export function forgetUnsaved(workspaceId: string, path: string, state?: CanvasState): void {
  const key = keyOf(workspaceId, path);
  if (!state || unsaved.get(key) === state) unsaved.delete(key);
}

/** The state to open a file with: what is on disk, with the edits kept from last time on top. */
export function reopenState(workspaceId: string, path: string, text: string): CanvasState {
  const kept = unsaved.get(keyOf(workspaceId, path));
  unsaved.delete(keyOf(workspaceId, path));
  return kept ? onDiskChange(kept, text) : openState(text);
}
