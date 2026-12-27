import { bodyOf } from "../domMembers";
import { dropTraps } from "../htmlDrawing";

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

/** Null when the text ends in a place that cannot be told from the rest, such as an attribute with a > in it. */
export function readPage(source: string, isWriting: boolean): UnfinishedPage | null {
  // Half a tag, or half a character, is not there yet.
  const written = isWriting ? `${source.replace(/<[^<>]*$/, "").replace(/&#?\w*$/, "")}<!--${END}-->` : source;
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
  return { page, isOpen: (node) => node === last || (node.nodeType === Node.TEXT_NODE ? node === before : node.contains(last)), last };
}
