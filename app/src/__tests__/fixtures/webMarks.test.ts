// Golden fixtures for the marks in a web answer. core/crates/research/tests/fixtures.rs runs the same JSON in Rust.
import { describe, expect, it } from "vitest";
import fixture from "../../../../shared/fixtures/research/webMarks.json";
import { findPassage, preparePage, type ReadPage } from "../../research/passages";
import { WebMarks } from "../../research/webMarks";

const pages = fixture.pages as Record<string, ReadPage>;

interface SettleInput {
  earlier: number;
  pages: string[];
  passes: string[];
}

function marksFor(input: SettleInput): WebMarks {
  const marks = new WebMarks(input.earlier);
  for (const name of input.pages) marks.add(pages[name]);
  return marks;
}

describe("marks in a web answer", () => {
  for (const { name, fn, input, expected } of fixture.cases) {
    if (fn === "findPassage") {
      const { page, statement } = input as { page: string; statement: string };
      it(name, () => expect(findPassage(statement, preparePage(pages[page]))).toBe(expected));
      continue;
    }
    const settle = input as SettleInput;
    it(name, () => {
      const marks = marksFor(settle);
      expect(settle.passes.map((pass) => marks.settle(pass, false))).toEqual(expected);
    });
    it(`${name}, while it is written`, () => {
      const marks = marksFor(settle);
      for (const pass of settle.passes) {
        const cuts = [...pass].map((_, at, letters) => marks.settle(letters.slice(0, at + 1).join(""), true).text);
        const finished = marks.settle(pass, false).text;
        // What is on screen only ever grows, so a mark can't come and go.
        for (const [at, shown] of cuts.entries()) expect((cuts[at + 1] ?? finished).startsWith(shown), shown).toBe(true);
      }
    });
  }
});
