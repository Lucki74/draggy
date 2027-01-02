import { visit } from "unist-util-visit";
import type { Element, Root } from "hast";

/** Makes the ways a model writes a media file into the ones the app draws, before the sanitizer drops them. */

const isText = (value: unknown): value is string => typeof value === "string";

/** file:///home/me/a.mp3 and C:\a.mp3 as a path from the root. Another computer's share, file://host/…, stays as it is. */
const asPath = (address: string) => address.trim().replace(/^file:\/\/(?:localhost)?(?=\/)/i, "").replace(/^(?=[a-z]:(?:[\\/]|%5C))/i, "/");

const sourceOf = (tag: Element): unknown =>
  tag.properties.src ?? tag.children.find((child): child is Element => child.type === "element" && child.tagName === "source")?.properties.src;

export function rehypeMediaTags() {
  return (tree: Root) =>
    visit(tree, "element", (node) => {
      if (node.tagName === "video" || node.tagName === "audio") {
        const src = sourceOf(node);
        if (!isText(src)) return;
        node.properties = { src, title: node.properties.title, dataKind: node.tagName };
        node.tagName = "img";
        node.children = [];
      }
      for (const name of ["src", "href"] as const) {
        const address = node.properties[name];
        if (isText(address)) node.properties[name] = asPath(address);
      }
    });
}
