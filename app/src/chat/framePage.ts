import { HANDLER, guardScript } from "./drawing/loopGuard";
import { bodyOf } from "./domMembers";
import { sceneCss } from "./drawing/sceneFrame";
import FIT from "./drawing/fit.ts?page";
import PAGE from "./drawing/pageScript.ts?page";
import { markPlaces } from "./drawing/places";
import type { PageSetup } from "./drawing/pageScript";
import START from "./framePageStart.js?raw";

/** Builds the document an isolated frame shows, from HTML that a server or a model wrote. It brings a JavaScript parser
 * along, so load it with import() when there is a page to show. */

/** Colours the page starts with, which its own styles may change. */
export interface FrameLook {
  dark: boolean;
  css: string;
  /** Added for a page with a background of its own. */
  card?: string;
}

export interface FramePage {
  html: string;
  /** What the page's scripts carry, and what the policy it is served under asks for. */
  nonce: string;
  /** A script could not be read, or none of them can run here. */
  isMissingScripts: boolean;
}

export interface FrameSetup {
  looks?: FrameLook[];
  /** The rules that bring the looks' fonts along. */
  fonts?: string;
  /** Asks what to say in a password field, which becomes a plain one. Without it, such a field stays. */
  passwordNote?: string;
  /** The page takes the place of its draft: what its scripts filled in arrives. */
  arrival?: PageSetup;
  /** For a page with 3D scenes: our script that draws them. */
  scenes?: { script: string; isStill: boolean };
}

/** Tags that load something or open another page by being there. A tag's name follows its "<" at once, so no other
 * spelling makes one, however often the text is read and written again. In XML a name may have any prefix, also one
 * with letters that \s takes for blanks, so the mark goes on the name behind it. */
export const ARMED = String.raw`<(\/?)((?:[^\t\n\f\r /<>]*:)?)((?:link|iframe|frame|frameset|object|embed|portal|fencedframe|base)(?=[\s/>]))`;

const SCRIPT_TYPES = new Set(["", "module", "text/javascript", "application/javascript"]);
/** Code that a library from outside would have to translate first. */
const NEEDS_LIBRARY = /babel|jsx|tsx|typescript/;

interface Colours {
  dark: boolean;
  background: string;
  text: string;
}

const lookCss = ({ dark, background, text }: Colours, rem: string): FrameLook => ({
  dark,
  css: `html{color-scheme:${dark ? "dark" : "light"};background:${background};color:${text};font:${rem}/1.5 system-ui,sans-serif}
body{margin:0;font-size:0.875rem;padding:16px;box-sizing:border-box;overflow-wrap:break-word}`,
});

const PAPER: Colours = { dark: false, background: "#ffffff", text: "#1a1e24" };
const NIGHT: Colours = { dark: true, background: "#15171a", text: "#e7eaed" };

/** The app's own colours first, then the opposite ones, for a page that cannot be read in the first. */
export function frameLooks(): FrameLook[] {
  const dark = document.body.classList.contains("dark");
  const style = getComputedStyle(document.body);
  const own = (name: string) => style.getPropertyValue(name).trim();
  const background = own("--surface-base");
  const text = own("--text-primary");
  const [app, other] = dark ? [NIGHT, PAPER] : [PAPER, NIGHT];
  // What 1rem is in the app, so the page follows the text size of the settings.
  const rem = getComputedStyle(document.documentElement).fontSize || "1rem";
  return [lookCss(background && text ? { dark, background, text } : app, rem), lookCss(other, rem)];
}

function newNonce(): string {
  return Array.from(crypto.getRandomValues(new Uint8Array(16)), (byte) => byte.toString(16).padStart(2, "0")).join("");
}

/** A value as code for one of our scripts, with nothing in it that could end that script. */
const inScript = (value: unknown) => JSON.stringify(value).replace(/</g, "\\u003c");

const HAS_LOOP = /\b(?:for|while|do)\b/;
/** Text that would end the script it is put in. */
const ENDS_SCRIPT = /<(?:\/?script|!--)/i;

/** The handlers of the page that hold a loop, by their text, as code for a list. The page's start script makes the
 * others from their text. */
