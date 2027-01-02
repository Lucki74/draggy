import type { Element, ElementContent, Root } from "hast";

/** In a table every word stays whole, and a wide table scrolls. A link, a path or a key has no word to keep, so it is
 * marked and may break: the style sheet gives `long-word` a least width. */

/** Too long for a column, with a sign or a digit amid its letters: "Rechtsschutzversicherungs-Gesellschaften," is words. */
const PIECE = "[!-~\\p{Script=Latin}\\p{Script=Cyrillic}]";
const UNBROKEN = new RegExp(`(?<!${PIECE})(?=${PIECE}*[\\d/\\\\_.:=?&#%@+][\\p{L}\\d/\\\\_])${PIECE}{25,}`, "gu");

const isMath = (element: Element) => [element.properties.className].flat().some((name) => String(name).startsWith("katex"));

function mark(element: Element): void {
  element.children = element.children.flatMap((child): ElementContent[] => {
    if (child.type === "element" && !isMath(child)) mark(child);
    if (child.type !== "text") return [child];
    const pieces: ElementContent[] = [];
    let last = 0;
    for (const { 0: word, index } of child.value.matchAll(UNBROKEN)) {
      if (index > last) pieces.push({ type: "text", value: child.value.slice(last, index) });
      pieces.push({ type: "element", tagName: "span", properties: { className: ["long-word"] }, children: [{ type: "text", value: word }] });
      last = index + word.length;
    }
    if (last === 0) return [child];
    if (last < child.value.length) pieces.push({ type: "text", value: child.value.slice(last) });
    return pieces;
  });
}

export function rehypeLongWords() {
  const visit = (parent: Root | Element) => {
    for (const child of parent.children) {
      if (child.type !== "element") continue;
      if (child.tagName === "td" || child.tagName === "th") mark(child);
      else visit(child);
    }
  };
  return visit;
}
