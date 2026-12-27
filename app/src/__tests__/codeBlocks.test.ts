import { describe, expect, it } from "vitest";
import { blockStarts, colourBlocks, editBlocks, moveColours, splitBlocks, type CodeBlock } from "../canvas/codeBlocks";
import type { Segment } from "../diff/highlightLines";

/** The code editor keeps its text in blocks, so that a letter in a long file only draws the lines around it. */

const file = (lines: number) => Array.from({ length: lines }, (_, index) => `line ${index}`).join("\n");
const textOf = (blocks: CodeBlock[]) => blocks.map((block) => block.text).join("\n");
const spelled = (colours: Segment[][] | null) => colours?.map((line) => line.map((run) => run.text).join("")).join("\n");
/** Every line in one colour, named after its block. */
const painted = (blocks: CodeBlock[], name = "old") =>
  colourBlocks(
    blocks,
    blocks,
    new Map(blocks.map((block) => [block.id, block.text.split("\n").map((text) => (text ? [{ text, classes: [`${name}-${block.id}`] }] : []))])),
  );

describe("the blocks of a text", () => {
  it("draws a letter by changing one block of a long file", () => {
    const before = splitBlocks(file(5000));
    const text = file(5000).replace("line 2520", "line x2520");
    const after = editBlocks(before, text);

    expect(textOf(after)).toBe(text);
    expect(after.filter((block, index) => block !== before[index])).toHaveLength(1);
    expect(after.map((block) => block.id)).toEqual(before.map((block) => block.id));
  });

  it("counts the lines after an edit from the new text", () => {
    const after = editBlocks(splitBlocks(file(300)), file(300).replace("line 3\n", "line 3\n\n\n"));
    const lines = textOf(after).split("\n");
    blockStarts(after).forEach((start, index) => expect(lines[start]).toBe(after[index].text.split("\n")[0]));
  });

  it("spells the text after any edit, and so do its colours", () => {
    let seed = 7;
    const random = (below: number) => (seed = (seed * 48271) % 2147483647) % below;
    const pieces = ["x", "\n", "\n\n", "", "😀", "line 1\nline 2\n", file(180), "line 50"];
    let text = file(260);
    let blocks = painted(splitBlocks(text));
    for (let round = 0; round < 400; round++) {
      const from = random(text.length + 1);
      const removed = round % 9 === 0 ? random(1500) : random(4);
      text = text.slice(0, from) + pieces[random(pieces.length)] + text.slice(from + removed);
      blocks = editBlocks(blocks, text);
      expect(textOf(blocks)).toBe(text);
      for (const block of blocks) {
        expect(block.lineCount).toBe(block.text.split("\n").length);
        expect(block.lineCount).toBeLessThanOrEqual(100);
        expect(spelled(block.colours)).toBe(block.text);
      }
      expect(new Set(blocks.map((block) => block.id)).size).toBe(blocks.length);
    }
  });

  it("keeps the same blocks when nothing changed", () => {
    const blocks = splitBlocks(file(120));
    expect(editBlocks(blocks, file(120))).toBe(blocks);
  });
});

describe("colours that move with an edit", () => {
  const line = (...runs: [string, string][]) => runs.map(([text, name]) => ({ text, classes: [name] }));

  it("gives a new letter the colour of the one before it", () => {
    const moved = moveColours("const a", [line(["const", "keyword"], [" a", "plain"])], "constx a");
    expect(moved).toEqual([line(["const", "keyword"], ["x", "keyword"], [" a", "plain"])]);
  });

  it("carries the colours of the lines below over a new line", () => {
    const moved = moveColours("one\ntwo", [line(["one", "a"]), line(["two", "b"])], "one\n\ntwo");
    expect(moved).toEqual([line(["one", "a"]), [], line(["two", "b"])]);
  });

  it("leaves the other lines as they are, so that only one is drawn again", () => {
    const [block] = painted(splitBlocks(file(40)));
    const moved = moveColours(block.text, block.colours!, block.text.replace("line 20", "line x20"));
    expect(moved.flatMap((runs, row) => (runs === block.colours![row] ? [] : [row]))).toEqual([20]);

    const longer = moveColours(block.text, block.colours!, block.text.replace("line 20", "line 20\n"));
    expect(longer.slice(22)).toEqual(block.colours!.slice(21));
    expect(longer.slice(22).every((runs, row) => runs === block.colours![row + 21])).toBe(true);
  });

  it("does not cut an emoji in half", () => {
    const moved = moveColours("😀", [line(["😀", "string"])], "😁");
    expect(moved).toEqual([line(["😁", "string"])].map((runs) => runs.map((run) => ({ ...run, classes: [] }))));
  });
});

describe("colours that come late", () => {
  const red = (block: CodeBlock) => block.text.split("\n").map((text) => [{ text, classes: ["new"] }]);

  it("puts them on the letters they were read for", () => {
    const read = splitBlocks("let a\nlet b");
    const now = editBlocks(read, "let abc\nlet b");
    const late = colourBlocks(now, read, new Map([[read[0].id, [[{ text: "let", classes: ["keyword"] }, { text: " a", classes: ["name"] }], [{ text: "let b", classes: ["keyword"] }]]]]));
    expect(late[0].colours).toEqual([
      [{ text: "let", classes: ["keyword"] }, { text: " a", classes: ["name"] }, { text: "bc", classes: ["name"] }],
      [{ text: "let b", classes: ["keyword"] }],
    ]);
  });

  it("leaves blocks alone that became one since", () => {
    const read = painted(splitBlocks(file(100)));
    const now = editBlocks(read, file(100).replace("line 49\n", "line 49"));
    expect(now).toHaveLength(1);
    const late = colourBlocks(now, read, new Map([[read[0].id, red(read[0])]]));
    expect(late[0]).toBe(now[0]);
  });

  it("does not draw a block again when its colours are the same", () => {
    const blocks = painted(splitBlocks(file(60)));
    expect(painted(blocks)[0]).toBe(blocks[0]);
  });
});
