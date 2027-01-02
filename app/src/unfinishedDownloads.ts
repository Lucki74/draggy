import { logSwallow } from "./logger";
import { safeJsonParse, writeLocalStorage } from "./utils";

/** A download that stopped partway, or a split model with some of its files missing. */
export interface UnfinishedDownload {
  /** The name its first file gets once it is complete. */
  filename: string;
  /** What its files take on the disk. */
  size: number;
  /** What to ask for to go on with it. Missing for one an older version started. */
  reference?: string;
}

/** The disk only has file names, so what each download was asked for is kept here until it ends. */
const REFERENCES_KEY = "draggy_unfinished_downloads";

function references(): Record<string, string> {
  const saved = localStorage.getItem(REFERENCES_KEY);
  if (!saved) return {};
  const read = safeJsonParse<Record<string, string>>(saved);
  if (read && typeof read === "object" && !Array.isArray(read)) return read;
  // Damaged: a copy is kept, as the next download writes a new list.
  writeLocalStorage(`${REFERENCES_KEY}_damaged`, saved);
  return {};
}

export function rememberDownload(filename: string, reference: string): void {
  writeLocalStorage(REFERENCES_KEY, JSON.stringify({ ...references(), [filename]: reference }));
}

export function forgetDownload(filename: string): void {
  const { [filename]: _ended, ...rest } = references();
  writeLocalStorage(REFERENCES_KEY, JSON.stringify(rest));
}

export async function listUnfinishedDownloads(): Promise<UnfinishedDownload[]> {
  try {
    const found = await window.draggy?.gguf?.listUnfinished?.();
    if (!Array.isArray(found)) return [];
    const known = references();
    return found.map((entry) => ({ ...entry, reference: known[entry.filename] }));
  } catch (error) {
    logSwallow("app", error, "listing unfinished downloads failed: none are shown");
    return [];
  }
}

/** Deletes what the download has on disk; false when it is running again or already gone. */
export async function removeUnfinishedDownload(filename: string): Promise<boolean> {
  const result = await window.draggy?.gguf?.removeUnfinished(filename);
  if (!result?.success) return false;
  forgetDownload(filename);
  return true;
}
