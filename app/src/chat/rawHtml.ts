import type { Html, Nodes, Paragraph, Parents, Root } from "mdast";
import type { VFile } from "vfile";

/** What happens to HTML a reply writes without a code fence. A piece with a look of its own or with controls becomes an
 * ```html block, so it is drawn in the same frame as a fenced one. Small tags in a sentence stay in the text. */

/** Tags that belong in a line of text. One alone in a paragraph is still text. */
const IN_TEXT = new Set([
  "a", "abbr", "b", "bdi", "bdo", "big", "br", "cite", "code", "del", "em", "font", "i", "img", "ins", "kbd", "mark", "q",
  "s", "samp", "small", "span", "strike", "strong", "sub", "sup", "time", "tt", "u", "var", "wbr",
]);
/** Left open, these go on through every paragraph after them. */
const RUNS_ON = new Set(["a", "b", "big", "code", "em", "font", "i", "s", "small", "strike", "strong", "tt", "u"]);
/** What a page may have before the part that is seen, or after it. */
const AROUND = new Set(["link", "meta", "script", "style", "title"]);
const VOID = new Set(["area", "base", "br", "col", "embed", "hr", "img", "input", "link", "meta", "source", "track", "wbr"]);

// Each of these has one way to read a text, so a long reply with odd tags takes no longer than any other.
const TAG = /<!--[\s\S]*?(?:-->|$)|<(\/?)([a-z][\w:-]*)(?![\w:-])((?:"[^"]*"|'[^']*'|[^'"<>])*)>/gi;
const FIRST_TAG = /^\s*(?:<!--(?:(?!-->)[\s\S])*-->\s*)*<(!doctype\s+html|[a-z][\w:-]*)/i;

/** Whether HTML says how it looks. Plain tags get the look of the app. */
export const hasOwnLook = (html: string): boolean => /<[^<>]*\sstyle\s*=|<style\b|<svg\b|<a-scene\b|^\s*<(?:!doctype\s+html|html)\b/i.test(html);

/** What the text of a reply cannot show. */
const CONTROL = /<(?:button|input|select|textarea|progress|meter)\b/i;
/** What only a page has. Without any of it, a box with a style around a player is no drawing. */
const PAGE = /<(?:style|svg|a-scene|script|!doctype\s+html|html)\b/i;
const PLAYER = /<(?:video|audio)\b/i;
// A player is the app's own, since a drawing's frame could not give it a file.
const needsFrame = (html: string): boolean => (hasOwnLook(html) || CONTROL.test(html)) && (!PLAYER.test(html) || PAGE.test(html) || CONTROL.test(html));

