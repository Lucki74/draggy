import { logSwallow } from "../logger";
import type { SettingsTab } from "../settings/pages";
import type { ViewMode } from "../app/AppShell";
import type { DockLayout } from "../app/dockLayout";

/** Where the user was when the window reloaded. Kept for this window only, so a restart opens as it always did. */

export interface Place {
  /** The open project. The chat is one of its chats. */
  workspaceId: string;
  chatId: string | null;
  view: ViewMode;
  settingsTab: SettingsTab;
  docks: Record<string, DockLayout>;
  dockWidth: number;
  canvas: { workspaceId: string; path: string } | null;
}

/** A place in a transcript: the row at the top edge, and how far that row has moved past it. */
export interface ReadingPlace {
  chatId: string;
  row: number;
  offset: number;
}

const PLACE_KEY = "draggy_reload_place";

type Kept = Place & { reading: ReadingPlace | null };

/** Undefined until read. Read once: only the page that loads right after a reload goes back anywhere. */
let returning: Kept | null | undefined;
/** The shell is on screen, so the place has served. A shell built anew in the same page opens as it always did. */
let arrived = false;
let readPlace: (() => Place) | null = null;
let readReading: (() => ReadingPlace | null) | null = null;

/** The shell says where the user is whenever a reload asks. */
export function providePlace(read: () => Place): () => void {
  arrived = true;
  readPlace = read;
  return () => {
    if (readPlace === read) readPlace = null;
  };
}

export function provideReading(read: () => ReadingPlace | null): () => void {
  readReading = read;
  return () => {
    if (readReading === read) readReading = null;
  };
}

export function keepPlace(): void {
  if (!readPlace) return;
  try {
    sessionStorage.setItem(PLACE_KEY, JSON.stringify({ ...readPlace(), reading: readReading?.() ?? null } satisfies Kept));
    returning = undefined;
    arrived = false;
  } catch (error) {
    logSwallow("app", error, "the window opens on the newest chat instead");
  }
}

function kept(): Kept | null {
  if (returning !== undefined) return returning;
  returning = null;
  try {
    const saved = sessionStorage.getItem(PLACE_KEY);
    sessionStorage.removeItem(PLACE_KEY);
    if (saved) returning = JSON.parse(saved) as Kept;
  } catch (error) {
    logSwallow("app", error, "the window opens on the newest chat instead");
  }
  return returning;
}

/** The place to open on, or null when the window was not reloaded or opens in another project.
 * That project doesn't list the chat, so the screen would be empty while messages still went to it. */
export function returningTo(workspaceId: string): Place | null {
  if (arrived) return null;
  const place = kept();
  return place?.workspaceId === workspaceId ? place : null;
}

/** Where the transcript of this chat was, until `readingRestored` or another chat opens. */
export function readingIn(chatId: string): ReadingPlace | null {
  const reading = kept()?.reading;
  return reading?.chatId === chatId ? reading : null;
}

export function readingRestored(): void {
  if (returning) returning = { ...returning, reading: null };
}
