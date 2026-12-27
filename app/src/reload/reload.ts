import { keepDraftFiles, saveDraftTexts } from "../chat/composerDrafts";
import { logRendererEvent, logSwallow } from "../logger";
import { onMac, pressedLetter } from "../ui/shortcuts";
import { keepPlace } from "./place";
import { endUnfinished, lookForUnfinished, saveUnfinished, unfinished, type Unfinished } from "./unfinished";

/** The page a browser bar steers, which the reload key goes to while that pane has the keys. */
interface PageInPane {
  holds: (element: Element | null) => boolean;
  /** The native page is on screen. Its keys never reach this window. */
  nativeShown: () => boolean;
  reload: () => void;
}

let pane: PageInPane | null = null;

export function providePageInPane(page: PageInPane): () => void {
  pane = page;
  return () => {
    if (pane === page) pane = null;
  };
}

/** Command+R on macOS; Ctrl+R and F5 elsewhere. Shift is the browsers' reload without the cache, which here is the same. */
export function isReloadKey(event: Pick<KeyboardEvent, "key" | "code" | "ctrlKey" | "metaKey" | "altKey">, mac = onMac()): boolean {
  if (event.altKey) return false;
  if (mac) return event.metaKey && !event.ctrlKey && pressedLetter(event) === "r";
  return !event.metaKey && (event.key === "F5" || event.key === "BrowserRefresh" || (event.ctrlKey && pressedLetter(event) === "r"));
}

/** Replaced in tests: jsdom cannot load a page again. */
export const page = { load: () => window.location.reload() };

export const RELOAD_EVENT = "draggy:reload-window";

/** For the command palette: the same reload as the key, with the same question. */
export const askToReload = () => void window.dispatchEvent(new Event(RELOAD_EVENT));

let leaving = false;

/** How long a stopped reply may take to write its last words. */
const END_WAIT_MS = 3000;

const atMost = (work: Promise<unknown>) => Promise.race([work, new Promise((resolve) => setTimeout(resolve, END_WAIT_MS))]);

/** Loads Draggy's window again when nothing would be lost. Otherwise does nothing and answers what is unfinished. */
export async function reloadWindow({ anyway = false } = {}): Promise<Unfinished[]> {
  if (leaving) return [];
  leaving = true;
  try {
    await atMost(Promise.all([saveUnfinished(), lookForUnfinished()]));
    const held = unfinished();
    if (held.length > 0 && !anyway) return held;
    if (!(await keepDraftFiles()) && !anyway) return ["files"];
    // Also when nothing is held: an idle shell needs no question, but Rust would keep it open for no one.
    await atMost(endUnfinished());
    saveDraftTexts();
    keepPlace();
    await atMost(Promise.resolve(window.draggy?.saveAll?.()));
    logRendererEvent("app", "INFO", "window reloaded by the user", { ended: held.join(",") });
    page.load();
    return [];
  } catch (error) {
    logSwallow("app", error, "the window stays as it is");
    return [];
  } finally {
    leaving = false;
  }
}

/** Reloads whatever has the keys: the pane's page, or the window through `reloadShell`. */
export function reloadInFront(reloadShell: () => void, target: Element | null = document.activeElement): void {
  if (pane && (pane.holds(target) || (!document.hasFocus() && pane.nativeShown()))) pane.reload();
  else reloadShell();
}