const FENCED_PAGE = /(?:`{3}|~{3})\s*(?:html|svg)\b/i;

const PLACED_MEDIA = /!\[|<(?:img|video|audio)\b/i;

/** Whether a reply may hold what would begin again when drawn anew: a drawing, or a picture, video or sound. */
export const mayBeginAgain = (text: string): boolean => FENCED_PAGE.test(text) || needsFrame(text) || PLACED_MEDIA.test(text);

const firstTag = (text: string): string | null => {
  const name = FIRST_TAG.exec(text)?.[1].toLowerCase();
  return name ? (name.startsWith("!") ? "html" : name) : null;
};

/** Parts of a page that nobody sees. */
const UNSEEN = new Set(["head", "link", "meta", "script", "title"]);

/** Whether a piece begins with something to see. */
export const startsSeen = (html: string): boolean => !UNSEEN.has(firstTag(html) ?? "");

/** Under a heading either may follow: a page that is drawn, or an example of code. */
const UNDER_HEADING = /^(?:h[1-6]|p|div|section|main|article|header|figure|hr)$/;
/** Longer than this, it is taken for what it is so far. */
const UNSURE_CHARS = 400;

/** Whether a piece that starts with a heading has shown neither a look of its own nor a tag of an example so far. */
export const mayGetLook = (html: string): boolean =>
  html.length < UNSURE_CHARS &&
  /^h[1-6]$/.test(firstTag(html) ?? "") &&
  [...html.matchAll(TAG)].every(([, , name]) => !name || UNDER_HEADING.test(name.toLowerCase()) || IN_TEXT.has(name.toLowerCase()));

/** How many of this tag a text opens, and how many of them it leaves open. */
function count(text: string, tag: string) {
  let opened = 0;
  let left = 0;
  for (const [, slash, name, rest] of text.matchAll(TAG)) {
    if (name?.toLowerCase() !== tag) continue;
    if (slash) left -= 1;
    else {
      opened += 1;
      if (!VOID.has(tag) && !rest.endsWith("/")) left += 1;
    }
  }
  return { opened, left };
}

const from = (node: Nodes) => node.position?.start.offset ?? 0;
const to = (node: Nodes) => node.position?.end.offset ?? 0;

/** The start of a shape, of a comment, or of a tag that is still written. */
const IN_SCENE = /^\s*(?:<\/?a-|<!--|<\/?a?$)/;

/** The last child of a scene that is open at this one. One that is never closed ends before the first ordinary text. */
function sceneEnd(children: Nodes[], at: number, source: string, open: number): { last: number; isClosed: boolean } {
  let last = at;
  let left = open;
  let isInside = true;
  for (let index = at + 1; index < children.length; index++) {
    const text = source.slice(from(children[index]), to(children[index]));
    left += count(text, "a-scene").left;
    if (left <= 0) return { last: index, isClosed: true };
    isInside &&= IN_SCENE.test(text);
    if (isInside) last = index;
  }
  return { last, isClosed: false };
}

/** The last child of the page that starts at this one, or -1 when none starts here. A blank line ends a piece of HTML in
 * Markdown, so the rest of a page is in the children after it. */
function pageEnd(children: Nodes[], at: number, source: string, unfinished: boolean): number {
  const node = children[at];
  if (node.type !== "html" && node.type !== "paragraph") return -1;
  let tag = firstTag(source.slice(from(node), to(node)));
  if (!tag || (IN_TEXT.has(tag) && node.type === "paragraph")) return -1;
  const looks = (end: number) => (needsFrame(source.slice(from(node), to(children[end]))) ? end : -1);

  let opened = 0;
  let left = 0;
  let scenes = 0;
  let scene = { last: at, isClosed: true };
  for (let index = at; index < children.length; index++) {
    const text = source.slice(from(children[index]), to(children[index]));
    const found = count(text, tag);
    opened += found.opened;
    left += found.left;
    scenes += count(text, "a-scene").left;
    if (scenes > 0 && index >= scene.last) scene = sceneEnd(children, index, source, scenes);
    if (index < scene.last) continue;
    if (!scene.isClosed) return looks(index);
    if (opened === 0 || left > 0) continue;
    if (node.type === "paragraph" && !text.trimEnd().endsWith(">")) return -1;

    const next = children[index + 1];
    const after = next?.type === "html" ? firstTag(source.slice(from(next), to(next))) : null;
    if (after && (AROUND.has(tag) || AROUND.has(after))) {
      tag = after;
      opened = 0;
      continue;
    }
    return looks(index);
  }
  if (unfinished) return looks(children.length - 1);
  return node.type === "html" ? looks(at) : -1;
}

/** The pages among the blocks of a reply, as the first and last block of each. */
export function rawPages(children: Nodes[], source: string, unfinished: boolean): [number, number][] {
  const pages: [number, number][] = [];
  for (let at = 0; at < children.length; at++) {
    const end = pageEnd(children, at, source, unfinished);
    if (end < 0) continue;
    pages.push([at, end]);
    at = end;
  }
  return pages;
}

const asText = (html: Html) => ({ type: "text" as const, value: html.value, position: html.position });

/** Shows a tag that is never closed as it was written, or it would go on through the text after it. */
function showUnclosed(parent: Parents, source: string) {
  const children = parent.children as Nodes[];
  const open: { tag: string; at: number }[] = [];
  children.forEach((node, at) => {
    if (node.type !== "html") return;
    if (parent.type === "root" || parent.type === "blockquote" || parent.type === "listItem") {
      const tag = firstTag(node.value);
      if (tag && RUNS_ON.has(tag) && count(source.slice(from(node), to(parent)), tag).left > 0) {
        children[at] = { type: "paragraph", children: [asText(node)], position: node.position } as Paragraph;
      }
      return;
    }
    const [, slash, name, rest] = [...node.value.matchAll(TAG)][0] ?? [];
    const tag = name?.toLowerCase();
    if (!tag || VOID.has(tag) || rest.endsWith("/")) return;
    if (!slash) {
      open.push({ tag, at });
      return;
    }
    const match = open.findLastIndex((other) => other.tag === tag);
    if (match >= 0) open.splice(match, 1);
  });
  for (const { at } of open) children[at] = asText(children[at] as Html);
}

export function remarkRawHtml({ unfinished = false }: { unfinished?: boolean } = {}) {
  return (tree: Root, file: VFile) => {
    const source = String(file);
    if (!source.includes("<")) return;
    for (const [first, last] of rawPages(tree.children, source, unfinished).reverse()) {
      const [start, end] = [tree.children[first], tree.children[last]];
      tree.children.splice(first, last - first + 1, {
        type: "code",
        lang: "html",
        value: source.slice(from(start), to(end)),
        position: { start: start.position!.start, end: end.position!.end },
      });
    }
    const visit = (parent: Parents) => {
      if (parent.type === "blockquote" || parent.type === "listItem") {
        // Each line in here may begin with the marks of the quote or the list, so a piece is taken by itself.
        parent.children.forEach((child, at) => {
          if (child.type === "html" && needsFrame(child.value)) parent.children[at] = { ...child, type: "code", lang: "html" };
        });
      }
      if (!unfinished) showUnclosed(parent, source);
      for (const child of parent.children) if ("children" in child) visit(child);
    };
    visit(tree);
  };
}
