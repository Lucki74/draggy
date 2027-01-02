import { readFileSync } from "node:fs";
import path from "node:path";
import { expect, it } from "vitest";

/** `first:` and its like on a list of selectors build to `:is(…):first-child`. WebKit tries that on every element, so
 * one put first in its parent restyles the one that was first before with all it holds: 330 ms for 1,246 files. */
it("keeps first: and last: off lists of selectors in index.css", () => {
  const css = readFileSync(path.resolve(import.meta.dirname, "../index.css"), "utf8").replace(/\/\*[\s\S]*?\*\//g, "");
  const lists = [...css.matchAll(/([^{};]*,[^{};]*)\{([^{}]*)\}/g)];
  expect(lists.length).toBeGreaterThan(0);
  const slow = lists.filter(([, , body]) => /@apply[^;]*\s(first|last|only|odd|even|nth-[^\s:]+):/.test(body)).map(([, selectors]) => selectors.trim());
  expect(slow).toEqual([]);
});
