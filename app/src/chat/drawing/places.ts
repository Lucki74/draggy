/** What is empty in the text of a page and meant for something: its script fills it in. */

const BOXES = "svg, canvas, tbody, ul, ol, div[id], section[id], main[id]";
const WORDS = "output, strong, b, em, span[id], p[id], td[id], h1, h2, h3";

export const isEmpty = (element: Element): boolean => element.children.length === 0 && !element.textContent?.trim();

/** A grey box, a grey word, or nothing. */
export function placeOf(element: Element): "box" | "words" | null {
  if (!isEmpty(element)) return null;
  if (element.matches(BOXES)) return "box";
  return element.matches(WORDS) ? "words" : null;
}

/** On what a script will fill, and on empty boxes a script may give a length. pageScript.ts takes them off again. */
export const FILLED = "data-soon";
export const GROWS = "data-grow";

export function markPlaces(body: Element): void {
  for (const element of body.querySelectorAll("*")) {
    if (placeOf(element)) element.setAttribute(FILLED, "");
    else if (element.matches("i, span, div") && element.childNodes.length === 0) element.setAttribute(GROWS, "");
  }
}
