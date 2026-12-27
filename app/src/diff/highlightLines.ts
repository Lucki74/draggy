/** A run of text and the Prism token classes around it. */
export interface Segment {
  text: string;
  classes: string[];
}

interface HastNode {
  type: string;
  value?: string;
  properties?: { className?: unknown };
  children?: HastNode[];
}

export interface Highlighter {
  registered: (language: string) => boolean;
  highlight: (value: string, language: string) => HastNode;
}

function flatten(node: HastNode, classes: string[], out: Segment[]) {
  if (node.type === "text") {
    out.push({ text: node.value ?? "", classes });
    return;
  }
  const own = node.properties?.className;
  const next = Array.isArray(own) ? [...classes, ...own.map(String)] : classes;
  for (const child of node.children ?? []) flatten(child, next, out);
}

/** Highlights lines together, so strings and comments that span lines keep their colour. */
export function highlightLines(highlighter: Highlighter, language: string, lines: string[]): Segment[][] {
  const flat: Segment[] = [];
  flatten(highlighter.highlight(lines.join("\n"), language), [], flat);
  const result: Segment[][] = [[]];
  for (const segment of flat) {
    segment.text.split("\n").forEach((part, index) => {
      if (index > 0) result.push([]);
      if (part) result[result.length - 1].push({ text: part, classes: segment.classes });
    });
  }
  while (result.length < lines.length) result.push([]);
  return result;
}
