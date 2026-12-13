import { readFileSync } from "node:fs";
import path from "node:path";
import { describe, expect, it } from "vitest";

const read = (file: string) => readFileSync(path.resolve(__dirname, "..", file), "utf8");

/** WebKit bug 326939: a grid item whose min-height is not auto keeps a stale row height after the
 * text rewraps. These folds close through the item's overflow: hidden instead of min-height: 0. */
describe("grid fold items", () => {
  it.each(["chat/StepLine.tsx", "chat/ProcessFold.tsx"])("%s keeps min-h-0 off the item of a 0fr fold", (file) => {
    const items = read(file)
      .split("grid-rows-[0fr]")
      .slice(1)
      .map((after) => after.match(/className=(?:"|{`)([^"`]*)/)?.[1]);
    expect(items.length).toBeGreaterThan(0);
    for (const item of items) expect(item).not.toMatch(/\bmin-h-0\b/);
  });

  it("keeps min-height: 0 off the rail's body", () => {
    const css = read("index.css").replace(/\/\*[\s\S]*?\*\//g, "");
    const rules = [...css.matchAll(/([^{}]*\.rail-body[^{}]*)\{([^}]*)\}/g)].map(([, selector, body]) => `${selector.trim()} {${body}}`);
    expect(rules.length).toBeGreaterThan(0);
    for (const rule of rules) expect(rule).not.toMatch(/min-height:\s*0\b/);
  });
});
