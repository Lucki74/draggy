import { bodyOf } from "../domMembers";
import { dropTraps } from "../htmlDrawing";
import { MAY_GO_ON, mendPage } from "./mending";

/** Reads a page whose end is not written yet. */

/** Stands where the writing has got to. The parser keeps a comment in its place everywhere, in a table as well. */
const END = "draggy-end";

export interface UnfinishedPage {
  page: Document;
  /** Whether more of this element, or of this text, is still to come. */
  isOpen(node: Node): boolean;
  /** The element the last letter went into. Text in a style or script counts as that element. */
  last: Element | null;
}

/** Whether this is a scene that was never closed, and only looks finished because a page seems to go on after it. */
export const mayGoOn = (node: Node) => node.lastChild?.nodeType === Node.COMMENT_NODE && node.lastChild.nodeValue === MAY_GO_ON;

/** Null when the text ends in a place that cannot be told from the rest, such as an attribute with a > in it. */
export function readPage(source: string, isWriting: boolean): UnfinishedPage | null {
  // Half a tag, or half a character, is not there yet.
  const whole = isWriting ? source.replace(/<[^<>]*$/, "").replace(/&#?\w*$/, "") : source;
  const written = mendPage(whole, isWriting) + (isWriting ? `<!--${END}-->` : "");
  const page = new DOMParser().parseFromString(written, "text/html");
  dropTraps(bodyOf(page));
  if (!isWriting) return { page, isOpen: () => false, last: null };

  const comments = page.createTreeWalker(page, NodeFilter.SHOW_COMMENT);
  let end: Node | null = null;
  while (comments.nextNode()) if (comments.currentNode.nodeValue === END) end = comments.currentNode;
  // In a style, a script or a text field the mark is part of the text.
  const mark = `<!--${END}-->`;
  const last = end ? end.parentElement : ([...page.querySelectorAll("style, script, textarea, title")].findLast((element) => element.textContent!.endsWith(mark)) ?? null);
  if (!end && !last) return null;
  if (!end && last) last.textContent = last.textContent!.slice(0, -mark.length);
  const before = end?.previousSibling ?? null;
  end?.parentNode?.removeChild(end);
  const holdsEnd = (node: Node) => node === last || (node.nodeType === Node.TEXT_NODE ? node === before : node.contains(last));
  return { page, isOpen: (node) => holdsEnd(node) || (mayGoOn(node) && holdsEnd(node.parentNode!)), last };
}
