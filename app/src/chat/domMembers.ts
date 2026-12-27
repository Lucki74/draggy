/**
 * Reads and changes a page a model wrote through the DOM's own members. A form answers `form.children` with its field
 * of that name, and a document `document.body` with its picture of that name, so neither is asked directly.
 */

function getter<Owner extends Node, Key extends keyof Owner>(owner: { prototype: Owner }, key: Key): (from: Owner) => Owner[Key] {
  const get = Object.getOwnPropertyDescriptor(owner.prototype, key)?.get;
  if (!get) throw new Error(`The DOM has no ${String(key)}`);
  return (from) => get.call(from) as Owner[Key];
}

const members = () => ({
  body: getter(Document, "body"),
  head: getter(Document, "head"),
  root: getter(Document, "documentElement"),
  tagName: getter(Element, "tagName"),
  attributes: getter(Element, "attributes"),
  children: getter(Element, "children"),
  lastElementChild: getter(Element, "lastElementChild"),
  childNodes: getter(Node, "childNodes"),
});

let read: ReturnType<typeof members> | undefined;
/** Made on first use, as this file is also loaded where there is no DOM. */
const own = () => (read ??= members());

export const bodyOf = (page: Document) => own().body(page);
export const headOf = (page: Document) => own().head(page);
export const rootOf = (page: Document) => own().root(page);
export const tagOf = (element: Element) => own().tagName(element).toLowerCase();
/** Lists of their own, so what is taken out meanwhile leaves none unread. */
export const attributesOf = (element: Element): Attr[] => Array.from(own().attributes(element));
export const childrenOf = (element: Element): Element[] => Array.from(own().children(element));
export const nodesOf = (element: Element): Node[] => Array.from(own().childNodes(element));
export const lastChildOf = (element: Element) => own().lastElementChild(element);

export function dropAttribute(element: Element, name: string): void {
  Element.prototype.removeAttribute.call(element, name);
}

export function drop(element: Element): void {
  Element.prototype.remove.call(element);
}

/** Leaves what is in the element in its place. */
export function unwrap(element: Element): void {
  Element.prototype.replaceWith.apply(element, nodesOf(element) as ChildNode[]);
}
