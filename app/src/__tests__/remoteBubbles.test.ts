import { readFileSync } from "node:fs";
import path from "node:path";
import { expect, it } from "vitest";

/** A user's turn is as wide as its own words, so a share of it broke "yes" into two lines. MessageItem caps the turn. */
it("gives a bubble on the remote page no width that is a share of its own words", () => {
  const css = readFileSync(path.resolve(import.meta.dirname, "../remote/ui/remote.css"), "utf8").replace(/\/\*[\s\S]*?\*\//g, "");
  const insideTurn = [...css.matchAll(/([^{};]*group\\\/turn[\s>][^{}]*)\{([^{}]*)\}/g)];
  expect(insideTurn.filter(([, , body]) => /(?:width|inline-size|flex-basis)\s*:[^;]*%/.test(body)).map(([, selector]) => selector.trim())).toEqual([]);
});
