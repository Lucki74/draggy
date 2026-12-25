import { onDiskChange, openState, type CanvasState } from "./drafts";

/** Edits that were not on disk yet when their file was closed, kept until the file is opened again. */
const unsaved = new Map<string, CanvasState>();

const keyOf = (workspaceId: string, path: string) => `${workspaceId}\n${path}`;

export function keepUnsaved(workspaceId: string, path: string, state: CanvasState): void {
  unsaved.set(keyOf(workspaceId, path), state);
}

/** Drops kept edits that reached the disk, unless newer ones took their place. */
export function forgetUnsaved(workspaceId: string, path: string, state: CanvasState): void {
  if (unsaved.get(keyOf(workspaceId, path)) === state) unsaved.delete(keyOf(workspaceId, path));
}

/** The state to open a file with: what is on disk, with the edits kept from last time on top. */
export function reopenState(workspaceId: string, path: string, text: string): CanvasState {
  const kept = unsaved.get(keyOf(workspaceId, path));
  unsaved.delete(keyOf(workspaceId, path));
  return kept ? onDiskChange(kept, text) : openState(text);
}
