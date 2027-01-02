// @vitest-environment jsdom
import { afterEach, describe, expect, it } from "vitest";
import { cleanup, render } from "@testing-library/react";
import { MARKDOWN_COMPONENTS } from "../chat/markdown";
import { SettledMarkdown } from "../chat/SettledMarkdown";
import StreamingMarkdown from "../chat/StreamingMarkdown";
import { nextWordEnd } from "../chat/streamReveal";

/** A dollar sign is a price or the edge of a formula, and a reply may hold both. */

afterEach(cleanup);

const settled = (source: string) =>
  render(<SettledMarkdown source={source} components={MARKDOWN_COMPONENTS} />).container;
const streamed = (source: string) =>
  render(<StreamingMarkdown source={source} streaming animateOnMount={false} components={MARKDOWN_COMPONENTS} />).container;
const formulas = (root: HTMLElement) =>
  [...root.querySelectorAll('annotation[encoding="application/x-tex"]')].map((formula) => formula.textContent);

const MONEY = [
  "Over the full loan you pay $1,432.25 × 360 = $515,609 in total, so $215,609 of it is interest.",
  "It costs $5 and $10.",
  "It costs $20/month, not $25.",
  "The plans are $5, $10 or $20.",
  "Expect $5-$10 a month.",
  "Expect $5–$10 a month.",
  "Expect $20 to $30.",
  "Expect $1.5M/$2M.",
  "Between $1k and $2k.",
  "It is $5.",
  "Pay $5 now\nand $10 later.",
  "Gas is $1.50 per therm (about $0.05/kWh).",
  "$3,000 + $500 = $3,500",
  "A profit of $300 - $120 = $180.",
  "Was ~$40, now <$30.",
  "It went from -$5 to +$5.",
  "It costs US$5 or A$8.",
  "It costs 5$ or 10$.",
  "It costs 5 $ or 6 $ more.",
  "It costs 5$, then 10$.",
  "Add 5 $ + 3 $ = 8 $.",
  "About $20 to 30$ each.",
  "Set $HOME and $PATH first.",
  "Set $MY_VAR and $MY_PATH first.",
  "Look in $HOME/$USER.",
];

const MATHS: [string, string[]][] = [
  ["Take $x^2$ here.", ["x^2"]],
  ["It is $\\frac{a}{b}$.", ["\\frac{a}{b}"]],
  ["For each $n$, add one.", ["n"]],
  ["Then $5x + 3$ follows.", ["5x + 3"]],
  ["Then $2$ follows.", ["2"]],
  ["$x$, $y$ and $z$", ["x", "y", "z"]],
  ["The $n$th term, the $n$-th term", ["n", "n"]],
  ["Take 2$x$ of it.", ["x"]],
  ["Take $ x + y $ of it.", ["x + y"]],
  ["Take $ \\alpha $ of it.", ["\\alpha"]],
  ["Take $a = b$, $a < b$ and $f(x) = 2x$.", ["a = b", "a < b", "f(x) = 2x"]],
  ["About $\\approx$5 of them.", ["\\approx"]],
  ["The set $\\{1, 2\\}$.", ["\\{1, 2\\}"]],
  ["So $a +\nb$ it is.", ["a +\nb"]],
  ["**$x$** and *$y$*", ["x", "y"]],
  ["Both \\(x\\) and $y$.", ["x", "y"]],
  ["$$\nx^2\n$$", ["x^2"]],
  ["Here $$x^2$$ inline.", ["x^2"]],
  ["\\[x^2\\]", ["x^2"]],
  // A dollar sign inside a formula.
  ["$M = 300{,}000 \\times 0.003333 = \\$1{,}432.25$", ["M = 300{,}000 \\times 0.003333 = \\$1{,}432.25"]],
  ["Principal: $1{,}432.25 - 1{,}000.00 = \\$432.25$ a month", ["1{,}432.25 - 1{,}000.00 = \\$432.25"]],
  ["$\\$5$", ["\\$5"]],
  ["$$\n\\$5 + \\$6\n$$", ["\\$5 + \\$6"]],
];

/** A formula beside a price, and the text that is left once the formula is taken out. */
const BOTH: [string, string[]][] = [
  ["It costs $5 and the formula is $x^2$.", ["x^2"]],
  ["At $x$ = 3 you pay $5 and $10, at $y$ more.", ["x", "y"]],
  ["If one costs $5, then $n$ cost $5n$.", ["n", "5n"]],
  ["Pay \\$5 for $x$ of them.", ["x"]],
  ["Run `echo $A$B` for $5.", []],
];

const ways = [["finished", settled], ["streaming", streamed]] as const;

describe.each(ways)("a %s reply", (_, show) => {
  it.each(MONEY)("leaves money alone: %s", (source) => {
    const root = show(source);
    expect(formulas(root)).toEqual([]);
    expect(root.textContent?.replace(/\s+/g, " ").trim()).toBe(source.replace(/\s+/g, " "));
  });

  it.each(MATHS)("draws a formula: %s", (source, expected) => {
    const root = show(source);
    expect(formulas(root)).toEqual(expected);
    expect(root.querySelector(".katex-error")).toBeNull();
  });

  it.each(BOTH)("tells them apart: %s", (source, expected) => {
    expect(formulas(show(source))).toEqual(expected);
  });
});

it.each(MONEY)("draws no formula on the way to: %s", (source) => {
  for (let end = nextWordEnd(source, 0, true); end < source.length; end = nextWordEnd(source, end, false)) {
    expect(formulas(settled(source.slice(0, end)))).toEqual([]);
    cleanup();
  }
});
