import { createContext, useContext, useMemo } from "react";
import { openFileProblem } from "../chat/openFileContext";
import { swallowed } from "../logger";
import { uiText } from "../i18n";
import { fileNameOf, mediaKindOf, type MediaItem } from "./mediaItem";

/** One way to open a picture, a video or a sound, wherever it is shown. */

/** Shows an item in the viewer, growing out of the picture in `opener`. `among` is what left and right step through. */
type OpenMedia = (item: MediaItem, opener: HTMLElement | null, among: MediaItem[]) => void;

export interface MediaViewerApi {
  open: OpenMedia;
  /** The workspace whose files an answer's links mean: the project, or the folder of a chat without one. */
  workspaceId: string;
  notify: (problem: string) => void;
}

export const MediaViewerContext = createContext<MediaViewerApi>({ open: () => {}, workspaceId: "", notify: () => {} });

/** The media of the chat on screen, asked for only when something opens. */
export const ChatMediaContext = createContext<() => MediaItem[]>(() => []);

type Found = { item: MediaItem } | { problem: string };

const slashes = (path: string) => path.replaceAll("\\", "/");

/** Whether an item is the file a link names: by its place on disk, or by its bare name. */
function isNamed(item: MediaItem, asked: string): boolean {
  const { source } = item;
  const path = source.from === "created" || source.from === "project" ? slashes(source.path ?? "") : "";
  return path === asked || path.endsWith(`/${asked}`) || (!path && item.name === asked);
}

/** Finds the media file a link in an answer names. The nearest place wins: this chat, then its folder, then the
 * created files, which every chat shares. The app looks a file up under the rules of its file tools. */
async function findMedia(link: string, chat: MediaItem[], workspaceId: string): Promise<Found> {
  const asked = slashes(decoded(link).trim()).replace(/^(\.\/)+|^\/(?=[a-z]:\/)/i, "");
  const problem = (reason: "missing" | "refused") => ({ problem: openFileProblem(uiText, asked, { success: false, reason }) ?? "" });
  const kind = mediaKindOf(asked);
  if (!kind) return problem("missing");
  // Pictures are looked up without a click, and only naming another computer's share would contact it.
  if (asked.startsWith("//")) return problem("refused");
  const inChat = chat.findLast((item) => isNamed(item, asked));
  if (inChat) return { item: inChat };

  const name = fileNameOf(asked);
  // A phone has no way to the computer's files: the viewer opens and says that it can't show this one.
  if (!window.draggy) return { item: { kind, name, source: { from: "project", workspaceId, path: asked } } };
  const ask = (workspace: string | null) =>
    window.draggy?.media?.open(workspace, asked).catch(swallowed("media", "the main process already logged this call"));
  const file = await ask(workspaceId);
  if (file?.success) return { item: { kind, name, source: { from: "project", workspaceId, path: file.path, address: file.address } } };
  const made = await ask(null);
  if (made?.success) return { item: { kind, name, source: { from: "created", file: fileNameOf(slashes(made.path)), path: made.path, address: made.address } } };
  return problem(!file || /^There is no |has no folder/.test(file.error) ? "missing" : "refused");
}

/** A link's text as a path. A stray % that is no escape leaves it as written. */
function decoded(link: string): string {
  try {
    return decodeURIComponent(link);
  } catch {
    return link;
  }
}

const placed = new WeakMap<Element, MediaItem>();

/** Keeps what an answer placed by its path: only drawing it finds the file, so no list of the chat knows it. */
export function keepPlaced(element: Element | null, item: MediaItem): void {
  if (element) placed.set(element, item);
}

/** What the answers of the chat around `opener` placed, from top to bottom. */
function placedAround(opener: HTMLElement | null): MediaItem[] {
  const answers = opener?.closest('[data-region="transcript"]')?.querySelectorAll("[data-placed]") ?? [];
  return [...answers].flatMap((element) => placed.get(element) ?? []);
}

/** Opens and finds media within the chat around the caller. */
export function useMedia() {
  const viewer = useContext(MediaViewerContext);
  const chat = useContext(ChatMediaContext);
  return useMemo(() => {
    const open = (item: MediaItem, opener: HTMLElement | null) => viewer.open(item, opener, [...chat(), ...placedAround(opener)]);
    const find = (link: string) => findMedia(link, chat(), viewer.workspaceId);
    /** Opens the file a link or a step names. One that is not there is said in the app's notice. */
    const openPath = async (link: string, opener: HTMLElement | null) => {
      const found = await find(link);
      if ("item" in found) open(found.item, opener);
      else viewer.notify(found.problem);
    };
    return { open, find, openPath };
  }, [viewer, chat]);
}
