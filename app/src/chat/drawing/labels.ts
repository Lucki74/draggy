import type { UnfinishedPage } from "./unfinished";

/** What is being made right now, as the key of what the user reads. It goes by the last thing that was written. */

const NAMES: [RegExp, string][] = [
  [/^input:range$/, "htmlMakesSliders"],
  [/^input:(checkbox|radio)$/, "htmlMakesChoices"],
  [/^(input|select|textarea|form|fieldset)/, "htmlMakesFields"],
  [/^button$/, "htmlMakesButtons"],
  [/^(table|thead|tbody|tr|td|th)$/, "htmlMakesTable"],
  [/^(ul|ol|li)$/, "htmlMakesList"],
  [/^h[1-6]$/, "htmlMakesHeading"],
  [/^(svg|canvas|path|rect|g|line|circle|ellipse|polyline|polygon|text)$/, "htmlMakesDrawing"],
  [/^a-/, "htmlMakesScene"],
  [/^p$/, "htmlMakesText"],
];
/** A box or a word in between says less than what came before it. */
const LOOKED_BACK = 5;

const nameOf = (element: Element) => {
  const name = element.localName;
  return name === "input" ? `input:${(element.getAttribute("type") ?? "text").toLowerCase()}` : name;
};
const isChart = (element: Element) => /chart|graph/i.test([...element.attributes].map(({ value }) => value).join(" "));

export function labelOf({ page, last }: UnfinishedPage): string {
  const body = page.body;
  if (last?.localName === "style") return "htmlMakesLook";
  // A script in the head comes before there is anything to make work.
  const isScript = last?.localName === "script" || body.lastElementChild?.localName === "script";
  if (isScript && body.children.length > 1) {
    if ([...body.querySelectorAll("svg, canvas")].some(isChart)) return "htmlMakesChart";
    return "htmlMakesWork";
  }
  const written = [...body.querySelectorAll("*")].filter((element) => !/^(script|style)$/.test(element.localName)).slice(-LOOKED_BACK).reverse();
  for (const [index, element] of written.entries()) {
    const label = NAMES.find(([names]) => names.test(nameOf(element)))?.[1];
    // Only the last thing counts as text: a heading further back is done.
    if (!label || (index > 0 && /Heading|Text/.test(label))) continue;
    if (label === "htmlMakesHeading" && body.querySelectorAll("h1, h2, h3, h4, h5, h6").length > 1) return "htmlMakesText";
    return label === "htmlMakesDrawing" && isChart(element) ? "htmlMakesChart" : label;
  }
  if (written.length > 0) return "htmlMakesParts";
  return page.querySelector("style") ? "htmlMakesLook" : "htmlMakesStart";
}

/** Not oftener than one can read. */
const SHOWN_MS = 450;

export interface LabelLine {
  say(label: string): void;
  end(): void;
}

/** Shows labels one after the other, each for long enough. What came and went in between is left out. */
export function createLabelLine(show: (label: string) => void): LabelLine {
  let shown = "";
  let next = "";
  let timer: ReturnType<typeof setTimeout> | undefined;
  const change = () => {
    timer = undefined;
    if (next === shown) return;
    shown = next;
    show(shown);
    timer = setTimeout(change, SHOWN_MS);
  };
  return {
    say(label) {
      next = label;
      if (timer === undefined) change();
    },
    end: () => clearTimeout(timer),
  };
}