function loopingHandlers(page: Document): string {
  const texts = new Set<string>();
  for (const element of page.querySelectorAll("*")) {
    for (const { name, value } of element.attributes) if (name.startsWith("on") && HAS_LOOP.test(value) && !ENDS_SCRIPT.test(value)) texts.add(value);
  }
  return [...texts]
    .map((text) => [text, guardScript(`(${HANDLER.replace("CODE", () => text)})`, "expression")])
    .filter(([, code]) => code !== null)
    .map(([text, code]) => `[${JSON.stringify(text)},${code}]`)
    .join(",");
}

export function buildFramePage(source: string, { looks = frameLooks(), fonts, passwordNote, arrival, scenes }: FrameSetup = {}): FramePage {
  const nonce = newNonce();
  let isUnread = false;
  let left = 0;
  let running = 0;
  const page = new DOMParser().parseFromString(source, "text/html");
  // Code stays out of the text that is searched for tags, and goes back in as it was.
  const code: string[] = [];
  const setCode = (element: Element, text: string) => {
    element.textContent = `/*${nonce}:${code.push(text) - 1}*/`;
  };

  for (const meta of page.querySelectorAll("meta[http-equiv]")) meta.remove();
  for (const script of page.querySelectorAll("script")) {
    const type = (script.getAttribute("type") ?? "").trim().toLowerCase();
    // A file from outside is never loaded, and a map or rules for loading could change what the page may load. One that
    // does not run now would still run later, with whatever the page puts in it.
    const isIdle = !(script instanceof HTMLScriptElement) || !script.text.trim() || script.hasAttribute("nomodule");
    // The library for scenes is not missed where ours draws them.
    if ((script.hasAttribute("src") && !(scenes && /a-?frame/i.test(script.getAttribute("src")!))) || NEEDS_LIBRARY.test(type)) left += 1;
    if (isIdle || script.hasAttribute("src") || type === "importmap" || type === "speculationrules") {
      script.remove();
      continue;
    }
    for (const name of ["nonce", "language", "event", "for"]) script.removeAttribute(name);
    if (!SCRIPT_TYPES.has(type)) {
      setCode(script, script.text);
      continue;
    }
    const guarded = guardScript(script.text, type === "module" ? "module" : "script");
    if (guarded === null) {
      isUnread = true;
      script.remove();
      continue;
    }
    running += 1;
    script.setAttribute("nonce", nonce);
    setCode(script, guarded);
  }

  const charset = page.createElement("meta");
  charset.setAttribute("charset", "utf-8");
  const style = (css: string) => {
    const element = page.createElement("style");
    setCode(element, css);
    return element;
  };
  const script = (code: string) => {
    const element = page.createElement("script");
    element.setAttribute("nonce", nonce);
    setCode(element, code);
    return element;
  };
  const look = style(looks[0].css);
  look.id = "draggy-look";
  const setup = inScript({ looks, armed: ARMED, passwordNote, handler: HANDLER });
  const first: Element[] = [charset, look, script(`(() => {${FIT}\n${START}\nstartFramePage(${setup});})()`)];
  if (fonts) first.splice(1, 0, style(fonts));
  if (arrival) markPlaces(bodyOf(page));
  if (scenes) first.push(style(sceneCss()), script(`(() => {${scenes.script}\ndraggyPage.startPage(${inScript({ isStill: scenes.isStill, arrives: Boolean(arrival) })});})()`));
  else if (arrival) first.push(script(`(() => {${PAGE}\ndraggyPage.startPage(${inScript(arrival)});})()`));
  const hasHandlers = [...page.querySelectorAll("*")].some((element) => element.getAttributeNames().some((name) => name.startsWith("on")));
  const isMissingScripts = isUnread || (left > 0 && running === 0 && !hasHandlers);
  const handlers = loopingHandlers(page);
  if (handlers) first.push(script(`draggyHandlers([${handlers}])`));
  page.head.prepend(...first);

  const html = page.documentElement.outerHTML
    .replace(new RegExp(ARMED, "gi"), "<$1$2x-$3")
    .replace(new RegExp(`/\\*${nonce}:(\\d+)\\*/`, "g"), (_, index: string) => code[Number(index)]);
  return { html: `<!doctype html>\n${html}`, nonce, isMissingScripts };
}
