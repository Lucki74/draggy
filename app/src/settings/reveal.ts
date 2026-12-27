import { createContext, useContext, useEffect, useRef, useState, type RefObject } from "react";
import type { SettingResult } from "./search";

/** Takes someone from a search result to the setting itself. Rows carry their name in `data-setting`. */

/** A row that waits on the app's backend shows up within this, and pushes the ones below it down. */
const SETTLE_MS = 1000;
const HIGHLIGHT_MS = 2000;

/** Where to land: a search result, or a setting another part of the app sends the user to. */
type Landing = Pick<SettingResult, "name" | "card" | "isPage">;

/** The name of the setting being looked for, for a part of a page that is folded away. */
export const SoughtSetting = createContext<{ name: string } | null>(null);

/** Opens a folded part of a page when the setting looked for is inside it. */
export function useShowWhenSought(names: string[], show: (name: string) => void) {
  const sought = useContext(SoughtSetting);
  const latest = useRef({ names, show });
  useEffect(() => {
    latest.current = { names, show };
  });
  useEffect(() => {
    if (sought && latest.current.names.includes(sought.name)) latest.current.show(sought.name);
  }, [sought]);
}

function find(page: HTMLElement, name: string | undefined): HTMLElement | undefined {
  if (!name) return undefined;
  const settings = [...page.querySelectorAll<HTMLElement>("[data-setting]")];
  // A row goes before the card of the same name; a name the page adds to still holds it.
  const same = settings.filter((element) => element.dataset.setting === name);
  return same.at(-1) ?? settings.find((element) => element.dataset.setting?.includes(name));
}

function scrollTo(page: HTMLElement, element: HTMLElement) {
  element.scrollIntoView({ block: element.offsetHeight > page.clientHeight ? "start" : "center" });
}

/** Moves focus to the setting, not its control: the next Tab reaches that, and a held Enter cannot flip it. */
function focusOn(element: HTMLElement, name: string) {
  const named = element.matches("div, section") && !element.hasAttribute("role");
  element.tabIndex = -1;
  if (named) {
    element.setAttribute("role", "group");
    element.setAttribute("aria-label", name);
  }
  element.addEventListener(
    "blur",
    () => {
      element.removeAttribute("tabindex");
      if (!named) return;
      element.removeAttribute("role");
      element.removeAttribute("aria-label");
    },
    { once: true },
  );
  element.focus({ preventScroll: true });
}

function highlight(element: HTMLElement) {
  element.setAttribute("data-sought", "");
  window.setTimeout(() => element.removeAttribute("data-sought"), HIGHLIGHT_MS);
}

/** Scrolls to the setting last asked for once its page shows it, or to the nearest place there is.
 * `missing` names the setting when it could not be shown. */
export function useReveal(page: RefObject<HTMLElement | null>, first: Landing | null = null) {
  const [sought, setSought] = useState<Landing | null>(first);
  const [missing, setMissing] = useState<string | null>(null);

  useEffect(() => {
    const main = page.current;
    if (!sought || !main) return;

    let landed: HTMLElement | undefined;
    const land = (element: HTMLElement) => {
      landed = element;
      scrollTo(main, element);
      focusOn(element, sought.name);
      if (!sought.isPage) highlight(element);
    };
    const look = () => {
      const element = sought.isPage ? (main.querySelector<HTMLElement>("h2") ?? undefined) : find(main, sought.name);
      if (element && element !== landed) land(element);
      else if (landed) scrollTo(main, landed);
    };

    const watcher = new MutationObserver(look);
    const stop = () => {
      watcher.disconnect();
      window.clearTimeout(deadline);
      for (const event of ["pointerdown", "wheel", "keydown"]) window.removeEventListener(event, stop, true);
    };
    const deadline = window.setTimeout(() => {
      stop();
      if (landed) return;
      setMissing(sought.name);
      const nearest = find(main, sought.card) ?? main.querySelector<HTMLElement>("h2");
      if (nearest) land(nearest);
    }, SETTLE_MS);
    // Whatever the user does next wins over a page still filling in.
    for (const event of ["pointerdown", "wheel", "keydown"]) window.addEventListener(event, stop, true);
    watcher.observe(main, { childList: true, subtree: true });
    look();
    return stop;
  }, [sought, page]);

  return {
    sought,
    missing,
    reveal(result: Landing) {
      setMissing(null);
      // A copy, so choosing the same place twice goes there twice.
      setSought({ ...result });
    },
    forget() {
      setMissing(null);
      setSought(null);
    },
  };
}
